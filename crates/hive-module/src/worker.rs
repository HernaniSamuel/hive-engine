//! Modules inside a Web Worker of `hive-jobs` (ADR 0056), where a copy of the
//! program reaches none of the browser's functions but those a script answers.
//!
//! That script is `worker_modules.js` ([`WORKER_SCRIPT`]). It has the modules'
//! instances, by number, and this file calls its three functions: to make one,
//! to call an export of it and to drop it. Each does all that `web.rs` does on
//! the page, with the same checks in the same order, and answers with a number:
//! a result from 0 on, or a code of [`failure`] below it. Bytes and texts that
//! go with it were left before, by [`hive_module_leave`].
//!
//! When the module calls an import, the script comes back into this program
//! twice: [`hive_module_ask`] checks the ranges and says where the request goes,
//! and [`hive_module_answer`] runs the operation. Both reach the instance's
//! [`State`] by the address the script was given for it. Nothing here is
//! borrowed while the module runs.
//!
//! An exception that goes through those two, such as a stack overflow, leaves
//! the state borrowed, as on the page. The script sees it, as it does not get to
//! the end of the import: it never uses the address again, and answers the call
//! with [`CUT`], after which the state is made again ([`Held::remake`]).

use std::cell::{Cell, RefCell};
use std::ptr;
use std::rc::Rc;

use wasm_bindgen::prelude::wasm_bindgen;

use crate::web::{Held, OVERFLOW, State};
use crate::{Imports, ModuleError};

/// What a pool of Web Workers must run in each of them for
/// [`Module::for_worker`](crate::Module::for_worker) to work there: a script
/// that calls `answerImports` with functions by the name of an import, and
/// `program` for the exports of the worker's copy of the program, as
/// `Jobs::with_worker_script` of `hive-jobs` gives them. Empty on native.
pub const WORKER_SCRIPT: &str = include_str!("worker_modules.js");

// Only a worker answers these. Each name starts with that of the crate, since a
// script answers every import of a name, whosever it is.
#[wasm_bindgen]
extern "C" {
    /// An instance of the module in the bytes at `wasm`, whose imports are
    /// answered over `state`: its number, or a code of [`failure`]. The names it
    /// may ask for are `count` pairs of an address and a length at `names`.
    fn hive_module_new(
        state: *const Handle,
        wasm: *const u8,
        wasm_len: usize,
        names: *const [u32; 2],
        count: usize,
    ) -> f64;

    /// Calls the export `name` of an instance. With one parameter, the request
    /// goes through the module's buffer and the reply is left; with none, what it
    /// returns is the number it gave. Or a code of [`failure`].
    fn hive_module_call(
        instance: u32,
        name: *const u8,
        name_len: usize,
        request: *const u8,
        request_len: usize,
        parameters: u32,
    ) -> f64;

    fn hive_module_drop(instance: u32);
}

/// What the script answers with when an exception went through the program in an
/// import.
const CUT: f64 = -7.0;

/// The error of the code `code` of `worker_modules.js`, with the texts it left.
///
/// # Panics
///
/// If the script has no such code.
fn failure(code: f64, texts: &[Vec<u8>]) -> ModuleError {
    let text = |index: usize| {
        let bytes = texts.get(index).map_or(&[][..], Vec::as_slice);
        String::from_utf8_lossy(bytes).into_owned()
    };
    match code {
        -1.0 => ModuleError::Invalid(text(0)),
        -2.0 => ModuleError::MissingImport {
            module: text(0),
            name: text(1),
        },
        -3.0 => ModuleError::Link(text(0)),
        -4.0 => ModuleError::MissingExport(text(0)),
        -5.0 => ModuleError::Trap(text(0)),
        -6.0 => ModuleError::OutOfBounds,
        _ => unreachable!("the script has no code {code}"),
    }
}

/// The state of an instance as the script reaches it, whatever its imports are.
type Handle = Rc<dyn Answer>;

/// The two halves of an import ([`State::ask`], [`State::answer`]), by address.
trait Answer {
    /// Where the request goes; null if the module is at fault.
    fn ask(
        &self,
        index: usize,
        size: Option<usize>,
        request: (u32, u32),
        reply: (u32, u32),
    ) -> *mut u8;

    /// The address and the length of the reply, or `None` if the module is at
    /// fault.
    fn answer(&self, index: usize, capacity: u32) -> Option<(*const u8, usize)>;
}

// The script calls nothing of a state that is borrowed: a call of an import that
// did not end is the last.
impl<I: Imports> Answer for RefCell<State<I>> {
    fn ask(
        &self,
        index: usize,
        size: Option<usize>,
        request: (u32, u32),
        reply: (u32, u32),
    ) -> *mut u8 {
        self.borrow_mut()
            .ask(index, size, request, reply)
            .map_or(ptr::null_mut(), <[u8]>::as_mut_ptr)
    }

    fn answer(&self, index: usize, capacity: u32) -> Option<(*const u8, usize)> {
        let mut state = self.borrow_mut();
        let reply = state.answer(index, capacity)?;
        Some((reply.as_ptr(), reply.len()))
    }
}

/// A handle whose address the script has, until this is dropped.
///
/// It keeps what [`Box::into_raw`] gave and no `Box`: under Stacked Borrows,
/// moving a `Box` ends every pointer taken from it, and the instance moves.
struct Lent(*mut Handle);

impl Lent {
    fn new(handle: Handle) -> Self {
        Self(Box::into_raw(Box::new(handle)))
    }
}

impl Drop for Lent {
    fn drop(&mut self) {
        // SAFETY: the address is of `Box::into_raw` in `new`, and only this frees
        // it, once. The script uses it only while the instance runs or starts,
        // and never again after an import was cut: a `Lent` is dropped after the
        // call that was cut, or with the instance.
        drop(unsafe { Box::from_raw(self.0) });
    }
}

/// An instance that the worker's script has.
pub(crate) struct WorkerInstance {
    number: u32,
    /// `None` once the script may no longer use it.
    handle: Option<Lent>,
}

impl WorkerInstance {
    /// [`Instance::new`](crate::Instance::new) of the module in `wasm`, whose
    /// imports `names` are answered by `held`.
    pub(crate) fn new<I: Imports>(
        wasm: &[u8],
        names: &[&str],
        held: &mut Held<I>,
    ) -> Result<Self, ModuleError> {
        let handle = Lent::new(held.handle());
        let list: Vec<[u32; 2]> = names
            .iter()
            .map(|name| [name.as_ptr() as usize as u32, name.len() as u32])
            .collect();
        let returned = hive_module_new(
            handle.0,
            wasm.as_ptr(),
            wasm.len(),
            list.as_ptr(),
            list.len(),
        );
        let texts = LEFT.take();
        if returned == CUT {
            return Err(ModuleError::Link(OVERFLOW.to_owned()));
        }
        let started = if returned < 0.0 {
            Err(failure(returned, &texts))
        } else {
            Ok(Self {
                number: returned as u32,
                handle: Some(handle),
            })
        };
        // Before what the script says: the start function may have caught it.
        match held.take_fault() {
            Some(fault) => Err(fault),
            None => started,
        }
    }

    /// [`Instance::call`](crate::Instance::call).
    pub(crate) fn call<I: Imports>(
        &mut self,
        held: &mut Held<I>,
        export: &str,
        request: &[u8],
        reply: &mut Vec<u8>,
    ) -> Result<(), ModuleError> {
        let (_, left) = self.run(held, export, request, 1)?;
        *reply = left.into_iter().next().unwrap_or_default();
        Ok(())
    }

    /// [`Instance::number`](crate::Instance::number).
    pub(crate) fn number<I: Imports>(
        &mut self,
        held: &mut Held<I>,
        export: &str,
    ) -> Result<u32, ModuleError> {
        self.run(held, export, &[], 0).map(|(number, _)| number)
    }

    /// Calls an export of `parameters` parameters, and gives the number the
    /// script answered with and what it left.
    fn run<I: Imports>(
        &mut self,
        held: &mut Held<I>,
        export: &str,
        request: &[u8],
        parameters: u32,
    ) -> Result<(u32, Vec<Vec<u8>>), ModuleError> {
        let returned = hive_module_call(
            self.number,
            export.as_ptr(),
            export.len(),
            request.as_ptr(),
            request.len(),
            parameters,
        );
        let left = LEFT.take();
        let cut = returned == CUT;
        if cut {
            // The script's own goes first, so that the state has one handle.
            self.handle = None;
            held.remake();
        }
        // Before what the module did: it may have caught the exception.
        if let Some(fault) = held.take_fault() {
            return Err(fault);
        }
        if cut {
            return Err(ModuleError::Trap(OVERFLOW.to_owned()));
        }
        if returned < 0.0 {
            return Err(failure(returned, &left));
        }
        Ok((returned as u32, left))
    }
}

impl Drop for WorkerInstance {
    fn drop(&mut self) {
        hive_module_drop(self.number);
    }
}

// The exports `worker_modules.js` calls.

thread_local! {
    /// What the script left as the last call ended: a reply or the texts of an
    /// error. The calls of instances that run inside an import took theirs
    /// before.
    ///
    /// Not a `RefCell`: a stack overflow in [`hive_module_leave`], for an instance
    /// inside an import, would leave it borrowed for the instance around it, which
    /// goes on.
    static LEFT: Cell<Vec<Vec<u8>>> = const { Cell::new(Vec::new()) };
    /// Where the reply of the last import is, until the next one. The script asks
    /// for it at once, so those of instances inside were read before.
    static REPLY: Cell<*const u8> = const { Cell::new(ptr::null()) };
}

/// Where the script writes `len` bytes that go with its answer.
#[unsafe(no_mangle)]
extern "C" fn hive_module_leave(len: usize) -> *mut u8 {
    let mut bytes = vec![0; len];
    let address = bytes.as_mut_ptr();
    // Moving the vector does not move its bytes.
    let mut left = LEFT.take();
    left.push(bytes);
    LEFT.set(left);
    address
}

/// The first half of the import `index` of an instance, called with these
/// ranges: where its request goes, or null if the module is at fault. `size` is
/// that of the module's memory, or negative while the module starts.
///
/// # Safety
///
/// `state` must be the address given to [`hive_module_new`], and the instance
/// one that is running and whose imports all ended.
#[unsafe(no_mangle)]
unsafe extern "C" fn hive_module_ask(
    state: *const Handle,
    index: usize,
    size: f64,
    request: u32,
    request_len: u32,
    reply: u32,
    capacity: u32,
) -> *mut u8 {
    // A memory of 4 GiB, whose size is no `usize` here, is taken for a byte less.
    let size = (size >= 0.0).then_some(size as usize);
    // SAFETY: by the caller's duty, which only the script has: the handle lives
    // as long as the `WorkerInstance`, which a call of the instance borrows, or
    // in `WorkerInstance::new`, which waits for the start.
    let state = unsafe { &*state };
    state.ask(index, size, (request, request_len), (reply, capacity))
}

/// The second half, once the request is there: the length of the reply, which
/// [`hive_module_reply`] points to, or -1 if the module is at fault.
///
/// # Safety
///
/// As [`hive_module_ask`], which must have given this import an address.
#[unsafe(no_mangle)]
unsafe extern "C" fn hive_module_answer(state: *const Handle, index: usize, capacity: u32) -> f64 {
    // SAFETY: as in `hive_module_ask`.
    let state = unsafe { &*state };
    match state.answer(index, capacity) {
        Some((address, len)) => {
            REPLY.set(address);
            len as f64
        }
        None => -1.0,
    }
}

/// Where the reply of the last [`hive_module_answer`] is.
#[unsafe(no_mangle)]
extern "C" fn hive_module_reply() -> *const u8 {
    REPLY.get()
}
