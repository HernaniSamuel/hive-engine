//! [`Follower`] without a browser: the texts a build file goes through, and
//! what each one does.

use std::sync::mpsc::{Receiver, TryRecvError};

use super::*;

/// The smallest module: the magic number and the version of the binary format.
const MODULE: &[u8] = b"\0asm\x01\0\0\0";

/// Begins as a module and is not one.
const BROKEN: &[u8] = b"\0asm, then nothing a module has";

/// What a development server gives for a file it does not have (ADR 0037).
const PAGE: &str = "<!doctype html>\n<html></html>\n";

fn build(page: &str, module: &str, error: &str) -> String {
    format!("{HEADER}\n{page}\n{module}\n{error}")
}

/// A follower that has read `first`, as a page that just started.
fn started(first: &str) -> (Follower, Receiver<ModuleUpdate>) {
    let (send, updates) = mpsc::channel();
    let mut follower = Follower::new(send);
    assert_eq!(follower.look(Some(first)), Step::Wait);
    (follower, updates)
}

fn failed(updates: &Receiver<ModuleUpdate>) -> String {
    match updates.try_recv() {
        Ok(ModuleUpdate::Failed(why)) => why,
        other => panic!("expected Failed, got {other:?}"),
    }
}

fn silent(updates: &Receiver<ModuleUpdate>) {
    let got = updates.try_recv();
    assert!(matches!(got, Err(TryRecvError::Empty)), "{got:?}");
}

/// Looks at `text`, which asks for the module, and gives it `bytes`.
fn fetch_module(follower: &mut Follower, text: &str, bytes: Option<&[u8]>) -> Step {
    assert_eq!(follower.look(Some(text)), Step::Fetch);
    follower.take(bytes, Duration::ZERO)
}

fn ready(updates: &Receiver<ModuleUpdate>) {
    let got = updates.try_recv();
    assert!(matches!(got, Ok(ModuleUpdate::Ready(_))), "{got:?}");
}

#[test]
fn a_new_build_is_fetched_and_the_same_text_is_left_alone() {
    let first = build("page", "one", "");
    let (mut follower, updates) = started(&first);
    silent(&updates);
    assert_eq!(follower.look(Some(&first)), Step::Wait);

    let second = build("page", "two", "");
    assert_eq!(
        fetch_module(&mut follower, &second, Some(MODULE)),
        Step::Wait
    );
    ready(&updates);
    assert_eq!(follower.look(Some(&second)), Step::Wait);
    silent(&updates);
}

#[test]
fn a_new_page_reloads_it() {
    let (mut follower, updates) = started(&build("page", "one", ""));
    let text = build("newer", "one", "");
    assert_eq!(follower.look(Some(&text)), Step::Reload);
    silent(&updates);
}

#[test]
fn an_error_is_shown_and_the_module_taken_again_when_it_goes() {
    let good = build("page", "one", "");
    let (mut follower, updates) = started(&good);
    // The module is the one that runs: the text differs by the error alone.
    let broken = build("page", "one", "error: no\n  --> src/lib.rs:1:1\n");
    assert_eq!(follower.look(Some(&broken)), Step::Wait);
    assert_eq!(failed(&updates), "error: no\n  --> src/lib.rs:1:1");
    assert_eq!(follower.look(Some(&broken)), Step::Wait);
    silent(&updates);

    assert_eq!(fetch_module(&mut follower, &good, Some(MODULE)), Step::Wait);
    ready(&updates);
}

#[test]
fn an_error_there_as_the_page_starts_is_shown_at_once() {
    let (send, updates) = mpsc::channel();
    let mut follower = Follower::new(send);
    let text = build("page", "one", "error: no").replace('\n', "\r\n");
    assert_eq!(follower.look(Some(&text)), Step::Wait);
    assert_eq!(failed(&updates), "error: no");
}

#[test]
fn text_that_is_not_a_build_file_changes_nothing() {
    let first = build("page", "one", "");
    let (mut follower, updates) = started(&first);
    let other_format = first.replace(HEADER, "hive-build 2");
    let cut = format!("{HEADER}\nnewer\n");
    for text in [Some(PAGE), Some(&other_format), Some(&cut), Some(""), None] {
        for _ in 0..3 {
            assert_eq!(follower.look(text), Step::Wait, "{text:?}");
        }
    }
    silent(&updates);
    assert_eq!(follower.look(Some(&first)), Step::Wait);
}

#[test]
fn a_page_stops_looking_after_two_looks_without_a_build_file() {
    let (send, updates) = mpsc::channel();
    let mut follower = Follower::new(send);
    assert_eq!(follower.look(None), Step::Wait);
    assert_eq!(follower.look(Some(PAGE)), Step::Stop);

    // One miss, then the file: it is where the page started, so it is followed
    // from there, and misses after it do not count.
    let (send, _updates) = mpsc::channel();
    let mut follower = Follower::new(send);
    assert_eq!(follower.look(None), Step::Wait);
    assert_eq!(follower.look(Some(&build("page", "one", ""))), Step::Wait);
    assert_eq!(follower.look(None), Step::Wait);
    assert_eq!(follower.look(None), Step::Wait);
    assert_eq!(follower.look(Some(&build("page", "two", ""))), Step::Fetch);
    silent(&updates);
}

#[test]
fn a_module_not_there_yet_is_asked_for_again() {
    let (mut follower, updates) = started(&build("page", "one", ""));
    let second = build("page", "two", "");
    for bytes in [None, Some(PAGE.as_bytes()), Some(&b""[..])] {
        assert_eq!(fetch_module(&mut follower, &second, bytes), Step::Wait);
        silent(&updates);
    }
    assert_eq!(
        fetch_module(&mut follower, &second, Some(MODULE)),
        Step::Wait
    );
    ready(&updates);
    assert_eq!(follower.look(Some(&second)), Step::Wait);
}

#[test]
fn a_module_that_does_not_compile_is_reported_once() {
    let (mut follower, updates) = started(&build("page", "one", ""));
    let second = build("page", "two", "");
    assert_eq!(
        fetch_module(&mut follower, &second, Some(BROKEN)),
        Step::Wait
    );
    assert!(failed(&updates).contains("not a WebAssembly module"));
    assert_eq!(follower.look(Some(&second)), Step::Wait);
    silent(&updates);
}

#[test]
fn a_change_that_nobody_receives_reloads_the_page() {
    let first = build("page", "one", "");
    for change in [build("page", "two", ""), build("page", "one", "error: no")] {
        let (mut follower, updates) = started(&first);
        drop(updates);
        assert_eq!(follower.look(Some(&first)), Step::Wait);
        let mut step = follower.look(Some(&change));
        if step == Step::Fetch {
            step = follower.take(Some(MODULE), Duration::ZERO);
        }
        assert_eq!(step, Step::Reload, "{change:?}");
    }
}

#[test]
fn a_first_module_that_is_none_or_does_not_compile_is_an_error() {
    let url = "game.wasm";
    for fetched in [Err("status 404".to_owned()), Ok(PAGE.as_bytes().to_vec())] {
        let error = first(url, fetched, Duration::ZERO).expect_err("no module");
        assert!(matches!(error, RunError::Fetch { .. }), "{error:?}");
        assert!(error.to_string().contains(url), "{error}");
    }
    let error = first(url, Ok(BROKEN.to_vec()), Duration::ZERO).expect_err("broken");
    assert!(
        matches!(
            error,
            RunError::Module(GameFault::Module(ModuleError::Invalid(_)))
        ),
        "{error:?}"
    );
    assert!(first(url, Ok(MODULE.to_vec()), Duration::ZERO).is_ok());
}

#[test]
fn run_served_is_for_pages_only() {
    let served = Served {
        module: "game.wasm".to_owned(),
        build: "game.build".to_owned(),
    };
    let result = run_served(served, Options::new(), Config::default());
    assert!(matches!(result, Err(RunError::Unsupported)), "{result:?}");
}

#[test]
fn benchmark_served_is_for_pages_only() {
    let served = Served {
        module: "game.wasm".to_owned(),
        build: "game.build".to_owned(),
    };
    let benchmark = Benchmark {
        title: "test".to_owned(),
        tick_rate: crate::TickRate::DEFAULT,
        size: (1920, 1080),
        skip_ticks: 0,
        ticks: 1,
        budget: Duration::from_millis(16),
        frustum_culling: crate::FrustumCulling::On,
        chunk_drawing: crate::ChunkDrawing::default(),
        workers: true,
        panel: false,
        values: crate::Values::default(),
    };
    let result = benchmark_served(served, Options::new(), &benchmark);
    assert!(matches!(result, Err(RunError::Unsupported)), "{result:?}");
}
