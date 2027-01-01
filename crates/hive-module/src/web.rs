//! [`Module`] and [`Instance`] over the browser's `WebAssembly` (ADR 0034),
//! through `js-sys`: no `unsafe` and no JavaScript file.
//!
//! An instance's [`Imports`] live in an `Rc<RefCell<_>>` shared with one
//! closure per import, dropped with the instance. No borrow of it is held while
//! the module runs. An import at fault records why and throws, and since a
//! module can catch that exception, what was recorded, not what the module
//! does next, is the result of the call.
//!
//! A module that recurses through an import can exhaust the JavaScript stack
//! inside the engine's own frames. The exception goes through them without
//! running anything of theirs, so the borrow of the state is never given back:
//! the instance then drops its closures and makes the cell again, which keeps
//! the [`Imports`] but leaves the module without them. Its operation may have
//! stopped half way.

use std::cell::{RefCell, RefMut};
use std::collections::BTreeMap;
use std::ops::DerefMut;
use std::rc::Rc;
use std::sync::Arc;

use js_sys::{Function, Object, Reflect, Uint8Array, WebAssembly};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};

use crate::{BUFFER, Imports, MEMORY, ModuleError, NAMESPACE, operate, range};

/// An import as JavaScript sees it: `(request, request_len, reply,
/// reply_capacity) -> reply_len`, which throws for `Err`.
type Import = Closure<dyn FnMut(u32, u32, u32, u32) -> Result<u32, JsValue>>;

/// What is said of a call stack exhausted inside an import.
const OVERFLOW: &str = "the call stack overflowed in an import";

/// A compiled module, which any number of [`Instance`]s can run.
///
/// It is a number of the table [`MODULES`], so that a job, which must be able
/// to go to another thread, can hold one. The module itself belongs to the
/// thread that compiled it, as every JavaScript value does, and a program has
/// no other on the web. The last clone to go takes it out of the table.
#[derive(Clone, Debug)]
pub struct Module(Arc<Entry>);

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
    /// Puts `module` in the table.
    fn keep(module: WebAssembly::Module) -> Self {
        MODULES.with_borrow_mut(|(modules, next)| {
            let number = *next;
            *next += 1;
            modules.insert(number, module);
            Self(Arc::new(Entry(number)))
        })
    }

    /// The module itself: another handle of the same value.
    fn compiled(&self) -> WebAssembly::Module {
        MODULES
            .with_borrow(|(modules, _)| modules.get(&self.0.0).cloned())
            .expect("the program has one thread, and a module is in its table while held")
    }

    /// Compiles the bytes of a module, on the calling thread. Chrome refuses
    /// one above 8 MiB there (ADR 0037).
    ///
    /// Only the binary format is accepted.
    ///
    /// # Errors
    ///
    /// [`ModuleError::Invalid`] if the browser does not accept the bytes.
    pub fn compile(wasm: &[u8]) -> Result<Self, ModuleError> {
        WebAssembly::Module::new(&Uint8Array::from(wasm).into())
            .map(Self::keep)
            .map_err(|error| ModuleError::Invalid(message(&error)))
    }
}

/// What the imports of an instance reach.
struct State<I> {
    imports: I,
    /// `None` while the module is instantiated, when it cannot be asked for.
    memory: Option<WebAssembly::Memory>,
    /// Why the first import at fault in the call under way failed.
    fault: Option<ModuleError>,
    /// The request and the reply of the import under way, kept so that a call
    /// allocates nothing.
    request: Vec<u8>,
    reply: Vec<u8>,
}

/// One call of an import, as the module made it: each range is an address and a
/// length.
struct ImportCall {
    index: usize,
    name: &'static str,
    request: (u32, u32),
    reply: (u32, u32),
}

impl<I: Imports> State<I> {
    /// Answers `call`, or throws: its own fault, or an earlier one of the same
    /// call of the module, without running the operation.
    fn import(&mut self, call: &ImportCall) -> Result<u32, JsValue> {
        if self.fault.is_none() {
            match self.answer(call) {
                Ok(len) => return Ok(len),
                Err(error) => self.fault = Some(error),
            }
        }
        let why = self.fault.as_ref().map(ToString::to_string);
        Err(js_sys::Error::new(&why.unwrap_or_default()).into())
    }

    /// Checks the module's ranges, runs the operation and writes its reply,
    /// returning the reply's length.
    fn answer(&mut self, call: &ImportCall) -> Result<u32, ModuleError> {
        let Some(memory) = &self.memory else {
            return Err(ModuleError::Link(format!(
                "the import `{}` was called before the module finished starting",
                call.name
            )));
        };
        // A new view at each call: the buffer is detached when the memory grows.
        let view = Uint8Array::new(&memory.buffer());
        let size = view.length() as usize;
        let request = range(size, call.request.0, call.request.1)?;
        let out = range(size, call.reply.0, call.reply.1)?;
        self.request.resize(request.len(), 0);
        // Both ends are inside the view, whose length is a `u32`.
        view.subarray(request.start as u32, request.end as u32)
            .copy_to(&mut self.request);
        operate(
            &mut self.imports,
            call.index,
            call.name,
            &self.request,
            out.len(),
            &mut self.reply,
        )?;
        let len = self.reply.len();
        view.subarray(out.start as u32, (out.start + len) as u32)
            .copy_from(&self.reply);
        // At most the capacity, a `u32`.
        Ok(len as u32)
    }
}

/// One running copy of a [`Module`], with its memory.
pub struct Instance<I: 'static> {
    /// `None` only while [`recover`](Self::recover) makes it again.
    state: Option<Rc<RefCell<State<I>>>>,
    exports: Object,
    memory: WebAssembly::Memory,
    buffer: Function,
    /// What the module's imports call, each with a handle of the state.
    closures: Vec<Import>,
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
    /// module's start function calls an import.
    pub fn new(
        module: &Module,
        names: &'static [&'static str],
        imports: I,
    ) -> Result<Self, ModuleError> {
        let module = module.compiled();
        check_imports(&module, names)?;
        let state = Rc::new(RefCell::new(State {
            imports,
            memory: None,
            fault: None,
            request: Vec::new(),
            reply: Vec::new(),
        }));
        let link = |error: JsValue| ModuleError::Link(message(&error));
        let offered = Object::new();
        let mut closures = Vec::with_capacity(names.len());
        for (index, &name) in names.iter().enumerate() {
            let state = Rc::clone(&state);
            let closure: Import = Closure::new(move |request, request_len, reply, capacity| {
                // Borrowed already only if an exception left an operation
                // without running anything and the module caught it. V8 lets
                // no module catch a stack overflow, which other engines may.
                let Ok(mut state) = state.try_borrow_mut() else {
                    return Err(js_sys::Error::new(OVERFLOW).into());
                };
                state.import(&ImportCall {
                    index,
                    name,
                    request: (request, request_len),
                    reply: (reply, capacity),
                })
            });
            Reflect::set(&offered, &name.into(), closure.as_ref()).map_err(link)?;
            closures.push(closure);
        }
        let namespaces = Object::new();
        Reflect::set(&namespaces, &NAMESPACE.into(), &offered).map_err(link)?;
        let instance = WebAssembly::Instance::new(&module, &namespaces);
        // A start function that called an import faulted, even if it caught
        // the exception. A borrow not given back is a stack overflow in it.
        let fault = match state.try_borrow_mut() {
            Ok(mut state) => state.fault.take(),
            Err(_) => Some(ModuleError::Link(OVERFLOW.to_owned())),
        };
        if let Some(fault) = fault {
            return Err(fault);
        }
        let exports = instance.map_err(link)?.exports();
        let memory = Reflect::get(&exports, &MEMORY.into())
            .ok()
            .and_then(|value| value.dyn_into::<WebAssembly::Memory>().ok())
            .ok_or_else(|| ModuleError::MissingExport(MEMORY.to_owned()))?;
        let buffer = export(&exports, BUFFER, 1)?;
        state.borrow_mut().memory = Some(memory.clone());
        Ok(Self {
            state: Some(state),
            exports,
            memory,
            buffer,
            closures,
        })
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
        let function = self::export(&self.exports, export, 1)?;
        let len = u32::try_from(request.len()).map_err(|_| ModuleError::OutOfBounds)?;
        let (view, start, end) = self.buffer_view(len, len)?;
        view.subarray(start, end).copy_from(request);
        let reply_len = self.invoke(export, &function, Some(len))?;
        // Asked again: the buffer may have moved while the module ran.
        let (view, start, end) = self.buffer_view(0, reply_len)?;
        reply.resize(reply_len as usize, 0);
        view.subarray(start, end).copy_to(reply);
        Ok(())
    }

    /// Calls the export `export`, `() -> u32`, such as the one that says which
    /// version of an interface a module was built for.
    ///
    /// # Errors
    ///
    /// As [`call`](Self::call).
    pub fn number(&mut self, export: &str) -> Result<u32, ModuleError> {
        let function = self::export(&self.exports, export, 0)?;
        self.invoke(export, &function, None)
    }

    /// What answers the imports.
    pub fn imports(&mut self) -> impl DerefMut<Target = I> + '_ {
        RefMut::map(self.state().borrow_mut(), |state| &mut state.imports)
    }

    /// The state, which only [`recover`](Self::recover) takes out, to put it
    /// back at once.
    fn state(&self) -> &RefCell<State<I>> {
        self.state.as_ref().expect("the instance has its state")
    }

    /// If an exception went through the engine's frames while the state was
    /// borrowed, makes its cell again, without the borrow, and says so.
    fn recover(&mut self) -> bool {
        if self.state().try_borrow_mut().is_ok() {
            return false;
        }
        // Their handles go with them, so that this one is the last.
        self.closures.clear();
        self.state = self
            .state
            .take()
            .and_then(Rc::into_inner)
            .map(|state| Rc::new(RefCell::new(state.into_inner())));
        true
    }

    /// Runs the export `name`, which is `function`, and gives the number it
    /// returned.
    fn invoke(
        &mut self,
        name: &str,
        function: &Function,
        argument: Option<u32>,
    ) -> Result<u32, ModuleError> {
        let returned = match argument {
            Some(argument) => function.call1(&JsValue::UNDEFINED, &argument.into()),
            None => function.call0(&JsValue::UNDEFINED),
        };
        let overflowed = self.recover();
        // Before what the module did: it may have caught the exception.
        let fault = self.state().borrow_mut().fault.take();
        if let Some(fault) = fault {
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
    fn buffer_view(&mut self, ask: u32, len: u32) -> Result<(Uint8Array, u32, u32), ModuleError> {
        let buffer = self.buffer.clone();
        let address = self.invoke(BUFFER, &buffer, Some(ask))?;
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
