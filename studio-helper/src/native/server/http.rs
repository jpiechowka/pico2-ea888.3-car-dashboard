//! HTTP framing and wire responses. Authorization remains in the dispatcher.
use core::future::poll_fn;
use core::pin::Pin;
use core::time::Duration;

use axum::body::{Body, HttpBody as _};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Request, Response, StatusCode};
use dashboard_helper_protocol::{Error, PollRequest};
use serde_json::{Value, json};
use tokio::time::{Instant, timeout_at};

use super::{ORIGINS, terminal};
/// Returns the sole UTF-8 value named `name` in `headers`, or `None` when missing,
/// non-text or repeated. Security-sensitive callers must treat absence as rejection.
///
/// Duplicate origin fields reject the connection. See
/// [`connect_refuses_ambiguous_authority_and_nonempty_body`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/tests.rs).
pub(super) fn one<'headers>(
    headers: &'headers HeaderMap,
    name: &str,
) -> Option<&'headers str> {
    let mut values = headers.get_all(name).iter();
    let first = values.next()?.to_str().ok()?;
    if values.next().is_some() { None } else { Some(first) }
}
/// Returns whether lowercase-hex 64-byte `actual` matches trusted `expected`.
///
/// Reject a malformed stored length before comparing. Equal-format input
/// uses a complete XOR fold, though length/format rejection is deliberately early.
///
/// A truncated expected token must fail. See
/// [`exact_capability_length_on_both_sides`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/http.rs).
pub(super) fn equal_capability(
    actual: &str,
    expected: &str,
) -> bool {
    actual.len() == 64
        && expected.len() == 64
        && actual
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        && actual
            .bytes()
            .zip(expected.bytes())
            .fold(0_u8, |difference, (left, right)| difference | (left ^ right))
            == 0
}

/// Return JSON `value` with `status`, no-store and response security headers.
///
/// Only a recognized `origin` receives CORS permission. Any supplied foreign
/// origin produces an empty forbidden response, including invalid header text.
/// This also protects direct response construction outside the dispatcher.
///
/// Malformed origins receive no CORS header. See
/// [`invalid_response_origins_fail_closed`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/http.rs).
pub(super) fn response(
    status: StatusCode,
    value: &Value,
    origin: Option<&str>,
) -> Response<Body> {
    let verified = origin.and_then(|candidate| ORIGINS.into_iter().find(|allowed| *allowed == candidate));
    let refused = origin.is_some() && verified.is_none();
    let mut reply = Response::new(if refused {
        Body::empty()
    } else {
        Body::from(value.to_string())
    });
    *reply.status_mut() = if refused { StatusCode::FORBIDDEN } else { status };
    for (key, header) in [
        ("content-type", "application/json; charset=utf-8"),
        ("cache-control", "no-store"),
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "no-referrer"),
        ("content-security-policy", "default-src 'none'; frame-ancestors 'none'"),
        ("connection", "close"),
    ] {
        reply
            .headers_mut()
            .extend([(Some(HeaderName::from_static(key)), HeaderValue::from_static(header))]);
    }
    if let Some(allowed) = verified {
        reply.headers_mut().extend([
            (
                Some(HeaderName::from_static("access-control-allow-origin")),
                HeaderValue::from_static(allowed),
            ),
            (
                Some(HeaderName::from_static("vary")),
                HeaderValue::from_static("Origin"),
            ),
        ]);
    }
    reply
}
/// Returns the standard one-field JSON error response for `code` and `status`,
/// forwarding already-admitted `origin` to [`response`].
///
/// Ambiguous authority returns no session identity. See
/// [`connect_refuses_ambiguous_authority_and_nonempty_body`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/tests.rs).
pub(super) fn error(
    status: StatusCode,
    code: &str,
    origin: Option<&str>,
) -> Response<Body> {
    // Keep requests, URIs and authorization headers out of diagnostics. Only
    // server-defined, bounded error codes may cross the terminal boundary.
    let reason = if code.len() <= 64 && code.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_') {
        code
    } else {
        "RequestRejected"
    };
    let hint = match status {
        StatusCode::FORBIDDEN => "Check loopback origin on port 8080 and reconnect",
        StatusCode::CONFLICT => "Refresh job and storage state before retrying",
        StatusCode::GONE => "Retained identity expired. Reconnect",
        StatusCode::SERVICE_UNAVAILABLE => "Check helper ownership and shutdown state",
        _ => "Review operation and protocol version",
    };
    terminal::record(
        if status.is_server_error() {
            terminal::Tone::Error
        } else {
            terminal::Tone::Warning
        },
        "http.rejected",
        &format!("status={} reason={reason} {hint}", status.as_u16()),
    );
    response(status, &json!({"error":code}), origin)
}
/// Return the response for a job-store `failure` and admitted `origin`.
/// Use 409 for conflicts, 410 for expiry and 404 for unavailable identities.
/// Other request contract violations use 400.
///
/// A stale project token cannot create a build. See
/// [`build_rejects_stale_token_and_closes_prerequisite_failure_without_artifact`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/tests.rs).
pub(super) fn store_error(
    failure: Error,
    origin: Option<&str>,
) -> Response<Body> {
    let status = match failure {
        Error::Busy | Error::Closed | Error::InvalidState => StatusCode::CONFLICT,
        Error::Expired => StatusCode::GONE,
        Error::NotFoundOrUnavailable => StatusCode::NOT_FOUND,
        Error::Schema | Error::Bounds | Error::ExpertRequired | Error::Clock | Error::SequenceExhausted => {
            StatusCode::BAD_REQUEST
        }
    };
    error(status, &failure.to_string(), origin)
}
/// Returns a validated polling request from exact decimal `after` and `limit`
/// parameters in `query`.
///
/// # Errors
/// Missing/duplicate/unknown keys, nondecimal/overflow values
/// and malformed pairs return schema errors; protocol range failures propagate.
///
/// An out-of-range event limit fails admission. See
/// [`duplicate_authority_query_and_restart_tokens_are_rejected`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/tests.rs).
pub(super) fn poll_query(query: Option<&str>) -> Result<PollRequest, Error> {
    let mut after = None;
    let mut limit = None;
    for pair in query.ok_or(Error::Schema)?.split('&') {
        let (key, value) = pair.split_once('=').ok_or(Error::Schema)?;
        if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(Error::Schema);
        }
        match key {
            "after" if after.is_none() => after = Some(value.parse().map_err(|_invalid| Error::Schema)?),
            "limit" if limit.is_none() => limit = Some(value.parse().map_err(|_invalid| Error::Schema)?),
            _ => return Err(Error::Schema),
        }
    }
    let request = PollRequest {
        after: after.ok_or(Error::Schema)?,
        limit: limit.ok_or(Error::Schema)?,
    };
    request.validate()?;
    Ok(request)
}

/// Return whether `headers` describe one supported body framing mode.
///
/// Reject concurrent transfer and length declarations, repeated declarations,
/// nondecimal lengths and unsupported transfer coding before reading bytes.
/// See [RFC 9112 section 6.3](https://www.rfc-editor.org/rfc/rfc9112.html#section-6.3).
///
/// Two lengths cannot count as no length. See
/// [`repeated_or_ambiguous_length_is_not_absence`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/http.rs).
pub(super) fn valid_framing(headers: &HeaderMap) -> bool {
    if headers.contains_key("transfer-encoding") {
        return !headers.contains_key("content-length") && one(headers, "transfer-encoding") == Some("chunked");
    }
    !headers.contains_key("content-length")
        || one(headers, "content-length")
            .is_some_and(|value| !value.is_empty() && value.bytes().all(|digit| digit.is_ascii_digit()))
}

/// Return at most `maximum` bytes of `body` within one ten-second deadline.
///
/// Cancellation drops collected bytes. Check wall time even when every poll
/// returns immediately, including empty frames that consume no byte budget.
///
/// # Errors
/// Return failure on timeout, trailers, read failure or oversize without a partial result.
///
/// # Panics
/// Requires a Tokio runtime with timers, supplied by the helper listener.
///
/// A reset before EOF cannot replace the last accepted upload. See
/// [`interrupted_body_keeps_previous_upload_and_allows_explicit_retry`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/upload_failure_tests.rs).
pub(super) async fn bounded_body(
    mut body: Body,
    maximum: usize,
) -> Result<Vec<u8>, ()> {
    let deadline = Instant::now().checked_add(Duration::from_secs(10)).ok_or(())?;
    timeout_at(deadline, async {
        let mut bytes = Vec::new();
        loop {
            let next = poll_fn(|context| Pin::new(&mut body).poll_frame(context)).await;
            if Instant::now() >= deadline {
                return Err(());
            }
            let Some(frame) = next else { return Ok(bytes) };
            let payload = frame.map_err(|_read| ())?;
            let data = payload.data_ref().ok_or(())?;
            if data.len() > maximum.saturating_sub(bytes.len()) {
                return Err(());
            }
            bytes.extend_from_slice(data);
        }
    })
    .await
    .map_err(|_deadline| ())?
}

/// Return true only if `body` ends without data or trailers before the deadline.
/// Errors and missing timer budget never count as a successful empty read.
///
/// # Panics
/// Requires a Tokio runtime with timers.
///
/// Connect rejects a one-byte body. See
/// [`connect_refuses_ambiguous_authority_and_nonempty_body`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/tests.rs).
pub(super) async fn empty_body(body: Body) -> bool { bounded_body(body, 0).await.is_ok() }

/// Return exact JSON `request` bytes up to `maximum` bytes.
///
/// # Errors
/// Use 400 on conflicting framing, 415 on unsupported media type,
/// and 413 with `bound_code` on declared or actual size, timeout or read failure.
///
/// # Panics
/// Requires a Tokio runtime with timers.
///
/// A declared length cannot coexist with transfer coding. See
/// [`repeated_or_ambiguous_length_is_not_absence`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/http.rs).
pub(super) async fn json_body(
    request: Request<Body>,
    maximum: usize,
    bound_code: &'static str,
) -> Result<Vec<u8>, (StatusCode, &'static str)> {
    request_bytes(
        request,
        maximum,
        bound_code,
        bound_code,
        "application/json",
        "ExpectedJson",
    )
    .await
}

/// Return the bounded body of a `request` of type `media` up to `maximum` bytes.
/// Check both declared and actual length before dispatch.
///
/// # Errors
/// Return 400 on conflicting lengths, 415 with `media_error` for the wrong type,
/// or 413 with `declared_error` or `body_error` on declared or actual size/read failure.
/// See [`declared_length_must_match_collected_bytes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/admission_tests.rs).
///
/// # Panics
/// The caller supplies the Tokio timer driver.
pub(super) async fn request_bytes(
    request: Request<Body>,
    maximum: usize,
    declared_error: &'static str,
    body_error: &'static str,
    media: &str,
    media_error: &'static str,
) -> Result<Vec<u8>, (StatusCode, &'static str)> {
    if !valid_framing(request.headers()) {
        return Err((StatusCode::BAD_REQUEST, "InvalidFraming"));
    }
    if one(request.headers(), "content-type") != Some(media) {
        return Err((StatusCode::UNSUPPORTED_MEDIA_TYPE, media_error));
    }
    let declared = one(request.headers(), "content-length")
        .map(str::parse::<usize>)
        .transpose()
        .map_err(|_overflow| (StatusCode::PAYLOAD_TOO_LARGE, declared_error))?;
    if declared.is_some_and(|bytes| bytes > maximum) {
        return Err((StatusCode::PAYLOAD_TOO_LARGE, declared_error));
    }
    let bytes = bounded_body(request.into_body(), maximum)
        .await
        .map_err(|()| (StatusCode::PAYLOAD_TOO_LARGE, body_error))?;
    if declared.is_some_and(|count| bytes.len() != count) {
        return Err((StatusCode::BAD_REQUEST, "InvalidFraming"));
    }
    Ok(bytes)
}
#[cfg(test)]
mod tests {
    //! Exercise raw frame handling without opening a socket or starting the helper.
    use serde_json::Value;

    use super::{Body, HeaderMap, Request, StatusCode, equal_capability, json_body, response};
    use crate::fixture_checks::{Checked as _, check, check_eq};

    /// A truncated expected secret must not authorize its complete prefix.
    ///
    /// # Errors
    /// Return an error if a wrong-length token compares equal.
    #[test]
    fn exact_capability_length_on_both_sides() -> Result<(), String> {
        let valid = "a".repeat(64);
        check!(equal_capability(&valid, &valid));
        for length in [0_usize, 1, 63, 65] {
            check!(
                !equal_capability(&valid, &"a".repeat(length)),
                "expected bytes {length}"
            );
        }
        Ok(())
    }

    /// Reject conflicting transfer and length evidence before reading any JSON bytes.
    ///
    /// # Errors
    /// Return construction failure or unexpected framing admission.
    ///
    /// # Panics
    /// The test runtime requires the local Tokio timer driver.
    #[tokio::test]
    async fn repeated_or_ambiguous_length_is_not_absence() -> Result<(), String> {
        for (key, value) in [
            ("content-length", "2"),
            ("content-length", "16"),
            ("transfer-encoding", "chunked"),
        ] {
            let request = Request::builder()
                .header("content-type", "application/json")
                .header("content-length", "2")
                .header(key, value)
                .body(Body::from("{}"))
                .checked()?;
            check_eq!(
                json_body(request, 8, "limit").await,
                Err((StatusCode::BAD_REQUEST, "InvalidFraming"))
            );
        }
        Ok(())
    }

    /// A rejected origin must never panic or create permission headers.
    ///
    /// # Errors
    /// Return an error on origin reflection, CORS or caching drift.
    #[test]
    fn invalid_response_origins_fail_closed() -> Result<(), String> {
        for origin in ["https://unrelated.invalid", "bad\r\nvalue"] {
            let result = response(StatusCode::OK, &Value::Null, Some(origin));
            let headers: &HeaderMap = result.headers();
            check!(!headers.contains_key("access-control-allow-origin"));
            check_eq!(result.status(), StatusCode::FORBIDDEN);
            check_eq!(headers.get("cache-control").checked()?, "no-store");
        }
        Ok(())
    }
}
