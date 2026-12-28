//! Dispatcher regressions using in-memory bodies and fresh independent sessions.
use alloc::sync::Arc;
use std::env::current_dir;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use dashboard_helper_protocol::Error;

use super::{AUTHORITY, ORIGINS, State, dispatch};
use crate::fixture_checks::{Checked as _, check, check_eq};

/// Refuse an inconsistent length even when a direct caller supplied otherwise valid JSON.
/// Hyper normally enforces this boundary on the socket.
///
/// # Errors
/// Return an unexpected route or framing status, including a partial dispatch.
///
/// # Panics
/// The local Tokio test runtime requires the timer driver for body deadlines.
#[tokio::test]
async fn declared_length_must_match_collected_bytes() -> Result<(), String> {
    let state = State::new(current_dir().checked()?)?;
    for (route, media) in [
        ("/api/v1/builds", "application/json"),
        ("/api/v1/projects", "application/octet-stream"),
    ] {
        for length in ["1", "3"] {
            let request = Request::builder()
                .method("POST")
                .uri(route)
                .header("host", AUTHORITY)
                .header("origin", ORIGINS[0])
                .header("x-studio-capability", &state.capability)
                .header("content-type", media)
                .header("content-length", length)
                .body(Body::from("{}"))
                .checked()?;
            let reply = dispatch(Arc::clone(&state), request).await;
            check_eq!(reply.status(), StatusCode::BAD_REQUEST);
            let bytes = super::http::bounded_body(reply.into_body(), 4096).await.checked()?;
            check_eq!(bytes.as_slice(), br#"{"error":"InvalidFraming"}"#);
        }
    }
    check!(state.inner.lock().checked()?.jobs.summaries().is_empty());
    check!(state.inner.lock().checked()?.project.is_none());
    Ok(())
}

/// A poisoned status mutex must fail closed even after a request passed its initial check.
///
/// # Errors
/// Return failure if the intended poison is lost or a fresh summary can be read.
#[test]
fn summary_rechecks_owner_after_dispatch_admission() -> Result<(), String> {
    use core::panic::AssertUnwindSafe;
    use std::panic::{catch_unwind, resume_unwind};

    let state = State::new(current_dir().checked()?)?;
    let id = dashboard_helper_protocol::JobId::new("e".repeat(32)).checked()?;
    let failed = catch_unwind(AssertUnwindSafe(|| {
        if let Ok(_hold) = state.inner.lock() {
            resume_unwind(Box::new("lost worker"));
        }
    }));
    check!(failed.is_err() && state.inner.is_poisoned());
    check!(matches!(super::summary(&state, &id), Err(Error::InvalidState)));
    Ok(())
}
