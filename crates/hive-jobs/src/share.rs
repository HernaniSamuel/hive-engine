//! Bytes that many jobs read, known to them by a number (ADR 0056).
//!
//! A program has one table of them, by number. On native the jobs read the
//! table they were put in. A Web Worker runs a program of its own: the page
//! sends it each of the pool's bytes once, before the jobs that may read them
//! (`web.rs`), and there they enter that program's table under the same number.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use crate::pool::lock;

/// The bytes shared and not forgotten, of every pool of the program.
static TABLE: Mutex<BTreeMap<u32, Arc<[u8]>>> = Mutex::new(BTreeMap::new());

/// Bytes that jobs read by their number, through [`shared()`]; made by
/// [`Jobs::share`](crate::Jobs::share).
///
/// Clones are the same bytes, and the last one to go forgets them. A job that
/// is data has only the number in its own bytes, so what submits it keeps a
/// clone until its result is taken. A clone in the job itself will do: the page
/// keeps every job it sent until it is answered.
#[derive(Clone, Debug)]
pub struct Shared(Arc<Entry>);

/// What takes the bytes out of [`TABLE`] when it is dropped.
#[derive(Debug)]
pub(crate) struct Entry {
    number: u32,
}

impl Shared {
    pub(crate) fn new(bytes: Arc<[u8]>) -> Self {
        // 32 bits, which JavaScript holds exactly: a program shares its bytes a
        // few times in each reload of a game, never four thousand million.
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        insert(number, bytes);
        Self(Arc::new(Entry { number }))
    }

    /// The number a job finds the bytes by. No other bytes have it while this
    /// program runs.
    pub fn number(&self) -> u32 {
        self.0.number
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn entry(&self) -> &Arc<Entry> {
        &self.0
    }
}

#[cfg(target_arch = "wasm32")]
impl Entry {
    pub(crate) fn number(&self) -> u32 {
        self.number
    }
}

impl Drop for Entry {
    fn drop(&mut self) {
        remove(self.number);
    }
}

/// The bytes of a [`Shared`] by its number, wherever a job runs. `None` once
/// they are forgotten.
///
/// On the web a worker is told that bytes are forgotten at the next
/// [`Jobs::run_pending`](crate::Jobs::run_pending) or answer of a worker, so
/// until then its jobs still find them.
pub fn shared(number: u32) -> Option<Arc<[u8]>> {
    lock(&TABLE).get(&number).cloned()
}

/// Puts bytes in the table: in a worker, those the page sent.
pub(crate) fn insert(number: u32, bytes: Arc<[u8]>) {
    lock(&TABLE).insert(number, bytes);
}

/// Takes bytes out of the table. Jobs that read them already keep them.
pub(crate) fn remove(number: u32) {
    lock(&TABLE).remove(&number);
}
