//! The cases of `tests/cases` on wasmtime, what holds on native alone, and the
//! run of the same cases in Node.
#![cfg(not(target_arch = "wasm32"))]

use hive_module::{Instance, Module, ModuleError};

mod cases;
#[path = "../../../scripts/node_example.rs"]
mod node_example;

use cases::{
    Echo, NAMES, call, compile, for_each_case, for_each_web_case, module, refused, request_to,
    start,
};

macro_rules! tests {
    ($($case:ident)*) => {
        $(
            #[test]
            fn $case() {
                cases::$case();
            }
        )*
    };
}

for_each_case!(tests);

macro_rules! count {
    ($($case:ident)*) => {
        [$(stringify!($case)),*].len()
    };
}

#[test]
fn the_cases_pass_in_node() {
    let cases_example = node_example::Example {
        package: "hive-module",
        name: "wasm_cases",
        export: "run",
        release: false,
        default_features: true,
        prelude: None,
        files: &[],
    };
    let output = node_example::run(&cases_example, env!("CARGO_TARGET_TMPDIR").as_ref());
    let cases = for_each_case!(count) + for_each_web_case!(count);
    assert_eq!(
        output.lines().last(),
        Some(format!("wasm_cases: {cases} cases passed").as_str()),
        "{output}"
    );
}

#[test]
fn an_import_of_another_type_stops_the_start() {
    let wrong_type = compile(
        r#"(module
            (import "hive" "double" (func (param i64)))
            (memory (export "memory") 1))"#,
    );
    assert!(matches!(refused(&wrong_type), ModuleError::Link(_)));
}

#[test]
fn an_export_of_another_type_is_missing() {
    for export in [
        r#"(func (export "go") (param i64))"#,
        r#"(func (export "go") (param i64) (result i32) (i32.const 0))"#,
    ] {
        let mut instance = start(&module(export));
        assert_eq!(
            call(&mut instance, &[]),
            Err(ModuleError::MissingExport("go".to_owned())),
            "{export}"
        );
    }
}

/// A module whose start function calls `import` with room for `capacity` bytes
/// of reply.
fn starting(import: &str, capacity: u32) -> Module {
    module(&format!(
        "(func $start
            (drop (call ${import}
                (i32.const 1024) (i32.const 0) (i32.const 2048) (i32.const {capacity}))))
        (start $start)"
    ))
}

#[test]
fn an_import_called_by_the_start_function_runs() {
    let mut instance: Instance<Echo> = start(&starting("double", 8));
    assert_eq!(instance.imports().calls, [(0, vec![])]);
    // Its fault comes out as itself.
    assert_eq!(
        Instance::new(&starting("double", 7), NAMES, Echo::default()).err(),
        Some(ModuleError::SmallReply {
            import: "double",
            capacity: 7,
            needed: 8
        })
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
fn a_module_can_be_compiled_on_another_thread() {
    fn assert_send<T: Send + 'static>() {}
    assert_send::<Module>();
    let compiled = std::thread::spawn(|| module(&request_to("double", 16)))
        .join()
        .expect("the thread compiles");
    assert_eq!(call(&mut start(&compiled), &[1]), Ok(vec![1, 1]));
}
