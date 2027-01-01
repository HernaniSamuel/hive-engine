//! [`Module`] and [`Instance`] over the browser's `WebAssembly` (ADR 0034): on
//! the page through `js-sys`, with no `unsafe` and no JavaScript file, and in a
//! Web Worker, which has no browser to call, through `worker.rs` (ADR 0056).
//!
//! An instance's [`Imports`] live in an `Rc<RefCell<_>>` ([`Held`]) shared with
//! what answers the module, on the page one closure per import, dropped with the
//! instance. No borrow of it is held while the module runs. An import at fault
//! records why and throws, and since a module can catch that exception, what was
//! recorded, not what the module does next, is the result of the call.
//!
//! A module that recurses through an import can exhaust the JavaScript stack
//! inside the engine's own frames. The exception goes through them without
//! running anything of theirs, so the borrow of the state is never given back:
//! the instance then drops its closures and makes the cell again, which keeps
//! the [`Imports`] but leaves the module without them. Its operation may have
//! stopped half way.

use std::cell::{OnceCell, RefCell, RefMut};
use std::collections::BTreeMap;
use std::ops::DerefMut;
use std::rc::Rc;
use std::sync::Arc;

use js_sys::{Function, Object, Reflect, Uint8Array, WebAssembly};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};

use crate::worker::WorkerInstance;
use crate::{BUFFER, Imports, MEMORY, ModuleError, NAMESPACE, operate, range};

/// An import as JavaScript sees it: `(request, request_len, reply,
/// reply_capacity) -> reply_len`, which throws for `Err`.
type Import = Closure<dyn FnMut(u32, u32, u32, u32) -> Result<u32, JsValue>>;

/// What is said of a call stack exhausted inside an import.
pub(crate) const OVERFLOW: &str = "the call stack overflowed in an import";

/// A compiled module, which any number of [`Instance`]s can run.
///
/// On the page it is a number of the table [`MODULES`], so that a job, which must
/// be able to go to another thread, can hold one. The compiled module itself
/// belongs to the thread that compiled it, as every JavaScript value does, and a
/// program has no other on the web. The last clone to go takes it out of the
/// table. In a Web Worker ([`for_worker`](Self::for_worker)) it is the bytes
/// alone.
#[derive(Clone, Debug)]
pub struct Module {
    wasm: Arc<[u8]>,
    /// `None` in a worker.
    compiled: Option<Arc<Entry>>,
}

/// What takes a module out of [`MODULES`] when it is dropped.
#[derive(Debug)]
struct Entry(u64);

thread_local! {
    /// The modules in use, by number, and the number of the next one.
    static MODULES: RefCell<(BTreeMap<u64, WebAssembly::Module>, u64)> =
        const { RefCell::new((BTreeMap::new(), 0)) };
}

impl Drop for Entry {
    fn drop(&mut self) {
        // Fails only as the program ends, and the table with it.
        let _ = MODULES.try_with(|modules| modules.borrow_mut().0.remove(&self.0));
    }
}

impl Module {
    /// The compiled module, another handle of the same value; `None` if this is
    /// of a worker.
    fn compiled(&self) -> Option<WebAssembly::Module> {
        let entry = self.compiled.as_ref()?;
        let module = MODULES.with_borrow(|(modules, _)| modules.get(&entry.0).cloned());
        Some(module.expect("the program has one thread, and a module is in its table while held"))
    }

    /// Compiles the bytes of a module, on the page's thread. Chrome refuses
    /// one above 8 MiB there (ADR 0037).
    ///
    /// Only the binary format is accepted.
    ///
    /// # Errors
    ///
    /// [`ModuleError::Invalid`] if the browser does not accept the bytes.
    pub fn compile(wasm: &[u8]) -> Result<Self, ModuleError> {
        let module = WebAssembly::Module::new(&Uint8Array::from(wasm).into())
            .map_err(|error| ModuleError::Invalid(message(&error)))?;
        let entry = MODULES.with_borrow_mut(|(modules, next)| {
            let number = *next;
            *next += 1;
            modules.insert(number, module);
            Entry(number)
        });
        Ok(Self {
            wasm: wasm.into(),
            compiled: Some(Arc::new(entry)),
        })
    }

    /// The module of the bytes `wasm` for a job that was sent to a Web Worker:
    /// only there, in a worker that runs [`WORKER_SCRIPT`](crate::WORKER_SCRIPT),
    /// do its instances work. On native it is [`compile`](Self::compile).
    ///
    /// # Errors
    ///
    /// None on the web: bytes that are no module are [`ModuleError::Invalid`]
    /// when an instance is made, which compiles them.
    pub fn for_worker(wasm: Arc<[u8]>) -> Result<Self, ModuleError> {
        Ok(Self {
            wasm,
            compiled: None,
        })
    }

    /// The bytes it was made from, to send to a worker.
    pub fn wasm(&self) -> &Arc<[u8]> {
        &self.wasm
    }
}

/// What the imports of an instance reach.
///
/// Whoever answers the module runs an import in two halves, [`ask`](Self::ask)
/// and [`answer`](Self::answer), and copies the request and the reply between
/// the two memories, which only JavaScript can.
pub(crate) struct State<I> {
    /// Those the instance was made with.
    names: &'static [&'static str],
    imports: I,
    /// Why the first import at fault in the call under way failed.
    fault: Option<ModuleError>,
    /// The request and the reply of the import under way, kept so that a call
    /// allocates nothing.
    request: Vec<u8>,
    reply: Vec<u8>,
}

impl<I: Imports> State<I> {
    /// Checks the ranges, each an address and a length, of a call of the import
    /// `index`, and gives where its request is to be copied. `size` is that of
    /// the module's memory, `None` while the module is instantiated, when it
    /// cannot be asked for.
    ///
    /// `None` if the module is at fault, now or earlier in the same call of it:
    /// the import is then to throw, and its operation does not run.
    pub(crate) fn ask(
        &mut self,
        index: usize,
        size: Option<usize>,
        request: (u32, u32),
        reply: (u32, u32),
    ) -> Option<&mut [u8]> {
        if self.fault.is_some() {
            return None;
        }
        let checked = size
            .ok_or_else(|| {
                ModuleError::Link(format!(
                    "the import `{}` was called before the module finished starting",
                    self.names[index]
                ))
            })
            .and_then(|size| {
                let request = range(size, request.0, request.1)?;
                range(size, reply.0, reply.1)?;
                Ok(request.len())
            });
        match checked {
            Ok(len) => {
                self.request.resize(len, 0);
                Some(&mut self.request)
            }
            Err(error) => {
                self.fault = Some(error);
                None
            }
        }
    }

    /// Runs the operation of that import on the request, now there, and gives its
    /// reply, which fits in the `capacity` bytes of room. `None` as
    /// [`ask`](Self::ask).
    pub(crate) fn answer(&mut self, index: usize, capacity: u32) -> Option<&[u8]> {
        let run = operate(
            &mut self.imports,
            index,
            self.names[index],
            &self.request,
            capacity as usize,
            &mut self.reply,
        );
        match run {
            Ok(()) => Some(&self.reply),
            Err(error) => {
                self.fault = Some(error);
                None
            }
        }
    }
}

/// The [`State`] of an instance, of which what answers the module has handles.
///
/// The cell is there but while [`remake`](Self::remake) makes it again.
pub(crate) struct Held<I>(Option<Rc<RefCell<State<I>>>>);

impl<I: Imports> Held<I> {
    fn new(names: &'static [&'static str], imports: I) -> Self {
        Self(Some(Rc::new(RefCell::new(State {
            names,
            imports,
            fault: None,
            request: Vec::new(),
            reply: Vec::new(),
        }))))
    }

    fn cell(&self) -> &Rc<RefCell<State<I>>> {
        self.0.as_ref().expect("the instance has its state")
    }

    /// Another handle.
    pub(crate) fn handle(&self) -> Rc<RefCell<State<I>>> {
        Rc::clone(self.cell())
    }

    /// Whether an exception went through the engine's frames while the state was
    /// borrowed. Asked while nothing of the instance runs.
    fn is_cut(&self) -> bool {
        self.cell().try_borrow_mut().is_err()
    }

    /// Makes the cell again, without the borrow, once every other handle is gone.
    pub(crate) fn remake(&mut self) {
        self.0 = self
            .0
            .take()
            .and_then(Rc::into_inner)
            .map(|state| Rc::new(RefCell::new(state.into_inner())));
    }

    /// Why the first import at fault in the last call failed, if any did.
    pub(crate) fn take_fault(&self) -> Option<ModuleError> {
        self.cell().borrow_mut().fault.take()
    }
}

/// One running copy of a [`Module`], with its memory.
pub struct Instance<I: 'static> {
    held: Held<I>,
    side: Side,
}

/// Where an instance runs.
enum Side {
    Page(PageInstance),
    Worker(WorkerInstance),
}

impl<I: Imports> Instance<I> {
    /// Instantiates `module`, giving it `imports` under the module `hive`: the
    /// import at position `i` of `names` is answered by
    /// [`Imports::call`] with `i`. A module may ask for any of them or none.
    ///
    /// # Errors
    ///
    /// [`ModuleError::MissingImport`] for an import that is not offered,
    /// [`ModuleError::MissingExport`] without `memory` or `hive_buffer`, and
    /// [`ModuleError::Link`] if instantiating fails, as it does when the
    /// module's start function calls an import. For a module of a worker also
    /// [`ModuleError::Invalid`].
    pub fn new(
        module: &Module,
        names: &'static [&'static str],
        imports: I,
    ) -> Result<Self, ModuleError> {
        let mut held = Held::new(names, imports);
        let side = match module.compiled() {
            Some(compiled) => Side::Page(PageInstance::new(&compiled, names, &held)?),
            None => Side::Worker(WorkerInstance::new(&module.wasm, names, &mut held)?),
        };
        Ok(Self { held, side })
    }

    /// Calls the export `export`, `(request_len) -> reply_len`, with `request`
    /// in the module's buffer, and leaves what it replies in `reply`, in place
    /// of what it held.
    ///
    /// # Errors
    ///
    /// [`ModuleError::MissingExport`] if there is no such export of that type,
    /// as far as JavaScript can tell, and otherwise why the module is at fault.
    /// `reply` is then empty.
    pub fn call(
        &mut self,
        export: &str,
        request: &[u8],
        reply: &mut Vec<u8>,
    ) -> Result<(), ModuleError> {
        reply.clear();
        match &mut self.side {
            Side::Page(page) => page.call(&mut self.held, export, request, reply),
            Side::Worker(worker) => worker.call(&mut self.held, export, request, reply),
        }
    }

    /// Calls the export `export`, `() -> u32`, such as the one that says which
    /// version of an interface a module was built for.
    ///
    /// # Errors
    ///
    /// As [`call`](Self::call).
    pub fn number(&mut self, export: &str) -> Result<u32, ModuleError> {
        match &mut self.side {
            Side::Page(page) => page.number(&mut self.held, export),
            Side::Worker(worker) => worker.number(&mut self.held, export),
        }
    }

    /// What answers the imports.
    pub fn imports(&mut self) -> impl DerefMut<Target = I> + '_ {
        RefMut::map(self.held.cell().borrow_mut(), |state| &mut state.imports)
    }
}

/// An instance on the page's thread.
struct PageInstance {
    exports: Object,
    memory: WebAssembly::Memory,
    buffer: Function,
    /// What the module's imports call, each with a handle of the state.
    closures: Vec<Import>,
}

/// Answers one call of the import `index` over `state`, its ranges as
/// [`State::ask`] takes them, or throws. `memory` is there once the module has
/// started.
fn import<I: Imports>(
    state: &mut State<I>,
    memory: Option<&WebAssembly::Memory>,
    index: usize,
    request: (u32, u32),
    reply: (u32, u32),
) -> Result<u32, JsValue> {
    // A new view at each call: the buffer is detached when the memory grows.
    let view = memory.map(|memory| Uint8Array::new(&memory.buffer()));
    let size = view.as_ref().map(|view| view.length() as usize);
    if let (Some(asked), Some(view)) = (state.ask(index, size, request, reply), &view) {
        // Both ends are inside the view, whose length is a `u32`.
        view.subarray(request.0, request.0 + request.1)
            .copy_to(asked);
        if let Some(answer) = state.answer(index, reply.1) {
            // At most the capacity, a `u32`.
            let len = answer.len() as u32;
            view.subarray(reply.0, reply.0 + len).copy_from(answer);
            return Ok(len);
        }
    }
    let why = state.fault.as_ref().map(ToString::to_string);
    Err(js_sys::Error::new(&why.unwrap_or_default()).into())
}

impl PageInstance {
    /// An instance of `module`, whose imports `names` are answered by `held`.
    fn new<I: Imports>(
        module: &WebAssembly::Module,
        names: &[&str],
        held: &Held<I>,
    ) -> Result<Self, ModuleError> {
        check_imports(module, names)?;
        let link = |error: JsValue| ModuleError::Link(message(&error));
        let known: Rc<OnceCell<WebAssembly::Memory>> = Rc::default();
        let offered = Object::new();
        let mut closures = Vec::with_capacity(names.len());
        for (index, &name) in names.iter().enumerate() {
            let state = held.handle();
            let memory = Rc::clone(&known);
            let closure: Import = Closure::new(move |request, request_len, reply, capacity| {
                // Borrowed already only if an exception left an operation
                // without running anything and the module caught it. V8 lets
                // no module catch a stack overflow, which other engines may.
                let Ok(mut state) = state.try_borrow_mut() else {
                    return Err(js_sys::Error::new(OVERFLOW).into());
                };
                let (request, reply) = ((request, request_len), (reply, capacity));
                import(&mut state, memory.get(), index, request, reply)
            });
            Reflect::set(&offered, &name.into(), closure.as_ref()).map_err(link)?;
            closures.push(closure);
        }
        let namespaces = Object::new();
        Reflect::set(&namespaces, &NAMESPACE.into(), &offered).map_err(link)?;
        let instance = WebAssembly::Instance::new(module, &namespaces);
        // A start function that called an import faulted, even if it caught
        // the exception. A borrow not given back is a stack overflow in it.
        if held.is_cut() {
            return Err(ModuleError::Link(OVERFLOW.to_owned()));
        }
        if let Some(fault) = held.take_fault() {
            return Err(fault);
        }
        let exports = instance.map_err(link)?.exports();
        let memory = Reflect::get(&exports, &MEMORY.into())
            .ok()
            .and_then(|value| value.dyn_into::<WebAssembly::Memory>().ok())
            .ok_or_else(|| ModuleError::MissingExport(MEMORY.to_owned()))?;
        let buffer = export(&exports, BUFFER, 1)?;
        // From here on the imports are answered.
        let _ = known.set(memory.clone());
        Ok(Self {
            exports,
            memory,
            buffer,
            closures,
        })
    }

    /// [`Instance::call`].
    fn call<I: Imports>(
        &mut self,
        held: &mut Held<I>,
        export: &str,
        request: &[u8],
        reply: &mut Vec<u8>,
    ) -> Result<(), ModuleError> {
        let function = self::export(&self.exports, export, 1)?;
        let len = u32::try_from(request.len()).map_err(|_| ModuleError::OutOfBounds)?;
        let (view, start, end) = self.buffer_view(held, len, len)?;
        view.subarray(start, end).copy_from(request);
        let reply_len = self.invoke(held, export, &function, Some(len))?;
        // Asked again: the buffer may have moved while the module ran.
        let (view, start, end) = self.buffer_view(held, 0, reply_len)?;
        reply.resize(reply_len as usize, 0);
        view.subarray(start, end).copy_to(reply);
        Ok(())
    }

    /// [`Instance::number`].
    fn number<I: Imports>(&mut self, held: &mut Held<I>, export: &str) -> Result<u32, ModuleError> {
        let function = self::export(&self.exports, export, 0)?;
        self.invoke(held, export, &function, None)
    }

    /// Runs the export `name`, which is `function`, and gives the number it
    /// returned.
    fn invoke<I: Imports>(
        &mut self,
        held: &mut Held<I>,
        name: &str,
        function: &Function,
        argument: Option<u32>,
    ) -> Result<u32, ModuleError> {
        let returned = match argument {
            Some(argument) => function.call1(&JsValue::UNDEFINED, &argument.into()),
            None => function.call0(&JsValue::UNDEFINED),
        };
        let overflowed = held.is_cut();
        if overflowed {
            // Their handles go with them, so that the instance's is the last.
            self.closures.clear();
            held.remake();
        }
        // Before what the module did: it may have caught the exception.
        if let Some(fault) = held.take_fault() {
            return Err(fault);
        }
        if overflowed {
            return Err(ModuleError::Trap(OVERFLOW.to_owned()));
        }
        let value = returned.map_err(|error| ModuleError::Trap(message(&error)))?;
        let number = value
            .as_f64()
            .ok_or_else(|| ModuleError::MissingExport(name.to_owned()))?;
        // An `i32` reaches JavaScript signed: back to the same 32 bits.
        Ok(number as i64 as u32)
    }

    /// The module's memory as it is now, and where `len` bytes of its buffer
    /// are in it, after asking it to hold at least `ask`.
    fn buffer_view<I: Imports>(
        &mut self,
        held: &mut Held<I>,
        ask: u32,
        len: u32,
    ) -> Result<(Uint8Array, u32, u32), ModuleError> {
        let buffer = self.buffer.clone();
        let address = self.invoke(held, BUFFER, &buffer, Some(ask))?;
        let view = Uint8Array::new(&self.memory.buffer());
        let range = range(view.length() as usize, address, len)?;
        // Both ends are inside the view, whose length is a `u32`.
        Ok((view, range.start as u32, range.end as u32))
    }
}

/// Refuses a module that asks for something that is not among the functions
/// `names` of the module `hive`, before it is instantiated: the browser's own
/// error would not say which.
fn check_imports(module: &WebAssembly::Module, names: &[&str]) -> Result<(), ModuleError> {
    for import in WebAssembly::Module::imports(module).iter() {
        let field = |key: &str| {
            Reflect::get(&import, &key.into())
                .ok()
                .and_then(|value| value.as_string())
                .unwrap_or_default()
        };
        let (from, name) = (field("module"), field("name"));
        if from != NAMESPACE || !names.contains(&name.as_str()) || field("kind") != "function" {
            return Err(ModuleError::MissingImport { module: from, name });
        }
    }
    Ok(())
}

/// The export `name`, if it is a function of `parameters` parameters.
fn export(exports: &Object, name: &str, parameters: u32) -> Result<Function, ModuleError> {
    Reflect::get(exports, &name.into())
        .ok()
        .and_then(|value| value.dyn_into::<Function>().ok())
        .filter(|function| function.length() == parameters)
        .ok_or_else(|| ModuleError::MissingExport(name.to_owned()))
}

/// What a JavaScript exception says.
fn message(error: &JsValue) -> String {
    match error.dyn_ref::<js_sys::Error>() {
        Some(error) => error.message().into(),
        None => format!("{error:?}"),
    }
}
