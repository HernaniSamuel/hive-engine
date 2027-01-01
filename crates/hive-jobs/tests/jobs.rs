//! The behaviour of the pool through its public interface, on threads and
//! inline.

use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use hive_jobs::{JobGroup, Jobs, PortableJob, Shared, shared};

/// Far longer than any step of these tests: reaching it means a hang.
const HANG: Duration = Duration::from_mins(1);

/// One pool of each kind.
fn pools() -> [Jobs; 2] {
    let threaded = Jobs::new();
    assert_ne!(threaded.threads(), 0, "tests run on native");
    [threaded, Jobs::inline()]
}

/// Takes every result of `group`, sorted.
fn drain(group: &mut JobGroup<usize>) -> Vec<usize> {
    let mut values: Vec<usize> =
        std::iter::from_fn(|| group.wait_next().map(|finished| finished.value)).collect();
    values.sort_unstable();
    values
}

/// A portable job that doubles its number, or panics with none. It runs where
/// it was submitted, so asking it for bytes fails the test.
struct Double(Option<usize>);

impl PortableJob for Double {
    type Output = usize;

    fn run(&self) -> usize {
        2 * self.0.expect("the portable job's own message")
    }

    fn encode(&self, _: &mut Vec<u8>) {
        unreachable!("no byte is made on native");
    }

    fn decode(_: &[u8]) -> Self {
        unreachable!("no byte is read on native");
    }

    fn encode_output(_: &usize, _: &mut Vec<u8>) {
        unreachable!("no byte is made on native");
    }

    fn decode_output(_: &[u8]) -> usize {
        unreachable!("no byte is read on native");
    }
}

#[test]
fn a_handle_can_be_shared_between_threads() {
    fn shareable<T: Clone + Send + Sync>() {}
    shareable::<Jobs>();
}

#[test]
fn a_pool_has_from_one_to_eight_threads_or_none_when_inline() {
    assert!((1..=8).contains(&Jobs::new().threads()));
    assert!((1..=8).contains(&Jobs::default().threads()));
    assert_eq!(Jobs::inline().threads(), 0);
}

#[test]
fn every_result_comes_back_once_to_the_group_that_submitted_it() {
    for jobs in pools() {
        let mut low = jobs.group();
        let mut high = jobs.group();
        for i in 0..500 {
            low.submit(move || i);
            high.submit(move || i + 1000);
        }
        assert_eq!(low.in_flight(), 500);
        assert_eq!(drain(&mut low), (0..500).collect::<Vec<_>>());
        assert_eq!(drain(&mut high), (1000..1500).collect::<Vec<_>>());
        assert_eq!((low.in_flight(), high.in_flight()), (0, 0));
        assert!(low.try_next().is_none() && high.try_next().is_none());
    }
}

#[test]
fn inline_jobs_run_only_when_asked_oldest_first() {
    let jobs = Jobs::inline();
    let mut group = jobs.group();
    assert!(!jobs.run_one());
    for i in 0..3 {
        group.submit(move || i);
    }
    assert!(group.try_next().is_none());
    for i in 0..3 {
        assert!(jobs.run_one());
        assert_eq!(group.try_next().map(|finished| finished.value), Some(i));
    }
    assert!(!jobs.run_one());
}

#[test]
fn a_threaded_pool_runs_its_jobs_itself() {
    let jobs = Jobs::new();
    let mut group = jobs.group();
    group.submit(|| thread::current().id());
    assert!(!jobs.run_one());
    let worker = group.wait_next().expect("one job in flight").value;
    assert_ne!(worker, thread::current().id());
}

#[test]
fn a_result_carries_the_time_its_job_took() {
    for jobs in pools() {
        let mut group = jobs.group();
        group.submit(|| thread::sleep(Duration::from_millis(5)));
        let finished = group.wait_next().expect("one job in flight");
        assert!(finished.time >= Duration::from_millis(5));
    }
}

#[test]
fn the_time_of_a_job_leaves_out_its_wait_in_the_queue() {
    // Long enough that running an empty job never takes it, however loaded
    // the machine.
    const WAIT: Duration = Duration::from_millis(200);
    let jobs = Jobs::inline();
    let mut group = jobs.group();
    group.submit(|| ());
    thread::sleep(WAIT);
    assert!(jobs.run_one());
    let finished = group.try_next().expect("the job ran");
    assert!(finished.time < WAIT, "{:?}", finished.time);
}

#[test]
fn run_pending_runs_one_job_at_least_and_stops_after_its_budget() {
    const JOB: Duration = Duration::from_millis(5);
    let jobs = Jobs::inline();
    let mut group = jobs.group();
    for _ in 0..10 {
        group.submit(|| thread::sleep(JOB));
    }
    let ran = |group: &mut JobGroup<()>| std::iter::from_fn(|| group.try_next()).count();

    jobs.run_pending(Duration::ZERO);
    assert_eq!(ran(&mut group), 1);

    // Each job takes at least 5 ms, so the third ends past 12 ms; a slow
    // machine runs fewer, never more.
    jobs.run_pending(Duration::from_millis(12));
    let in_budget = ran(&mut group);
    assert!((1..=3).contains(&in_budget), "{in_budget}");

    jobs.run_pending(HANG);
    assert_eq!(ran(&mut group), 9 - in_budget);
    assert_eq!(group.in_flight(), 0);
}

#[test]
fn a_panic_reaches_whoever_takes_the_result() {
    for jobs in pools() {
        let mut group = jobs.group::<usize>();
        group.submit(|| panic!("the job's own message"));
        let payload = panic::catch_unwind(AssertUnwindSafe(|| group.wait_next()))
            .expect_err("wait_next resumes the panic");
        assert_eq!(
            payload.downcast_ref::<&str>(),
            Some(&"the job's own message")
        );
        assert_eq!(group.in_flight(), 0);

        // Through `try_next` too, and the pool goes on working.
        group.submit(|| panic!("again"));
        let start = Instant::now();
        let payload = loop {
            assert!(start.elapsed() < HANG, "try_next never resumed the panic");
            jobs.run_one();
            match panic::catch_unwind(AssertUnwindSafe(|| group.try_next())) {
                Err(payload) => break payload,
                Ok(result) => assert!(result.is_none()),
            }
            thread::yield_now();
        };
        assert_eq!(payload.downcast_ref::<&str>(), Some(&"again"));
        for i in 0..32 {
            group.submit(move || i);
        }
        assert_eq!(drain(&mut group), (0..32).collect::<Vec<_>>());
    }
}

#[test]
fn wait_next_ends_when_nothing_is_in_flight() {
    for jobs in pools() {
        let mut group = jobs.group::<usize>();
        assert!(group.wait_next().is_none());
        group.submit(|| 1);
        assert_eq!(drain(&mut group), [1]);
        assert!(group.wait_next().is_none());
    }
}

#[test]
fn the_webs_switch_and_message_time_are_nothing_on_native() {
    let jobs = Jobs::new();
    let threads = jobs.threads();
    jobs.set_workers(false);
    assert_eq!(jobs.threads(), threads);
    let mut group = jobs.group();
    group.submit(|| 1);
    assert_eq!(drain(&mut group), [1]);
    assert_eq!(jobs.take_message_time(), Duration::ZERO);
}

#[test]
fn dropping_a_threaded_pool_drops_the_queued_jobs_and_waits_for_the_running_ones() {
    let jobs = Jobs::new();
    let threads = jobs.threads();
    let mut group = jobs.group::<()>();
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let release_rx = Arc::new(Mutex::new(release_rx));
    let finished = Arc::new(AtomicUsize::new(0));
    let queued_ran = Arc::new(AtomicUsize::new(0));

    // One job per worker, each held until the release channel disconnects.
    for _ in 0..threads {
        let (started, release) = (started_tx.clone(), Arc::clone(&release_rx));
        let finished = Arc::clone(&finished);
        group.submit(move || {
            started.send(()).expect("the test is waiting");
            let release = release.lock().expect("no job panics");
            assert_eq!(
                release.recv_timeout(HANG),
                Err(mpsc::RecvTimeoutError::Disconnected)
            );
            finished.fetch_add(1, Ordering::SeqCst);
        });
    }
    for _ in 0..threads {
        started_rx.recv_timeout(HANG).expect("every worker starts");
    }
    // The only sender goes with a queued job, so the running ones end only if
    // the queued jobs are dropped before the workers are joined.
    let ran = Arc::clone(&queued_ran);
    group.submit(move || {
        let _release = release_tx;
        ran.fetch_add(1, Ordering::SeqCst);
    });

    drop(jobs);
    drop(group);
    assert_eq!(finished.load(Ordering::SeqCst), threads);
    assert_eq!(queued_ran.load(Ordering::SeqCst), 0);
}

#[test]
fn dropping_an_inline_pool_drops_the_queued_jobs_unrun() {
    let jobs = Jobs::inline();
    let mut group = jobs.group();
    let input = Arc::new(());
    for _ in 0..3 {
        let input = Arc::clone(&input);
        group.submit(move || drop(input));
    }
    drop(group);
    assert_eq!(Arc::strong_count(&input), 4, "the pool still has a handle");
    drop(jobs);
    assert_eq!(Arc::strong_count(&input), 1);
}

#[test]
fn dropping_a_group_that_is_not_the_last_handle_leaves_its_queued_jobs_to_run() {
    for jobs in pools() {
        let ran = Arc::new(AtomicUsize::new(0));
        let mut dropped = jobs.group();
        for _ in 0..3 {
            let ran = Arc::clone(&ran);
            dropped.submit(move || ran.fetch_add(1, Ordering::SeqCst));
        }
        drop(dropped);

        // Jobs start in the order they were submitted, but on threads a later
        // one may end first, so the count is waited for.
        let mut other = jobs.group();
        other.submit(|| 7);
        assert_eq!(drain(&mut other), [7], "only its own result");
        let start = Instant::now();
        while ran.load(Ordering::SeqCst) < 3 {
            assert!(start.elapsed() < HANG, "a job of the dropped group is lost");
            thread::yield_now();
        }
    }
}

#[test]
fn a_group_keeps_the_pool_alive() {
    for jobs in pools() {
        let mut group = jobs.group();
        group.submit(|| 1);
        drop(jobs);
        group.submit(|| 2);
        assert_eq!(drain(&mut group), [1, 2]);
    }
}

#[test]
fn a_job_that_holds_the_last_handle_drops_the_pool_without_hanging() {
    let jobs = Jobs::new();
    let mut group = jobs.group();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let (done_tx, done_rx) = mpsc::channel();
    let handle = jobs.clone();
    group.submit(move || {
        release_rx.recv_timeout(HANG).expect("released below");
        drop(handle);
        done_tx.send(()).expect("the test is waiting");
    });
    drop(group);
    drop(jobs);
    release_tx.send(()).expect("the job is waiting or queued");
    done_rx.recv_timeout(HANG).expect("the drop returns");
}

#[test]
fn a_portable_job_gives_its_finished_result_and_finish_runs_once() {
    for jobs in pools() {
        let finishes = Arc::new(AtomicUsize::new(0));
        let mut group = jobs.group();
        for i in 0..100 {
            let finishes = Arc::clone(&finishes);
            group.submit_portable(Double(Some(i)), move |doubled| {
                finishes.fetch_add(1, Ordering::SeqCst);
                doubled + 1
            });
        }
        assert_eq!(group.in_flight(), 100);
        assert_eq!(
            drain(&mut group),
            (0..100).map(|i| 2 * i + 1).collect::<Vec<_>>()
        );
        assert_eq!(finishes.load(Ordering::SeqCst), 100);
    }
}

#[test]
fn portable_jobs_and_closures_share_one_queue_oldest_first() {
    let jobs = Jobs::inline();
    let mut group = jobs.group();
    group.submit(|| 1);
    group.submit_portable(Double(Some(1)), |doubled| doubled);
    group.submit(|| 3);
    group.submit_portable(Double(Some(2)), |doubled| doubled);
    for expected in [1, 2, 3, 4] {
        assert!(jobs.run_one());
        assert_eq!(
            group.try_next().map(|finished| finished.value),
            Some(expected)
        );
    }
    assert!(!jobs.run_one());
}

#[test]
fn a_panic_of_a_portable_job_or_of_its_finish_reaches_whoever_takes_the_result() {
    for jobs in pools() {
        let mut group = jobs.group::<usize>();
        group.submit_portable(Double(None), |_| unreachable!("the job panicked"));
        let payload = panic::catch_unwind(AssertUnwindSafe(|| group.wait_next()))
            .expect_err("wait_next resumes the job's panic");
        // `expect` panics with a `&str` or a `String`, as the compiler likes.
        let message = payload
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| payload.downcast_ref::<&str>().copied());
        assert_eq!(message, Some("the portable job's own message"));

        group.submit_portable(Double(Some(1)), |_| panic!("finish's own message"));
        let payload = panic::catch_unwind(AssertUnwindSafe(|| group.wait_next()))
            .expect_err("wait_next resumes finish's panic");
        assert_eq!(
            payload.downcast_ref::<&str>(),
            Some(&"finish's own message")
        );
        assert_eq!(group.in_flight(), 0);
    }
}

#[test]
fn jobs_read_shared_bytes_by_their_number() {
    fn shareable<T: Clone + Send + Sync>() {}
    shareable::<Shared>();
    for jobs in pools() {
        let bytes = jobs.share([1, 2, 3]);
        let others = jobs.share([1, 2, 3]);
        assert_ne!(bytes.number(), others.number(), "the same bytes, twice");
        let empty = jobs.share([]);
        let mut group = jobs.group();
        for (shared_bytes, expected) in [(&bytes, 6), (&others, 6), (&empty, 0)] {
            let number = shared_bytes.number();
            group.submit(move || {
                let bytes = shared(number).expect("they are kept");
                bytes.iter().map(|&byte| usize::from(byte)).sum()
            });
            assert_eq!(group.wait_next().map(|done| done.value), Some(expected));
        }
    }
}

#[test]
fn shared_bytes_end_with_their_last_handle() {
    let jobs = Jobs::inline();
    let first = jobs.share([1]);
    let other = jobs.share([2]);
    let number = first.number();
    let clone = first.clone();
    drop(first);
    assert_eq!(shared(number).as_deref(), Some([1].as_slice()));

    // A job that holds a clone keeps them until it has run.
    let mut group = jobs.group();
    group.submit(move || shared(clone.number()).map_or(0, |bytes| bytes.len()));
    assert!(shared(number).is_some());
    assert_eq!(group.wait_next().map(|done| done.value), Some(1));
    assert_eq!(shared(number), None);

    // Those already read stay, and the pool is not what keeps them.
    let read = shared(other.number());
    drop((group, jobs));
    assert!(shared(other.number()).is_some());
    let number = other.number();
    drop(other);
    assert_eq!(shared(number), None);
    assert_eq!(read.as_deref(), Some([2].as_slice()));
}

#[test]
fn a_script_for_the_workers_changes_nothing_on_native() {
    let jobs = Jobs::with_worker_script("this is no JavaScript");
    assert_eq!(jobs.threads(), Jobs::new().threads());
    let mut group = jobs.group();
    group.submit_portable(Double(Some(4)), |value| value);
    assert_eq!(drain(&mut group), [8]);
}
