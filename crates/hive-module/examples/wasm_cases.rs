//! The cases of `tests/cases` in the browser's engine, and those that hold on
//! the web alone. `tests/modules.rs` builds this for `wasm32` and runs its
//! export `run` in Node, whose engine (V8) is Chrome's; on native it is empty.
#![cfg(target_arch = "wasm32")]

use hive_module::{Imports, Instance, ModuleError};
use wasm_bindgen::prelude::wasm_bindgen;

#[path = "../tests/cases/mod.rs"]
mod cases;

use cases::{
    Echo, NAMES, call, compile, fault_without_a_call, for_each_case, for_each_web_case, module,
    refused, start,
};

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = console, js_name = log)]
    fn print(line: &str);
    #[wasm_bindgen(js_namespace = console, js_name = error)]
    fn print_error(line: &str);
}

/// Runs every case, printing the name of each and at the end how many passed.
///
/// # Panics
///
/// If a case fails, after printing why.
#[wasm_bindgen]
pub fn run() {
    // Without a hook, a panic is only the trap it ends in.
    std::panic::set_hook(Box::new(|info| print_error(&info.to_string())));
    let mut passed = 0;
    macro_rules! shared {
        ($($case:ident)*) => {
            $(
                print(stringify!($case));
                cases::$case();
                passed += 1;
            )*
        };
    }
    macro_rules! web {
        ($($case:ident)*) => {
            $(
                print(stringify!($case));
                $case();
                passed += 1;
            )*
        };
    }
    for_each_case!(shared);
    for_each_web_case!(web);
    print(&format!("wasm_cases: {passed} cases passed"));
}

/// A module that imports `double` with the type `signature` and calls it in
/// `go` with `arguments`.
fn mistyped(signature: &str, arguments: &str) -> Instance<Echo> {
    start(&compile(&format!(
        r#"(module
            (import "hive" "double" (func $double {signature}))
            (memory (export "memory") 1)
            (func (export "hive_buffer") (param i32) (result i32) (i32.const 1024))
            (func (export "go") (param i32) (result i32)
                (call $double {arguments})
                (i32.const 0)))"#
    )))
}

fn an_import_of_another_type_is_found_when_it_is_called() {
    // A `BigInt` does not convert to a number: the call of the import throws.
    let mut instance = mistyped("(param i64)", "(i64.const 1)");
    let error = call(&mut instance, &[]).expect_err("the import cannot be called");
    assert!(matches!(error, ModuleError::Trap(_)), "{error}");
    assert!(instance.imports().calls.is_empty());

    // Floats do convert, to numbers outside the memory, which is checked all
    // the same.
    let mut instance = mistyped(
        "(param f32 f32 f32 f32)",
        "(f32.const -1) (f32.const 1) (f32.const 2048) (f32.const 16)",
    );
    assert_eq!(call(&mut instance, &[]), Err(ModuleError::OutOfBounds));
    assert!(instance.imports().calls.is_empty());
}

fn an_export_of_another_type_is_missing_or_traps() {
    let missing = Err(ModuleError::MissingExport("go".to_owned()));
    // Another count of parameters, no result, and a result that is no number.
    for export in [
        r#"(func (export "go") (result i32) (i32.const 0))"#,
        r#"(func (export "go") (param i32 i32) (result i32) (i32.const 0))"#,
        r#"(func (export "go") (param i32))"#,
        r#"(func (export "go") (param i32) (result i64) (i64.const 0))"#,
    ] {
        let mut instance = start(&module(export));
        assert_eq!(call(&mut instance, &[]), missing, "{export}");
    }
    // A parameter that a number does not convert to.
    let mut instance = start(&module(
        r#"(func (export "go") (param i64) (result i32) (i32.const 0))"#,
    ));
    assert!(matches!(
        call(&mut instance, &[]),
        Err(ModuleError::Trap(_))
    ));
}

fn an_import_called_by_the_start_function_stops_the_start() {
    let starting = module(
        "(func $start
            (drop (call $double
                (i32.const 1024) (i32.const 0) (i32.const 2048) (i32.const 16))))
        (start $start)",
    );
    assert!(matches!(refused(&starting), ModuleError::Link(_)));
}

fn a_module_that_catches_an_imports_exception_still_faults() {
    // `catch_all` of the first proposal of exception handling, which every
    // engine here runs without a flag. After catching the refusal, the module
    // calls another import and returns as if all were well.
    let body = r#"(func (export "go") (param i32) (result i32)
        try
            (drop (call $refuse
                (i32.const 1024) (i32.const 0) (i32.const 2048) (i32.const 1)))
        catch_all
        end
        try
            (drop (call $double
                (i32.const 1024) (i32.const 1) (i32.const 2048) (i32.const 16)))
        catch_all
        end
        (i32.const 0))"#;
    let mut instance = start(&module(body));
    let refused = Err(ModuleError::Import {
        import: "refuse",
        message: "not today".to_owned(),
    });
    assert_eq!(call(&mut instance, &[1]), refused);
    // The second import threw without running its operation.
    assert_eq!(instance.imports().calls, [(1, vec![])]);
    // The fault is gone with its call.
    assert_eq!(call(&mut instance, &[1]), refused);
    assert_eq!(instance.imports().calls, [(1, vec![]), (1, vec![])]);
    // And a fault before anything ran is one the same way.
    let body = r#"(func (export "go") (param i32) (result i32)
        try
            (drop (call $double
                (i32.const -1) (i32.const 1) (i32.const 2048) (i32.const 16)))
        catch_all
        end
        (i32.const 0))"#;
    assert_eq!(fault_without_a_call(body), ModuleError::OutOfBounds);
}

/// Imports whose `refuse` leaves through the engine's frames with a JavaScript
/// exception, as a stack overflow inside an operation does: nothing of theirs
/// runs on the way out. Unlike an overflow, which V8 lets no module catch, a
/// module can catch this one, on any stack.
#[derive(Default)]
struct Throwing {
    /// How many times another import ran.
    others: usize,
}

impl Imports for Throwing {
    fn max_reply(&self, _import: usize) -> usize {
        0
    }

    fn call(&mut self, import: usize, _request: &[u8], _reply: &mut Vec<u8>) -> Result<(), String> {
        if NAMES[import] == "refuse" {
            wasm_bindgen::throw_str("thrown through the engine");
        }
        self.others += 1;
        Ok(())
    }
}

fn a_module_that_catches_an_exception_from_inside_an_operation_still_traps() {
    // Catches it, calls another import, notes that it went on, and returns as
    // if all were well.
    let body = r#"(func (export "go") (param i32) (result i32)
            try
                (drop (call $refuse
                    (i32.const 1024) (i32.const 0) (i32.const 2048) (i32.const 0)))
            catch_all
            end
            try
                (drop (call $double
                    (i32.const 1024) (i32.const 0) (i32.const 2048) (i32.const 0)))
            catch_all
            end
            (i32.store (i32.const 0) (i32.const 1))
            (i32.const 0))
        (func (export "went_on") (result i32) (i32.load (i32.const 0)))"#;
    let mut instance =
        Instance::new(&module(body), NAMES, Throwing::default()).expect("the test's module starts");
    let mut reply = Vec::new();
    let error = instance
        .call("go", &[], &mut reply)
        .expect_err("the state was cut off");
    assert!(matches!(error, ModuleError::Trap(_)), "{error}");
    // The second import threw, without panicking on the borrow that was never
    // given back, so the module went on, and nothing ran.
    assert_eq!(instance.number("went_on"), Ok(1));
    assert_eq!(instance.imports().others, 0);
}
