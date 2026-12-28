//! The queue, the worker threads that empty it, and the handle to both.

use std::collections::VecDeque;
use std::io;
use std::mem;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use web_time::Instant;

use crate::group::JobGroup;

/// A queued job: the closure with the sending of its result already in it.
pub(crate) type Job = Box<dyn FnOnce() + Send>;

/// The most worker threads a pool starts (ADR 0020).
const MAX_THREADS: usize = 8;

/// The logical processors left to the frame's thread and the rest of the
/// system (ADR 0020).
const SPARE_PROCESSORS: usize = 2;

/// A handle to a first-in, first-out queue of background jobs.
///
/// Clones share the queue and the threads. Work is submitted through a
/// [`JobGroup`], made with [`Jobs::group`].
#[derive(Clone)]
pub struct Jobs {
    pool: Arc<Pool>,
}

impl Jobs {
    /// A pool with worker threads: the machine's logical processors less 2,
    /// between 1 and 8, started with the first job. On the web it is inline,
    /// as it is from the first job on if no thread can start.
    pub fn new() -> Self {
        let threads = if cfg!(target_arch = "wasm32") {
            0
        } else {
            worker_count(thread::available_parallelism().map_or(1, usize::from))
        };
        Self::with_threads(threads)
    }

    /// A pool that never starts a thread: its jobs run only when
    /// [`Jobs::run_one`], [`Jobs::run_pending`] or [`JobGroup::wait_next`] is
    /// called, in the order they were submitted. For tests.
    pub fn inline() -> Self {
        Self::with_threads(0)
    }

    fn with_threads(threads: usize) -> Self {
        Self {
            pool: Arc::new(Pool {
                shared: Arc::new(Shared::default()),
                workers: Mutex::new(Workers::Unstarted(threads)),
            }),
        }
    }

    /// The number of worker threads, 0 when inline. Before the first job it is
    /// the number that job will try to start.
    pub fn threads(&self) -> usize {
        self.pool.threads()
    }

    /// Runs the oldest queued job on this thread. `false` if none is queued, or
    /// if the pool has threads, which run the jobs themselves.
    pub fn run_one(&self) -> bool {
        self.pool.run_one()
    }

    /// Calls [`Jobs::run_one`] until `budget` is spent or it returns `false`.
    /// It runs at least one job if any is queued, and starts none once the
    /// budget is spent; the last one may end past it.
    pub fn run_pending(&self, budget: Duration) {
        let start = Instant::now();
        while self.run_one() {
            if start.elapsed() >= budget {
                break;
            }
        }
    }

    /// A new group, through which one system submits jobs that return a `T` and
    /// takes their results.
    pub fn group<T: Send + 'static>(&self) -> JobGroup<T> {
        JobGroup::new(Arc::clone(&self.pool))
    }
}

impl Default for Jobs {
    /// [`Jobs::new`].
    fn default() -> Self {
        Self::new()
    }
}

/// The worker threads for a machine with `processors` logical processors.
fn worker_count(processors: usize) -> usize {
    processors
        .saturating_sub(SPARE_PROCESSORS)
        .clamp(1, MAX_THREADS)
}

/// What the handles share. The workers hold only [`Shared`], so the last handle
/// to go drops this and stops them.
pub(crate) struct Pool {
    shared: Arc<Shared>,
    workers: Mutex<Workers>,
}

/// What the handles and the workers share.
#[derive(Default)]
struct Shared {
    queue: Mutex<Queue>,
    /// Signalled when a job is queued and when the queue closes.
    wake: Condvar,
}

#[derive(Default)]
struct Queue {
    jobs: VecDeque<Job>,
    /// Set when the pool is dropped: the workers leave.
    closed: bool,
}

/// The threads of a pool. Inline is none, planned or started.
enum Workers {
    /// No job yet: how many threads the first one starts.
    Unstarted(usize),
    Started(Vec<JoinHandle<()>>),
}

impl Pool {
    pub(crate) fn push(&self, job: Job) {
        self.start(spawn_thread);
        lock(&self.shared.queue).jobs.push_back(job);
        self.shared.wake.notify_one();
    }

    pub(crate) fn run_one(&self) -> bool {
        if self.threads() != 0 {
            return false;
        }
        // Taken in its own statement, so the job runs with the queue unlocked.
        let job = lock(&self.shared.queue).jobs.pop_front();
        match job {
            Some(job) => {
                job();
                true
            }
            None => false,
        }
    }

    fn threads(&self) -> usize {
        match &*lock(&self.workers) {
            Workers::Unstarted(threads) => *threads,
            Workers::Started(handles) => handles.len(),
        }
    }

    /// Starts the threads if this is the first job. Those `spawn` gives are
    /// kept up to its first error; with none, the pool is inline from here on.
    fn start(&self, mut spawn: impl FnMut(usize, Job) -> io::Result<JoinHandle<()>>) {
        let mut workers = lock(&self.workers);
        let Workers::Unstarted(threads) = *workers else {
            return;
        };
        let handles = (0..threads)
            .map_while(|index| {
                let shared = Arc::clone(&self.shared);
                spawn(index, Box::new(move || work(&shared))).ok()
            })
            .collect();
        *workers = Workers::Started(handles);
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        let dropped = {
            let mut queue = lock(&self.shared.queue);
            queue.closed = true;
            mem::take(&mut queue.jobs)
        };
        // Outside the lock: dropping a job drops its input, which is not ours.
        drop(dropped);
        self.shared.wake.notify_all();
        let workers = self
            .workers
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner);
        if let Workers::Started(handles) = workers {
            let current = thread::current().id();
            for handle in handles.drain(..) {
                // A job that held the last handle drops the pool on its own
                // worker, which cannot join itself; it leaves by itself.
                if handle.thread().id() != current {
                    // An error is a panic outside every job; nothing to add.
                    let _ = handle.join();
                }
            }
        }
    }
}

fn spawn_thread(index: usize, body: Job) -> io::Result<JoinHandle<()>> {
    thread::Builder::new()
        .name(format!("hive-job-{index}"))
        .spawn(body)
}

/// A worker's life: run the queued jobs, sleep while there are none, leave when
/// the queue closes.
fn work(shared: &Shared) {
    loop {
        let job = {
            let mut queue = lock(&shared.queue);
            loop {
                if queue.closed {
                    return;
                }
                if let Some(job) = queue.jobs.pop_front() {
                    break job;
                }
                queue = shared
                    .wake
                    .wait(queue)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        };
        job();
    }
}

/// Locks `mutex`. No job runs under a lock of this crate, so a poisoned one
/// still holds consistent data.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_worker_count_leaves_two_processors_and_stays_from_one_to_eight() {
        for (processors, expected) in [(1, 1), (2, 1), (3, 1), (4, 2), (10, 8), (64, 8)] {
            assert_eq!(worker_count(processors), expected, "{processors}");
        }
    }

    #[test]
    fn a_pool_starts_no_thread_before_its_first_job() {
        let jobs = Jobs::new();
        let unstarted = || matches!(*lock(&jobs.pool.workers), Workers::Unstarted(1..));
        let mut group = jobs.group();
        assert!(!jobs.run_one());
        jobs.run_pending(Duration::ZERO);
        assert_ne!(jobs.threads(), 0);
        assert!(unstarted(), "nothing but a job starts the threads");

        group.submit(|| 7);
        assert!(
            matches!(&*lock(&jobs.pool.workers), Workers::Started(handles) if !handles.is_empty())
        );
        assert_eq!(group.wait_next().map(|finished| finished.value), Some(7));
    }

    #[test]
    fn a_pool_whose_threads_cannot_start_is_inline() {
        let jobs = Jobs::with_threads(4);
        jobs.pool
            .start(|_, _| Err(io::Error::from(io::ErrorKind::Unsupported)));
        assert_eq!(jobs.threads(), 0);

        let mut group = jobs.group();
        group.submit(|| 7);
        assert!(jobs.run_one());
        assert_eq!(group.try_next().map(|finished| finished.value), Some(7));
    }

    #[test]
    fn a_pool_keeps_the_threads_that_started_before_the_first_failure() {
        let jobs = Jobs::with_threads(4);
        jobs.pool.start(|index, body| {
            if index < 2 {
                spawn_thread(index, body)
            } else {
                Err(io::Error::from(io::ErrorKind::WouldBlock))
            }
        });
        assert_eq!(jobs.threads(), 2);

        let mut group = jobs.group();
        group.submit(|| 7);
        assert_eq!(group.wait_next().map(|finished| finished.value), Some(7));
    }
}
