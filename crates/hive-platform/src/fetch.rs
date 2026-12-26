//! What a page does with its server (ADR 0037): [`bytes`] fetches a file beside
//! it, [`wait`] sleeps without blocking the page's thread and [`reload_page`]
//! starts the page again.
//!
//! On native there is no page: [`bytes`] fails, [`wait`] returns at once and
//! [`reload_page`] does nothing, so a caller has no `cfg` of its own. It asks
//! [`IS_WEB`](crate::IS_WEB) before it relies on any of them.

use std::error::Error;
use std::fmt;
use std::time::Duration;

/// Why [`bytes`] has no file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FetchError(String);

impl fmt::Display for FetchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Error for FetchError {}

/// The content of the file at `url`, which may be relative to the page.
///
/// The browser is told to ask the server whether what it has cached is still
/// the file (cache mode `no-cache`), so that a new one is seen.
///
/// # Errors
///
/// A [`FetchError`] if the server cannot be reached, if it answers with a
/// status that is not a success, and always on native.
#[cfg_attr(not(target_arch = "wasm32"), allow(clippy::unused_async))]
pub async fn bytes(url: &str) -> Result<Vec<u8>, FetchError> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = url;
        Err(FetchError(
            "only a page fetches files, and this is not one".to_owned(),
        ))
    }
    #[cfg(target_arch = "wasm32")]
    {
        web::bytes(url).await
    }
}

/// Completes after `time`, while the page goes on. At once on native.
#[cfg_attr(not(target_arch = "wasm32"), allow(clippy::unused_async))]
pub async fn wait(time: Duration) {
    #[cfg(not(target_arch = "wasm32"))]
    let _ = time;
    #[cfg(target_arch = "wasm32")]
    web::wait(time).await;
}

/// Loads the page again, as the browser's reload does. Nothing on native.
pub fn reload_page() {
    #[cfg(target_arch = "wasm32")]
    web::reload_page();
}

#[cfg(target_arch = "wasm32")]
mod web {
    //! The browser's `fetch`, `setTimeout` and `location.reload`.

    use std::time::Duration;

    use js_sys::{Promise, Uint8Array};
    use wasm_bindgen::{JsCast, JsValue};
    use wasm_bindgen_futures::JsFuture;
    use web_sys::{Request, RequestCache, RequestInit, Response, Window};

    use super::FetchError;

    fn window() -> Result<Window, FetchError> {
        web_sys::window().ok_or_else(|| FetchError("there is no window".to_owned()))
    }

    fn thrown(value: &JsValue) -> FetchError {
        let message = value
            .dyn_ref::<js_sys::Error>()
            .map(|error| String::from(error.message()));
        FetchError(message.unwrap_or_else(|| format!("{value:?}")))
    }

    pub(super) async fn bytes(url: &str) -> Result<Vec<u8>, FetchError> {
        let init = RequestInit::new();
        init.set_cache(RequestCache::NoCache);
        let request = Request::new_with_str_and_init(url, &init).map_err(|e| thrown(&e))?;
        let response: Response = JsFuture::from(window()?.fetch_with_request(&request))
            .await
            .map_err(|e| thrown(&e))?
            .unchecked_into();
        if !response.ok() {
            return Err(FetchError(format!(
                "the server answered with the status {}",
                response.status()
            )));
        }
        let body = response.array_buffer().map_err(|e| thrown(&e))?;
        let buffer = JsFuture::from(body).await.map_err(|e| thrown(&e))?;
        Ok(Uint8Array::new(&buffer).to_vec())
    }

    /// Where no timer can be set it never completes, which ends the loop that
    /// waits: completing at once would make it spin.
    pub(super) async fn wait(time: Duration) {
        let millis = i32::try_from(time.as_millis()).unwrap_or(i32::MAX);
        let timer = Promise::new(&mut |resolve, _reject| {
            let set = web_sys::window().map(|window| {
                window.set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, millis)
            });
            if !matches!(set, Some(Ok(_))) {
                log::warn!("cannot set a timer: the page stops waiting");
            }
        });
        // The timer's promise is never rejected.
        let _ = JsFuture::from(timer).await;
    }

    pub(super) fn reload_page() {
        let reloaded = web_sys::window().map(|window| window.location().reload());
        if !matches!(reloaded, Some(Ok(()))) {
            log::warn!("cannot reload the page: reload it by hand");
        }
    }
}

#[cfg(all(test, feature = "window", not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::window::block_on;

    #[test]
    fn native_has_no_page() {
        let fetched = block_on(bytes("sandbox_game.wasm")).expect("native may block");
        assert!(fetched.is_err(), "{fetched:?}");
        // Returns at once: an hour would hang the test.
        block_on(wait(Duration::from_hours(1))).expect("native may block");
        reload_page();
    }
}
