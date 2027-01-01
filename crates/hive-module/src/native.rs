//! [`Module`] and [`Instance`] over wasmtime (ADR 0034).

use std::ops::{DerefMut, Range};
use std::sync::Arc;

use wasmtime::{Caller, Engine, Extern, ExternType, Linker, Memory, Store, TypedFunc};

use crate::{BUFFER, Imports, MEMORY, ModuleError, NAMESPACE, operate, range};

/// A compiled module, which any number of [`Instance`]s can run. It can be
/// compiled off the thread that runs it.
#[derive(Clone, Debug)]
pub struct Module {
    wasm: Arc<[u8]>,
    compiled: wasmtime::Module,
}

impl Module {
    /// Compiles the bytes of a module.
    ///
    /// Only the binary format is accepted, except with this crate's feature
    /// `wat`, which tests alone ask for.
    ///
    /// # Errors
    ///
    /// [`ModuleError::Invalid`] if the bytes are not a module the runtime
    /// accepts.
    pub fn compile(wasm: &[u8]) -> Result<Self, ModuleError> {
        Self::for_worker(wasm.into())
    }

    /// As [`compile`](Self::compile). On the web, the module for a job that was
    /// sent to a Web Worker; native has none, and only tests send jobs.
    ///
    /// # Errors
    ///
    /// As [`compile`](Self::compile).
    pub fn for_worker(wasm: Arc<[u8]>) -> Result<Self, ModuleError> {
        let compiled = wasmtime::Module::new(&Engine::default(), &wasm)
            .map_err(|error| ModuleError::Invalid(format!("{error:#}")))?;
        Ok(Self { wasm, compiled })
    }

    /// The bytes it was made from, to send to a worker.
    pub fn wasm(&self) -> &Arc<[u8]> {
        &self.wasm
    }
}

/// What the imports of an instance reach.
struct State<I> {
    imports: I,
    /// The reply of the import under way, kept so that a call allocates
    /// nothing.
    reply: Vec<u8>,
}

/// One running copy of a [`Module`], with its memory.
pub struct Instance<I: 'static> {
    store: Store<State<I>>,
    exports: wasmtime::Instance,
    memory: Memory,
    buffer: TypedFunc<u32, u32>,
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
    /// [`ModuleError::Link`] or the errors of a call if instantiating fails.
    pub fn new(
        module: &Module,
        names: &'static [&'static str],
        imports: I,
    ) -> Result<Self, ModuleError> {
        for import in module.compiled.imports() {
            let offered = import.module() == NAMESPACE
                && names.contains(&import.name())
                && matches!(import.ty(), ExternType::Func(_));
            if !offered {
                return Err(ModuleError::MissingImport {
                    module: import.module().to_owned(),
                    name: import.name().to_owned(),
                });
            }
        }
        let engine = module.compiled.engine();
        let mut linker = Linker::new(engine);
        for (index, &name) in names.iter().enumerate() {
            linker
                .func_wrap(
                    NAMESPACE,
                    name,
                    move |caller: Caller<'_, State<I>>,
                          request: u32,
                          request_len: u32,
                          reply: u32,
                          capacity: u32| {
                        let call = ImportCall {
                            index,
                            name,
                            request: (request, request_len),
                            reply: (reply, capacity),
                        };
                        call.answer(caller).map_err(wasmtime::Error::new)
                    },
                )
                .map_err(|error| ModuleError::Link(format!("{error:#}")))?;
        }
        let state = State {
            imports,
            reply: Vec::new(),
        };
        let mut store = Store::new(engine, state);
        let instance =
            linker
                .instantiate(&mut store, &module.compiled)
                .map_err(|error| match error.downcast::<ModuleError>() {
                    Ok(error) => error,
                    Err(error) => ModuleError::Link(format!("{error:#}")),
                })?;
        let memory = instance
            .get_memory(&mut store, MEMORY)
            .ok_or_else(|| ModuleError::MissingExport(MEMORY.to_owned()))?;
        let buffer = instance
            .get_typed_func(&mut store, BUFFER)
            .map_err(|_| ModuleError::MissingExport(BUFFER.to_owned()))?;
        Ok(Self {
            store,
            exports: instance,
            memory,
            buffer,
        })
    }

    /// Calls the export `export`, `(request_len) -> reply_len`, with `request`
    /// in the module's buffer, and leaves what it replies in `reply`, in place
    /// of what it held.
    ///
    /// # Errors
    ///
    /// [`ModuleError::MissingExport`] if there is no such export of that type,
    /// and otherwise why the module is at fault. `reply` is then empty.
    pub fn call(
        &mut self,
        export: &str,
        request: &[u8],
        reply: &mut Vec<u8>,
    ) -> Result<(), ModuleError> {
        reply.clear();
        let function: TypedFunc<u32, u32> = self.export(export)?;
        let len = u32::try_from(request.len()).map_err(|_| ModuleError::OutOfBounds)?;
        let range = self.buffer_range(len, len)?;
        self.memory.data_mut(&mut self.store)[range].copy_from_slice(request);
        let reply_len = function.call(&mut self.store, len).map_err(fault)?;
        // Asked again: the buffer may have moved while the module ran.
        let range = self.buffer_range(0, reply_len)?;
        reply.extend_from_slice(&self.memory.data(&self.store)[range]);
        Ok(())
    }

    /// Calls the export `export`, `() -> u32`, such as the one that says which
    /// version of an interface a module was built for.
    ///
    /// # Errors
    ///
    /// As [`call`](Self::call).
    pub fn number(&mut self, export: &str) -> Result<u32, ModuleError> {
        let function: TypedFunc<(), u32> = self.export(export)?;
        function.call(&mut self.store, ()).map_err(fault)
    }

    /// What answers the imports.
    pub fn imports(&mut self) -> impl DerefMut<Target = I> + '_ {
        &mut self.store.data_mut().imports
    }

    /// The export `name` as a function of this type.
    fn export<Params, Results>(
        &mut self,
        name: &str,
    ) -> Result<TypedFunc<Params, Results>, ModuleError>
    where
        Params: wasmtime::WasmParams,
        Results: wasmtime::WasmResults,
    {
        self.exports
            .get_typed_func(&mut self.store, name)
            .map_err(|_| ModuleError::MissingExport(name.to_owned()))
    }

    /// Where `len` bytes of the module's buffer are, after asking it to hold at
    /// least `ask`.
    fn buffer_range(&mut self, ask: u32, len: u32) -> Result<Range<usize>, ModuleError> {
        let address = self.buffer.call(&mut self.store, ask).map_err(fault)?;
        range(self.memory.data_size(&self.store), address, len)
    }
}

/// One call of an import, as the module made it: each range is an address and a
/// length.
struct ImportCall {
    index: usize,
    name: &'static str,
    request: (u32, u32),
    reply: (u32, u32),
}

impl ImportCall {
    /// Checks the module's ranges, runs the operation and writes its reply,
    /// returning the reply's length.
    fn answer<I: Imports>(&self, mut caller: Caller<'_, State<I>>) -> Result<u32, ModuleError> {
        let Some(Extern::Memory(memory)) = caller.get_export(MEMORY) else {
            return Err(ModuleError::MissingExport(MEMORY.to_owned()));
        };
        let (data, state) = memory.data_and_store_mut(&mut caller);
        let request = range(data.len(), self.request.0, self.request.1)?;
        let out = range(data.len(), self.reply.0, self.reply.1)?;
        operate(
            &mut state.imports,
            self.index,
            self.name,
            &data[request],
            out.len(),
            &mut state.reply,
        )?;
        let len = state.reply.len();
        data[out.start..out.start + len].copy_from_slice(&state.reply);
        // At most the capacity, a `u32`.
        Ok(len as u32)
    }
}

/// The error of a failed call: the one an import raised, or else the trap.
fn fault(error: wasmtime::Error) -> ModuleError {
    match error.downcast::<ModuleError>() {
        Ok(error) => error,
        Err(error) => ModuleError::Trap(format!("{error:#}")),
    }
}
