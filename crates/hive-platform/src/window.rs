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
        event_loop.spawn_app(app);
        Ok(())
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
    let Some(document) = web_sys::window().and_then(|window| window.document()) else {
        return;
    };
    let Some(body) = document.body() else {
        return;
    };
    let Ok(paragraph) = document.create_element("p") else {
        return;
    };
    paragraph.set_id("hive-error");
    paragraph.set_text_content(Some(message));
    // Inline style: the page's own CSS (a canvas that fills it) must not hide
    // the message, and the crate must not require a stylesheet.
    let _ = paragraph.set_attribute(
        "style",
        "position:fixed;top:0;left:0;right:0;margin:0;padding:1em;z-index:1;\
         background:#300;color:#fff;font-family:sans-serif",
    );
    let _ = body.append_child(&paragraph);
}
