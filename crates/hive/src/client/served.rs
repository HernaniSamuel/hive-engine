//! A page's game (ADR 0037): [`run_served`] fetches the module, plays it with
//! [`run_module`] and follows the *build file* beside it, which announces new
//! builds:
//!
//! ```text
//! hive-build 1
//! <the page's version>
//! <the module's version>
//! <why the last build failed, any number of lines; nothing if it did not>
//! ```
//!
//! [`benchmark_served`] fetches the module the same way and plays it measured,
//! with no build file.
//!
//! What a text of that file asks for is decided by `Follower`, which touches no
//! browser, so the tests drive it natively. The loop that fetches and waits is
//! `follow`.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc::{self, Sender};
use std::time::Duration;

use hive_platform::IS_WEB;
use hive_platform::fetch;
use hive_platform::time::Instant;
use hive_platform::window::spawn;

use super::benchmark::{self, BenchmarkRun};
use super::{Benchmark, Config, Mode, ModuleUpdate, RunError, fatal, run_module, start};
use crate::{GameFault, Module, ModuleError, ModuleGame, Options};

/// The first line of a build file (ADR 0037). Another number is another
/// format.
const HEADER: &str = "hive-build 1";

/// How a WebAssembly module in the binary format begins.
const MAGIC: &[u8] = b"\0asm";

/// How often the build file is read (ADR 0037): twice a second, about
/// desktop's time to notice a save.
const LOOK: Duration = Duration::from_millis(500);

/// The looks without a build file after which a page that never found one
/// stops looking (ADR 0037): a published site has none, and is not polled.
const MISSES: u32 = 2;

/// The addresses of a game's module and of its build file (ADR 0037).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Served {
    /// The module's file, relative to the page or absolute.
    pub module: String,
    /// The build file, which a published site does not have.
    pub build: String,
}

/// [`run_module`] for a page: fetches the module of `served`, makes the game
/// from `options` and runs it as `config` says, taking each new build that the
/// build file announces.
///
/// A new build is taken as [`run_module`] takes an update; a failed one shows
/// its error on the panel's group `game`; a new page reloads the page. If the
/// first module cannot be fetched or does not start, the page says why, and is
/// reloaded at the next change of the build file.
///
/// It returns at once, since the page cannot wait: later failures are shown in
/// the page, as [`run`](super::run)'s are.
///
/// # Errors
///
/// [`RunError::Unsupported`] on desktop, where the launcher builds the module
/// and calls [`run_module`]. Shown in the page: [`RunError::Fetch`] if the
/// module is not there, and those of [`run_module`].
pub fn run_served(served: Served, options: Options, config: Config) -> Result<(), RunError> {
    hive_platform::init_logging();
    if !IS_WEB {
        return Err(fatal(RunError::Unsupported));
    }
    spawn(serve(served, options, config));
    Ok(())
}

/// [`benchmark`](super::benchmark()) for a page: fetches the module of
/// `served`, makes the game from `options` and plays it as
/// [`benchmark`](super::benchmark()) plays a game, in a canvas of
/// `benchmark.size` physical pixels, whatever the page's size. Only
/// [`Served::module`] is read: the build file is not followed.
///
/// It returns at once, since the page cannot wait. When the run ends, the
/// report goes to the log and into the page, in a `<pre id="hive-report">`;
/// every failure is shown in the page, as [`run`](super::run)'s are.
///
/// # Errors
///
/// [`RunError::Unsupported`] on desktop. Shown in the page: [`RunError::Fetch`]
/// if the module is not there, those of [`run_module`] for a first module, and
/// those of [`benchmark`](super::benchmark()).
pub fn benchmark_served(
    served: Served,
    options: Options,
    benchmark: &Benchmark,
) -> Result<(), RunError> {
    hive_platform::init_logging();
    if !IS_WEB {
        return Err(fatal(RunError::Unsupported));
    }
    let run = Rc::new(RefCell::new(BenchmarkRun::new(benchmark)));
    let config = benchmark::config(benchmark);
    spawn(async move {
        match fetch_game(&served.module, options).await {
            // It shows its own failures, and writes the report itself.
            Ok(game) => drop(start(game, config, Mode::Benchmark(run))),
            Err(error) => drop(fatal(error)),
        }
    });
    Ok(())
}

/// The game of the module at `url`, made from `options`.
async fn fetch_game(url: &str, options: Options) -> Result<ModuleGame, RunError> {
    let started = Instant::now();
    let fetched = fetch::bytes(url).await;
    let module = first(
        url,
        fetched.map_err(|error| error.to_string()),
        started.elapsed(),
    )?;
    ModuleGame::new(&module, options).map_err(|error| RunError::Module(GameFault::Module(error)))
}

/// The page's side of [`run_served`].
async fn serve(served: Served, options: Options, config: Config) {
    let (send, updates) = mpsc::channel();
    let mut follower = Follower::new(send);
    // Read before the module is fetched, so that a build that ends during the
    // fetch is seen as a change.
    follower.look(read(&served.build).await.as_deref());
    spawn(follow(follower, served.clone()));

    match fetch_game(&served.module, options).await {
        // It shows its own failures.
        Ok(game) => drop(run_module(game, updates, config)),
        // `updates` is dropped on return, which the follower finds out.
        Err(error) => drop(fatal(error)),
    }
}

/// The text of the build file at `url`, if it can be fetched and is UTF-8.
async fn read(url: &str) -> Option<String> {
    String::from_utf8(fetch::bytes(url).await.ok()?).ok()
}

/// Looks at the build file every [`LOOK`] and does what it asks for, until the
/// page reloads or there is nothing to follow.
async fn follow(mut follower: Follower, served: Served) {
    loop {
        fetch::wait(LOOK).await;
        let mut step = follower.look(read(&served.build).await.as_deref());
        if step == Step::Fetch {
            let started = Instant::now();
            let bytes = fetch::bytes(&served.module).await.ok();
            step = follower.take(bytes.as_deref(), started.elapsed());
        }
        match step {
            Step::Reload => return fetch::reload_page(),
            Step::Stop => return,
            Step::Wait | Step::Fetch => {}
        }
    }
}

/// The first module of a page, from what fetching `url` gave.
fn first(
    url: &str,
    fetched: Result<Vec<u8>, String>,
    fetching: Duration,
) -> Result<Module, RunError> {
    let error = |reason| RunError::Fetch {
        url: url.to_owned(),
        reason,
    };
    let bytes = fetched.map_err(error)?;
    if !bytes.starts_with(MAGIC) {
        return Err(error(
            "what it gives is not a WebAssembly module".to_owned(),
        ));
    }
    compile(&bytes, fetching).map_err(|error| RunError::Module(GameFault::Module(error)))
}

/// [`Module::compile`], logging how long the module took to arrive and to
/// compile.
fn compile(bytes: &[u8], fetching: Duration) -> Result<Module, ModuleError> {
    let started = Instant::now();
    let module = Module::compile(bytes);
    log::info!(
        "the game's module: fetched in {:.0} ms, compiled in {:.0} ms",
        fetching.as_secs_f64() * 1000.0,
        started.elapsed().as_secs_f64() * 1000.0
    );
    module
}

/// The parts of a build file that the engine acts on. The module's version is
/// not among them: it only makes the text differ.
struct BuildFile<'a> {
    page: &'a str,
    /// Why the last build failed; empty if it did not.
    error: String,
}

impl<'a> BuildFile<'a> {
    /// `None` if `text` is not a build file.
    fn parse(text: &'a str) -> Option<Self> {
        let mut lines = text.lines();
        if lines.next()? != HEADER {
            return None;
        }
        let page = lines.next()?;
        lines.next()?;
        let error = lines.collect::<Vec<_>>().join("\n").trim_end().to_owned();
        Some(Self { page, error })
    }
}

/// What the caller of a [`Follower`] is to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    /// Look again later.
    Wait,
    /// Fetch the module and give it to [`Follower::take`].
    Fetch,
    /// Reload the page.
    Reload,
    /// Stop looking: the page has no build file.
    Stop,
}

/// Follows the texts of a page's build file, and sends the game what they
/// bring. It learns that nobody receives when a send fails: the first module
/// did not start, and only a reload of the page can try again.
struct Follower {
    updates: Sender<ModuleUpdate>,
    /// The page's version in the first build file read; `None` until one is.
    page: Option<String>,
    /// The last text that was acted on.
    seen: String,
    /// The text whose module is being fetched.
    asked: Option<String>,
    /// The looks that found no build file before the first one.
    misses: u32,
}

impl Follower {
    fn new(updates: Sender<ModuleUpdate>) -> Self {
        Self {
            updates,
            page: None,
            seen: String::new(),
            asked: None,
            misses: 0,
        }
    }

    /// What the text of the build file asks for; `None` when it could not be
    /// fetched.
    fn look(&mut self, text: Option<&str>) -> Step {
        let Some((text, build)) = text.and_then(|text| Some((text, BuildFile::parse(text)?)))
        else {
            if self.page.is_none() {
                self.misses += 1;
                if self.misses >= MISSES {
                    return Step::Stop;
                }
            }
            return Step::Wait;
        };
        let Some(page) = &self.page else {
            // What the page started from: there is nothing to take, only an
            // error to show.
            self.page = Some(build.page.to_owned());
            text.clone_into(&mut self.seen);
            return if build.error.is_empty() {
                Step::Wait
            } else {
                self.send(ModuleUpdate::Failed(build.error))
            };
        };
        if text == self.seen {
            return Step::Wait;
        }
        if build.page != page {
            return Step::Reload;
        }
        if build.error.is_empty() {
            // Seen once the module arrives, so that it is asked for again if
            // it does not.
            self.asked = Some(text.to_owned());
            Step::Fetch
        } else {
            text.clone_into(&mut self.seen);
            self.send(ModuleUpdate::Failed(build.error))
        }
    }

    /// Takes the module asked for by [`Step::Fetch`], which took `fetching` to
    /// arrive. Bytes that are no module yet, as those of a server that is
    /// replacing its files, leave the text to be followed again.
    fn take(&mut self, bytes: Option<&[u8]>, fetching: Duration) -> Step {
        let Some(bytes) = bytes.filter(|bytes| bytes.starts_with(MAGIC)) else {
            return Step::Wait;
        };
        if let Some(text) = self.asked.take() {
            self.seen = text;
        }
        let update = match compile(bytes, fetching) {
            Ok(module) => ModuleUpdate::Ready(module),
            Err(error) => ModuleUpdate::Failed(error.to_string()),
        };
        self.send(update)
    }

    fn send(&self, update: ModuleUpdate) -> Step {
        match self.updates.send(update) {
            Ok(()) => Step::Wait,
            Err(_) => Step::Reload,
        }
    }
}

#[cfg(test)]
mod tests;
