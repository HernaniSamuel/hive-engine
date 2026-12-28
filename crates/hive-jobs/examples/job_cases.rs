//! The cases of `hive-jobs`' Web Workers, which `tests/web.rs` builds for
//! `wasm32` and runs in Node with `tests/worker_shim.js`, which dresses Node's
//! worker threads as the browser's `Worker`, so that the real `worker.js` runs
//! over a second instance of this module. On native it is empty.
//!
//! Its exports return a promise: the workers answer by messages, so a case
//! waits by giving the thread back to the event loop.
#![cfg(target_arch = "wasm32")]

use std::future::{Future, poll_fn};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use hive_jobs::{JobGroup, Jobs, PortableJob};
use js_sys::{Array, Function, Promise, Reflect};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::wasm_bindgen;
use wasm_bindgen::{JsCast, JsValue};
use web_time::Instant;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = console, js_name = log)]
    fn print(line: &str);
    #[wasm_bindgen(js_namespace = console, js_name = error)]
    fn print_error(line: &str);
    #[wasm_bindgen(js_name = setTimeout)]
    fn set_timeout(callback: &JsValue, milliseconds: u32);
}

/// How long a case waits for the workers before it fails: far above what a
/// thread takes to start on a loaded machine.
const PATIENCE: Duration = Duration::from_secs(30);

/// The squares of `count` numbers from `from` on.
#[derive(Clone, Copy)]
struct Squares {
    from: u32,
    count: u32,
}

impl PortableJob for Squares {
    type Output = Vec<u32>;

    fn run(&self) -> Vec<u32> {
        (self.from..self.from + self.count)
            .map(|n| n.wrapping_mul(n))
            .collect()
    }

    fn encode(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.from.to_le_bytes());
        out.extend_from_slice(&self.count.to_le_bytes());
    }

    fn decode(bytes: &[u8]) -> Self {
        let word = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().expect("4 bytes"));
        assert_eq!(bytes.len(), 8);
        Self {
            from: word(0),
            count: word(4),
        }
    }

    fn encode_output(output: &Vec<u32>, out: &mut Vec<u8>) {
        out.extend(output.iter().flat_map(|n| n.to_le_bytes()));
    }

    fn decode_output(bytes: &[u8]) -> Vec<u32> {
        bytes
            .chunks_exact(4)
            .map(|word| u32::from_le_bytes(word.try_into().expect("4 bytes")))
            .collect()
    }
}

/// `len` bytes of a pattern: an output of any size from a job of a few bytes.
#[derive(Clone, Copy)]
struct Pattern {
    len: u32,
}

impl PortableJob for Pattern {
    type Output = Vec<u8>;

    fn run(&self) -> Vec<u8> {
        (0..self.len).map(|i| (i % 251) as u8).collect()
    }

    fn encode(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.len.to_le_bytes());
    }

    fn decode(bytes: &[u8]) -> Self {
        Self {
            len: u32::from_le_bytes(bytes.try_into().expect("4 bytes")),
        }
    }

    fn encode_output(output: &Vec<u8>, out: &mut Vec<u8>) {
        out.extend_from_slice(output);
    }

    fn decode_output(bytes: &[u8]) -> Vec<u8> {
        bytes.to_vec()
    }
}

/// A job that panics wherever it runs.
struct Faulty;

impl PortableJob for Faulty {
    type Output = ();

    fn run(&self) {
        panic!("this job panics on purpose");
    }

    fn encode(&self, _: &mut Vec<u8>) {}

    fn decode(_: &[u8]) -> Self {
        Self
    }

    fn encode_output((): &(), _: &mut Vec<u8>) {}

    fn decode_output(_: &[u8]) {}
}

/// A job that traps with no panic, as one out of memory or of stack does, so
/// that no hook gives it a message.
struct Trap;

impl PortableJob for Trap {
    type Output = ();

    fn run(&self) {
        std::arch::wasm32::unreachable();
    }

    fn encode(&self, _: &mut Vec<u8>) {}

    fn decode(_: &[u8]) -> Self {
        Self
    }

    fn encode_output((): &(), _: &mut Vec<u8>) {}

    fn decode_output(_: &[u8]) {}
}

/// Runs every case, ending with every worker terminated.
///
/// # Panics
///
/// In a later turn of the event loop, if a case fails.
#[wasm_bindgen]
pub fn run() -> Promise {
    report_panics();
    promise(async {
        results_equal_those_of_running_here().await;
        print("results equal those of running here");
        a_large_output_grows_the_workers_memory().await;
        print("a large output grows the worker's memory");
        a_message_holds_sixteen_jobs_and_few_jobs_spread_out().await;
        print("a message holds sixteen jobs and few jobs spread out");
        wait_next_runs_here_what_the_workers_hold().await;
        print("wait_next runs here what the workers hold");
        with_no_worker_every_job_runs_here().await;
        print("with no worker every job runs here");
        a_worker_lost_after_it_was_sent_jobs_gives_them_back().await;
        print("a lost worker gives its jobs back");
        a_refused_message_leaves_its_jobs_queued_in_order().await;
        print("a refused message leaves its jobs queued in order");
        workers_turned_off_are_sent_no_more().await;
        print("workers turned off are sent no more");
        assert_eq!(live_workers(), 0, "every pool was dropped");
    })
}

/// Ends in a panic: that of a job in a worker, when its result is taken.
///
/// # Panics
///
/// Always, in a later turn of the event loop.
#[wasm_bindgen]
pub fn panics() -> Promise {
    report_panics();
    promise(async {
        // One worker, so that all the jobs are in one message.
        let jobs = pool(3).await;
        let mut faulty = jobs.group();
        let mut others = jobs.group();
        others.submit_portable(Squares { from: 0, count: 3 }, |output| output);
        faulty.submit_portable(Faulty, |()| ());
        for from in 1..5 {
            others.submit_portable(Squares { from, count: 3 }, |output| output);
        }
        jobs.run_pending(Duration::ZERO);
        assert_eq!(take_messages(), [(0, 6)]);

        // Those after the one that panicked return to the queue and run here,
        // the worker being gone.
        let mut results = Vec::new();
        until("the other jobs", || {
            jobs.run_pending(Duration::ZERO);
            results.extend(std::iter::from_fn(|| others.try_next()).map(|done| done.value));
            results.len() == 5
        })
        .await;
        results.sort();
        let expected: Vec<_> = (0..5)
            .map(|from| Squares { from, count: 3 }.run())
            .collect();
        assert_eq!(results, expected);
        assert_eq!(jobs.threads(), 0, "the worker was dropped");
        assert_eq!(live_workers(), 0);
        print("the other jobs came back");

        faulty.try_next();
        unreachable!("taking the result of the panicked job must panic");
    })
}

/// Ends in a panic: that of a job that trapped in a worker after another job of
/// the same message, when its result is taken.
///
/// # Panics
///
/// Always, in a later turn of the event loop.
#[wasm_bindgen]
pub fn traps() -> Promise {
    report_panics();
    promise(async {
        let jobs = pool(3).await;
        let mut before = jobs.group();
        let mut trap = jobs.group();
        // Its output is what the worker would answer with, as the trap's
        // message, were it not emptied as the next job starts.
        before.submit_portable(Squares { from: 2, count: 3 }, |output| output);
        trap.submit_portable(Trap, |()| ());
        jobs.run_pending(Duration::ZERO);
        assert_eq!(take_messages(), [(0, 2)]);

        let mut result = None;
        until("the job before the trap", || {
            result = before.try_next().map(|done| done.value);
            result.is_some()
        })
        .await;
        assert_eq!(result, Some(Squares { from: 2, count: 3 }.run()));
        print("the job before the trap came back");

        trap.try_next();
        unreachable!("taking the result of the trapped job must panic");
    })
}

/// Installs a panic hook, as a page does: without one a panic is only the trap
/// it ends in.
fn report_panics() {
    std::panic::set_hook(Box::new(|info| {
        print_error(&format!("page panic: {info}"));
    }));
}

async fn results_equal_those_of_running_here() {
    set_processors(5);
    let jobs = Jobs::new();
    let mut squares = jobs.group();
    let mut patterns = jobs.group();
    assert_eq!(jobs.threads(), 0, "no job yet");
    assert_eq!(live_workers(), 0, "no job yet");

    squares.submit_portable(Squares { from: 7, count: 9 }, |output| output);
    assert_eq!(live_workers(), 3, "5 processors less 2");
    assert_eq!(jobs.threads(), 0, "not ready yet");
    until("three workers", || jobs.threads() == 3).await;

    for n in 0..20 {
        squares.submit_portable(
            Squares {
                from: n * 1000,
                count: n,
            },
            |output| output,
        );
        patterns.submit_portable(Pattern { len: n * 3 }, |output| output);
    }
    // A closure stays on this thread, and runs while the others are away.
    let mut closures = jobs.group();
    closures.submit(|| 5);
    jobs.run_pending(Duration::ZERO);
    assert_eq!(closures.try_next().map(|done| done.value), Some(5));
    assert!(squares.try_next().is_none(), "sent, not run here");

    let mut got_squares = Vec::new();
    let mut got_patterns = Vec::new();
    until("the results", || {
        jobs.run_pending(Duration::ZERO);
        got_squares.extend(std::iter::from_fn(|| squares.try_next()).map(|done| done.value));
        got_patterns.extend(std::iter::from_fn(|| patterns.try_next()).map(|done| done.value));
        got_squares.len() == 21 && got_patterns.len() == 20
    })
    .await;
    let mut expected: Vec<_> = (0..20)
        .map(|n| {
            Squares {
                from: n * 1000,
                count: n,
            }
            .run()
        })
        .collect();
    expected.push(Squares { from: 7, count: 9 }.run());
    expected.sort();
    got_squares.sort();
    assert_eq!(got_squares, expected);
    got_patterns.sort_by_key(Vec::len);
    let expected: Vec<_> = (0..20).map(|n| Pattern { len: n * 3 }.run()).collect();
    assert_eq!(got_patterns, expected);
    let sent: usize = take_messages().iter().map(|&(_, count)| count).sum();
    assert_eq!(sent, 41, "every portable job went to a worker");
    assert!(jobs.take_message_time() > Duration::ZERO);
    assert_eq!(jobs.take_message_time(), Duration::ZERO, "taken");

    drop((squares, patterns, closures, jobs));
    assert_eq!(live_workers(), 0, "dropping the pool ends its workers");
}

async fn a_large_output_grows_the_workers_memory() {
    let jobs = pool(3).await;
    let mut group = jobs.group();
    // Several times the memory the program starts with, and three in a row,
    // so that the buffer is detached between jobs of one message.
    let job = Pattern { len: 8 << 20 };
    for _ in 0..3 {
        group.submit_portable(job, |output| output);
    }
    jobs.run_pending(Duration::ZERO);
    assert_eq!(take_messages(), [(0, 3)]);
    let expected = job.run();
    let mut done = 0;
    until("the large outputs", || {
        while let Some(finished) = group.try_next() {
            assert!(finished.value == expected, "the output differs");
            done += 1;
        }
        done == 3
    })
    .await;
}

async fn a_message_holds_sixteen_jobs_and_few_jobs_spread_out() {
    // 4 is the most, whatever the processors.
    let jobs = pool(16).await;
    assert_eq!(jobs.threads(), 4);
    let mut group = jobs.group();
    for (count, expected) in [
        (4, vec![(0, 1), (1, 1), (2, 1), (3, 1)]),
        (8, vec![(0, 2), (1, 2), (2, 1), (3, 1), (2, 1), (3, 1)]),
    ] {
        submit_squares(&mut group, count);
        jobs.run_pending(Duration::ZERO);
        assert_eq!(take_messages(), expected, "{count} jobs");
        take_squares(&jobs, &mut group, count).await;
        take_messages();
    }
    drop((group, jobs));

    let jobs = pool(4).await;
    let mut group = jobs.group();
    submit_squares(&mut group, 200);
    jobs.run_pending(Duration::ZERO);
    assert_eq!(take_messages(), [(0, 16), (1, 16)]);
    // Both are full, so nothing more is sent.
    jobs.run_pending(Duration::ZERO);
    assert_eq!(take_messages(), []);
    take_squares(&jobs, &mut group, 200).await;
    let messages = take_messages();
    assert!(
        messages.iter().all(|&(_, count)| count <= 16),
        "{messages:?}"
    );
    let sent: usize = messages.iter().map(|&(_, count)| count).sum();
    assert_eq!(sent, 200 - 32);
}

async fn wait_next_runs_here_what_the_workers_hold() {
    let jobs = pool(4).await;
    let mut group = jobs.group();
    // `finish` must be `Send`, as on native.
    let count = Arc::new(AtomicUsize::new(0));
    for from in 0..100 {
        let count = Arc::clone(&count);
        group.submit_portable(Squares { from, count: 2 }, move |output| {
            count.fetch_add(1, Ordering::Relaxed);
            output
        });
    }
    jobs.run_pending(Duration::ZERO);
    assert_eq!(take_messages(), [(0, 16), (1, 16)]);
    // In the order submitted: those sent, oldest first, then those queued.
    for from in 0..100 {
        let done = group.wait_next().map(|done| done.value);
        assert_eq!(done, Some(Squares { from, count: 2 }.run()));
    }
    assert_eq!(group.wait_next().map(|done| done.value), None);
    assert_eq!(count.load(Ordering::Relaxed), 100);

    // The answers to what was sent arrive late, and are dropped.
    let mut late = 0;
    until("the late answers", || {
        late += answers();
        late == 2
    })
    .await;
    assert!(
        jobs.take_message_time() > Duration::ZERO,
        "they were received"
    );
    assert!(group.try_next().is_none());
    assert_eq!(group.in_flight(), 0);
    assert_eq!(count.load(Ordering::Relaxed), 100, "each job finished once");
    assert_eq!(jobs.threads(), 2);
}

async fn with_no_worker_every_job_runs_here() {
    for mode in ["none", "throws", "fails"] {
        set_mode(mode);
        set_processors(4);
        let jobs = Jobs::new();
        let mut group = jobs.group();
        submit_squares(&mut group, 5);
        // An error event comes later; what cannot be made is gone already.
        until(mode, || live_workers() == 0).await;
        assert_eq!(jobs.threads(), 0, "{mode}");
        jobs.run_pending(Duration::MAX);
        for from in 0..5 {
            let done = group.try_next().map(|done| done.value);
            assert_eq!(done, Some(Squares { from, count: 4 }.run()), "{mode}");
        }
        assert_eq!(take_messages(), [], "{mode}");
    }
    set_mode("threads");
}

async fn a_worker_lost_after_it_was_sent_jobs_gives_them_back() {
    let jobs = pool(4).await;
    let mut group = jobs.group();
    submit_squares(&mut group, 40);
    jobs.run_pending(Duration::ZERO);
    // The second takes half of the 24 left.
    assert_eq!(take_messages(), [(0, 16), (1, 12)]);
    fail_workers();
    assert_eq!(jobs.threads(), 0);
    assert_eq!(live_workers(), 0);
    jobs.run_pending(Duration::MAX);
    let mut results: Vec<_> = std::iter::from_fn(|| group.try_next())
        .map(|done| done.value)
        .collect();
    results.sort();
    let expected: Vec<_> = (0..40)
        .map(|from| Squares { from, count: 4 }.run())
        .collect();
    assert_eq!(results, expected);
}

async fn a_refused_message_leaves_its_jobs_queued_in_order() {
    let jobs = pool(4).await;
    let mut group = jobs.group();
    submit_squares(&mut group, 40);
    set_mode("refuses");
    // Each worker's message is refused in turn and the worker dropped, the
    // jobs going back to the queue, so that all of them run here, none lost
    // and in the order submitted.
    jobs.run_pending(Duration::MAX);
    assert_eq!((jobs.threads(), live_workers()), (0, 0));
    for from in 0..40 {
        let done = group.try_next().map(|done| done.value);
        assert_eq!(done, Some(Squares { from, count: 4 }.run()));
    }
    assert_eq!(group.in_flight(), 0);
    set_mode("threads");
}

async fn workers_turned_off_are_sent_no_more() {
    let jobs = pool(4).await;
    let mut sent = jobs.group();
    submit_squares(&mut sent, 6);
    jobs.run_pending(Duration::ZERO);
    assert_eq!(take_messages(), [(0, 3), (1, 2), (1, 1)]);

    jobs.set_workers(false);
    assert_eq!(jobs.threads(), 0);
    let mut here = jobs.group();
    submit_squares(&mut here, 6);
    jobs.run_pending(Duration::MAX);
    for from in 0..6 {
        let done = here.try_next().map(|done| done.value);
        assert_eq!(done, Some(Squares { from, count: 4 }.run()));
    }
    assert_eq!(take_messages(), []);
    // What was sent still arrives.
    take_squares(&jobs, &mut sent, 6).await;
    assert_eq!(live_workers(), 2, "kept");

    jobs.set_workers(true);
    assert_eq!(jobs.threads(), 2);
    submit_squares(&mut sent, 2);
    jobs.run_pending(Duration::ZERO);
    assert_eq!(take_messages(), [(0, 1), (1, 1)]);
    take_squares(&jobs, &mut sent, 2).await;
}

/// A pool whose workers are all ready, on a machine of `processors`: its first
/// job has run.
async fn pool(processors: u32) -> Jobs {
    set_processors(processors);
    let jobs = Jobs::new();
    let mut group = jobs.group();
    group.submit_portable(Squares { from: 0, count: 0 }, |output| output);
    let workers = (processors.saturating_sub(2).clamp(1, 4)) as usize;
    until("the workers", || jobs.threads() == workers).await;
    assert!(group.wait_next().is_some());
    take_messages();
    answers();
    jobs.take_message_time();
    jobs
}

fn submit_squares(group: &mut JobGroup<Vec<u32>>, count: u32) {
    for from in 0..count {
        group.submit_portable(Squares { from, count: 4 }, |output| output);
    }
}

/// Takes the results of [`submit_squares`], whatever their order.
async fn take_squares(jobs: &Jobs, group: &mut JobGroup<Vec<u32>>, count: u32) {
    let mut results = Vec::new();
    until("the squares", || {
        jobs.run_pending(Duration::ZERO);
        results.extend(std::iter::from_fn(|| group.try_next()).map(|done| done.value));
        results.len() == count as usize
    })
    .await;
    results.sort();
    let expected: Vec<_> = (0..count)
        .map(|from| Squares { from, count: 4 }.run())
        .collect();
    assert_eq!(results, expected);
}

/// Waits, giving the thread to the event loop, until `done` says so.
async fn until(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < PATIENCE, "waited for {what} in vain");
        let mut yielded = false;
        poll_fn(|_| {
            if std::mem::replace(&mut yielded, true) {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        })
        .await;
    }
}

/// The promise of `future`, polled once a turn of the event loop. Its wakers
/// are never used, as [`until`] asks to be polled again by being pending.
fn promise(future: impl Future<Output = ()> + 'static) -> Promise {
    let mut future: Option<Pin<Box<dyn Future<Output = ()>>>> = Some(Box::pin(future));
    Promise::new(&mut |resolve, _| {
        if let Some(future) = future.take() {
            poll(future, resolve);
        }
    })
}

fn poll(mut future: Pin<Box<dyn Future<Output = ()>>>, resolve: Function) {
    let mut context = Context::from_waker(Waker::noop());
    if future.as_mut().poll(&mut context).is_ready() {
        // Resolving cannot throw.
        let _ = resolve.call0(&JsValue::NULL);
    } else {
        set_timeout(&Closure::once_into_js(move || poll(future, resolve)), 1);
    }
}

/// Calls a function of the shim.
fn shim(name: &str, argument: &JsValue) -> JsValue {
    let shim = Reflect::get(&js_sys::global(), &"hiveShim".into()).expect("the shim is loaded");
    let function: Function = Reflect::get(&shim, &name.into())
        .expect("the shim has it")
        .unchecked_into();
    function.call1(&shim, argument).expect("the shim works")
}

/// What the next pool's browser says its logical processors are.
fn set_processors(processors: u32) {
    shim("setProcessors", &processors.into());
}

/// How the next workers behave: see the shim.
fn set_mode(mode: &str) {
    shim("setMode", &mode.into());
}

/// The workers made and not terminated.
fn live_workers() -> u32 {
    shim("live", &JsValue::NULL).as_f64().expect("a number") as u32
}

/// The job messages posted since the last call: the worker, counted from 0 in
/// its pool's order, and the jobs in the message.
fn take_messages() -> Vec<(usize, usize)> {
    let messages: Array = shim("takeMessages", &JsValue::NULL).unchecked_into();
    messages
        .iter()
        .map(|message| {
            let pair: Array = message.unchecked_into();
            let number = |i| pair.get(i).as_f64().expect("a number") as usize;
            (number(0), number(1))
        })
        .collect()
}

/// The answers to job messages received since the last call.
fn answers() -> u32 {
    shim("answers", &JsValue::NULL).as_f64().expect("a number") as u32
}

/// Gives every live worker's `Worker` an error event.
fn fail_workers() {
    shim("fail", &JsValue::NULL);
}
