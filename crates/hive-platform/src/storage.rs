//! Where saves are stored: a directory per save on native, an `IndexedDB`
//! database per save on the web (ADRs 0030, 0032).
//!
//! [`Storage::open`] takes hold of one save and reads all its files,
//! [`Storage::write`] replaces some of them without waiting, and
//! [`Storage::poll`] and [`Storage::finish`] say how that went. The files are
//! names and bytes: what is in them is `hive-persistence`'s, which this crate
//! does not know.
//!
//! - **One holder.** A save is held by one window, tab or process at a time;
//!   another gets [`StorageError::InUse`]. The system, or the browser, releases
//!   it when the holder dies.
//! - **A batch**, one `write`, stops at its first failure. On native each file
//!   is written as `<name>.tmp` and synced, and only then are they renamed over
//!   the old ones, in the order given, so a file is always whole and the files
//!   after a failure are not replaced. On the web a batch is one transaction:
//!   whole or nothing.
//! - **What failed is kept** and goes before the next batch, which replaces the
//!   files both hold. One batch is written at a time, and `world.hive`, the
//!   player's state, is never written before a region it was saved with.
//!
//! On native the writing is done by one thread that the [`Storage`] owns, not by
//! jobs, which are to be pure and short (ADR 0020). On the web it is done by
//! tasks of the page's thread.

use std::fmt;
use std::sync::Arc;

/// A file to write: its name, and its content as parts to be joined in order.
type File = (String, Vec<Arc<[u8]>>);

/// The file of the game's state (ADR 0030), which is written after the regions
/// it was saved with, also when it waited for another try.
const STATE_FILE: &str = "world.hive";

/// The longest name of a game or of a save: far below the 255 bytes file
/// systems allow for one component, and short enough to type.
const MAX_NAME: usize = 64;

/// The names Windows gives to devices, which cannot name a directory there.
/// Checked on every platform, so that a name that works on one works on all.
const RESERVED: [&str; 24] = [
    "con", "prn", "aux", "nul", "com0", "com1", "com2", "com3", "com4", "com5", "com6", "com7",
    "com8", "com9", "lpt0", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// Which save: the game it belongs to and its own name, both checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveName {
    game: String,
    name: String,
}

impl SaveName {
    /// The save `name` of the game `game`.
    ///
    /// # Errors
    ///
    /// Each name is 1 to 64 of `a-z`, `0-9`, `-` and `_`, and not a name
    /// Windows reserves, such as `con` or `com1`: any other gives a
    /// [`SaveNameError`].
    pub fn new(game: &str, name: &str) -> Result<Self, SaveNameError> {
        Ok(Self {
            game: checked(game)?,
            name: checked(name)?,
        })
    }

    /// The game's name.
    pub fn game(&self) -> &str {
        &self.game
    }

    /// The save's own name.
    pub fn name(&self) -> &str {
        &self.name
    }
}

fn checked(name: &str) -> Result<String, SaveNameError> {
    let allowed = |byte: u8| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_');
    if (1..=MAX_NAME).contains(&name.len())
        && name.bytes().all(allowed)
        && !RESERVED.contains(&name)
    {
        Ok(name.to_owned())
    } else {
        Err(SaveNameError(name.to_owned()))
    }
}

/// A name that cannot be a game's or a save's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveNameError(String);

impl fmt::Display for SaveNameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "`{}` cannot name a save: use 1 to {MAX_NAME} of a-z, 0-9, - and _, \
             and no name Windows reserves (con, nul, com1, ...)",
            self.0
        )
    }
}

impl std::error::Error for SaveNameError {}

/// Why a save cannot be stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StorageError {
    /// Another window, tab or process holds the save.
    InUse,
    /// There is nowhere to store it: no data directory, or one that cannot be
    /// made; a browser without `IndexedDB` or Web Locks, or one refusing them.
    Unavailable(String),
    /// The save's directory or database is there, and something failed.
    Failed(String),
}

impl fmt::Display for StorageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InUse => f.write_str("the save is open in another window or tab"),
            Self::Unavailable(reason) => write!(f, "saves cannot be stored here: {reason}"),
            Self::Failed(reason) => write!(f, "the storage of the save failed: {reason}"),
        }
    }
}

impl std::error::Error for StorageError {}

/// An open save, held until this is dropped.
///
/// Dropping it on native waits for the batches already written and then
/// releases the save; on the web they go on by themselves, and the save is
/// released after the last one. Neither tries again what failed: that is
/// [`Storage::finish`].
pub struct Storage(imp::Storage);

impl Storage {
    /// Takes hold of the save `name`, making it if it is new, and reads its
    /// files, each as its name and content. Files whose name does not end in
    /// `.hive` are left alone and not given.
    ///
    /// On native the work is done before the first poll returns, so a caller
    /// that may block can simply wait for it. On the web it waits up to 2 s for
    /// the save to be free.
    ///
    /// # Errors
    ///
    /// [`StorageError::InUse`] when another holds the save,
    /// [`StorageError::Unavailable`] when there is nowhere to keep it, and
    /// [`StorageError::Failed`] when it is there and cannot be read.
    // Only the web's opening has something to await.
    #[cfg_attr(not(target_arch = "wasm32"), allow(clippy::unused_async))]
    pub async fn open(name: &SaveName) -> Result<(Self, Vec<(String, Vec<u8>)>), StorageError> {
        #[cfg(not(target_arch = "wasm32"))]
        let (storage, files) = imp::Storage::open(name)?;
        #[cfg(target_arch = "wasm32")]
        let (storage, files) = imp::Storage::open(name).await?;
        Ok((Self(storage), files))
    }

    /// Replaces the files given, each by its parts joined, in the order given,
    /// after what an earlier call could not store. It returns at once: the
    /// result comes from [`Storage::poll`]. With no files it only tries again
    /// what is kept.
    ///
    /// Names are plain file names ending in `.hive`; others would not be read
    /// back.
    pub fn write(&self, files: Vec<(String, Vec<Arc<[u8]>>)>) {
        self.0.write(files);
    }

    /// The result of the earliest [`Storage::write`] not yet asked about, or
    /// `None` while there is none finished. Each call to `write` gives one.
    pub fn poll(&self) -> Option<Result<(), StorageError>> {
        self.0.poll()
    }

    /// Ends the use of the save: tries once more what is still kept, and
    /// releases the save.
    ///
    /// Native: waits, and returns the results of the writes not yet polled,
    /// followed by that of the extra try, if there was anything to try. Web:
    /// the page cannot wait, so it returns the results already there; what is
    /// left runs on for as long as the page lives.
    pub fn finish(self) -> Vec<Result<(), StorageError>> {
        self.0.finish()
    }
}

/// What the writer is asked to do, in order.
enum Message {
    /// A batch of `write`.
    Write(Vec<File>),
    /// The last try of [`Storage::finish`].
    Finish,
}

/// The files the writer stores next for `message`, taking those in `kept`, or
/// `None` when there is nothing to do and no result to give.
fn batch(kept: &mut Vec<File>, message: Message) -> Option<Vec<File>> {
    match message {
        Message::Write(newer) => Some(merge(std::mem::take(kept), newer)),
        Message::Finish => (!kept.is_empty()).then(|| std::mem::take(kept)),
    }
}

/// The files of a failed batch (`kept`) followed by those of the next one. A
/// file in both is written once, the newer, in its place in the newer batch.
///
/// A kept [`STATE_FILE`] that the newer batch does not replace goes to the end:
/// left in place it would be written before newer regions, and the player's
/// state must not overtake the regions it was saved with.
fn merge(mut kept: Vec<File>, newer: Vec<File>) -> Vec<File> {
    if kept.is_empty() {
        return newer;
    }
    let replaced: std::collections::HashSet<&str> =
        newer.iter().map(|(name, _)| name.as_str()).collect();
    kept.retain(|(name, _)| !replaced.contains(name.as_str()));
    let state = kept
        .iter()
        .position(|(name, _)| name == STATE_FILE)
        .map(|at| kept.remove(at));
    kept.extend(newer);
    kept.extend(state);
    kept
}

/// Whether a stored name is one of a save's files. The case counts: a save
/// writes `.hive` only.
#[allow(clippy::case_sensitive_file_extension_comparisons)]
fn is_save_file(name: &str) -> bool {
    name.ends_with(".hive")
}

/// The error of a database that could not be opened, by the `name` of the
/// browser's `DOMException`. `VersionError` (a newer version of it exists) and
/// `UnknownError` (the disk or the data failed) say the database is there; the
/// rest, that this browser or page does not give one.
#[cfg(any(target_arch = "wasm32", test))]
fn open_error(name: &str, message: &str) -> StorageError {
    let reason = format!("IndexedDB: {name}: {message}");
    match name {
        "VersionError" | "UnknownError" => StorageError::Failed(reason),
        _ => StorageError::Unavailable(reason),
    }
}

/// The error of a Web Lock that was not granted, by the `name` of the
/// `DOMException`. The wait ends with the signal's reason, a `TimeoutError`
/// (`AbortError` in browsers that do not pass the reason on): only another
/// holder makes it end. The rest say the browser refuses locks.
#[cfg(any(target_arch = "wasm32", test))]
fn lock_error(name: &str, message: &str) -> StorageError {
    match name {
        "TimeoutError" | "AbortError" => StorageError::InUse,
        _ => StorageError::Unavailable(format!("Web Locks: {name}: {message}")),
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod imp {
    //! A directory per save, a lock file in it and a thread that writes.

    use std::cell::Cell;
    use std::ffi::OsString;
    use std::fs::{self, TryLockError};
    use std::io::{self, Write};
    use std::path::{Path, PathBuf};
    use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
    use std::thread::{self, JoinHandle};

    use super::{File, Message, SaveName, StorageError, batch, is_save_file};

    /// The file whose lock says the save is held. It does not end in `.hive`,
    /// so it is never read as part of the save.
    const LOCK_FILE: &str = ".lock";

    /// The files of a save as read.
    type Files = Vec<(String, Vec<u8>)>;

    pub(super) struct Storage {
        /// `None` once the thread was told to end.
        sender: Option<Sender<Message>>,
        results: Receiver<Result<(), StorageError>>,
        /// Writes whose result was not taken.
        unanswered: Cell<usize>,
        thread: Option<JoinHandle<()>>,
    }

    impl Storage {
        pub(super) fn open(name: &SaveName) -> Result<(Self, Files), StorageError> {
            let root = save_root(System::CURRENT, |variable| std::env::var_os(variable))
                .ok_or_else(|| {
                    StorageError::Unavailable("no variable names a data directory".into())
                })?;
            Self::open_at(&root.join(name.game()).join(name.name()))
        }

        /// Opens the save that lives in `directory`.
        pub(super) fn open_at(directory: &Path) -> Result<(Self, Files), StorageError> {
            fs::create_dir_all(directory).map_err(|error| {
                StorageError::Unavailable(format!("cannot make {}: {error}", directory.display()))
            })?;
            let lock = lock(directory)?;
            // Read after locking: another holder's `.tmp` files are not ours to
            // remove.
            let files = read(directory)?;

            let (sender, messages) = mpsc::channel();
            let (answers, results) = mpsc::channel();
            let directory = directory.to_owned();
            let thread = thread::Builder::new()
                .name("hive-storage".into())
                .spawn(move || work(&directory, lock, &messages, &answers))
                .map_err(|error| {
                    StorageError::Failed(format!("cannot start the storage thread: {error}"))
                })?;
            let storage = Self {
                sender: Some(sender),
                results,
                unanswered: Cell::new(0),
                thread: Some(thread),
            };
            Ok((storage, files))
        }

        pub(super) fn write(&self, files: Vec<File>) {
            self.unanswered.set(self.unanswered.get() + 1);
            if let Some(sender) = &self.sender {
                // Fails only if the thread is gone, which `poll` reports.
                let _ = sender.send(Message::Write(files));
            }
        }

        pub(super) fn poll(&self) -> Option<Result<(), StorageError>> {
            let result = match self.results.try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Disconnected) if self.unanswered.get() > 0 => Err(stopped()),
                Err(_) => return None,
            };
            self.unanswered.set(self.unanswered.get().saturating_sub(1));
            Some(result)
        }

        pub(super) fn finish(mut self) -> Vec<Result<(), StorageError>> {
            if let Some(sender) = &self.sender {
                let _ = sender.send(Message::Finish);
            }
            self.end();
            let mut results: Vec<_> = self.results.try_iter().collect();
            // Only a thread that died leaves writes without a result.
            while results.len() < self.unanswered.get() {
                results.push(Err(stopped()));
            }
            results
        }

        /// Waits for the thread to write what it was given and release the save.
        fn end(&mut self) {
            self.sender = None;
            if let Some(thread) = self.thread.take()
                && thread.join().is_err()
            {
                log::error!("the storage thread panicked");
            }
        }
    }

    impl Drop for Storage {
        fn drop(&mut self) {
            self.end();
            // What nobody polled; `finish` has taken its own.
            for error in self.results.try_iter().filter_map(Result::err) {
                log::error!("a save was not stored: {error}");
            }
        }
    }

    fn stopped() -> StorageError {
        StorageError::Failed("the storage thread stopped".into())
    }

    /// Writes the batches in order, holding `_lock` until the last one.
    fn work(
        directory: &Path,
        _lock: fs::File,
        messages: &Receiver<Message>,
        answers: &Sender<Result<(), StorageError>>,
    ) {
        let mut kept = Vec::new();
        for message in messages {
            let last = matches!(message, Message::Finish);
            if let Some(mut files) = batch(&mut kept, message) {
                let result = store(directory, &files).map_err(|(stored, error)| {
                    kept = files.split_off(stored);
                    error
                });
                // The receiver outlives this thread, which `end` joins.
                let _ = answers.send(result);
            }
            if last {
                break;
            }
        }
    }

    /// Stores a batch: every file as `<name>.tmp`, synced, then each renamed
    /// over the old one, in order.
    ///
    /// The error comes with how many of the files, from the first, are stored.
    fn store(directory: &Path, files: &[File]) -> Result<(), (usize, StorageError)> {
        let failed = |name: &str, error: io::Error| {
            StorageError::Failed(format!(
                "cannot write {}: {error}",
                directory.join(name).display()
            ))
        };
        let temporary = |name: &str| directory.join(format!("{name}.tmp"));
        for (name, parts) in files {
            write_synced(&temporary(name), parts).map_err(|error| (0, failed(name, error)))?;
        }
        for (stored, (name, _)) in files.iter().enumerate() {
            fs::rename(temporary(name), directory.join(name))
                .map_err(|error| (stored, failed(name, error)))?;
        }
        Ok(())
    }

    fn write_synced(path: &Path, parts: &[std::sync::Arc<[u8]>]) -> io::Result<()> {
        let mut file = fs::File::create(path)?;
        for part in parts {
            file.write_all(part)?;
        }
        file.sync_all()
    }

    fn lock(directory: &Path) -> Result<fs::File, StorageError> {
        let path = directory.join(LOCK_FILE);
        let failed = |error: io::Error| {
            StorageError::Failed(format!("cannot lock {}: {error}", path.display()))
        };
        let file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(failed)?;
        match file.try_lock() {
            Ok(()) => Ok(file),
            Err(TryLockError::WouldBlock) => Err(StorageError::InUse),
            Err(TryLockError::Error(error)) => Err(failed(error)),
        }
    }

    /// The save's files, after removing what an interrupted write left.
    fn read(directory: &Path) -> Result<Files, StorageError> {
        let failed = |path: &Path, error: io::Error| {
            StorageError::Failed(format!("cannot read {}: {error}", path.display()))
        };
        let mut files = Vec::new();
        for entry in fs::read_dir(directory).map_err(|error| failed(directory, error))? {
            let path = entry.map_err(|error| failed(directory, error))?.path();
            // A name that is not UTF-8 is none that a save wrote.
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if name.ends_with(".hive.tmp") {
                // Left there it does no harm: the next write replaces it.
                if let Err(error) = fs::remove_file(&path) {
                    log::warn!("cannot remove {}: {error}", path.display());
                }
            } else if is_save_file(name) {
                let content = fs::read(&path).map_err(|error| failed(&path, error))?;
                files.push((name.to_owned(), content));
            }
        }
        Ok(files)
    }

    /// The desktop systems, by where they keep a program's data.
    #[derive(Clone, Copy, Debug)]
    pub(super) enum System {
        Windows,
        MacOs,
        /// Linux and the other systems that follow the XDG directories.
        Xdg,
    }

    impl System {
        const CURRENT: Self = if cfg!(windows) {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::MacOs
        } else {
            Self::Xdg
        };
    }

    /// The directory that holds the games' saves, from the environment
    /// variables `variable` reads, or `None` if they name none.
    pub(super) fn save_root(
        system: System,
        variable: impl Fn(&str) -> Option<OsString>,
    ) -> Option<PathBuf> {
        // Empty is unset, and a relative path would depend on where the game
        // was started from (the XDG specification says to ignore one).
        let directory = |name: &str| {
            variable(name)
                .map(PathBuf::from)
                .filter(|path| path.has_root())
        };
        let data = match system {
            System::Windows => directory("APPDATA")?.join("HIVE"),
            System::MacOs => directory("HOME")?
                .join("Library")
                .join("Application Support")
                .join("HIVE"),
            System::Xdg => directory("XDG_DATA_HOME")
                .or_else(|| Some(directory("HOME")?.join(".local").join("share")))?
                .join("hive"),
        };
        Some(data.join("saves"))
    }
}

#[cfg(target_arch = "wasm32")]
mod imp {
    //! An `IndexedDB` database per save, held by a Web Lock, with a queue of
    //! batches written one transaction at a time.

    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;
    use std::rc::Rc;

    use js_sys::{Array, Function, Object, Promise, Reflect, Uint8Array};
    use wasm_bindgen::closure::Closure;
    use wasm_bindgen::prelude::wasm_bindgen;
    use wasm_bindgen::{JsCast, JsValue};
    use wasm_bindgen_futures::{JsFuture, spawn_local};
    use web_sys::{AbortSignal, DomException, IdbDatabase, IdbTransaction, IdbTransactionMode};

    use super::{
        File, Message, SaveName, StorageError, batch, is_save_file, lock_error, open_error,
    };

    /// The one object store of a save's database: file name to `Uint8Array`.
    const STORE: &str = "files";

    /// How long to wait for a save that is held: a page that reloads may
    /// still hold its lock for a moment.
    const LOCK_WAIT_MS: u32 = 2000;

    #[wasm_bindgen]
    extern "C" {
        /// `navigator.locks`. `web-sys` has it only as unstable, so its one
        /// function is declared here.
        type LockManager;

        #[wasm_bindgen(method, catch)]
        fn request(
            this: &LockManager,
            name: &str,
            options: &Object,
            callback: &Function,
        ) -> Result<Promise, JsValue>;
    }

    /// The files of a save as read.
    type Files = Vec<(String, Vec<u8>)>;

    /// A held Web Lock, released when dropped.
    struct Lock {
        /// Resolves the promise the lock is held by.
        release: Function,
    }

    impl Drop for Lock {
        fn drop(&mut self) {
            // Resolving a promise's own function does not throw.
            let _ = self.release.call0(&JsValue::NULL);
        }
    }

    /// What the `Storage` and the task that writes share: the save stays open
    /// until both are gone.
    struct Shared {
        database: IdbDatabase,
        queue: RefCell<VecDeque<Message>>,
        kept: RefCell<Vec<File>>,
        results: RefCell<VecDeque<Result<(), StorageError>>>,
        /// A task is writing the queue.
        writing: Cell<bool>,
        _lock: Lock,
    }

    impl Drop for Shared {
        fn drop(&mut self) {
            self.database.close();
        }
    }

    pub(super) struct Storage(Rc<Shared>);

    impl Storage {
        pub(super) async fn open(name: &SaveName) -> Result<(Self, Files), StorageError> {
            let name = format!("hive/{}/{}", name.game(), name.name());
            let lock = lock(&name).await?;
            let database = database(&name).await?;
            let shared = Rc::new(Shared {
                database,
                queue: RefCell::default(),
                kept: RefCell::default(),
                results: RefCell::default(),
                writing: Cell::new(false),
                _lock: lock,
            });
            // On failure `shared` drops, which closes and releases.
            let files = read(&shared.database).await?;
            Ok((Self(shared), files))
        }

        pub(super) fn write(&self, files: Vec<File>) {
            self.send(Message::Write(files));
        }

        pub(super) fn poll(&self) -> Option<Result<(), StorageError>> {
            self.0.results.borrow_mut().pop_front()
        }

        pub(super) fn finish(self) -> Vec<Result<(), StorageError>> {
            let results = self.0.results.borrow_mut().drain(..).collect();
            self.send(Message::Finish);
            results
        }

        /// Queues `message` and starts the task that writes, if none runs.
        fn send(&self, message: Message) {
            self.0.queue.borrow_mut().push_back(message);
            if !self.0.writing.replace(true) {
                spawn_local(work(Rc::clone(&self.0)));
            }
        }
    }

    /// Writes the queue, one transaction after the other has ended.
    async fn work(shared: Rc<Shared>) {
        loop {
            let Some(message) = shared.queue.borrow_mut().pop_front() else {
                break;
            };
            let Some(files) = batch(&mut shared.kept.borrow_mut(), message) else {
                continue;
            };
            let result = store(&shared.database, &files).await;
            if let Err(error) = &result {
                // A transaction is whole or nothing: all of it is kept.
                *shared.kept.borrow_mut() = files;
                // With the `Storage` gone nobody polls.
                if Rc::strong_count(&shared) == 1 {
                    log::error!("a save was not stored: {error}");
                }
            }
            shared.results.borrow_mut().push_back(result);
        }
        shared.writing.set(false);
    }

    /// Takes the Web Lock `name`, waiting [`LOCK_WAIT_MS`] for it.
    async fn lock(name: &str) -> Result<Lock, StorageError> {
        let no_locks = || {
            StorageError::Unavailable(
                "the browser has no Web Locks (the page must be served by https or from \
                 localhost)"
                    .into(),
            )
        };
        let navigator = web_sys::window().ok_or_else(no_locks)?.navigator();
        let locks = Reflect::get(&navigator, &JsValue::from_str("locks"))
            .ok()
            .filter(|locks| !locks.is_undefined() && !locks.is_null())
            .ok_or_else(no_locks)?
            .unchecked_into::<LockManager>();

        let options = Object::new();
        let signal = AbortSignal::timeout_with_u32(LOCK_WAIT_MS);
        Reflect::set(&options, &JsValue::from_str("signal"), &signal)
            .map_err(|error| StorageError::Unavailable(describe(&error)))?;

        // The lock is held until the promise the callback returns resolves.
        let mut release = None;
        let held = Promise::new(&mut |resolve, _| release = Some(resolve));
        let release = release.ok_or_else(no_locks)?;
        // Resolves when the lock is granted, rejects when the request fails.
        let granted = Promise::new(&mut |resolve, reject| {
            let held = held.clone();
            let callback = Closure::once_into_js(move |_lock: JsValue| -> Promise {
                let _ = resolve.call0(&JsValue::NULL);
                held
            });
            match locks.request(name, &options, callback.unchecked_ref()) {
                Ok(request) => spawn_local(async move {
                    if let Err(error) = JsFuture::from(request).await {
                        let _ = reject.call1(&JsValue::NULL, &error);
                    }
                }),
                Err(error) => {
                    let _ = reject.call1(&JsValue::NULL, &error);
                }
            }
        });
        match JsFuture::from(granted).await {
            Ok(_) => Ok(Lock { release }),
            Err(error) => Err(exception(&error).map_or_else(
                || StorageError::Unavailable(describe(&error)),
                |e| lock_error(&e.name(), &e.message()),
            )),
        }
    }

    /// Opens the database `name`, making it with its store if it is new.
    async fn database(name: &str) -> Result<IdbDatabase, StorageError> {
        let factory = web_sys::window()
            .and_then(|window| window.indexed_db().ok().flatten())
            .ok_or_else(|| StorageError::Unavailable("the browser has no IndexedDB".into()))?;
        let request = factory
            .open_with_u32(name, 1)
            .map_err(|error| StorageError::Unavailable(describe(&error)))?;
        let new = request.clone();
        let create = Closure::once_into_js(move |_event: JsValue| {
            let Ok(database) = new.result() else {
                return;
            };
            // Without the store every transaction fails, which is reported.
            if let Err(error) = database
                .unchecked_into::<IdbDatabase>()
                .create_object_store(STORE)
            {
                log::error!("cannot make the store of a save: {}", describe(&error));
            }
        });
        request.set_onupgradeneeded(Some(create.unchecked_ref()));
        let opened = Promise::new(&mut |resolve, reject| {
            request.set_onsuccess(Some(&resolve));
            request.set_onerror(Some(&reject));
        });
        if JsFuture::from(opened).await.is_err() {
            let (name, message) = request
                .error()
                .ok()
                .flatten()
                .map_or_else(Default::default, |e| (e.name(), e.message()));
            return Err(open_error(&name, &message));
        }
        request
            .result()
            .map(JsCast::unchecked_into)
            .map_err(|error| failed(&error))
    }

    /// Waits for `transaction` to complete. Call it before awaiting anything
    /// else, so that the event cannot be missed.
    async fn completed(transaction: &IdbTransaction) -> Result<(), StorageError> {
        let done = Promise::new(&mut |resolve, reject| {
            transaction.set_oncomplete(Some(&resolve));
            // A failed request aborts its transaction.
            transaction.set_onabort(Some(&reject));
        });
        JsFuture::from(done).await.map(drop).map_err(|_| {
            StorageError::Failed(transaction.error().map_or_else(
                || "IndexedDB: the transaction was aborted".into(),
                |e| format!("IndexedDB: {}: {}", e.name(), e.message()),
            ))
        })
    }

    async fn read(database: &IdbDatabase) -> Result<Files, StorageError> {
        let transaction = database
            .transaction_with_str_and_mode(STORE, IdbTransactionMode::Readonly)
            .map_err(|error| failed(&error))?;
        let store = transaction
            .object_store(STORE)
            .map_err(|error| failed(&error))?;
        // Both in one transaction, so they list the same entries in the same
        // order.
        let keys = store.get_all_keys().map_err(|error| failed(&error))?;
        let values = store.get_all().map_err(|error| failed(&error))?;
        completed(&transaction).await?;
        let keys: Array = keys
            .result()
            .map_err(|error| failed(&error))?
            .unchecked_into();
        let values: Array = values
            .result()
            .map_err(|error| failed(&error))?
            .unchecked_into();

        let mut files = Vec::new();
        for (key, value) in keys.iter().zip(values.iter()) {
            let Some(name) = key.as_string().filter(|name| is_save_file(name)) else {
                continue;
            };
            let content = value.dyn_into::<Uint8Array>().map_err(|_| {
                StorageError::Failed(format!("IndexedDB: {name} does not hold bytes"))
            })?;
            files.push((name, content.to_vec()));
        }
        Ok(files)
    }

    /// Puts a batch in one transaction.
    async fn store(database: &IdbDatabase, files: &[File]) -> Result<(), StorageError> {
        if files.is_empty() {
            return Ok(());
        }
        let transaction = database
            .transaction_with_str_and_mode(STORE, IdbTransactionMode::Readwrite)
            .map_err(|error| failed(&error))?;
        let store = transaction
            .object_store(STORE)
            .map_err(|error| failed(&error))?;
        for (name, parts) in files {
            let length = parts.iter().map(|part| part.len() as u32).sum();
            let content = Uint8Array::new_with_length(length);
            let mut start = 0;
            for part in parts {
                let end = start + part.len() as u32;
                content.subarray(start, end).copy_from(part);
                start = end;
            }
            if let Err(error) = store.put_with_key(&content, &JsValue::from_str(name)) {
                // Else the files already put would be committed by themselves.
                let _ = transaction.abort();
                return Err(failed(&error));
            }
        }
        completed(&transaction).await
    }

    fn exception(error: &JsValue) -> Option<&DomException> {
        error.dyn_ref()
    }

    fn describe(error: &JsValue) -> String {
        exception(error).map_or_else(
            || format!("{error:?}"),
            |e| format!("{}: {}", e.name(), e.message()),
        )
    }

    fn failed(error: &JsValue) -> StorageError {
        StorageError::Failed(format!("IndexedDB: {}", describe(error)))
    }
}

/// Every test here writes in a directory of its own under the system's
/// temporary one, never where the games keep their saves.
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use std::ffi::OsString;
    use std::fs;
    use std::path::PathBuf;
    use std::time::Duration;

    use super::imp::{System, save_root};
    use super::*;

    /// What opening a save gives.
    type Opened = Result<(Storage, Vec<(String, Vec<u8>)>), StorageError>;

    /// A directory removed when dropped.
    struct Directory(PathBuf);

    impl Directory {
        fn new(test: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("hive-storage-{}-{test}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            Self(path)
        }

        /// The save in this directory, open.
        fn open(&self) -> Opened {
            let (storage, mut files) = imp::Storage::open_at(&self.0)?;
            files.sort();
            Ok((Storage(storage), files))
        }

        fn read(&self, name: &str) -> Option<Vec<u8>> {
            fs::read(self.0.join(name)).ok()
        }

        /// Puts a directory where the file `name` goes, so it cannot be
        /// replaced.
        fn block(&self, name: &str) {
            let path = self.0.join(name);
            let _ = fs::remove_file(&path);
            fs::create_dir(&path).expect("a directory in the file's place");
        }

        fn unblock(&self, name: &str) {
            fs::remove_dir(self.0.join(name)).expect("the directory removed");
        }
    }

    impl Drop for Directory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn file(name: &str, parts: &[&str]) -> File {
        let parts = parts.iter().map(|p| Arc::from(p.as_bytes())).collect();
        (name.to_owned(), parts)
    }

    /// The result of the next write, waited for.
    fn result(storage: &Storage) -> Result<(), StorageError> {
        // Far more than a write takes; only a broken storage reaches it.
        for _ in 0..10_000 {
            if let Some(result) = storage.poll() {
                return result;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        panic!("no result of a write");
    }

    fn assert_failed(result: &Result<(), StorageError>, name: &str) {
        match result {
            Err(StorageError::Failed(reason)) => assert!(reason.contains(name), "{reason}"),
            other => panic!("expected a failure on {name}, got {other:?}"),
        }
    }

    fn kind<T>(result: &Result<T, StorageError>) -> &'static str {
        match result {
            Ok(_) => "ok",
            Err(StorageError::InUse) => "in use",
            Err(StorageError::Unavailable(_)) => "unavailable",
            Err(StorageError::Failed(_)) => "failed",
        }
    }

    #[test]
    fn files_come_back_also_over_older_ones() {
        let directory = Directory::new("come-back");
        let (storage, files) = directory.open().expect("a new save");
        assert!(files.is_empty());
        storage.write(vec![
            file("region.a.hive", &["old"]),
            file("world.hive", &["one ", "two"]),
        ]);
        assert_eq!(result(&storage), Ok(()));
        storage.write(vec![file("region.a.hive", &["new, ", "longer"])]);
        assert_eq!(result(&storage), Ok(()));
        assert_eq!(storage.poll(), None);
        assert_eq!(storage.finish(), []);

        fs::write(directory.0.join("notes.txt"), "not a save's").expect("written");
        let (_storage, files) = directory.open().expect("the same save");
        assert_eq!(
            files,
            [
                ("region.a.hive".to_owned(), b"new, longer".to_vec()),
                ("world.hive".to_owned(), b"one two".to_vec()),
            ]
        );
        assert!(directory.read("notes.txt").is_some(), "left alone");
    }

    #[test]
    fn a_leftover_tmp_is_ignored_and_removed() {
        let directory = Directory::new("leftover");
        fs::create_dir_all(&directory.0).expect("made");
        fs::write(directory.0.join("world.hive"), "whole").expect("written");
        fs::write(directory.0.join("world.hive.tmp"), "half").expect("written");
        fs::write(directory.0.join("region.a.hive.tmp"), "half").expect("written");

        let (_storage, files) = directory.open().expect("opens");
        assert_eq!(files, [("world.hive".to_owned(), b"whole".to_vec())]);
        assert_eq!(directory.read("world.hive.tmp"), None);
        assert_eq!(directory.read("region.a.hive.tmp"), None);
    }

    #[test]
    fn a_save_is_held_by_one_at_a_time() {
        let directory = Directory::new("held");
        let (storage, _) = directory.open().expect("opens");
        // A `.tmp` of the holder's write is not the second's to remove.
        fs::write(directory.0.join("world.hive.tmp"), "being written").expect("written");
        assert_eq!(kind(&directory.open()), "in use");
        assert!(directory.read("world.hive.tmp").is_some());

        storage.write(vec![file("world.hive", &["state"])]);
        drop(storage);
        // Dropping waited for the write.
        let (_storage, files) = directory.open().expect("released");
        assert_eq!(files, [("world.hive".to_owned(), b"state".to_vec())]);
    }

    #[test]
    fn what_failed_is_stored_by_the_next_write_before_its_state() {
        let directory = Directory::new("next-write");
        let (storage, _) = directory.open().expect("opens");
        directory.block("region.a.hive");
        storage.write(vec![
            file("region.z.hive", &["z"]),
            file("region.a.hive", &["a"]),
            file("region.b.hive", &["b"]),
        ]);
        assert_failed(&result(&storage), "region.a.hive");
        // In order: the one before was stored, the one after left alone.
        assert_eq!(directory.read("region.z.hive"), Some(b"z".to_vec()));
        assert_eq!(directory.read("region.b.hive"), None);

        // The state fails now, so what is stored went before it.
        directory.unblock("region.a.hive");
        directory.block("world.hive");
        storage.write(vec![file("world.hive", &["state"])]);
        assert_failed(&result(&storage), "world.hive");
        assert_eq!(directory.read("region.a.hive"), Some(b"a".to_vec()));
        assert_eq!(directory.read("region.b.hive"), Some(b"b".to_vec()));

        // A write with nothing new tries again.
        directory.unblock("world.hive");
        storage.write(Vec::new());
        assert_eq!(result(&storage), Ok(()));
        assert_eq!(directory.read("world.hive"), Some(b"state".to_vec()));
        assert_eq!(storage.finish(), []);
    }

    #[test]
    fn finish_tries_once_more_what_is_kept() {
        let directory = Directory::new("finish");
        let (storage, _) = directory.open().expect("opens");
        directory.block("region.a.hive");
        storage.write(vec![
            file("region.a.hive", &["a"]),
            file("world.hive", &["state"]),
        ]);
        assert_failed(&result(&storage), "region.a.hive");
        directory.unblock("region.a.hive");
        assert_eq!(storage.finish(), [Ok(())]);
        assert_eq!(directory.read("region.a.hive"), Some(b"a".to_vec()));
        assert_eq!(directory.read("world.hive"), Some(b"state".to_vec()));
    }

    #[test]
    fn finish_gives_every_result_not_yet_polled() {
        let directory = Directory::new("unpolled");
        let (storage, _) = directory.open().expect("opens");
        directory.block("world.hive");
        storage.write(vec![file("region.a.hive", &["a"])]);
        storage.write(vec![file("world.hive", &["state"])]);
        let results = storage.finish();
        assert_eq!(results.len(), 3, "{results:?}");
        assert_eq!(results[0], Ok(()));
        assert_failed(&results[1], "world.hive");
        assert_failed(&results[2], "world.hive");
    }

    #[test]
    fn a_file_that_cannot_be_written_fails_the_batch_before_any_is_replaced() {
        let directory = Directory::new("no-tmp");
        let (storage, _) = directory.open().expect("opens");
        directory.block("region.b.hive.tmp");
        storage.write(vec![
            file("region.a.hive", &["a"]),
            file("region.b.hive", &["b"]),
        ]);
        assert_failed(&result(&storage), "region.b.hive");
        assert_eq!(directory.read("region.a.hive"), None);
        directory.unblock("region.b.hive.tmp");
        storage.write(Vec::new());
        assert_eq!(result(&storage), Ok(()));
        assert_eq!(directory.read("region.a.hive"), Some(b"a".to_vec()));
        assert_eq!(directory.read("region.b.hive"), Some(b"b".to_vec()));
    }

    #[test]
    fn a_newer_file_replaces_the_kept_one_and_the_state_stays_last() {
        let names = |files: &[File]| files.iter().map(|f| f.0.clone()).collect::<Vec<_>>();
        let kept = vec![
            file("a.hive", &["old"]),
            file("b.hive", &["old"]),
            file("world.hive", &["old"]),
        ];
        let newer = vec![file("a.hive", &["new"]), file("world.hive", &["new"])];
        let merged = merge(kept.clone(), newer);
        assert_eq!(names(&merged), ["b.hive", "a.hive", "world.hive"]);
        assert_eq!(merged[1], file("a.hive", &["new"]));
        assert_eq!(merged[2], file("world.hive", &["new"]));

        // No new state: the kept one still waits for the newer regions.
        let merged = merge(kept, vec![file("c.hive", &["new"])]);
        assert_eq!(names(&merged), ["a.hive", "b.hive", "c.hive", "world.hive"]);
        assert_eq!(merged[3], file("world.hive", &["old"]));
    }

    #[test]
    fn open_errors_are_of_the_kind_said() {
        // A directory that cannot be made: a file is in the way.
        let directory = Directory::new("unavailable");
        fs::create_dir_all(&directory.0).expect("made");
        fs::write(directory.0.join("file"), "").expect("written");
        let under_a_file = Directory(directory.0.join("file").join("save"));
        assert_eq!(kind(&under_a_file.open()), "unavailable");

        // The directory is there, and what is in it cannot be used.
        let no_lock = Directory::new("no-lock");
        fs::create_dir_all(no_lock.0.join(".lock")).expect("made");
        assert_eq!(kind(&no_lock.open()), "failed");
        let unreadable = Directory::new("unreadable");
        fs::create_dir_all(unreadable.0.join("world.hive")).expect("made");
        assert_eq!(kind(&unreadable.open()), "failed");

        // The browser's errors, on the web. A wait for a held lock ends with
        // the timeout signal's reason.
        for name in ["TimeoutError", "AbortError"] {
            assert_eq!(lock_error(name, ""), StorageError::InUse, "{name}");
        }
        assert!(matches!(
            lock_error("SecurityError", ""),
            StorageError::Unavailable(_)
        ));
        for name in ["SecurityError", "InvalidStateError", "QuotaExceededError"] {
            assert!(matches!(open_error(name, ""), StorageError::Unavailable(_)));
        }
        for name in ["VersionError", "UnknownError"] {
            assert!(matches!(open_error(name, ""), StorageError::Failed(_)));
        }
    }

    #[test]
    fn the_saves_are_under_the_users_data_directory() {
        let root = |system, set: &[(&str, &str)]| {
            save_root(system, |name| {
                set.iter()
                    .find(|(variable, _)| *variable == name)
                    .map(|(_, value)| OsString::from(value))
            })
        };
        let path = |parts: &[&str]| Some(parts.iter().collect::<PathBuf>());

        assert_eq!(
            root(System::Windows, &[("APPDATA", "/roaming")]),
            path(&["/roaming", "HIVE", "saves"])
        );
        assert_eq!(
            root(System::MacOs, &[("HOME", "/me")]),
            path(&["/me", "Library", "Application Support", "HIVE", "saves"])
        );
        assert_eq!(
            root(System::Xdg, &[("XDG_DATA_HOME", "/data"), ("HOME", "/me")]),
            path(&["/data", "hive", "saves"])
        );
        for unset in ["", "relative"] {
            assert_eq!(
                root(System::Xdg, &[("XDG_DATA_HOME", unset), ("HOME", "/me")]),
                path(&["/me", ".local", "share", "hive", "saves"]),
                "`{unset}`"
            );
            assert_eq!(root(System::Windows, &[("APPDATA", unset)]), None);
        }
        for system in [System::Windows, System::MacOs, System::Xdg] {
            assert_eq!(root(system, &[]), None, "{system:?}");
        }
    }

    #[test]
    fn names_outside_the_rule_are_refused() {
        let longest = "a".repeat(64);
        for good in ["a", "terrain-castle", "shapes_2", "0", "console", &longest] {
            assert!(SaveName::new(good, good).is_ok(), "{good}");
        }
        let too_long = "a".repeat(65);
        for bad in [
            "", "Castle", "a b", "a.b", "..", "a/b", "a\\b", "c:", "maçã", "con", "nul", "aux",
            "prn", "com1", "lpt9", &too_long,
        ] {
            assert!(SaveName::new(bad, "save").is_err(), "game `{bad}`");
            assert!(SaveName::new("game", bad).is_err(), "save `{bad}`");
        }
        let name = SaveName::new("sandbox", "castle").expect("valid");
        assert_eq!((name.game(), name.name()), ("sandbox", "castle"));
    }
}
