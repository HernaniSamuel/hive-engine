//! Polling file watcher, for hot reload.
//!
//! [`FileWatcher`] reports which of a fixed list of files changed on disk, and
//! [`read_to_string`] and [`read_bytes`] read one. It polls
//! `std::fs::metadata` instead of using the operating system's change
//! notifications: polling is the same code on Windows, Linux and macOS, needs
//! no dependency, and a handful of shader and texture files polled four times
//! a second costs nothing measurable.
//!
//! On the web there is no file system: a watcher watches nothing and reading
//! fails with [`io::ErrorKind::Unsupported`], so the `cfg` stays in this crate
//! and callers need none.
//!
//! The caller passes the time to [`FileWatcher::poll`], so tests drive it
//! with explicit instants instead of sleeping.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::time::Instant;

/// How often [`FileWatcher::poll`] looks at the disk at most.
///
/// Four checks a second: a saved shader shows within a second (the bar
/// for hot reload: an edit must feel immediate) once it has stayed the same
/// for one more check, and the cost is a few `metadata` calls.
pub const POLL_INTERVAL: Duration = Duration::from_millis(250);

/// What identifies a version of a file without reading it.
///
/// The modification time alone can miss a quick second save on a file system
/// with coarse timestamps, and the size alone misses an edit that keeps the
/// length; together they miss only an edit that keeps both.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Stamp {
    /// `None` when the file system does not report modification times.
    modified: Option<std::time::SystemTime>,
    len: u64,
}

/// The watch state of one file.
#[derive(Debug)]
struct Entry {
    path: PathBuf,
    /// The version last reported, or present when the watcher was created;
    /// `None` while the file has never existed.
    reported: Option<Stamp>,
    /// A version seen once and not yet reported: it is reported when the next
    /// check sees it unchanged, so a file still being written is not read half
    /// done.
    candidate: Option<Stamp>,
    /// The file was missing since the last report. Some editors save by
    /// deleting and creating the file again, and the new file may have the
    /// same time and size as the old one: it is still a change.
    was_missing: bool,
}

/// Reports which files of a fixed list changed, by polling their metadata.
///
/// A file is reported once per change, by its index in the list given to
/// [`FileWatcher::new`], after its modification time and size stayed the same
/// for one check. A file that is deleted and created again (how some editors
/// save) is reported once, after it reappears and is stable; while it is
/// missing it is not reported, and the last known version stays the
/// reference.
///
/// On the web this watches nothing.
#[derive(Debug)]
pub struct FileWatcher {
    entries: Vec<Entry>,
    /// When the disk was last looked at, `None` before the first poll.
    last_check: Option<Instant>,
}

impl FileWatcher {
    /// Starts watching `paths`, taking their current state as the reference:
    /// a file that exists now is not reported until it changes, and one that
    /// does not exist is reported when it appears.
    ///
    /// Indices in [`FileWatcher::poll`]'s result are positions in `paths`.
    /// On the web nothing is watched and `paths` is ignored.
    pub fn new<P: AsRef<Path>>(paths: impl IntoIterator<Item = P>) -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        let entries = paths
            .into_iter()
            .map(|path| {
                let path = path.as_ref().to_path_buf();
                Entry {
                    reported: stamp(&path),
                    path,
                    candidate: None,
                    was_missing: false,
                }
            })
            .collect();
        #[cfg(target_arch = "wasm32")]
        let entries = {
            drop(paths);
            Vec::new()
        };
        Self {
            entries,
            last_check: None,
        }
    }

    /// Returns the indices of the files that changed and stayed the same since
    /// the previous check, each once per change.
    ///
    /// Looks at the disk at most once per [`POLL_INTERVAL`]: a call sooner
    /// than that after the last check returns an empty list. `now` is the
    /// caller's clock, so a test needs no sleep. The first call always checks.
    pub fn poll(&mut self, now: Instant) -> Vec<usize> {
        if let Some(last) = self.last_check
            && now.saturating_duration_since(last) < POLL_INTERVAL
        {
            return Vec::new();
        }
        self.last_check = Some(now);

        let mut changed = Vec::new();
        for (index, entry) in self.entries.iter_mut().enumerate() {
            let Some(current) = stamp(&entry.path) else {
                // Missing: keep the last known version as the reference, and
                // restart the stability wait when it comes back.
                entry.was_missing = true;
                entry.candidate = None;
                continue;
            };
            if Some(current) == entry.reported && !entry.was_missing {
                // The reported version (again): nothing pending.
                entry.candidate = None;
            } else if entry.candidate == Some(current) {
                entry.reported = Some(current);
                entry.candidate = None;
                entry.was_missing = false;
                changed.push(index);
            } else {
                entry.candidate = Some(current);
            }
        }
        changed
    }
}

/// The version of the file at `path`, `None` when it cannot be read.
///
/// On the web there are no files and the watcher has no entries, so this is
/// never called there; it returns `None` to keep `poll` free of `cfg`.
fn stamp(path: &Path) -> Option<Stamp> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let metadata = std::fs::metadata(path).ok()?;
        Some(Stamp {
            modified: metadata.modified().ok(),
            len: metadata.len(),
        })
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = path;
        None
    }
}

/// Reads the file at `path` as UTF-8 text.
///
/// # Errors
///
/// Returns the file system's error when the file cannot be read or is not
/// valid UTF-8. On the web there are no files and the error is
/// [`io::ErrorKind::Unsupported`].
pub fn read_to_string(path: impl AsRef<Path>) -> io::Result<String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::fs::read_to_string(path)
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = path;
        Err(no_file_system())
    }
}

/// Reads the file at `path` as bytes.
///
/// # Errors
///
/// Returns the file system's error when the file cannot be read. On the web
/// there are no files and the error is [`io::ErrorKind::Unsupported`].
pub fn read_bytes(path: impl AsRef<Path>) -> io::Result<Vec<u8>> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::fs::read(path)
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = path;
        Err(no_file_system())
    }
}

/// The error of reading a file on the web.
#[cfg(target_arch = "wasm32")]
fn no_file_system() -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, "the web has no file system")
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use std::fs::{self, File};
    use std::time::SystemTime;

    /// A directory of its own under the system temp directory, removed on
    /// drop. Named by process and test so parallel tests do not meet.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(test: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("hive-watch-{}-{test}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("create the test directory");
            Self(dir)
        }

        /// Writes `text` to `name` and gives it the modification time
        /// `seconds` after the epoch, so a test controls what the watcher
        /// sees instead of waiting for the clock.
        fn write(&self, name: &str, text: &str, seconds: u64) -> PathBuf {
            let path = self.0.join(name);
            fs::write(&path, text).expect("write the test file");
            let file = File::options()
                .write(true)
                .open(&path)
                .expect("open the test file");
            file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds))
                .expect("set the modification time");
            path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// `n` poll intervals after `start`.
    fn tick(start: Instant, n: u32) -> Instant {
        start + POLL_INTERVAL * n
    }

    #[test]
    fn an_unchanged_file_is_never_reported() {
        let dir = TempDir::new("unchanged");
        let path = dir.write("a.wgsl", "one", 1000);
        let mut watcher = FileWatcher::new([&path]);
        let start = Instant::now();
        for n in 0..6 {
            assert!(watcher.poll(tick(start, n)).is_empty(), "poll {n}");
        }
    }

    #[test]
    fn a_changed_file_is_reported_once_after_it_is_stable() {
        let dir = TempDir::new("changed");
        let path = dir.write("a.wgsl", "one", 1000);
        let mut watcher = FileWatcher::new([&path]);
        let start = Instant::now();
        assert!(watcher.poll(tick(start, 0)).is_empty());

        dir.write("a.wgsl", "two!", 2000);
        // Seen for the first time: not stable yet.
        assert!(watcher.poll(tick(start, 1)).is_empty());
        // Same time and size as the previous check: reported.
        assert_eq!(watcher.poll(tick(start, 2)), vec![0]);
        // Once per change.
        assert!(watcher.poll(tick(start, 3)).is_empty());
        assert!(watcher.poll(tick(start, 4)).is_empty());
    }

    #[test]
    fn a_change_of_time_alone_or_of_size_alone_counts() {
        let dir = TempDir::new("time_or_size");
        let path = dir.write("a.wgsl", "one", 1000);
        let mut watcher = FileWatcher::new([&path]);
        let start = Instant::now();

        // Same size, new time.
        dir.write("a.wgsl", "one", 2000);
        assert!(watcher.poll(tick(start, 0)).is_empty());
        assert_eq!(watcher.poll(tick(start, 1)), vec![0]);

        // Same time, new size.
        dir.write("a.wgsl", "one more", 2000);
        assert!(watcher.poll(tick(start, 2)).is_empty());
        assert_eq!(watcher.poll(tick(start, 3)), vec![0]);
    }

    #[test]
    fn a_file_still_changing_waits_until_it_stops() {
        let dir = TempDir::new("still_changing");
        let path = dir.write("a.wgsl", "one", 1000);
        let mut watcher = FileWatcher::new([&path]);
        let start = Instant::now();

        dir.write("a.wgsl", "two", 2000);
        assert!(watcher.poll(tick(start, 0)).is_empty());
        dir.write("a.wgsl", "three", 3000);
        assert!(watcher.poll(tick(start, 1)).is_empty(), "changed again");
        assert_eq!(watcher.poll(tick(start, 2)), vec![0]);
        assert!(watcher.poll(tick(start, 3)).is_empty());
    }

    #[test]
    fn a_change_undone_before_it_is_reported_is_not_reported() {
        let dir = TempDir::new("undone");
        let path = dir.write("a.wgsl", "one", 1000);
        let mut watcher = FileWatcher::new([&path]);
        let start = Instant::now();

        dir.write("a.wgsl", "two", 2000);
        assert!(watcher.poll(tick(start, 0)).is_empty());
        dir.write("a.wgsl", "one", 1000);
        assert!(watcher.poll(tick(start, 1)).is_empty());
        assert!(watcher.poll(tick(start, 2)).is_empty());
    }

    #[test]
    fn polls_closer_than_the_interval_do_not_look_at_the_disk() {
        let dir = TempDir::new("throttle");
        let path = dir.write("a.wgsl", "one", 1000);
        let mut watcher = FileWatcher::new([&path]);
        let start = Instant::now();
        assert!(watcher.poll(start).is_empty());

        dir.write("a.wgsl", "two", 2000);
        // Too soon after the check at `start`: the change is not seen, and
        // the early call does not postpone the next real check.
        assert!(watcher.poll(start + Duration::from_millis(100)).is_empty());
        assert!(watcher.poll(tick(start, 1)).is_empty(), "first sight");
        // Two calls inside one interval cannot report what takes two checks.
        assert!(
            watcher
                .poll(tick(start, 1) + Duration::from_millis(10))
                .is_empty()
        );
        assert_eq!(watcher.poll(tick(start, 2)), vec![0]);
    }

    #[test]
    fn a_deleted_and_created_file_is_reported_once_after_it_is_stable() {
        let dir = TempDir::new("recreated");
        let path = dir.write("a.wgsl", "one", 1000);
        let mut watcher = FileWatcher::new([&path]);
        let start = Instant::now();

        fs::remove_file(&path).unwrap();
        for n in 0..3 {
            assert!(watcher.poll(tick(start, n)).is_empty(), "missing, poll {n}");
        }
        dir.write("a.wgsl", "two!", 2000);
        assert!(watcher.poll(tick(start, 3)).is_empty(), "reappeared");
        assert_eq!(watcher.poll(tick(start, 4)), vec![0]);
        assert!(watcher.poll(tick(start, 5)).is_empty());
    }

    #[test]
    fn a_file_recreated_with_the_same_time_and_size_is_still_reported() {
        let dir = TempDir::new("recreated_same");
        let path = dir.write("a.wgsl", "one", 1000);
        let mut watcher = FileWatcher::new([&path]);
        let start = Instant::now();

        fs::remove_file(&path).unwrap();
        assert!(watcher.poll(tick(start, 0)).is_empty());
        dir.write("a.wgsl", "one", 1000);
        assert!(watcher.poll(tick(start, 1)).is_empty());
        assert_eq!(watcher.poll(tick(start, 2)), vec![0]);
        assert!(watcher.poll(tick(start, 3)).is_empty());
    }

    #[test]
    fn a_file_that_disappears_while_waiting_starts_the_wait_again() {
        let dir = TempDir::new("vanishes");
        let path = dir.write("a.wgsl", "one", 1000);
        let mut watcher = FileWatcher::new([&path]);
        let start = Instant::now();

        dir.write("a.wgsl", "two", 2000);
        assert!(watcher.poll(tick(start, 0)).is_empty(), "first sight");
        fs::remove_file(&path).unwrap();
        assert!(watcher.poll(tick(start, 1)).is_empty(), "missing");
        dir.write("a.wgsl", "two", 2000);
        assert!(watcher.poll(tick(start, 2)).is_empty(), "back, not stable");
        assert_eq!(watcher.poll(tick(start, 3)), vec![0]);
    }

    #[test]
    fn a_file_missing_at_the_start_is_reported_when_it_appears() {
        let dir = TempDir::new("late");
        let path = dir.0.join("a.wgsl");
        let mut watcher = FileWatcher::new([&path]);
        let start = Instant::now();
        assert!(watcher.poll(tick(start, 0)).is_empty());
        assert!(watcher.poll(tick(start, 1)).is_empty());

        dir.write("a.wgsl", "one", 1000);
        assert!(watcher.poll(tick(start, 2)).is_empty());
        assert_eq!(watcher.poll(tick(start, 3)), vec![0]);
    }

    #[test]
    fn indices_follow_the_order_of_the_paths() {
        let dir = TempDir::new("indices");
        let a = dir.write("a.wgsl", "one", 1000);
        let b = dir.write("b.wgsl", "one", 1000);
        let mut watcher = FileWatcher::new([&a, &b]);
        let start = Instant::now();

        dir.write("b.wgsl", "two", 2000);
        assert!(watcher.poll(tick(start, 0)).is_empty());
        assert_eq!(watcher.poll(tick(start, 1)), vec![1]);

        dir.write("a.wgsl", "two", 2000);
        dir.write("b.wgsl", "three", 3000);
        assert!(watcher.poll(tick(start, 2)).is_empty());
        assert_eq!(watcher.poll(tick(start, 3)), vec![0, 1]);
    }

    #[test]
    fn read_bytes_reads_a_file_that_is_not_text_and_reports_a_missing_one() {
        let dir = TempDir::new("read_bytes");
        let path = dir.0.join("a.png");
        fs::write(&path, [0x89, 0, 0xFF]).expect("write the test file");
        assert_eq!(read_bytes(&path).unwrap(), [0x89, 0, 0xFF]);
        let missing = dir.0.join("nope.png");
        assert_eq!(
            read_bytes(&missing).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }

    #[test]
    fn read_to_string_reads_a_file_and_reports_a_missing_one() {
        let dir = TempDir::new("read");
        let path = dir.write("a.wgsl", "fn main() {}", 1000);
        assert_eq!(read_to_string(&path).unwrap(), "fn main() {}");
        let missing = dir.0.join("nope.wgsl");
        assert_eq!(
            read_to_string(&missing).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }
}
