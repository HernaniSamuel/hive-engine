//! The cases of `tests/cases` in the browser's engine, with those that hold on
//! the web alone, on the page's thread. `tests/modules.rs` builds this for
//! `wasm32` and runs its export `run` in Node, whose engine (V8) is Chrome's; on
//! native it is empty. The example `worker_cases` of `hive`, which may use
//! `hive-jobs`, runs the same cases in a Web Worker.
#![cfg(target_arch = "wasm32")]

use wasm_bindgen::prelude::wasm_bindgen;

#[path = "../tests/cases/mod.rs"]
mod cases;

use cases::{for_each_case, for_each_web_case, web};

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
    macro_rules! web_only {
        ($($case:ident)*) => {
            $(
                print(stringify!($case));
                web::$case();
                passed += 1;
            )*
        };
    }
    for_each_case!(shared);
    for_each_web_case!(web_only);
    print(&format!("wasm_cases: {passed} cases passed"));
}
