//! The window, the event loop and the helpers that differ per platform.
//!
//! winit is re-exported as [`winit`], so a crate that needs a window depends on
//! `hive-platform` alone and always gets the version this crate was built
//! against.

pub use winit;

use std::future::Future;
use winit::application::ApplicationHandler;
use winit::error::EventLoopError;
use winit::event_loop::EventLoop;
use winit::window::WindowAttributes;

/// Attributes for the game window, with the given title.
///
/// On the web winit makes a canvas; this appends it to the page body and
/// makes it focusable (a canvas gets keyboard events only with a `tabindex`),
/// and winit focuses it when the window is created. The user may still need
/// to click it once for the browser to keep focus there.
pub fn window_attributes(title: &str) -> WindowAttributes {
    let attributes = WindowAttributes::default().with_title(title);
    #[cfg(target_arch = "wasm32")]
    let attributes = {
        use winit::platform::web::WindowAttributesExtWebSys;
        attributes.with_append(true).with_focusable(true)
    };
    attributes
}

/// Runs `app` on `event_loop`.
///
/// Native: blocks until the loop exits (the window closes) and returns its
/// result. Web: the browser owns the loop, so this returns `Ok(())` at once,
/// and `app` lives on for as long as the page does.
///
/// On the web it also lets the browser's own keys through: winit calls
/// `preventDefault` on every key event of the canvas, which would leave the
/// developer tools and reload unreachable while the game has focus. The keys
/// that open the developer tools or reload (F12, F5, Ctrl+R, Ctrl+Shift+I and
/// their macOS forms) never reach winit, so the game does not see them
/// either.
///
/// # Errors
///
/// Returns winit's error when the loop cannot run or ends abnormally (native
/// only).
pub fn run_event_loop<T, A>(event_loop: EventLoop<T>, app: A) -> Result<(), EventLoopError>
where
    T: 'static,
    A: ApplicationHandler<T> + 'static,
{
    #[cfg(not(target_arch = "wasm32"))]
    {
        let mut app = app;
        event_loop.run_app(&mut app)
    }
    #[cfg(target_arch = "wasm32")]
    {
        use winit::platform::web::EventLoopExtWebSys;
        browser_keys::let_through();
        event_loop.spawn_app(app);
        Ok(())
    }
}

/// Whether a key event belongs to the browser rather than the page: the keys
/// that open the developer tools or reload, which a game must not swallow.
///
/// `key` and `code` are the DOM's `KeyboardEvent.key` and `.code`; a letter
/// matches by either, so a shortcut is found on any keyboard layout and also
/// with Alt held on macOS, where `key` becomes another character. The keys
/// are F12 and F5; Ctrl or Cmd with R (reload, also with Shift); and Ctrl+Shift
/// or Cmd+Option with I, J or C (the developer tools, console and inspector of
/// Chromium and Firefox).
///
/// Built on desktop only for its tests: there it has no use.
#[cfg(any(target_arch = "wasm32", test))]
fn is_browser_key(key: &str, code: &str, modifiers: KeyModifiers) -> bool {
    let letter =
        |letter: &str| key.eq_ignore_ascii_case(letter) || code.strip_prefix("Key") == Some(letter);
    let KeyModifiers {
        ctrl,
        shift,
        alt,
        meta,
    } = modifiers;
    let function_key = matches!(code, "F12" | "F5") || matches!(key, "F12" | "F5");
    let reload = (ctrl || meta) && letter("R");
    let dev_tools =
        ((ctrl && shift && !meta) || (meta && alt)) && (letter("I") || letter("J") || letter("C"));
    function_key || reload || dev_tools
}

/// The modifier keys held during a key event, as the DOM reports them.
#[allow(clippy::struct_excessive_bools)] // The DOM's four flags, each independent.
#[cfg(any(target_arch = "wasm32", test))]
#[derive(Clone, Copy, Debug, Default)]
struct KeyModifiers {
    ctrl: bool,
    shift: bool,
    alt: bool,
    /// Cmd on macOS, the Windows key elsewhere.
    meta: bool,
}

#[cfg(target_arch = "wasm32")]
mod browser_keys {
    //! A listener that keeps the browser's own keys away from winit.

    use wasm_bindgen::JsCast;
    use wasm_bindgen::closure::Closure;
    use web_sys::KeyboardEvent;

    use super::{KeyModifiers, is_browser_key};

    /// Installs, on the page's `window` and in the capture phase, a listener
    /// for key presses and releases that stops the browser's keys before they
    /// reach the canvas. Stopping propagation does not cancel the browser's
    /// default action: only `preventDefault` does, and winit's listener, which
    /// would call it, never runs. Releases are stopped too, so the game does
    /// not see a release for a press it never had. The closure lives as long
    /// as the page, so it is leaked on purpose.
    pub(super) fn let_through() {
        let Some(window) = web_sys::window() else {
            return;
        };
        let on_key = Closure::<dyn FnMut(KeyboardEvent)>::new(|event: KeyboardEvent| {
            let modifiers = KeyModifiers {
                ctrl: event.ctrl_key(),
                shift: event.shift_key(),
                alt: event.alt_key(),
                meta: event.meta_key(),
            };
            if is_browser_key(&event.key(), &event.code(), modifiers) {
                event.stop_propagation();
            }
        });
        for name in ["keydown", "keyup"] {
            if window
                .add_event_listener_with_callback_and_bool(
                    name,
                    on_key.as_ref().unchecked_ref(),
                    true,
                )
                .is_err()
            {
                log::warn!("cannot listen to `{name}`: the canvas may swallow F12 and F5");
            }
        }
        on_key.forget();
    }
}

/// Runs a future that has no way to be awaited by its caller.
///
/// Native: blocks the calling thread until the future completes
/// (`pollster`). Web: schedules it on the browser's event queue and returns
/// at once, since the main thread cannot block there. The future therefore
/// reports its result by sending an event, never by a return value.
pub fn spawn<F>(future: F)
where
    F: Future<Output = ()> + 'static,
{
    #[cfg(not(target_arch = "wasm32"))]
    pollster::block_on(future);
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_futures::spawn_local(future);
}

/// Runs a future to completion and returns its output, where the thread may
/// block.
///
/// Native: blocks the calling thread until the future completes
/// (`pollster`) and returns `Some(output)`. Web: returns `None` without
/// polling the future, which is dropped, because the page's thread cannot
/// block and the browser would never get to finish what the future waits for.
/// Callers that need a result and have no web path (a screenshot) treat `None`
/// as "unsupported here".
pub fn block_on<F>(future: F) -> Option<F::Output>
where
    F: Future,
{
    #[cfg(not(target_arch = "wasm32"))]
    {
        Some(pollster::block_on(future))
    }
    #[cfg(target_arch = "wasm32")]
    {
        drop(future);
        None
    }
}

/// Whether the browser took pointer lock away since the last call, or refused
/// a request for it. Always `false` on desktop.
///
/// Winit's web backend reports neither: the browser leaves pointer lock by
/// itself on Escape (and when the page loses the focus), and a refused request
/// (the lock needs a user gesture, and the browser can say no) is only an event
/// on the document. A caller that thinks it holds the lock asks this each frame
/// and each event, so its idea of "captured" follows the real lock.
///
/// It answers from the document's own events alone: true once after each
/// `pointerlockchange` in which `pointerLockElement` went from set to none, and
/// once after each `pointerlockerror`. This includes the lock ending because
/// the caller asked for it, so a caller that released by itself sees one more
/// `true` and must treat a loss while not captured as nothing.
///
/// The first call installs the document's listeners, so the first call must
/// come before the first lock request (the app calls it every frame).
pub fn pointer_lock_lost() -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        pointer_lock::take_lost()
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        false
    }
}

#[cfg(target_arch = "wasm32")]
mod pointer_lock {
    //! The document's pointer lock events, kept as two flags the app polls.

    use std::cell::Cell;

    use wasm_bindgen::JsCast;
    use wasm_bindgen::closure::Closure;
    use web_sys::Event;

    // The page has one thread, so thread-local is page-global; a `Cell` needs
    // no lock.
    thread_local! {
        /// The lock was lost or refused, and nobody asked yet.
        static LOST: Cell<bool> = const { Cell::new(false) };
        /// The listeners are installed.
        static WATCHING: Cell<bool> = const { Cell::new(false) };
        /// The document had a pointer lock element at the last change.
        static LOCKED: Cell<bool> = const { Cell::new(false) };
    }

    /// Returns whether the lock was lost since the last call, and clears it.
    pub(super) fn take_lost() -> bool {
        watch();
        LOST.with(Cell::take)
    }

    /// Installs the two listeners, once. The closures live as long as the page,
    /// so they are leaked on purpose.
    fn watch() {
        if WATCHING.with(|watching| watching.replace(true)) {
            return;
        }
        let Some(document) = web_sys::window().and_then(|window| window.document()) else {
            return;
        };
        let reader = document.clone();
        let on_change = Closure::<dyn FnMut(Event)>::new(move |_event: Event| {
            let locked = reader.pointer_lock_element().is_some();
            if LOCKED.with(|was| was.replace(locked)) && !locked {
                LOST.with(|lost| lost.set(true));
            }
        });
        let on_error = Closure::<dyn FnMut(Event)>::new(|_event: Event| {
            LOST.with(|lost| lost.set(true));
        });
        // A listener that cannot be added leaves the flags false, so the app
        // would never learn that the lock is gone (the browser takes Escape
        // for itself while it holds the lock): say so in the log.
        for (name, closure) in [
            ("pointerlockchange", &on_change),
            ("pointerlockerror", &on_error),
        ] {
            if document
                .add_event_listener_with_callback(name, closure.as_ref().unchecked_ref())
                .is_err()
            {
                log::error!("cannot listen to `{name}`: the mouse capture may outlive the lock");
            }
        }
        on_change.forget();
        on_error.forget();
    }
}

/// The value of `name` in the query of the page's address, the part after `?`:
/// empty for a word with no `=`, the first one if it is there twice, `None` if
/// it is not there. Always `None` on desktop, which has no address.
///
/// The value is given as the address has it: nothing is percent-decoded, so it
/// is for words and numbers.
pub fn page_query(name: &str) -> Option<String> {
    #[cfg(target_arch = "wasm32")]
    {
        let query = web_sys::window()?.location().search().ok()?;
        query_value(&query, name)
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = name;
        None
    }
}

/// [`page_query`] over the text of a query, with or without its `?`.
///
/// Built on desktop only for its tests.
#[cfg(any(target_arch = "wasm32", test))]
fn query_value(query: &str, name: &str) -> Option<String> {
    query
        .strip_prefix('?')
        .unwrap_or(query)
        .split('&')
        .filter(|part| !part.is_empty())
        .map(|part| part.split_once('=').unwrap_or((part, "")))
        .find(|&(word, _)| word == name)
        .map(|(_, value)| value.to_owned())
}

/// Shows the report of a measured run in the page, in a `<pre id="hive-report">`
/// over the canvas, where a person reads it and a script finds it. Nothing on
/// desktop, where a report is returned to whoever asked for the run.
pub fn show_report(report: &str) {
    #[cfg(target_arch = "wasm32")]
    add_to_page(
        "pre",
        "hive-report",
        report,
        "position:fixed;top:0;left:0;max-height:100%;overflow:auto;margin:0;\
         padding:1em;z-index:1;background:#000c;color:#fff",
    );
    #[cfg(not(target_arch = "wasm32"))]
    let _ = report;
}

/// Tells the user that the program cannot go on.
///
/// Always logs `message` as an error. On the web it also writes it into the
/// page, in a `<p id="hive-error">` laid over the canvas, because a user
/// looking at a blank canvas does not open the console. Native users see the
/// log; a dialog would need a dependency this milestone does not justify.
pub fn show_fatal_error(message: &str) {
    log::error!("{message}");
    #[cfg(target_arch = "wasm32")]
    show_in_page(message);
}

#[cfg(target_arch = "wasm32")]
fn show_in_page(message: &str) {
    add_to_page(
        "p",
        "hive-error",
        message,
        "position:fixed;top:0;left:0;right:0;margin:0;padding:1em;z-index:1;\
         background:#300;color:#fff;font-family:sans-serif",
    );
}

/// Appends to the page's body an element `tag` with `id`, `text` and `style`.
/// A page that cannot take it keeps what it has: the text is in the log too.
///
/// The style is inline: the page's own CSS (a canvas that fills it) must not
/// hide the text, and the crate must not require a stylesheet.
#[cfg(target_arch = "wasm32")]
fn add_to_page(tag: &str, id: &str, text: &str, style: &str) {
    let Some(document) = web_sys::window().and_then(|window| window.document()) else {
        return;
    };
    let Some(body) = document.body() else {
        return;
    };
    let Ok(element) = document.create_element(tag) else {
        return;
    };
    element.set_id(id);
    element.set_text_content(Some(text));
    let _ = element.set_attribute("style", style);
    let _ = body.append_child(&element);
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: KeyModifiers = KeyModifiers {
        ctrl: false,
        shift: false,
        alt: false,
        meta: false,
    };
    const CTRL: KeyModifiers = KeyModifiers { ctrl: true, ..NONE };
    const CTRL_SHIFT: KeyModifiers = KeyModifiers {
        shift: true,
        ..CTRL
    };
    const CMD_OPTION: KeyModifiers = KeyModifiers {
        meta: true,
        alt: true,
        ..NONE
    };

    #[test]
    fn a_word_of_the_query_is_found_with_its_value() {
        let query = "?benchmark&ticks=1800&heavy=&ticks=5&name=abc";
        let value = |name| query_value(query, name);
        assert_eq!(value("benchmark").as_deref(), Some(""));
        assert_eq!(value("heavy").as_deref(), Some(""));
        assert_eq!(value("ticks").as_deref(), Some("1800"));
        assert_eq!(value("name").as_deref(), Some("abc"));
        // Without its `?` too.
        assert_eq!(query_value("ticks=2", "ticks").as_deref(), Some("2"));
    }

    #[test]
    fn a_word_that_is_not_there_has_no_value() {
        for query in ["", "?", "?&&", "?benchmarks&a=benchmark", "?=benchmark"] {
            assert_eq!(query_value(query, "benchmark"), None, "{query}");
        }
    }

    #[test]
    fn desktop_has_no_address() {
        assert_eq!(page_query("benchmark"), None);
    }

    #[test]
    fn the_developer_tools_and_reload_keys_are_the_browsers() {
        assert!(is_browser_key("F12", "F12", NONE));
        assert!(is_browser_key("F5", "F5", NONE));
        assert!(is_browser_key("F5", "F5", CTRL));
        assert!(is_browser_key("r", "KeyR", CTRL));
        assert!(is_browser_key("R", "KeyR", CTRL_SHIFT));
        assert!(is_browser_key(
            "r",
            "KeyR",
            KeyModifiers { meta: true, ..NONE }
        ));
        for (key, code) in [("I", "KeyI"), ("J", "KeyJ"), ("C", "KeyC")] {
            assert!(is_browser_key(key, code, CTRL_SHIFT), "{code}");
        }
        // Cmd+Option+I on macOS: Option turns `key` into another character.
        assert!(is_browser_key("ˆ", "KeyI", CMD_OPTION));
    }

    #[test]
    fn a_letter_matches_by_its_character_on_another_layout() {
        // Dvorak: the key that prints "r" is where QWERTY has "O".
        assert!(is_browser_key("r", "KeyO", CTRL));
    }

    #[test]
    fn the_games_keys_stay_the_games() {
        assert!(!is_browser_key("r", "KeyR", NONE));
        assert!(!is_browser_key("i", "KeyI", CTRL));
        assert!(!is_browser_key("c", "KeyC", CTRL));
        assert!(!is_browser_key(
            "I",
            "KeyI",
            KeyModifiers {
                shift: true,
                ..NONE
            }
        ));
        assert!(!is_browser_key("F11", "F11", NONE));
        assert!(!is_browser_key("Escape", "Escape", NONE));
        assert!(!is_browser_key(" ", "Space", CTRL_SHIFT));
    }
}
