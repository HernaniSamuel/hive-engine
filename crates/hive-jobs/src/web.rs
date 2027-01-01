//! The web's workers (ADR 0043): Web Workers that each run a second instance
//! of this program, the jobs sent to them and not yet answered, and the five
//! exports that `worker.js`, their script, calls.
//!
//! The first portable job starts the workers. Each gets the compiled module and
//! answers `ready`; one that cannot be made, or that fails before or after, is
//! dropped, and its jobs return to the queue. A message is one buffer with the
//! bytes of up to [`MESSAGE_JOBS`] jobs, with each job's function and length;
//! the answer is one buffer with the outputs, in the order sent. The page keeps
//! every job it sent until its answer comes, so that it can run it itself
//! ([`Web::take_oldest_sent`]).
//!
//! The bytes of `Jobs::share` have a message of their own. Before the workers
//! are sent jobs, each ready one is brought up to the pool's list of them
//! ([`Member::share`]): it is sent those it has not, and told to forget those
//! whose last `Shared` is gone. Messages arrive in the order sent, so a job
//! finds all that was shared before it, and one sent before its bytes were
//! forgotten still finds them.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::mem;
use std::panic;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, Once, Weak};
use std::time::Duration;

use js_sys::{Array, Float64Array, Object, Reflect, Uint8Array, Uint32Array};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{Blob, BlobPropertyBag, ErrorEvent, MessageEvent, Url, Worker};
use web_time::Instant;

use crate::group::{Finished, Outcome};
use crate::pool::{Pool, Queue, lock, worker_count};
use crate::portable::PortableJob;
use crate::share::{self, Entry, Shared};

/// The workers' script, started from a `Blob`, as the microphone's is (ADR
/// 0029), so that there is no second file to serve.
const SCRIPT: &str = include_str!("worker.js");

/// The most workers a pool starts. With the page slowed 4 times, the prototype
/// of the M16 plan loaded the view in 1.8 s with 2, 1.5 s with 4 and 1.5 s with
/// 8, and each worker takes memory of its own.
const MAX_WORKERS: usize = 4;

/// The unanswered jobs a worker is filled up to, the prototype's.
const MESSAGE_JOBS: usize = 16;

/// A worker gets a message only while it has at most this many unanswered
/// jobs, so that messages are not a job or two each.
const SEND_BELOW: usize = 8;

/// A job's code as a worker runs it: the job's bytes in, the output's bytes
/// appended to the vector.
type Run = fn(&[u8], &mut Vec<u8>);

/// The [`Run`] of the jobs of type `J`. Its address is what a page sends.
fn run_encoded<J: PortableJob>(input: &[u8], output: &mut Vec<u8>) {
    let job = J::decode(input);
    J::encode_output(&job.run(), output);
}

/// A queued or sent portable job with what turns its output into the group's
/// result, whatever its types. Each of `run`, `finish` and `fail` sends that
/// result.
pub(crate) trait Movable: Send {
    /// The code a worker runs for this job.
    fn function(&self) -> Run;

    /// Appends the job's bytes to `out`.
    fn encode(&self, out: &mut Vec<u8>);

    /// Runs the job on this thread.
    fn run(self: Box<Self>);

    /// Finishes with the bytes of the output a worker made in `time`.
    fn finish(self: Box<Self>, output: &[u8], time: Duration);

    /// The job panicked in a worker, with `message`.
    fn fail(self: Box<Self>, message: String);
}

/// The [`Movable`] of one submitted job.
pub(crate) struct Travel<J, F, T> {
    pub(crate) job: J,
    pub(crate) finish: F,
    pub(crate) sender: Sender<Outcome<T>>,
}

impl<J, F, T> Movable for Travel<J, F, T>
where
    J: PortableJob,
    F: FnOnce(J::Output) -> T + Send + 'static,
    T: Send + 'static,
{
    fn function(&self) -> Run {
        run_encoded::<J>
    }

    fn encode(&self, out: &mut Vec<u8>) {
        self.job.encode(out);
    }

    // The sends fail only if the group is gone, and then nobody wants them.
    fn run(self: Box<Self>) {
        let start = Instant::now();
        let value = (self.finish)(self.job.run());
        let time = start.elapsed();
        let _ = self.sender.send(Ok(Finished { value, time }));
    }

    fn finish(self: Box<Self>, output: &[u8], time: Duration) {
        let value = (self.finish)(J::decode_output(output));
        let _ = self.sender.send(Ok(Finished { value, time }));
    }

    fn fail(self: Box<Self>, message: String) {
        let _ = self.sender.send(Err(Box::new(message)));
    }
}

/// The workers of a pool made by `Jobs::new`.
pub(crate) struct Web {
    // The page has one thread, and no borrow is held while a job or a `finish`
    // runs.
    crew: RefCell<Crew>,
}

struct Crew {
    started: bool,
    /// Off after `set_workers(false)`.
    on: bool,
    members: Vec<Member>,
    /// The number of the next job sent: the lowest unanswered is the oldest.
    next_number: u64,
    /// The time spent receiving answers since it was last taken.
    message_time: Duration,
    /// The script's `blob:` address, kept while the workers may load it.
    url: Option<String>,
    /// What the pool's owner adds to the workers' script.
    script: &'static str,
    /// The bytes shared with the workers' jobs; the dead ones are forgotten.
    shares: Vec<Weak<Entry>>,
}

impl Crew {
    /// Drops the worker at `index`; the jobs it has not answered return to the
    /// queue.
    fn dismiss(&mut self, index: usize, queue: &Mutex<Queue>) {
        let mut member = self.members.remove(index);
        lock(queue).put_back(member.sent.drain(..).filter_map(|sent| sent.job));
    }

    /// Brings every ready worker up to the bytes shared now, dropping one that
    /// cannot be sent them.
    fn share(&mut self, queue: &Mutex<Queue>) {
        self.shares.retain(|entry| entry.strong_count() > 0);
        let live: Vec<u32> = self
            .shares
            .iter()
            .filter_map(Weak::upgrade)
            .map(|entry| entry.number())
            .collect();
        let mut index = 0;
        while let Some(member) = self.members.get_mut(index) {
            if member.ready && member.share(&live).is_err() {
                self.dismiss(index, queue);
            } else {
                index += 1;
            }
        }
    }
}

impl Drop for Crew {
    fn drop(&mut self) {
        if let Some(url) = &self.url {
            // Nothing to do about an address that cannot be revoked.
            let _ = Url::revoke_object_url(url);
        }
    }
}

/// One worker. Dropping it terminates it.
struct Member {
    id: usize,
    worker: Worker,
    ready: bool,
    /// The jobs sent and not answered, in the order sent.
    sent: VecDeque<Sent>,
    /// The numbers of the shared bytes it was sent and not told to forget.
    shares: Vec<u32>,
    // Kept alive as long as the worker may call them.
    _on_message: Closure<dyn FnMut(MessageEvent)>,
    _on_error: Closure<dyn FnMut(ErrorEvent)>,
}

struct Sent {
    number: u64,
    /// `None` once the page ran it itself: the answer is then dropped.
    job: Option<Box<dyn Movable>>,
}

impl Drop for Member {
    fn drop(&mut self) {
        self.worker.set_onmessage(None);
        self.worker.set_onerror(None);
        self.worker.terminate();
    }
}

impl Member {
    /// A worker of the script at `url`, sent this program. Its callbacks hold
    /// the pool weakly, or the pool would never drop.
    ///
    /// # Errors
    ///
    /// What the browser threw: it has no `Worker`, or refuses this one.
    fn new(pool: &Weak<Pool>, url: &str, id: usize) -> Result<Self, JsValue> {
        let worker = Worker::new(url)?;
        let weak = Weak::clone(pool);
        let on_message = Closure::<dyn FnMut(MessageEvent)>::new(move |event: MessageEvent| {
            if let Some(pool) = weak.upgrade() {
                receive(&pool, id, &event.data());
            }
        });
        let weak = Weak::clone(pool);
        // A worker that is refused fires a plain event, not an `ErrorEvent`, so
        // nothing of it is read.
        let on_error = Closure::<dyn FnMut(ErrorEvent)>::new(move |event: ErrorEvent| {
            // Handled here: it is no error of the page's.
            event.prevent_default();
            if let Some(pool) = weak.upgrade() {
                lose(&pool, id);
            }
        });
        worker.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
        worker.set_onerror(Some(on_error.as_ref().unchecked_ref()));
        let member = Self {
            id,
            worker,
            ready: false,
            sent: VecDeque::new(),
            shares: Vec::new(),
            _on_message: on_message,
            _on_error: on_error,
        };
        member
            .worker
            .post_message(&object(&[("module", &wasm_bindgen::module())]))?;
        Ok(member)
    }

    /// Tells the worker to forget the shared bytes that are not in `live`, and
    /// sends it those of `live` that it has not.
    ///
    /// # Errors
    ///
    /// What the browser threw, refusing a message; the worker then cannot be
    /// told what it has.
    fn share(&mut self, live: &[u32]) -> Result<(), JsValue> {
        let (kept, forgotten): (Vec<u32>, Vec<u32>) = mem::take(&mut self.shares)
            .into_iter()
            .partition(|number| live.contains(number));
        self.shares = kept;
        for number in forgotten {
            self.worker.post_message(&object(&[
                ("share", &number.into()),
                ("bytes", &JsValue::NULL),
            ]))?;
        }
        for &number in live {
            if self.shares.contains(&number) {
                continue;
            }
            // A live number is in this program's table.
            let Some(bytes) = share::shared(number) else {
                continue;
            };
            let bytes = Uint8Array::from(&*bytes);
            self.worker
                .post_message(&object(&[("share", &number.into()), ("bytes", &bytes)]))?;
            self.shares.push(number);
        }
        Ok(())
    }

    /// Sends `jobs` as one message and keeps them until answered.
    ///
    /// # Errors
    ///
    /// The jobs, if the browser refuses the message.
    fn post(
        &mut self,
        next_number: &mut u64,
        jobs: Vec<Box<dyn Movable>>,
    ) -> Result<(), Vec<Box<dyn Movable>>> {
        let mut bytes = Vec::new();
        let mut functions = Vec::with_capacity(jobs.len());
        let mut lengths = Vec::with_capacity(jobs.len());
        for job in &jobs {
            let start = bytes.len();
            job.encode(&mut bytes);
            // A function's address is its place in the program's table, the
            // same in every instance of one program (ADR 0043).
            functions.push(job.function() as usize as u32);
            lengths.push((bytes.len() - start) as u32);
        }
        let bytes = Uint8Array::from(bytes.as_slice());
        let message = object(&[
            ("jobs", &bytes),
            ("functions", &Uint32Array::from(functions.as_slice())),
            ("lengths", &Uint32Array::from(lengths.as_slice())),
        ]);
        let transfer = Array::of1(&bytes.buffer());
        if self
            .worker
            .post_message_with_transfer(&message, &transfer)
            .is_err()
        {
            return Err(jobs);
        }
        for job in jobs {
            self.sent.push_back(Sent {
                number: *next_number,
                job: Some(job),
            });
            *next_number += 1;
        }
        Ok(())
    }
}

/// A JavaScript object with these properties.
fn object(properties: &[(&str, &JsValue)]) -> Object {
    let object = Object::new();
    for (key, value) in properties {
        // Setting a property of a new plain object cannot fail.
        let _ = Reflect::set(&object, &JsValue::from_str(key), value);
    }
    object
}

/// The property `key` of `value`, or `undefined` where there is none.
fn property(value: &JsValue, key: &str) -> JsValue {
    Reflect::get(value, &JsValue::from_str(key)).unwrap_or(JsValue::UNDEFINED)
}

/// The logical processors the browser tells, 1 if it tells none. Read from the
/// global object, which a page and Node both have, unlike `window`.
fn processors() -> usize {
    property(
        &property(&js_sys::global(), "navigator"),
        "hardwareConcurrency",
    )
    .as_f64()
    .map_or(1, |processors| processors as usize)
}

/// The `blob:` address of the workers' script, with what the pool's owner adds
/// to it in a function of its own, so that the two share no names but those
/// `worker.js` offers.
fn script_url(added: &str) -> Result<String, JsValue> {
    let kind = BlobPropertyBag::new();
    kind.set_type("text/javascript");
    let script = format!("{SCRIPT}\n(() => {{\n{added}\n}})();\n");
    let blob = Blob::new_with_str_sequence_and_options(&Array::of1(&script.into()), &kind)?;
    Url::create_object_url_with_blob(&blob)
}

impl Web {
    pub(crate) fn new(script: &'static str) -> Self {
        Self {
            crew: RefCell::new(Crew {
                started: false,
                on: true,
                members: Vec::new(),
                next_number: 0,
                message_time: Duration::ZERO,
                url: None,
                script,
                shares: Vec::new(),
            }),
        }
    }

    /// Makes the workers, the first time it is called: the logical processors
    /// less 2, between 1 and [`MAX_WORKERS`]. Those that cannot be made are
    /// left out.
    pub(crate) fn start(&self, pool: &Arc<Pool>) {
        let mut crew = self.crew.borrow_mut();
        if mem::replace(&mut crew.started, true) {
            return;
        }
        let Ok(url) = script_url(crew.script) else {
            return;
        };
        let pool = Arc::downgrade(pool);
        crew.members = (0..worker_count(processors(), MAX_WORKERS))
            .filter_map(|id| Member::new(&pool, &url, id).ok())
            .collect();
        crew.url = Some(url);
    }

    /// The workers taking jobs: those ready, none while they are off.
    pub(crate) fn taking(&self) -> usize {
        let crew = self.crew.borrow();
        if crew.on {
            crew.members.iter().filter(|member| member.ready).count()
        } else {
            0
        }
    }

    pub(crate) fn set_on(&self, on: bool) {
        self.crew.borrow_mut().on = on;
    }

    /// Has the workers sent the bytes of `shared` before the next jobs.
    pub(crate) fn share(&self, shared: &Shared) {
        let entry = Arc::downgrade(shared.entry());
        self.crew.borrow_mut().shares.push(entry);
    }

    pub(crate) fn take_message_time(&self) -> Duration {
        mem::take(&mut self.crew.borrow_mut().message_time)
    }

    /// The oldest job that was sent and is not done, whose answer will then be
    /// dropped.
    pub(crate) fn take_oldest_sent(&self) -> Option<Box<dyn Movable>> {
        let mut crew = self.crew.borrow_mut();
        crew.members
            .iter_mut()
            .flat_map(|member| member.sent.iter_mut())
            .filter(|sent| sent.job.is_some())
            .min_by_key(|sent| sent.number)
            .and_then(|sent| sent.job.take())
    }

    /// Sends queued portable jobs while a ready worker has room: to the one
    /// with the fewest unanswered, as many as bring it to [`MESSAGE_JOBS`] but
    /// no more than its share of the queue, so that few jobs spread out. The
    /// shared bytes go first, also to workers that are off, which forget as the
    /// others do.
    pub(crate) fn send(&self, queue: &Mutex<Queue>) {
        let crew = &mut *self.crew.borrow_mut();
        crew.share(queue);
        if !crew.on {
            return;
        }
        loop {
            let ready = crew.members.iter().filter(|member| member.ready).count();
            let Some(index) = (0..crew.members.len())
                .filter(|&index| crew.members[index].ready)
                .min_by_key(|&index| crew.members[index].sent.len())
            else {
                return;
            };
            let member = &mut crew.members[index];
            let unanswered = member.sent.len();
            if unanswered > SEND_BELOW {
                return;
            }
            let jobs = {
                let mut queue = lock(queue);
                let share = queue.portables().div_ceil(ready);
                queue.take_portables(share.min(MESSAGE_JOBS - unanswered))
            };
            if jobs.is_empty() {
                return;
            }
            if let Err(jobs) = member.post(&mut crew.next_number, jobs) {
                // These first: the older ones it had then go in front of them.
                lock(queue).put_back(jobs);
                crew.dismiss(index, queue);
            }
        }
    }
}

/// A message from the worker `id`: that it is ready, or the outputs of the
/// oldest jobs it was sent.
fn receive(pool: &Pool, id: usize, data: &JsValue) {
    let Some(web) = pool.web() else {
        return;
    };
    if data.as_string().is_some_and(|text| text == "ready") {
        let mut crew = web.crew.borrow_mut();
        if let Some(member) = crew.members.iter_mut().find(|member| member.id == id) {
            member.ready = true;
        }
        return;
    }
    let start = Instant::now();
    let outputs = Uint8Array::new(&property(data, "outputs")).to_vec();
    let lengths = Uint32Array::new(&property(data, "lengths")).to_vec();
    let times = Float64Array::new(&property(data, "times")).to_vec();
    let failure = property(data, "panic").as_string();

    let (answered, panicked) = {
        let mut crew = web.crew.borrow_mut();
        let Some(index) = crew.members.iter().position(|member| member.id == id) else {
            return;
        };
        let sent = &mut crew.members[index].sent;
        let count = lengths.len().min(sent.len());
        let answered: Vec<_> = sent.drain(..count).map(|sent| sent.job).collect();
        let panicked = failure.and_then(|message| {
            // The panic stopped its instance: the job after the answered ones
            // is the one that panicked, and the rest have not run.
            let job = crew.members[index].sent.pop_front();
            crew.dismiss(index, pool.queue());
            let job = job.and_then(|sent| sent.job);
            job.map(|job| (job, message))
        });
        (answered, panicked)
    };

    // Outside the borrow: `finish` is code of the group's owner.
    let mut rest = outputs.as_slice();
    for ((job, length), milliseconds) in answered.into_iter().zip(lengths).zip(times) {
        let (output, after) = rest.split_at(length as usize);
        rest = after;
        if let Some(job) = job {
            let time = Duration::from_secs_f64(milliseconds.max(0.0) / 1000.0);
            job.finish(output, time);
        }
    }
    if let Some((job, message)) = panicked {
        job.fail(message);
    }
    web.send(pool.queue());
    web.crew.borrow_mut().message_time += start.elapsed();
}

/// The worker `id` reported an error: it is dropped, and what it was sent
/// returns to the queue.
fn lose(pool: &Pool, id: usize) {
    let Some(web) = pool.web() else {
        return;
    };
    let mut crew = web.crew.borrow_mut();
    let Some(index) = crew.members.iter().position(|member| member.id == id) else {
        return;
    };
    crew.dismiss(index, pool.queue());
}

// The exports `worker.js` calls, in a worker's instance of the program.

thread_local! {
    /// The bytes of the job to run, a buffer kept between jobs.
    static INPUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    /// The last job's output, or after a trap the panic's message; emptied as
    /// the next job starts, with its input.
    static OUTPUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// Where the script writes the `len` bytes of the next job.
#[unsafe(no_mangle)]
extern "C" fn hive_job_input(len: usize) -> *mut u8 {
    // Here too, not only as the job runs: a buffer that cannot grow traps with
    // no message, and the script would send the output before it as one.
    OUTPUT.with_borrow_mut(Vec::clear);
    INPUT.with_borrow_mut(|input| {
        input.resize(len, 0);
        input.as_mut_ptr()
    })
}

/// Runs the job of `len` bytes written at [`hive_job_input`] with the code at
/// `function`, leaving its output for [`hive_job_output`].
///
/// # Safety
///
/// `function` must be the address of a [`Run`] in this program's table, as a
/// page running this same module sends it.
#[unsafe(no_mangle)]
unsafe extern "C" fn hive_job_run(function: usize, len: usize) {
    static HOOK: Once = Once::new();
    HOOK.call_once(|| {
        panic::set_hook(Box::new(|info| {
            OUTPUT.with_borrow_mut(|output| {
                output.clear();
                output.extend_from_slice(info.to_string().as_bytes());
            });
        }));
    });
    // Taken, not borrowed, so that the hook can write the message while the job
    // runs; a trap with no message then leaves it empty.
    let mut output = OUTPUT.take();
    output.clear();
    let input = INPUT.take();
    // SAFETY: only a page of this same module sends a number here (the caller's
    // duty), and it is `run_encoded::<J> as usize`, a `Run`.
    let run = unsafe { mem::transmute::<usize, Run>(function) };
    run(&input[..len], &mut output);
    INPUT.set(input);
    OUTPUT.set(output);
}

/// Keeps the `len` bytes written at [`hive_job_input`] as the shared bytes
/// `number`, or, if not `keep`, forgets those.
#[unsafe(no_mangle)]
extern "C" fn hive_job_share(number: u32, len: usize, keep: bool) {
    if keep {
        // Taken: the buffer of the jobs does not stay as large as these.
        let mut bytes = INPUT.take();
        bytes.truncate(len);
        share::insert(number, bytes.into());
    } else {
        share::remove(number);
    }
}

/// The start of the last output or panic message.
#[unsafe(no_mangle)]
extern "C" fn hive_job_output() -> *const u8 {
    OUTPUT.with_borrow(Vec::as_ptr)
}

/// The length of what [`hive_job_output`] points to.
#[unsafe(no_mangle)]
extern "C" fn hive_job_output_len() -> usize {
    OUTPUT.with_borrow(Vec::len)
}
