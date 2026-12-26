//! Runs small modules written in the text format (wasmtime's feature `wat`,
//! which only the tests have): what crosses the boundary both ways, and that
//! whatever a module does wrong is an error, never a panic.
#![cfg(not(target_arch = "wasm32"))]

use hive_module::{Imports, Instance, Module, ModuleError, SUPPORTED};

/// The imports the tests offer, in the order of [`Echo`]'s numbers.
const NAMES: &[&str] = &["double", "refuse", "greedy"];

/// Records the requests of each import. `double` replies with the request
/// twice, `refuse` fails, and `greedy` replies more than it says it may.
#[derive(Default)]
struct Echo {
    calls: Vec<(usize, Vec<u8>)>,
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
fn module(body: &str) -> Module {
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

fn compile(text: &str) -> Module {
    match Module::compile(text.as_bytes()) {
        Ok(module) => module,
        Err(error) => panic!("the test's module compiles: {error}"),
    }
}

fn start(module: &Module) -> Instance<Echo> {
    match Instance::new(module, NAMES, Echo::default()) {
        Ok(instance) => instance,
        Err(error) => panic!("the test's module starts: {error}"),
    }
}

/// The error of starting a module that cannot start.
fn refused(module: &Module) -> ModuleError {
    Instance::new(module, NAMES, Echo::default())
        .err()
        .expect("the module is refused")
}

/// The error of calling the export `go` of a module with `body`, which must not
/// have run the operation of any import.
fn fault_without_a_call(body: &str) -> ModuleError {
    let mut instance = start(&module(body));
    let error = call(&mut instance, &[1, 2]).expect_err("the module is at fault");
    assert!(instance.imports().calls.is_empty());
    error
}

fn call(instance: &mut Instance<Echo>, request: &[u8]) -> Result<Vec<u8>, ModuleError> {
    let mut reply = vec![0xFF; 3];
    let result = instance.call("go", request, &mut reply);
    if result.is_err() {
        assert!(reply.is_empty(), "a failed call leaves no reply");
    }
    result.map(|()| reply)
}

/// An export `go` that calls `import` with these four arguments, given as text,
/// and replies what the import wrote at 2048.
fn calls(import: &str, arguments: &str) -> String {
    format!(
        r#"(func (export "go") (param $len i32) (result i32)
            (local $n i32)
            (local.set $n (call ${import} {arguments}))
            (memory.copy (i32.const 1024) (i32.const 2048) (local.get $n))
            (local.get $n))"#
    )
}

/// The request at the buffer, and room for `capacity` bytes of reply at 2048.
fn request_to(import: &str, capacity: u32) -> String {
    calls(
        import,
        &format!("(i32.const 1024) (local.get $len) (i32.const 2048) (i32.const {capacity})"),
    )
}

#[test]
fn bytes_cross_both_ways() {
    const { assert!(SUPPORTED) };
    let mut instance = start(&module(&request_to("double", 16)));
    assert_eq!(call(&mut instance, &[1, 2, 3]), Ok(vec![1, 2, 3, 1, 2, 3]));
    assert_eq!(call(&mut instance, &[9]), Ok(vec![9, 9]));
    assert_eq!(call(&mut instance, &[]), Ok(vec![]));
    assert_eq!(
        instance.imports().calls,
        [(0, vec![1, 2, 3]), (0, vec![9]), (0, vec![])]
    );
}

#[test]
fn a_buffer_that_grows_the_memory_and_moves_is_followed() {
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

#[test]
fn a_number_is_read_from_an_export_without_arguments() {
    let module = module(r#"(func (export "version") (result i32) (i32.const 7))"#);
    let mut instance = start(&module);
    assert_eq!(instance.number("version"), Ok(7));
    assert_eq!(
        instance.number("other"),
        Err(ModuleError::MissingExport("other".to_owned()))
    );
}

#[test]
fn a_missing_import_is_named() {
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

#[test]
fn an_import_of_another_type_and_a_start_that_traps_stop_the_start() {
    let wrong_type = compile(
        r#"(module
            (import "hive" "double" (func (param i64)))
            (memory (export "memory") 1))"#,
    );
    assert!(matches!(refused(&wrong_type), ModuleError::Link(_)));
    let trapping = compile("(module (func $start unreachable) (start $start))");
    assert!(matches!(refused(&trapping), ModuleError::Link(_)));
}

#[test]
fn a_fault_of_an_import_during_the_start_comes_out_as_itself() {
    // The start function calls the import, so instantiating is what fails.
    let starting = |import: &str, capacity: u32| {
        module(&format!(
            "(func $start
                (drop (call ${import}
                    (i32.const 1024) (i32.const 0) (i32.const 2048) (i32.const {capacity}))))
            (start $start)"
        ))
    };
    assert_eq!(
        refused(&starting("double", 7)),
        ModuleError::SmallReply {
            import: "double",
            capacity: 7,
            needed: 8
        }
    );
    assert_eq!(
        refused(&starting("refuse", 1)),
        ModuleError::Import {
            import: "refuse",
            message: "not today".to_owned()
        }
    );
}

#[test]
fn missing_exports_are_named() {
    let missing = |name: &str| ModuleError::MissingExport(name.to_owned());
    let no_memory = compile("(module)");
    assert_eq!(refused(&no_memory), missing("memory"));
    let no_buffer = compile("(module (memory (export \"memory\") 1))");
    assert_eq!(refused(&no_buffer), missing("hive_buffer"));
    let other_type =
        compile(r#"(module (memory (export "memory") 1) (func (export "hive_buffer")))"#);
    assert_eq!(refused(&other_type), missing("hive_buffer"));

    let mut instance = start(&module(r#"(func (export "go") (param i64))"#));
    assert_eq!(call(&mut instance, &[]), Err(missing("go")));
    let mut instance = start(&module(""));
    assert_eq!(call(&mut instance, &[]), Err(missing("go")));
}

#[test]
fn a_trap_is_an_error_and_the_instance_stays_usable() {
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

#[test]
fn an_address_outside_the_memory_is_refused_before_the_operation() {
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

#[test]
fn too_little_room_for_the_largest_reply_is_refused_before_the_operation() {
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

#[test]
fn what_an_import_refuses_is_an_error() {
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

#[test]
fn a_buffer_or_a_reply_outside_the_memory_is_an_error() {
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

#[test]
fn bytes_that_are_not_webassembly_are_refused() {
    // Nothing, text of another kind, a header cut short, and a header followed
    // by a section that does not exist.
    for bytes in [
        &b""[..],
        b"MZ\x90\x00 not a module",
        b"\0asm\x01\0",
        b"\0asm\x01\0\0\0\xFF\xFF\xFF",
    ] {
        assert!(
            matches!(Module::compile(bytes), Err(ModuleError::Invalid(_))),
            "{bytes:?}"
        );
    }
}

#[test]
fn a_module_can_be_compiled_on_another_thread() {
    fn assert_send<T: Send + 'static>() {}
    assert_send::<Module>();
    let compiled = std::thread::spawn(|| module(&request_to("double", 16)))
        .join()
        .expect("the thread compiles");
    assert_eq!(call(&mut start(&compiled), &[1]), Ok(vec![1, 1]));
}
