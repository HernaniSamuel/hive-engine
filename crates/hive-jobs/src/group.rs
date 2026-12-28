//! A system's own view of the pool: what it submitted and the results.

use std::any::Any;
use std::panic::{self, AssertUnwindSafe};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use web_time::Instant;

use crate::pool::Pool;
use crate::portable::PortableJob;

/// What a job sends back: its result, or what it panicked with.
type Outcome<T> = Result<Finished<T>, Box<dyn Any + Send>>;

/// The result of one job.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Finished<T> {
    /// What the job returned.
    pub value: T,
    /// How long the job ran, without the time it waited in the queue.
    pub time: Duration,
}

/// The jobs one system submits to a pool, and their results.
///
/// Results arrive in the order the jobs finish, which on threads is not the
/// order of submission. Made by [`Jobs::group`](crate::Jobs::group).
///
/// Dropping a group that is not the pool's last handle does not remove its
/// queued jobs: they still run, and their results are thrown away.
pub struct JobGroup<T> {
    pool: Arc<Pool>,
    // The group keeps a sender of its own, so the channel never disconnects.
    sender: Sender<Outcome<T>>,
    receiver: Receiver<Outcome<T>>,
    in_flight: usize,
}

impl<T: Send + 'static> JobGroup<T> {
    pub(crate) fn new(pool: Arc<Pool>) -> Self {
        let (sender, receiver) = mpsc::channel();
        Self {
            pool,
            sender,
            receiver,
            in_flight: 0,
        }
    }

    /// Puts `job` at the back of the pool's queue.
    pub fn submit(&mut self, job: impl FnOnce() -> T + Send + 'static) {
        let sender = self.sender.clone();
        self.in_flight += 1;
        self.pool.push(Box::new(move || {
            let start = Instant::now();
            // Unwind safety: the job owns its input or shares it immutably, and
            // the panic is not swallowed but resumed by whoever takes it.
            let outcome = panic::catch_unwind(AssertUnwindSafe(job)).map(|value| Finished {
                value,
                time: start.elapsed(),
            });
            // Fails only if the group is gone, and then nobody wants it.
            let _ = sender.send(outcome);
        }));
    }

    /// Puts `job` at the back of the pool's queue, as [`JobGroup::submit`]
    /// does a closure. `finish` turns its output into the group's result and
    /// adds what need not travel with the job; it runs once, after the job.
    ///
    /// Every job runs in this program, so no byte of it is made. `finish` runs
    /// with the job, its time is part of [`Finished::time`], and a panic in
    /// either reaches whoever takes the result.
    pub fn submit_portable<J: PortableJob>(
        &mut self,
        job: J,
        finish: impl FnOnce(J::Output) -> T + Send + 'static,
    ) {
        self.submit(move || finish(job.run()));
    }

    /// How many jobs were submitted and their results not yet taken.
    pub fn in_flight(&self) -> usize {
        self.in_flight
    }

    /// The next finished result, or `None` if none is ready. Never blocks and
    /// never runs a job.
    ///
    /// # Panics
    ///
    /// Resumes the panic of a job that panicked, which then counts as taken.
    pub fn try_next(&mut self) -> Option<Finished<T>> {
        let outcome = self.receiver.try_recv().ok()?;
        Some(self.take(outcome))
    }

    /// The next result, waiting for it. An inline pool runs its queued jobs,
    /// oldest first and other groups' included, until one of this group's is
    /// done. `None` if nothing is in flight.
    ///
    /// # Panics
    ///
    /// Resumes the panic of a job that panicked, which then counts as taken.
    pub fn wait_next(&mut self) -> Option<Finished<T>> {
        if self.in_flight == 0 {
            return None;
        }
        loop {
            if let Some(finished) = self.try_next() {
                return Some(finished);
            }
            if !self.pool.run_one() {
                break;
            }
        }
        // A worker has the job, or another thread took it with `run_one`.
        let outcome = self.receiver.recv().ok()?;
        Some(self.take(outcome))
    }

    /// Counts `outcome` as taken and unpacks it.
    fn take(&mut self, outcome: Outcome<T>) -> Finished<T> {
        self.in_flight -= 1;
        outcome.unwrap_or_else(|payload| panic::resume_unwind(payload))
    }
}
