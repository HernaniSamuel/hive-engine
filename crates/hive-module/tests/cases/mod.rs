//! What `hive-module` does on every platform, as small modules written in the
//! text format: what crosses the boundary both ways, and that whatever a module
//! does wrong is an error, never a panic. `tests/modules.rs` runs them on
//! wasmtime and `examples/wasm_cases.rs` in Node, on the page's thread; the
//! example `worker_cases` of `hive` runs them in a Web Worker, where
//! [`IN_WORKER`] has them make their modules as a job does there.

use std::cell::Cell;

use hive_module::{Imports, Instance, Module, ModuleError};

#[cfg(target_arch = "wasm32")]
pub(crate) mod web;

thread_local! {
    /// Whether the cases run in a Web Worker.
    pub(crate) static IN_WORKER: Cell<bool> = const { Cell::new(false) };
}

/// Calls `$then` with the name of every case of this file, so that neither
/// platform can leave one out.
macro_rules! for_each_case {
    ($then:ident) => {
        $then! {
            bytes_cross_both_ways
            a_buffer_that_grows_the_memory_and_moves_is_followed
            a_number_is_read_from_an_export_without_arguments
            a_missing_import_is_named
            missing_exports_are_named
            a_trap_is_an_error_and_the_instance_stays_usable
            an_address_outside_the_memory_is_refused_before_the_operation
            too_little_room_for_the_largest_reply_is_refused_before_the_operation
            what_an_import_refuses_is_an_error
            a_buffer_or_a_reply_outside_the_memory_is_an_error
            bytes_that_are_not_webassembly_are_refused
            a_start_that_traps_stops_the_start
            an_import_reaches_memory_that_grew_during_the_call
            a_stack_overflow_through_an_import_is_a_trap
            an_import_can_run_other_instances
            an_instance_that_traps_inside_an_import_leaves_the_others_usable
            an_instance_inside_an_import_can_grow_the_programs_memory
            a_stack_overflow_through_an_import_that_runs_an_instance_is_a_trap
            a_job_can_hold_a_module_which_lasts_as_long_as_its_clones
        }
    };
}

/// [`for_each_case`] for the cases that hold on the web alone, which are in
/// `web.rs`; here so that the native test knows their number.
macro_rules! for_each_web_case {
    ($then:ident) => {
        $then! {
            an_import_of_another_type_is_found_when_it_is_called
            an_export_of_another_type_is_missing_or_traps
            an_import_called_by_the_start_function_stops_the_start
            a_module_that_catches_an_imports_exception_still_faults
            a_module_that_catches_an_exception_from_inside_an_operation_still_traps
        }
    };
}

pub(crate) use {for_each_case, for_each_web_case};

/// The imports the tests offer, in the order of [`Echo`]'s numbers.
pub(crate) const NAMES: &[&str] = &["double", "refuse", "greedy"];

/// Records the requests of each import. `double` replies with the request
/// twice, `refuse` fails, and `greedy` replies more than it says it may.
#[derive(Default)]
pub(crate) struct Echo {
    pub(crate) calls: Vec<(usize, Vec<u8>)>,
}

impl Imports for Echo {
    fn max_reply(&self, import: usize) -> usize {
        match import {
            0 => 8,
            _ => 1,
        }
    }

    fn call(&mut self, import: usize, request: &[u8], reply: &mut Vec<u8>) -> Result<(), String> {
        assert!(reply.is_empty(), "the reply comes empty");
        self.calls.push((import, request.to_vec()));
        match import {
            0 => {
                reply.extend_from_slice(request);
                reply.extend_from_slice(request);
                Ok(())
            }
            1 => Err("not today".to_owned()),
            _ => {
                reply.extend_from_slice(&[7; 32]);
                Ok(())
            }
        }
    }
}

/// A module with the imports of [`NAMES`], one page of memory, a buffer at
/// 1024 and `body` besides.
pub(crate) fn module(body: &str) -> Module {
    compile(&format!(
        r#"(module
            (import "hive" "double" (func $double (param i32 i32 i32 i32) (result i32)))
            (import "hive" "refuse" (func $refuse (param i32 i32 i32 i32) (result i32)))
            (import "hive" "greedy" (func $greedy (param i32 i32 i32 i32) (result i32)))
            (memory (export "memory") 1)
            (func (export "hive_buffer") (param i32) (result i32) (i32.const 1024))
            {body})"#
    ))
}

/// The module of these bytes, where the cases run.
fn module_of(wasm: &[u8]) -> Result<Module, ModuleError> {
    if IN_WORKER.get() {
        Module::for_worker(wasm.into())
    } else {
        Module::compile(wasm)
    }
}

pub(crate) fn compile(text: &str) -> Module {
    let bytes = wat::parse_str(text).expect("the test's text is WebAssembly");
    match module_of(&bytes) {
        Ok(module) => module,
        Err(error) => panic!("the test's module compiles: {error}"),
    }
}

pub(crate) fn start(module: &Module) -> Instance<Echo> {
    match Instance::new(module, NAMES, Echo::default()) {
        Ok(instance) => instance,
        Err(error) => panic!("the test's module starts: {error}"),
    }
}

/// Jobs hold the module whose stages they run (ADR 0056), and must be able to
/// go to another thread.
pub(crate) fn a_job_can_hold_a_module_which_lasts_as_long_as_its_clones() {
    fn held(module: Module) -> impl Fn() -> Instance<Echo> + Send + Sync + 'static {
        move || start(&module)
    }
    let echo = r#"(func (export "go") (param i32) (result i32) (local.get 0))"#;
    let first = module(echo);
    let job = held(first.clone());
    // Others come and go meanwhile.
    drop((first, module("")));
    let mut instance = job();
    drop(job);
    assert_eq!(call(&mut instance, &[7]), Ok(vec![7]));
}

/// The error of starting a module that cannot start.
pub(crate) fn refused(module: &Module) -> ModuleError {
    Instance::new(module, NAMES, Echo::default())
        .err()
        .expect("the module is refused")
}

/// The error of calling the export `go` of a module with `body`, which must not
/// have run the operation of any import.
pub(crate) fn fault_without_a_call(body: &str) -> ModuleError {
    let mut instance = start(&module(body));
    let error = call(&mut instance, &[1, 2]).expect_err("the module is at fault");
    assert!(instance.imports().calls.is_empty());
    error
}

pub(crate) fn call<I: Imports>(
    instance: &mut Instance<I>,
    request: &[u8],
) -> Result<Vec<u8>, ModuleError> {
    let mut reply = vec![0xFF; 3];
    let result = instance.call("go", request, &mut reply);
    if result.is_err() {
        assert!(reply.is_empty(), "a failed call leaves no reply");
    }
    result.map(|()| reply)
}

/// An export `go` that calls `import` with these four arguments, given as text,
/// and replies what the import wrote at 2048.
pub(crate) fn calls(import: &str, arguments: &str) -> String {
    format!(
        r#"(func (export "go") (param $len i32) (result i32)
            (local $n i32)
            (local.set $n (call ${import} {arguments}))
            (memory.copy (i32.const 1024) (i32.const 2048) (local.get $n))
            (local.get $n))"#
    )
}

/// The request at the buffer, and room for `capacity` bytes of reply at 2048.
pub(crate) fn request_to(import: &str, capacity: u32) -> String {
    calls(
        import,
        &format!("(i32.const 1024) (local.get $len) (i32.const 2048) (i32.const {capacity})"),
    )
}

pub(crate) fn bytes_cross_both_ways() {
    let mut instance = start(&module(&request_to("double", 16)));
    assert_eq!(call(&mut instance, &[1, 2, 3]), Ok(vec![1, 2, 3, 1, 2, 3]));
    assert_eq!(call(&mut instance, &[9]), Ok(vec![9, 9]));
    assert_eq!(call(&mut instance, &[]), Ok(vec![]));
    assert_eq!(
        instance.imports().calls,
        [(0, vec![1, 2, 3]), (0, vec![9]), (0, vec![])]
    );
}

pub(crate) fn a_buffer_that_grows_the_memory_and_moves_is_followed() {
    // `hive_buffer` grows the memory until a request fits after the first page,
    // and the export moves the buffer to a page that did not exist when it was
    // called, so the reply is read from the new address.
    let mut instance = start(&compile(
        r#"(module
            (memory (export "memory") 1)
            (global $buffer (mut i32) (i32.const 65536))
            (func (export "hive_buffer") (param $len i32) (result i32)
                (loop $more
                    (if (i32.gt_u
                            (i32.add (global.get $buffer) (local.get $len))
                            (i32.mul (memory.size) (i32.const 65536)))
                        (then (drop (memory.grow (i32.const 1))) (br $more))))
                (global.get $buffer))
            (func (export "go") (param $len i32) (result i32)
                (local $new i32)
                (local.set $new (i32.mul (memory.grow (i32.const 4)) (i32.const 65536)))
                (memory.copy (local.get $new) (global.get $buffer) (local.get $len))
                (i32.store8 (local.get $new) (i32.const 42))
                (global.set $buffer (local.get $new))
                (local.get $len)))"#,
    ));
    let request: Vec<u8> = (0..100_000_u32).map(|i| (i % 251) as u8).collect();
    let mut expected = request.clone();
    expected[0] = 42;
    assert_eq!(call(&mut instance, &request), Ok(expected));
    // Again, from the buffer's new place.
    assert_eq!(call(&mut instance, &[5, 6]), Ok(vec![42, 6]));
}

pub(crate) fn a_number_is_read_from_an_export_without_arguments() {
    let module = module(r#"(func (export "version") (result i32) (i32.const 7))"#);
    let mut instance = start(&module);
    assert_eq!(instance.number("version"), Ok(7));
    assert_eq!(
        instance.number("other"),
        Err(ModuleError::MissingExport("other".to_owned()))
    );
}

pub(crate) fn a_missing_import_is_named() {
    for (from, name) in [("hive", "teleport"), ("env", "double")] {
        let module = compile(&format!(
            r#"(module
                (import "{from}" "{name}" (func (param i32) (result i32)))
                (memory (export "memory") 1)
                (func (export "hive_buffer") (param i32) (result i32) (i32.const 0)))"#
        ));
        let error = refused(&module);
        assert!(
            error.to_string().contains(&format!("{from}.{name}")),
            "{error}"
        );
        assert_eq!(
            error,
            ModuleError::MissingImport {
                module: from.to_owned(),
                name: name.to_owned()
            }
        );
    }
    // An offered name that is asked for as something else than a function.
    let module = compile(r#"(module (import "hive" "double" (global i32)))"#);
    assert!(matches!(
        refused(&module),
        ModuleError::MissingImport { .. }
    ));
}

pub(crate) fn missing_exports_are_named() {
    let missing = |name: &str| ModuleError::MissingExport(name.to_owned());
    let no_memory = compile("(module)");
    assert_eq!(refused(&no_memory), missing("memory"));
    let no_buffer = compile("(module (memory (export \"memory\") 1))");
    assert_eq!(refused(&no_buffer), missing("hive_buffer"));
    let other_type =
        compile(r#"(module (memory (export "memory") 1) (func (export "hive_buffer")))"#);
    assert_eq!(refused(&other_type), missing("hive_buffer"));

    let mut instance = start(&module(""));
    assert_eq!(call(&mut instance, &[]), Err(missing("go")));
}

pub(crate) fn a_trap_is_an_error_and_the_instance_stays_usable() {
    // Traps after the import on a request of one byte, and else replies with
    // the request.
    let body = r#"(func (export "go") (param i32) (result i32)
        (drop (call $double (i32.const 1024) (local.get 0) (i32.const 2048) (i32.const 16)))
        (if (i32.eq (local.get 0) (i32.const 1)) (then unreachable))
        (local.get 0))"#;
    let mut instance = start(&module(body));
    let error = call(&mut instance, &[4]).expect_err("the module traps");
    assert!(
        matches!(&error, ModuleError::Trap(why) if why.contains("unreachable")),
        "{error}"
    );
    assert_eq!(instance.imports().calls, [(0, vec![4])]);
    assert_eq!(call(&mut instance, &[5, 6]), Ok(vec![5, 6]));
    assert_eq!(instance.imports().calls, [(0, vec![4]), (0, vec![5, 6])]);
}

pub(crate) fn an_address_outside_the_memory_is_refused_before_the_operation() {
    // One page is 65536 bytes. The request, then the room for the reply, each
    // ending outside it, and one whose end does not fit 32 bits.
    for arguments in [
        "(i32.const 65535) (i32.const 2) (i32.const 2048) (i32.const 16)",
        "(i32.const 65537) (i32.const 0) (i32.const 2048) (i32.const 16)",
        "(i32.const -1) (i32.const -1) (i32.const 2048) (i32.const 16)",
        "(i32.const 1024) (i32.const 2) (i32.const 65530) (i32.const 16)",
        "(i32.const 1024) (i32.const 2) (i32.const 2048) (i32.const -1)",
    ] {
        assert_eq!(
            fault_without_a_call(&calls("double", arguments)),
            ModuleError::OutOfBounds,
            "{arguments}"
        );
    }
}

pub(crate) fn too_little_room_for_the_largest_reply_is_refused_before_the_operation() {
    // The reply of this request would be 4 bytes and fit: what counts is the
    // largest the operation may give.
    assert_eq!(
        fault_without_a_call(&request_to("double", 7)),
        ModuleError::SmallReply {
            import: "double",
            capacity: 7,
            needed: 8
        }
    );
}

pub(crate) fn what_an_import_refuses_is_an_error() {
    let mut instance = start(&module(&request_to("refuse", 1)));
    assert_eq!(
        call(&mut instance, &[3]),
        Err(ModuleError::Import {
            import: "refuse",
            message: "not today".to_owned()
        })
    );
    assert_eq!(instance.imports().calls, [(1, vec![3])]);
    // The instance can be called again, and faults the same way.
    assert!(matches!(
        call(&mut instance, &[4]),
        Err(ModuleError::Import {
            import: "refuse",
            ..
        })
    ));
    assert_eq!(instance.imports().calls, [(1, vec![3]), (1, vec![4])]);
    // A reply above what the imports declare is not written past the room.
    let mut instance = start(&module(&request_to("greedy", 1)));
    assert!(matches!(
        call(&mut instance, &[]),
        Err(ModuleError::Import {
            import: "greedy",
            ..
        })
    ));
}

pub(crate) fn a_buffer_or_a_reply_outside_the_memory_is_an_error() {
    let buffer_at = |address: &str, reply_len: &str| {
        compile(&format!(
            r#"(module
                (memory (export "memory") 1)
                (func (export "hive_buffer") (param i32) (result i32) (i32.const {address}))
                (func (export "go") (param i32) (result i32) (i32.const {reply_len})))"#
        ))
    };
    for (address, reply_len) in [("65535", "0"), ("-1", "0"), ("0", "65537"), ("0", "-1")] {
        let mut instance = start(&buffer_at(address, reply_len));
        assert_eq!(
            call(&mut instance, &[1, 2]),
            Err(ModuleError::OutOfBounds),
            "a buffer at {address}, a reply of {reply_len}"
        );
    }
    let trapping = compile(
        r#"(module
            (memory (export "memory") 1)
            (func (export "hive_buffer") (param i32) (result i32) unreachable)
            (func (export "go") (param i32) (result i32) (i32.const 0)))"#,
    );
    assert!(matches!(
        call(&mut start(&trapping), &[]),
        Err(ModuleError::Trap(_))
    ));
}

pub(crate) fn bytes_that_are_not_webassembly_are_refused() {
    // Nothing, text of another kind, a header cut short, and a header followed
    // by a section that does not exist.
    for bytes in [
        &b""[..],
        b"MZ\x90\x00 not a module",
        b"\0asm\x01\0",
        b"\0asm\x01\0\0\0\xFF\xFF\xFF",
    ] {
        // In a worker it is found as an instance is made.
        let started = module_of(bytes)
            .and_then(|module| Instance::new(&module, NAMES, Echo::default()).map(drop));
        assert!(matches!(started, Err(ModuleError::Invalid(_))), "{bytes:?}");
    }
}

pub(crate) fn a_start_that_traps_stops_the_start() {
    let trapping = compile("(module (func $start unreachable) (start $start))");
    assert!(matches!(refused(&trapping), ModuleError::Link(_)));
}

pub(crate) fn an_import_reaches_memory_that_grew_during_the_call() {
    // The request and the reply of the import are in a page that did not exist
    // when the call was made.
    let mut instance = start(&module(
        r#"(func (export "go") (param $len i32) (result i32)
            (drop (memory.grow (i32.const 1)))
            (memory.copy (i32.const 65536) (i32.const 1024) (local.get $len))
            (drop (call $double
                (i32.const 65536) (local.get $len) (i32.const 70000) (i32.const 8)))
            (memory.copy (i32.const 1024) (i32.const 70000) (i32.const 4))
            (i32.const 4))"#,
    ));
    assert_eq!(call(&mut instance, &[3, 4]), Ok(vec![3, 4, 3, 4]));
}

pub(crate) fn a_stack_overflow_through_an_import_is_a_trap() {
    // Each level calls an import, so the stack may end inside the engine's own
    // frames. Several times, since where it ends is not ours to say.
    let endless = module(ENDLESS);
    for _ in 0..4 {
        let mut instance = start(&endless);
        for _ in 0..2 {
            let error = call(&mut instance, &[1]).expect_err("the stack ends");
            assert!(matches!(error, ModuleError::Trap(_)), "{error}");
        }
        // What answers the imports is still there.
        assert!(!instance.imports().calls.is_empty());
    }
}

/// Imports that run another instance inside, as those of a stage do that asks
/// for what another stage makes (ADR 0059): of the first module of `inside`,
/// whose own imports run the next one. With none left, the reply is the request
/// twice.
struct Nested {
    inside: Vec<Module>,
    /// The instance inside, made at the first call and out of here while it
    /// runs. A browser has no room for one at each level of a recursion.
    kept: Option<Box<Instance<Nested>>>,
    /// Why instances inside failed. The import then replies nothing.
    failures: Vec<ModuleError>,
}

/// The most an import of [`Nested`] replies: the end of the inner reply.
const NESTED_REPLY: usize = 8;

impl Imports for Nested {
    fn max_reply(&self, _import: usize) -> usize {
        NESTED_REPLY
    }

    fn call(&mut self, _import: usize, request: &[u8], reply: &mut Vec<u8>) -> Result<(), String> {
        let Some((module, inside)) = self.inside.split_first() else {
            reply.extend_from_slice(&request.repeat(2));
            return Ok(());
        };
        let mut instance = self.kept.take().unwrap_or_else(|| {
            let made = nested(module, inside).expect("the test's module starts");
            Box::new(made)
        });
        match call(&mut instance, request) {
            Ok(inner) => {
                reply.extend_from_slice(&inner[inner.len().saturating_sub(NESTED_REPLY)..]);
            }
            Err(error) => self.failures.push(error),
        }
        self.kept = Some(instance);
        Ok(())
    }
}

/// An instance of `module` whose imports run those of `inside`.
fn nested(module: &Module, inside: &[Module]) -> Result<Instance<Nested>, ModuleError> {
    let imports = Nested {
        inside: inside.to_vec(),
        kept: None,
        failures: Vec::new(),
    };
    Instance::new(module, NAMES, imports)
}

/// A module that replies its request, then `mark`, then what an import answers
/// to the request. Every one has its buffers at the same addresses, so a byte
/// written to the memory of another would show.
fn marking(mark: u8) -> Module {
    module(&format!(
        r#"(func (export "go") (param $len i32) (result i32)
            (local $n i32)
            (local.set $n (call $double
                (i32.const 1024) (local.get $len) (i32.const 2048) (i32.const 16)))
            (i32.store8 offset=1024 (local.get $len) (i32.const {mark}))
            (memory.copy
                (i32.add (i32.const 1025) (local.get $len)) (i32.const 2048) (local.get $n))
            (i32.add (i32.add (local.get $len) (i32.const 1)) (local.get $n)))"#
    ))
}

/// The body of a module that calls an import at every level of a recursion
/// without end, on a request of one byte, and else replies with the request.
const ENDLESS: &str = r#"(func $deeper (result i32)
        (drop (call $double
            (i32.const 1024) (i32.const 1) (i32.const 2048) (i32.const 16)))
        (call $deeper))
    (func (export "go") (param i32) (result i32)
        (if (i32.eq (local.get 0) (i32.const 1)) (then (return (call $deeper))))
        (local.get 0))"#;

pub(crate) fn an_import_can_run_other_instances() {
    // Three at once: a stage that asks for a shape that asks for a map.
    let mut instance =
        nested(&marking(1), &[marking(2), marking(3)]).expect("the test's module starts");
    for byte in [5, 6] {
        assert_eq!(
            call(&mut instance, &[byte]),
            Ok(vec![byte, 1, byte, 2, byte, 3, byte, byte])
        );
    }
    assert_eq!(instance.imports().failures, []);
}

pub(crate) fn an_instance_that_traps_inside_an_import_leaves_the_others_usable() {
    let unreachable = r#"(func (export "go") (param i32) (result i32)
        (if (i32.eq (local.get 0) (i32.const 1)) (then unreachable))
        (local.get 0))"#;
    for body in [unreachable, ENDLESS] {
        let (outer, inside) = (marking(1), [module(body)]);
        let mut instance = nested(&outer, &inside).expect("the test's module starts");
        for _ in 0..2 {
            // The outer one goes on, in the same call and in the next.
            assert_eq!(call(&mut instance, &[9]), Ok(vec![9, 1]));
            assert_eq!(call(&mut instance, &[5, 6]), Ok(vec![5, 6, 1, 5, 6]));
        }
        let failures = instance.imports().failures.clone();
        assert!(
            matches!(failures[..], [ModuleError::Trap(_), ModuleError::Trap(_)]),
            "{failures:?}"
        );
        let mut another = nested(&outer, &inside).expect("the test's module starts");
        assert_eq!(call(&mut another, &[7, 8]), Ok(vec![7, 8, 1, 7, 8]));
    }
}

/// The size in bytes of the memory of the program that runs the modules. On
/// native, where nothing moves as it grows, any size.
fn program_memory() -> usize {
    #[cfg(target_arch = "wasm32")]
    return core::arch::wasm32::memory_size::<0>() * 65536;
    #[cfg(not(target_arch = "wasm32"))]
    return 1 << 20;
}

pub(crate) fn an_instance_inside_an_import_can_grow_the_programs_memory() {
    // A reply of as many bytes as the request says, which end in 1 to 8.
    let long = module(
        r#"(func (export "go") (param i32) (result i32)
            (local $len i32)
            (local.set $len (i32.load (i32.const 1024)))
            (drop (memory.grow (i32.add
                (i32.div_u (local.get $len) (i32.const 65536)) (i32.const 1))))
            (i64.store offset=1016 (local.get $len) (i64.const 0x0807060504030201))
            (local.get $len))"#,
    );
    let mut instance = nested(&marking(1), &[long]).expect("the test's module starts");
    // As much as the whole memory, so that it has no room for it. On the web,
    // what JavaScript saw of that memory before is then detached.
    let before = program_memory();
    let request = (before as u32).to_le_bytes();
    let mut expected = request.to_vec();
    expected.extend([1, 1, 2, 3, 4, 5, 6, 7, 8]);
    assert_eq!(call(&mut instance, &request), Ok(expected));
    assert_eq!(instance.imports().failures, []);
    if cfg!(target_arch = "wasm32") {
        assert!(program_memory() > before, "the memory did not grow");
    }
}

pub(crate) fn a_stack_overflow_through_an_import_that_runs_an_instance_is_a_trap() {
    // The stack may also end inside the engine's frames of the instance inside,
    // while the one around it goes on to its end.
    let (outer, inside) = (module(ENDLESS), [marking(2)]);
    for _ in 0..4 {
        let mut instance = nested(&outer, &inside).expect("the test's module starts");
        for _ in 0..2 {
            let error = call(&mut instance, &[1]).expect_err("the stack ends");
            assert!(matches!(error, ModuleError::Trap(_)), "{error}");
        }
    }
    // Neither what ended there nor the instances left behind are in the way.
    let mut another = nested(&marking(1), &inside).expect("the test's module starts");
    assert_eq!(call(&mut another, &[5]), Ok(vec![5, 1, 5, 2, 5, 5]));
}
