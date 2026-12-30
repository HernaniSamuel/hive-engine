//! Copying text to the system's clipboard: [`Clipboard::copy`] asks for it and
//! [`Clipboard::poll`] says how it went.
//!
//! The two calls are apart because a browser answers later, through a promise;
//! on native the answer is there as soon as `copy` returns. Nothing is read
//! from the clipboard.
//!
//! Native: `arboard`, which reaches the clipboard of Windows, macOS and X11
//! (Wayland through `XWayland`). Keep the [`Clipboard`] for as long as the
//! window lives: on X11 the program that copied is the one that serves the
//! text to whoever pastes it.
//!
//! Web: `navigator.clipboard.writeText`. The browser has it only on a secure
//! page (HTTPS, or the machine's own `localhost`), and may refuse a call that
//! no press of the user is behind, so call [`Clipboard::copy`] soon after the
//! click. Safari may take a copy only inside the click's own handler, and then
//! refuses one made in the next frame.

use std::fmt;

/// The system's clipboard, to copy text to.
///
/// Making one touches nothing of the system: that waits for the first
/// [`Clipboard::copy`].
#[derive(Default)]
pub struct Clipboard {
    #[cfg(not(target_arch = "wasm32"))]
    system: native::System,
    #[cfg(target_arch = "wasm32")]
    system: web::System,
}

impl Clipboard {
    /// Puts `text` on the clipboard, in place of what is there. How it went
    /// comes from [`Clipboard::poll`], which from now on says nothing of the
    /// copies asked for before this one.
    pub fn copy(&mut self, text: String) {
        self.system.copy(text);
    }

    /// How the last [`Clipboard::copy`] went: `None` while the answer has not
    /// come, after it was given once, and when nothing was copied. A failure is
    /// a message for the log, and leaves the clipboard without the text.
    pub fn poll(&mut self) -> Option<Result<(), String>> {
        self.system.poll()
    }
}

impl fmt::Debug for Clipboard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The system's object says nothing about itself.
        f.debug_struct("Clipboard").finish_non_exhaustive()
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    //! `arboard`, one object from the first copy that could make it.

    #[derive(Default)]
    pub(super) struct System {
        /// Kept once made (see the module above, on X11). A failure to make it
        /// is not kept: the next copy tries again.
        board: Option<arboard::Clipboard>,
        answer: Option<Result<(), String>>,
    }

    impl System {
        pub(super) fn copy(&mut self, text: String) {
            self.answer = Some(self.write(text).map_err(|error| error.to_string()));
        }

        pub(super) fn poll(&mut self) -> Option<Result<(), String>> {
            self.answer.take()
        }

        fn write(&mut self, text: String) -> Result<(), arboard::Error> {
            let board = match &mut self.board {
                Some(board) => board,
                none => none.insert(arboard::Clipboard::new()?),
            };
            board.set_text(text)
        }
    }
}

#[cfg(target_arch = "wasm32")]
mod web {
    //! `navigator.clipboard.writeText` and the promise that answers it.

    use std::cell::RefCell;
    use std::rc::Rc;

    use wasm_bindgen::{JsCast, JsValue};
    use wasm_bindgen_futures::{JsFuture, spawn_local};

    /// Where the promise of one copy leaves its answer.
    type Answer = Rc<RefCell<Option<Result<(), String>>>>;

    #[derive(Default)]
    pub(super) struct System {
        /// The last copy's. A new copy takes a new one, so that the late answer
        /// of an older copy goes nowhere.
        answer: Answer,
    }

    impl System {
        // The signature of native's, where `arboard` takes the text.
        #[allow(clippy::needless_pass_by_value)]
        pub(super) fn copy(&mut self, text: String) {
            self.answer = Answer::default();
            let Some(clipboard) = clipboard() else {
                *self.answer.borrow_mut() = Some(Err(
                    "this page has no clipboard: the browser gives one only to a secure page \
                     (HTTPS or localhost)"
                        .to_owned(),
                ));
                return;
            };
            // Called now, not inside the task: the browser looks for the user's
            // press at the call.
            let written = JsFuture::from(clipboard.write_text(&text));
            let answer = Rc::clone(&self.answer);
            spawn_local(async move {
                let result = written.await.map(drop).map_err(|error| thrown(&error));
                *answer.borrow_mut() = Some(result);
            });
        }

        pub(super) fn poll(&mut self) -> Option<Result<(), String>> {
            self.answer.borrow_mut().take()
        }
    }

    /// The page's clipboard. A page that is not secure has no
    /// `navigator.clipboard`, though its binding says it always does, and a
    /// call on it would throw.
    fn clipboard() -> Option<web_sys::Clipboard> {
        let clipboard = web_sys::window()?.navigator().clipboard();
        let value: &JsValue = clipboard.as_ref();
        (!value.is_undefined()).then_some(clipboard)
    }

    /// The message of what `writeText` rejects with, a `DOMException`.
    fn thrown(value: &JsValue) -> String {
        value.dyn_ref::<web_sys::DomException>().map_or_else(
            || format!("{value:?}"),
            |error| format!("{}: {}", error.name(), error.message()),
        )
    }
}
