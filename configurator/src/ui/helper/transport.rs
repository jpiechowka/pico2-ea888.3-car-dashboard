//! Common loopback fetch policy. Callers own deadlines, authentication and continuation epochs.
use js_sys::Reflect;
use wasm_bindgen::JsCast as _;
use wasm_bindgen_futures::JsFuture;
use web_sys::{AbortController, ReadableStreamDefaultReader, Request, RequestInit, Response};

/// Returns CORS fetch options using `method` and `abort`'s signal, omitting credentials, cache reuse and
/// redirects.
///
/// Callers supply fixed HTTP methods and attach authentication separately. No fetch or deadline is started
/// here.
pub(super) fn request_init(
    method: &str,
    abort: &AbortController,
) -> RequestInit {
    let init = RequestInit::new();
    init.set_method(method);
    init.set_signal(Some(&abort.signal()));
    init.set_mode(web_sys::RequestMode::Cors);
    init.set_credentials(web_sys::RequestCredentials::Omit);
    init.set_cache(web_sys::RequestCache::NoStore);
    init.set_redirect(web_sys::RequestRedirect::Error);
    init
}

/// Fetch `request` and return at most `max_bytes` response bytes. Only successful
/// HTTP statuses pass, except 409 when `accept_storage_conflict` requests its typed
/// body.
///
/// # Errors
/// Return sanitized diagnostics for network, abort, status, stream and size failures.
/// Caller owns the `AbortController` and deadline; dropping this future alone does
/// not request network cancellation. The reader lock is released on normal/error
/// completion, but this helper does not cancel the remaining body after oversize.
/// See [Fetch](https://fetch.spec.whatwg.org/) for abort and response semantics.
// CLIPPY-LOCAL W001 — Fetch and its stream reader settle on the requesting window.
#[expect(
    clippy::future_not_send,
    reason = "Fetch and its stream reader settle on the requesting window"
)]
pub(super) async fn fetch_bounded(
    request: &Request,
    max_bytes: usize,
    accept_storage_conflict: bool,
) -> Result<Vec<u8>, &'static str> {
    let response = JsFuture::from(
        web_sys::window()
            .ok_or("Browser window unavailable")?
            .fetch_with_request(request),
    )
    .await
    .map_err(|_exception| "Helper unreachable or request timed out. Check the local terminal, then reconnect.")?
    .dyn_into::<Response>()
    .map_err(|_exception| "Invalid helper response")?;
    if !(response.ok() || accept_storage_conflict && response.status() == 409) {
        return Err(match response.status() {
            400 => "HTTP 400. Request rejected. Check inputs and helper version before retrying.",
            403 => "HTTP 403. Session expired or origin rejected. Reconnect from Studio on port 8080.",
            404 => "HTTP 404. Operation or retained result unavailable. Reconnect to refresh.",
            409 => "HTTP 409. Job or state conflict. Reconnect to inspect the latest status.",
            410 => "HTTP 410. Retained result expired. Reconnect to refresh.",
            413 => "HTTP 413. Payload exceeds the helper limit. Check the project and helper version.",
            503 => "HTTP 503. Helper unavailable. Check the terminal and job ownership before retrying.",
            500..=599 => "Helper server error. Inspect its terminal and reconnect before starting another job.",
            _ => "Helper request failed. Check its terminal for details.",
        });
    }
    let stream = response.body().ok_or("Helper response body unavailable")?;
    let reader = stream
        .get_reader()
        .dyn_into::<ReadableStreamDefaultReader>()
        .map_err(|_exception| "Cannot read helper response")?;
    let mut bytes = Vec::new();
    let result = async {
        loop {
            let chunk = JsFuture::from(reader.read())
                .await
                .map_err(|_exception| "Helper response was interrupted")?;
            if Reflect::get(&chunk, &"done".into())
                .ok()
                .and_then(|flag| flag.as_bool())
                == Some(true)
            {
                break;
            }
            let value = Reflect::get(&chunk, &"value".into()).map_err(|_exception| "Invalid helper stream")?;
            let data = value
                .dyn_into::<js_sys::Uint8Array>()
                .map_err(|_exception| "Invalid helper byte stream")?;
            let count = usize::try_from(data.length()).map_err(|_overflow| "Invalid helper byte stream")?;
            let at = bytes.len();
            let end = at
                .checked_add(count)
                .filter(|length| *length <= max_bytes)
                .ok_or("Helper response exceeds the allowed size")?;
            bytes.resize(end, 0);
            data.copy_to(bytes.get_mut(at..end).ok_or("Invalid helper byte stream")?);
        }
        Ok(bytes)
    }
    .await;
    reader.release_lock();
    result
}
