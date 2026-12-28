//! Interrupted project upload retains previous accepted state and supports an explicit new attempt.

use alloc::sync::Arc;
use core::pin::Pin;
use core::task::{Context, Poll};
use std::env::current_dir;
use std::io::{Error, ErrorKind};

use axum::body::{Body, Bytes};
use axum::http::StatusCode;
use hyper::body::{Body as HttpBody, Frame};

use super::tests::{accepted, project_bytes, retained, upload};
use super::{State, dispatch};
use crate::fixture_checks::{Checked as _, check, check_eq};

/// Body yielding one prefix then a repeated connection-reset error.
struct InterruptedBody(
    /// Whether the sole successful prefix frame has already been yielded.
    bool,
);
impl HttpBody for InterruptedBody {
    /// Owned byte chunks matching the server body adapter.
    type Data = Bytes;
    /// Injected transport reset surfaced through bounded body collection.
    type Error = Error;

    /// Return the initial project magic once, then an injected reset on every poll.
    /// The unused task context is never parked. The first reset aborts replacement in
    /// [`interrupted_body_keeps_previous_upload_and_allows_explicit_retry`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/server/upload_failure_tests.rs).
    fn poll_frame(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        if self.0 {
            Poll::Ready(Some(Err(Error::new(
                ErrorKind::ConnectionReset,
                "injected upload disconnect",
            ))))
        } else {
            self.0 = true;
            Poll::Ready(Some(Ok(Frame::data(Bytes::from_static(b"EAVPROJ\0")))))
        }
    }
}

/// A disconnected upload retains the accepted project until a new explicit upload succeeds.
///
/// # Errors
/// Return request or receipt failures, changed identity or any unexpected job or status.
///
/// # Panics
/// The local Tokio test runtime requires the timer driver for body deadlines.
#[tokio::test]
async fn interrupted_body_keeps_previous_upload_and_allows_explicit_retry() -> Result<(), String> {
    let state = State::new(current_dir().checked()?)?;
    let bytes = project_bytes()?;
    let before = accepted(&state, Body::from(bytes.clone())).await?;
    let receipt = before.response().clone();
    let interrupted = upload(&state, Body::new(InterruptedBody(false)))?;
    check_eq!(
        dispatch(Arc::clone(&state), interrupted).await.status(),
        StatusCode::PAYLOAD_TOO_LARGE
    );
    let after = retained(&state)?;
    check_eq!(after.response(), &receipt);
    check!(Arc::ptr_eq(&before, &after));
    check!(state.inner.lock().checked()?.jobs.summaries().is_empty());
    let retry = accepted(&state, Body::from(bytes)).await?;
    check!(retry.response().project_id != before.response().project_id);
    check_eq!(retry.response().project_sha256, before.response().project_sha256);
    Ok(())
}
