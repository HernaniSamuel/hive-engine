//! The queue, the worker threads that empty it, and the handle to both.
//!
//! A queued job is an `Entry`: a closure, or, on the web, a portable job, which
//! can leave the page's thread. The Web Workers of `web.rs` take the portable
//! ones from the queue (`take_portables`) and put back those of a worker that
//! is lost (`put_back`). While they take jobs, this thread runs only closures
//! (`take_closure`), except for a group that waits, which runs whatever is left
//! (`run_one_for_wait`).

use std::collections::VecDeque;
use std::io;
use std::mem;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use web_time::Instant;

use crate::group::JobGroup;
use crate::share::Shared;
#[cfg(target_arch = "wasm32")]
use crate::web::{Movable, Web};

/// A closure with the sending of its result already in it.
pub(crate) type Job = Box<dyn FnOnce() + Send>;

/// A queued job.
pub(crate) enum Entry {
    Closure(Job),
    /// A portable job of a pool with Web Workers, which can leave this thread.
    #[cfg(target_arch = "wasm32")]
    Portable(Box<dyn Movable>),
}

impl Entry {
    /// Runs the job on this thread.
    fn run(self) {
        match self {
            Self::Closure(job) => job(),
            #[cfg(target_arch = "wasm32")]
            Self::Portable(job) => job.run(),
        }
    }
}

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
    /// between 1 and 8, started with the first job. If no thread can start it
    /// is inline from the first job on.
    ///
    /// On the web it has no thread, and Web Workers for the portable jobs (ADR
    /// 0043): the logical processors the browser tells less 2, between 1 and
    /// 4, made by the first of them. Closures run on the page's thread, as
    /// portable jobs do until a worker is ready and where none starts.
    pub fn new() -> Self {
        Self::with_worker_script("")
    }

    /// [`Jobs::new`], whose Web Workers answer some of the program's imports
    /// with the functions of `script` (ADR 0056). On native `script` is
    /// nothing.
    ///
    /// A worker runs a copy of the program whose imports all throw, so a job
    /// cannot reach the browser. `script` is JavaScript that runs once in each
    /// worker, in a function of its own, before the program is there. It calls
    /// `answerImports({ name(...) { ... } })` with functions by the name that a
    /// `#[wasm_bindgen] extern "C"` block gives them (`js_name`, if it has
    /// one), and the worker answers those imports with them. Only the name is
    /// compared: a function also answers any other import of its name, whatever
    /// its module, namespace or class, those of `js-sys` and `web-sys` among
    /// them (`new`, `call`), so its name must be one that nothing else has.
    /// `program()` gives them the copy's exports, its `memory` among them,
    /// whose `buffer` is another object each time the memory grows. An import
    /// may call those exports, so the program must hold no borrow they need.
    ///
    /// Such an import takes and returns only 32-bit integers and floats: a
    /// worker has none of the code `wasm-bindgen` writes for other types.
    /// Bytes are an address and a length. A `u32` arrives signed: `>>> 0` makes
    /// it whole again. What a function throws ends the job as a panic does.
    ///
    /// A script with a syntax error, or that throws as it runs, loses every
    /// worker, as one that cannot start is lost: the portable jobs then run on
    /// the page's thread, and nothing else says so.
    ///
    /// The script is not on the page, where a portable job may run too (ADR
    /// 0043). A job made by [`PortableJob::decode`](crate::PortableJob::decode)
    /// runs in a worker; any other must do without these imports.
    #[cfg_attr(not(target_arch = "wasm32"), expect(unused_variables))]
    pub fn with_worker_script(script: &'static str) -> Self {
        let threads = if cfg!(target_arch = "wasm32") {
            0
        } else {
            let processors = thread::available_parallelism().map_or(1, usize::from);
            worker_count(processors, MAX_THREADS)
        };
        #[cfg_attr(not(target_arch = "wasm32"), expect(unused_mut))]
        let mut pool = Pool::with_threads(threads);
        #[cfg(target_arch = "wasm32")]
        {
            pool.web = Some(Web::new(script));
        }
        Self::from_pool(pool)
    }

    /// A pool that never starts a thread: its jobs run only when
    /// [`Jobs::run_one`], [`Jobs::run_pending`] or [`JobGroup::wait_next`] is
    /// called, in the order they were submitted. For tests.
    pub fn inline() -> Self {
        Self::with_threads(0)
    }

    /// A pool with `threads` worker threads, started with the first job, for a
    /// caller that knows better than [`Jobs::new`] how many suit it, as a
    /// benchmark does. 0 is [`Jobs::inline`], and so is any number on the web,
    /// where no thread starts.
    pub fn with_threads(threads: usize) -> Self {
        Self::from_pool(Pool::with_threads(threads))
    }

    fn from_pool(pool: Pool) -> Self {
        // In a browser a pool holds JavaScript's values and stays on its one
        // thread, where an `Rc` would do; native needs the `Arc`.
        #[cfg_attr(target_arch = "wasm32", expect(clippy::arc_with_non_send_sync))]
        let pool = Arc::new(pool);
        Self { pool }
    }

    /// The number of worker threads, 0 when inline. Before the first job it is
    /// the number that job will try to start.
    ///
    /// On the web it is the workers that take jobs: those ready, so 0 before
    /// and just after the first portable job, and 0 while they are off.
    pub fn threads(&self) -> usize {
        self.pool.threads()
    }

    /// Runs the oldest queued job on this thread. `false` if none is queued, or
    /// if the pool has threads, which run the jobs themselves.
    ///
    /// On the web, while workers take jobs, it is the oldest closure: the
    /// portable jobs are theirs.
    pub fn run_one(&self) -> bool {
        self.pool.run_one()
    }

    /// Calls [`Jobs::run_one`] until `budget` is spent or it returns `false`.
    /// It runs at least one job if any is queued, and starts none once the
    /// budget is spent; the last one may end past it.
    ///
    /// On the web it first sends the queued portable jobs to the ready
    /// workers, as many as they take.
    pub fn run_pending(&self, budget: Duration) {
        #[cfg(target_arch = "wasm32")]
        if let Some(web) = self.pool.web() {
            web.send(self.pool.queue());
        }
        let start = Instant::now();
        while self.run_one() {
            if start.elapsed() >= budget {
                break;
            }
        }
    }

    /// On the web, whether the workers take jobs; they do until this says
    /// otherwise. Turned off, they are kept with their memory, what they were
    /// sent still arrives, and the jobs queued run on this thread. Nothing on
    /// native, nor in a pool of [`Jobs::inline`].
    #[cfg_attr(not(target_arch = "wasm32"), expect(unused_variables))]
    pub fn set_workers(&self, on: bool) {
        #[cfg(target_arch = "wasm32")]
        if let Some(web) = self.pool.web() {
            web.set_on(on);
        }
    }

    /// Shares `bytes` with the jobs of this pool, which read them with
    /// [`shared()`](crate::shared()) by the number of the [`Shared`] this
    /// returns: for what many jobs need, which would be dear to put in the
    /// bytes of each. They are forgotten when its last clone is dropped.
    ///
    /// On the web each worker is sent them once, before any job submitted after
    /// this call.
    pub fn share(&self, bytes: impl Into<Arc<[u8]>>) -> Shared {
        let shared = Shared::new(bytes.into());
        #[cfg(target_arch = "wasm32")]
        if let Some(web) = self.pool.web() {
            web.share(&shared);
        }
        shared
    }

    /// The time this thread spent receiving the workers' answers, and sending
    /// them more, since the last call. It is spent between frames, outside any
    /// timing of the caller's. Zero on native.
    pub fn take_message_time(&self) -> Duration {
        #[cfg(target_arch = "wasm32")]
        if let Some(web) = self.pool.web() {
            return web.take_message_time();
        }
        Duration::ZERO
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

/// The workers, at most `most`, for a machine with `processors` logical
/// processors.
pub(crate) fn worker_count(processors: usize, most: usize) -> usize {
    processors.saturating_sub(SPARE_PROCESSORS).clamp(1, most)
}

/// What the handles share. The workers hold only [`Common`], so the last handle
/// to go drops this and stops them.
pub(crate) struct Pool {
    shared: Arc<Common>,
    workers: Mutex<Workers>,
    /// The Web Workers, of a pool made by [`Jobs::new`] on the web.
    #[cfg(target_arch = "wasm32")]
    web: Option<Web>,
}

/// What the handles and the workers share.
#[derive(Default)]
struct Common {
    queue: Mutex<Queue>,
    /// Signalled when a job is queued and when the queue closes.
    wake: Condvar,
}

#[derive(Default)]
pub(crate) struct Queue {
    jobs: VecDeque<Entry>,
    /// Set when the pool is dropped: the workers leave.
    closed: bool,
}

#[cfg(target_arch = "wasm32")]
impl Queue {
    /// How many portable jobs are queued.
    pub(crate) fn portables(&self) -> usize {
        let portable = |entry: &&Entry| matches!(entry, Entry::Portable(_));
        self.jobs.iter().filter(portable).count()
    }

    /// Takes the `count` oldest portable jobs, or all if there are fewer,
    /// leaving the closures in their order.
    pub(crate) fn take_portables(&mut self, count: usize) -> Vec<Box<dyn Movable>> {
        let mut taken = Vec::with_capacity(count);
        let mut left = VecDeque::new();
        while taken.len() < count {
            match self.jobs.pop_front() {
                Some(Entry::Portable(job)) => taken.push(job),
                Some(closure) => left.push_back(closure),
                None => break,
            }
        }
        left.append(&mut self.jobs);
        self.jobs = left;
        taken
    }

    /// Puts jobs that a worker did not run back at the front, oldest first.
    pub(crate) fn put_back(
        &mut self,
        jobs: impl IntoIterator<Item = Box<dyn Movable>, IntoIter: DoubleEndedIterator>,
    ) {
        for job in jobs.into_iter().rev() {
            self.jobs.push_front(Entry::Portable(job));
        }
    }

    /// Takes the oldest closure.
    fn take_closure(&mut self) -> Option<Entry> {
        let closure = |entry: &Entry| matches!(entry, Entry::Closure(_));
        let index = self.jobs.iter().position(closure)?;
        self.jobs.remove(index)
    }
}

/// The threads of a pool. Inline is none, planned or started.
enum Workers {
    /// No job yet: how many threads the first one starts.
    Unstarted(usize),
    Started(Vec<JoinHandle<()>>),
}

impl Pool {
    fn with_threads(threads: usize) -> Self {
        Self {
            shared: Arc::new(Common::default()),
            workers: Mutex::new(Workers::Unstarted(threads)),
            #[cfg(target_arch = "wasm32")]
            web: None,
        }
    }

    pub(crate) fn push(&self, job: Job) {
        self.start(spawn_thread);
        lock(&self.shared.queue).jobs.push_back(Entry::Closure(job));
        self.shared.wake.notify_one();
    }

    /// Queues a job that can leave for a Web Worker, making the workers if it
    /// is the first. Only for a pool that [`Pool::web`] gives workers.
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn push_portable(self: &Arc<Self>, job: Box<dyn Movable>) {
        if let Some(web) = &self.web {
            web.start(self);
        }
        lock(&self.shared.queue)
            .jobs
            .push_back(Entry::Portable(job));
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn web(&self) -> Option<&Web> {
        self.web.as_ref()
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn queue(&self) -> &Mutex<Queue> {
        &self.shared.queue
    }

    pub(crate) fn run_one(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if self.threads() != 0 {
            return false;
        }
        // Taken in a statement of its own, so the job runs with the queue
        // unlocked.
        let entry = self.next_here();
        match entry {
            Some(entry) => {
                entry.run();
                true
            }
            None => false,
        }
    }

    /// The oldest queued job that is to run on this thread.
    fn next_here(&self) -> Option<Entry> {
        let mut queue = lock(&self.shared.queue);
        #[cfg(target_arch = "wasm32")]
        if self.web.as_ref().is_some_and(|web| web.taking() > 0) {
            return queue.take_closure();
        }
        queue.jobs.pop_front()
    }

    /// Runs a job for [`JobGroup::wait_next`], which cannot wait for a
    /// worker's message: on the web, first those sent, oldest first, then those
    /// queued, workers or not. Elsewhere [`Pool::run_one`].
    pub(crate) fn run_one_for_wait(&self) -> bool {
        #[cfg(target_arch = "wasm32")]
        if let Some(web) = &self.web {
            if let Some(job) = web.take_oldest_sent() {
                job.run();
                return true;
            }
            let entry = lock(&self.shared.queue).jobs.pop_front();
            return entry.map(Entry::run).is_some();
        }
        self.run_one()
    }

    fn threads(&self) -> usize {
        #[cfg(target_arch = "wasm32")]
        if let Some(web) = &self.web {
            return web.taking();
        }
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
fn work(shared: &Common) {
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
        job.run();
    }
}

/// Locks `mutex`. No job runs under a lock of this crate, so a poisoned one
/// still holds consistent data.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_worker_count_leaves_two_processors_and_stays_from_one_to_eight() {
        for (processors, expected) in [(1, 1), (2, 1), (3, 1), (4, 2), (10, 8), (64, 8)] {
            assert_eq!(
                worker_count(processors, MAX_THREADS),
                expected,
                "{processors}"
            );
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
