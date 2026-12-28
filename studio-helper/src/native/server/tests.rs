//! HTTP authority, bounded admission, retained-output and cancellation ownership regressions without physical devices.

use alloc::sync::Arc;
use core::time::Duration;
use std::env::{current_dir, temp_dir};
use std::sync::mpsc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use dashboard_config::startup::StartupProfile;
use dashboard_config::{default_config, validate};
use dashboard_config_tools::project::{ExportMode, Project};
use dashboard_helper_protocol::{
    ArtifactId,
    ArtifactSummary,
    BuildOptions,
    Error,
    JobId,
    MAX_UF2_BYTES,
    OperationKind,
    PROJECT_UPLOAD_BYTES,
    PollRequest,
    ProjectBuildRequest,
    ProjectUploadResponse,
    Sha256,
    StageState,
    TerminalCause,
    Wire as _,
    decode,
    diagnostics,
    encode,
    normalize,
};
use serde_json::{Value, from_slice, json};
use tokio::spawn;
use tokio::sync::oneshot;
use tokio::time::timeout;

use super::super::artifacts::Artifact;
use super::super::build_input::UploadedProject;
use super::super::random_hex;
use super::http::{bounded_body, poll_query};
use super::operations::start_build;
use super::{AUTHORITY, ORIGINS, State, dispatch, read_build_storage, summary};
use crate::fixture_checks::{Checked as _, check, check_eq};

/// Return a converted-only encoding of the validated default dashboard and startup profile.
///
/// The missing-root build test uses this default project before prerequisite rejection. See
/// [`browser_poll_preflight_and_typed_build_route`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/server/tests.rs).
///
/// # Errors
/// Return validation or encoding failures before any request is built.
pub(super) fn project_bytes() -> Result<Vec<u8>, String> {
    let config = validate(default_config()).checked()?;
    Project::new(&config, StartupProfile::default(), None)
        .checked()?
        .encode(ExportMode::ConvertedOnly)
        .checked()
}

/// Return an authorized binary project request with `body` for `state`.
///
/// A reset after the magic prefix fails without publishing replacement bytes in
/// [`interrupted_body_keeps_previous_upload_and_allows_explicit_retry`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/server/upload_failure_tests.rs).
///
/// # Errors
/// Return the request construction failure if a fixture header is invalid.
pub(super) fn upload(
    state: &State,
    body: Body,
) -> Result<Request<Body>, String> {
    Request::builder()
        .uri("/api/v1/projects")
        .method("POST")
        .header("host", AUTHORITY)
        .header("origin", ORIGINS[0])
        .header("x-studio-capability", &state.capability)
        .header("content-type", "application/octet-stream")
        .body(body)
        .checked()
}

/// Return a reference-counted snapshot of the currently accepted project in `state`.
///
/// The failed retry preserves the exact allocation in
/// [`interrupted_body_keeps_previous_upload_and_allows_explicit_retry`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/server/upload_failure_tests.rs).
///
/// # Errors
/// Return a poisoned owner or missing project without manufacturing a replacement.
pub(super) fn retained(state: &State) -> Result<Arc<UploadedProject>, String> {
    let inner = state.inner.lock().checked()?;
    let project = Arc::clone(inner.project.as_ref().checked()?);
    drop(inner);
    Ok(project)
}

/// Submit `body` in `state` and return the snapshot bound to the complete 201 receipt.
///
/// Identical bytes receive a fresh project token but the same project digest in
/// [`project_upload_is_bounded_and_replacement_gets_a_new_token`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/server/tests.rs).
///
/// # Errors
/// Return request or response errors, a missing project or mismatched identities.
///
/// # Panics
/// The HTTP deadline requires a Tokio timer driver.
pub(super) async fn accepted(
    state: &Arc<State>,
    body: Body,
) -> Result<Arc<UploadedProject>, String> {
    let result = dispatch(Arc::clone(state), upload(state, body)?).await;
    check_eq!(result.status(), StatusCode::CREATED);
    let bytes = bounded_body(result.into_body(), ProjectUploadResponse::MAX_BYTES)
        .await
        .checked()?;
    let receipt: ProjectUploadResponse = decode(&bytes).checked()?;
    let project = retained(state)?;
    check_eq!(receipt.session_id, state.session);
    check_eq!(&receipt, project.response());
    Ok(project)
}

/// Slow blocking storage keeps its activity permit through HTTP cancellation without locking status reads.
///
/// # Errors
/// Return a fixture failure, timeout, lost signal or premature release of the blocking permit.
///
/// # Panics
/// The local Tokio test runtime requires the timer driver for request deadlines.
#[tokio::test]
async fn slow_storage_read_does_not_hold_status_owner() -> Result<(), String> {
    let state = State::new(current_dir().checked()?)?;
    let (entered, ready) = oneshot::channel();
    let (finished, completion) = oneshot::channel();
    let (release, wait) = mpsc::channel();
    let reader = spawn(read_build_storage(Arc::clone(&state), move |_, _| {
        entered.send(()).map_err(|()| "storage observer disconnected")?;
        wait.recv_timeout(Duration::from_secs(3)).checked()?;
        finished.send(()).map_err(|()| "completion observer disconnected")?;
        Err("injected read failure".into())
    }));
    timeout(Duration::from_secs(3), ready).await.checked()?.checked()?;
    drop(state.inner.try_lock().checked()?);
    check!(matches!(state.reserve(), Err(Error::Busy)));
    let request = Request::builder()
        .uri("/api/v1/session")
        .header("host", AUTHORITY)
        .header("origin", ORIGINS[0])
        .header("x-studio-capability", &state.capability)
        .body(Body::empty())
        .checked()?;
    check_eq!(
        timeout(Duration::from_secs(1), dispatch(Arc::clone(&state), request))
            .await
            .checked()?
            .status(),
        StatusCode::OK
    );
    // Dropping a timed-out HTTP future cannot release a blocking reader's
    // permit. A replacement request stays bounded until the real work ends.
    reader.abort();
    check!(reader.await.err().checked()?.is_cancelled());
    check!(matches!(state.reserve(), Err(Error::Busy)));
    release.send(()).checked()?;
    timeout(Duration::from_secs(1), completion).await.checked()?.checked()?;
    let permit = timeout(Duration::from_secs(1), state.activity.acquire())
        .await
        .checked()?
        .checked()?;
    drop(permit);

    Ok(())
}

/// Flash-history cleanup rejects missing capability and an existing unclosed operation before worker launch.
///
/// # Errors
/// Return an unexpected flash-cleanup status or launch, or the failed fixture operation.
///
/// # Panics
/// The local Tokio test runtime requires the timer driver for request deadlines.
#[tokio::test]
async fn cleanup_requires_authority_and_a_closed_operation() -> Result<(), String> {
    cleanup_admission("/api/v1/flash-attempts/cleanup").await
}

/// Build cleanup enforces the same authority and closed-job admission boundary as flash-history cleanup.
///
/// # Errors
/// Return an unexpected build-cleanup status or launch, or the failed fixture operation.
///
/// # Panics
/// The local Tokio test runtime requires the timer driver for request deadlines.
#[tokio::test]
async fn build_cleanup_requires_authority_and_a_closed_operation() -> Result<(), String> {
    cleanup_admission("/api/v1/build-attempts/cleanup").await
}

/// Verify `route` refuses unauthorized cleanup and conflicts with an unclosed build.
///
/// Build cleanup sees the same open-job conflict as flash cleanup in
/// [`build_cleanup_requires_authority_and_a_closed_operation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/server/tests.rs).
///
/// # Errors
/// Return the failed fixture operation or any unexpected status or worker launch.
///
/// # Panics
/// HTTP request deadlines require a Tokio runtime with timers.
async fn cleanup_admission(route: &str) -> Result<(), String> {
    let state = State::new(current_dir().checked()?)?;
    let body = json!({"attempts":["1".repeat(32)]}).to_string();
    let unauthenticated = Request::builder()
        .method("POST")
        .uri(route)
        .header("host", AUTHORITY)
        .header("origin", ORIGINS[0])
        .header("content-type", "application/json")
        .body(Body::from(body.clone()))
        .checked()?;
    check_eq!(
        dispatch(Arc::clone(&state), unauthenticated).await.status(),
        StatusCode::FORBIDDEN
    );
    let active = state
        .inner
        .lock()
        .checked()?
        .jobs
        .start(JobId::new("2".repeat(32)).checked()?, OperationKind::Build, None)
        .checked()?;
    check!(!active.events_closed);
    let authorized = Request::builder()
        .method("POST")
        .uri(route)
        .header("host", AUTHORITY)
        .header("origin", ORIGINS[0])
        .header("content-type", "application/json")
        .header("x-studio-capability", &state.capability)
        .body(Body::from(body))
        .checked()?;
    check_eq!(
        dispatch(Arc::clone(&state), authorized).await.status(),
        StatusCode::CONFLICT
    );
    let owner = state.inner.lock().checked()?;
    check!(owner.worker.is_none());
    check_eq!(owner.jobs.summaries(), [active]);
    drop(owner);
    Ok(())
}

/// Legacy/non-W board acknowledgement fails wire admission; valid W spelling proceeds only to unavailable artifact
/// lookup.
///
/// # Errors
/// Return request failures or an unexpected board, lookup, job or worker disposition.
///
/// # Panics
/// The local Tokio test runtime requires the timer driver for request deadlines.
#[tokio::test]
async fn flash_route_requires_w_consent_before_artifact_lookup_or_work() -> Result<(), String> {
    let state = State::new(current_dir().checked()?)?;
    let mut body = json!({
        "artifact_id": "a".repeat(64),
        "device_id": "b".repeat(32),
        "editor_revision": 1_u64,
        "project_sha256": "c".repeat(64),
        "config_sha256": "d".repeat(64),
        "expected_options": BuildOptions::default(),
        "retry_of": null,
        "board_acknowledgement": {
            "device_id": "b".repeat(32),
            "session_id": state.session,
            "information_sha256": "e".repeat(64),
            "board": "genuine_pico2_w"
        }
    });
    for (board, expected) in [
        ("genuine_pico2", StatusCode::BAD_REQUEST),
        ("unknown", StatusCode::BAD_REQUEST),
        ("genuine_pico2_w", StatusCode::NOT_FOUND),
    ] {
        *body.pointer_mut("/board_acknowledgement/board").checked()? = json!(board);
        let request = Request::builder()
            .method("POST")
            .uri("/api/v1/flashes")
            .header("host", AUTHORITY)
            .header("origin", ORIGINS[0])
            .header("x-studio-capability", &state.capability)
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .checked()?;
        check_eq!(dispatch(Arc::clone(&state), request).await.status(), expected);
        let inner = state.inner.lock().checked()?;
        check!(inner.jobs.summaries().is_empty());
        check!(inner.worker.is_none());
        drop(inner);
    }
    Ok(())
}

/// Diagnostic relay rejects foreign origin/capability, oversize and private-message-shaped input without creating
/// jobs.
///
/// # Errors
/// Return request failures or an unexpected relay status or job admission.
///
/// # Panics
/// The local Tokio test runtime requires the timer driver for request deadlines.
#[tokio::test]
async fn diagnostics_route_requires_authority_and_bounds_without_jobs() -> Result<(), String> {
    let state = State::new(current_dir().checked()?)?;
    let good = json!({"version":1_u8,"events":[{
        "severity":"Warn","category":"Storage","code":"storage.failed",
        "workspace":"Diagnostics","sequence":"1","client_elapsed_ms":"0",
        "accepted_revision":"0"}]})
    .to_string();
    for (capability, origin, body, expected) in [
        ("", ORIGINS[0], good.clone(), StatusCode::FORBIDDEN),
        (
            state.capability.as_str(),
            "http://localhost:8081",
            good.clone(),
            StatusCode::FORBIDDEN,
        ),
        (
            state.capability.as_str(),
            ORIGINS[0],
            "x".repeat(diagnostics::REQUEST_BYTES.strict_add(1)),
            StatusCode::PAYLOAD_TOO_LARGE,
        ),
        (
            state.capability.as_str(),
            ORIGINS[0],
            "{\"message\":\"secret\"}".into(),
            StatusCode::BAD_REQUEST,
        ),
        (state.capability.as_str(), ORIGINS[0], good, StatusCode::OK),
    ] {
        let request = Request::builder()
            .method("POST")
            .uri("/api/v1/diagnostics")
            .header("host", AUTHORITY)
            .header("origin", origin)
            .header("x-studio-capability", capability)
            .header("content-type", "application/json")
            .body(Body::from(body))
            .checked()?;
        check_eq!(dispatch(Arc::clone(&state), request).await.status(), expected);
    }
    check!(state.inner.lock().checked()?.jobs.summaries().is_empty());
    Ok(())
}

/// Re-uploading identical valid bytes issues a fresh token.
///
/// Empty or invalid bytes at the size limit reach project validation. An extra
/// byte fails the HTTP bound. Rejected and busy uploads preserve the same snapshot.
///
/// # Errors
/// Return a failed encode, request or receipt, or unexpected identity or status.
///
/// # Panics
/// The local Tokio test runtime requires the timer driver for request deadlines.
#[tokio::test]
async fn project_upload_is_bounded_and_replacement_gets_a_new_token() -> Result<(), String> {
    let state = State::new(current_dir().checked()?)?;
    let bytes = project_bytes()?;
    let first = accepted(&state, Body::from(bytes.clone())).await?;
    let second = accepted(&state, Body::from(bytes.clone())).await?;
    check!(first.response().project_id != second.response().project_id);
    check_eq!(first.response().project_sha256, second.response().project_sha256);
    for (length, status) in [
        (0_usize, StatusCode::BAD_REQUEST),
        (PROJECT_UPLOAD_BYTES, StatusCode::BAD_REQUEST),
        (PROJECT_UPLOAD_BYTES.strict_add(1), StatusCode::PAYLOAD_TOO_LARGE),
    ] {
        let request = upload(&state, Body::from(vec![0_u8; length]))?;
        check_eq!(
            dispatch(Arc::clone(&state), request).await.status(),
            status,
            "length {length}"
        );
        let after = retained(&state)?;
        check_eq!(after.response().project_id, second.response().project_id);
        check!(Arc::ptr_eq(&after, &second));
    }
    let permit = state.reserve().checked()?;
    let busy = upload(&state, Body::from(bytes))?;
    check_eq!(dispatch(Arc::clone(&state), busy).await.status(), StatusCode::CONFLICT);
    drop(permit);
    check!(Arc::ptr_eq(&retained(&state)?, &second));
    check!(state.inner.lock().checked()?.jobs.summaries().is_empty());
    Ok(())
}

/// Stale project digest fails before job admission; a missing prerequisite closes failure without storage/artifact
/// publication.
///
/// # Errors
/// Return a failed fixture or an unexpected job, stage, storage or artifact result.
///
/// # Panics
/// The local Tokio test runtime requires the timer driver for request deadlines.
#[tokio::test]
async fn build_rejects_stale_token_and_closes_prerequisite_failure_without_artifact() -> Result<(), String> {
    let repo = temp_dir().join(format!("studio-missing-{}", random_hex::<16>().checked()?));
    check!(!repo.exists());
    let state = State::new(repo.clone())?;
    let bytes = project_bytes()?;
    let project = UploadedProject::admit(state.session.clone(), bytes).checked()?;
    let mut request = ProjectBuildRequest {
        editor_revision: 7,
        project_id: project.response().project_id.clone(),
        project_sha256: project.response().project_sha256.clone(),
        options: BuildOptions::default(),
        retry_of: None,
    };
    state.inner.lock().checked()?.project = Some(Arc::new(project));
    request.project_sha256 = Sha256::new("0".repeat(64)).checked()?;
    check_eq!(
        start_build(Arc::clone(&state), request.clone()).await.err().checked()?,
        Error::Schema
    );
    check!(state.inner.lock().checked()?.jobs.summaries().is_empty());
    request.project_sha256 = retained(&state)?.response().project_sha256.clone();
    let job = start_build(Arc::clone(&state), request).await.checked()?;
    let worker = state.inner.lock().checked()?.worker.take().checked()?;
    worker.await.checked()?;
    let result = summary(&state, &job.job_id).checked()?;
    check!(result.events_closed);
    check!(result.artifact_id.is_none());
    check_eq!(result.terminal_cause, Some(TerminalCause::Failed));
    check_eq!(result.stages.first().checked()?.state, StageState::Failed);
    check_eq!(result.stages.get(1).checked()?.state, StageState::Skipped);
    check!(!repo.exists(), "prerequisite failure must not reserve snapshot storage");
    Ok(())
}

/// Event preflight enforces typed query bounds; a typed build request admits a job that closes on missing
/// prerequisites.
///
/// # Errors
/// Return preflight, upload, build or job-closure discrepancies and fixture failures.
///
/// # Panics
/// The local Tokio test runtime requires the timer driver for request deadlines.
#[tokio::test]
async fn browser_poll_preflight_and_typed_build_route() -> Result<(), String> {
    let repo = temp_dir().join(format!("studio-missing-{}", random_hex::<16>().checked()?));
    check!(!repo.exists());
    let state = State::new(repo.clone())?;
    for (query, status) in [
        ("after=0&limit=128", StatusCode::NO_CONTENT),
        ("after=0&limit=129", StatusCode::FORBIDDEN),
    ] {
        let request = Request::builder()
            .uri(format!("/api/v1/jobs/{}/events?{query}", "1".repeat(32)))
            .method("OPTIONS")
            .header("host", AUTHORITY)
            .header("origin", ORIGINS[0])
            .header("access-control-request-method", "GET")
            .header("access-control-request-headers", "x-studio-capability")
            .body(Body::empty())
            .checked()?;
        check_eq!(dispatch(Arc::clone(&state), request).await.status(), status);
    }
    let bytes = project_bytes()?;
    let upload = UploadedProject::admit(state.session.clone(), bytes).checked()?;
    let body = ProjectBuildRequest {
        editor_revision: 1,
        project_id: upload.response().project_id.clone(),
        project_sha256: upload.response().project_sha256.clone(),
        options: BuildOptions::default(),
        retry_of: None,
    };
    state.inner.lock().checked()?.project = Some(Arc::new(upload));
    let request = Request::builder()
        .uri("/api/v1/builds")
        .method("POST")
        .header("host", AUTHORITY)
        .header("origin", ORIGINS[0])
        .header("x-studio-capability", &state.capability)
        .header("content-type", "application/json")
        .body(Body::from(encode(&body).checked()?))
        .checked()?;
    check_eq!(
        dispatch(Arc::clone(&state), request).await.status(),
        StatusCode::ACCEPTED
    );
    let worker = state.inner.lock().checked()?.worker.take().checked()?;
    worker.await.checked()?;
    check!(
        state
            .inner
            .lock()
            .checked()?
            .jobs
            .summaries()
            .first()
            .checked()?
            .events_closed
    );
    check!(!repo.exists());
    Ok(())
}

/// Authorized download returns exact retained bytes even without a live flashing lease; missing capability is
/// forbidden.
///
/// # Errors
/// Return construction errors, an unexpected lease, or a status, header or byte mismatch.
///
/// # Panics
/// The local Tokio test runtime requires the timer driver for request deadlines.
#[tokio::test]
async fn artifact_download_requires_capability_and_uses_retained_bytes() -> Result<(), String> {
    let state = State::new(current_dir().checked()?)?;
    let hash = Sha256::new("1".repeat(64)).checked()?;
    let id = ArtifactId::new("2".repeat(64)).checked()?;
    let metadata = ArtifactSummary {
        artifact_id: id.clone(),
        session_id: state.session.clone(),
        editor_revision: 1,
        project_sha256: hash.clone(),
        config_sha256: hash.clone(),
        startup_profile_sha256: hash.clone(),
        startup_asset_sha256: hash.clone(),
        source_sha256: hash.clone(),
        elf_sha256: hash.clone(),
        uf2_sha256: hash.clone(),
        converter_sha256: hash,
        options: normalize(&BuildOptions::default()).checked()?,
        uf2_bytes: 512,
        hardware_qualified: false,
        flash_ready: false,
    };
    state.inner.lock().checked()?.artifacts.push(Artifact {
        summary: metadata,
        uf2: vec![7; 512].into(),
        lease: None,
    });
    let failure = state
        .inner
        .lock()
        .checked()?
        .artifacts
        .first()
        .checked()?
        .verify_lease()
        .err()
        .checked()?;
    check_eq!(failure, "Artifact has no retained native lease");
    for authorized in [false, true] {
        let mut builder = Request::builder()
            .uri(format!("/api/v1/artifacts/{}/uf2", id.as_str()))
            .header("host", AUTHORITY)
            .header("origin", ORIGINS[0]);
        if authorized {
            builder = builder.header("x-studio-capability", &state.capability);
        }
        let result = dispatch(Arc::clone(&state), builder.body(Body::empty()).checked()?).await;
        check_eq!(
            result.status(),
            if authorized {
                StatusCode::OK
            } else {
                StatusCode::FORBIDDEN
            }
        );
        if authorized {
            check_eq!(result.headers().get("content-length").checked()?, "512");
            check_eq!(result.headers().get("cache-control").checked()?, "no-store");
            check_eq!(
                bounded_body(result.into_body(), MAX_UF2_BYTES).await.checked()?,
                vec![7; 512]
            );
        }
    }
    Ok(())
}

/// Unknown selected device ID rejects inspection before job admission or native work.
///
/// # Errors
/// Return request failures, unexpected device admission or job creation.
///
/// # Panics
/// The local Tokio test runtime requires the timer driver for request deadlines.
#[tokio::test]
async fn device_inspection_requires_cached_selected_id() -> Result<(), String> {
    let state = State::new(current_dir().checked()?)?;
    let request = Request::builder()
        .uri(format!("/api/v1/devices/{}/inspect", "1".repeat(32)))
        .method("POST")
        .header("host", AUTHORITY)
        .header("origin", ORIGINS[0])
        .header("x-studio-capability", &state.capability)
        .body(Body::empty())
        .checked()?;
    check_eq!(
        dispatch(Arc::clone(&state), request).await.status(),
        StatusCode::NOT_FOUND
    );
    check!(state.inner.lock().checked()?.jobs.summaries().is_empty());
    Ok(())
}

/// Ambiguous headers and a nonempty connect request never return session credentials.
///
/// # Errors
/// Return construction, unexpected status, credential disclosure or job-admission failures.
///
/// # Panics
/// The local Tokio test runtime requires the timer driver for body deadlines.
#[tokio::test]
async fn connect_refuses_ambiguous_authority_and_nonempty_body() -> Result<(), String> {
    let state = State::new(current_dir().checked()?)?;
    for (header, expected) in [
        (Some(("origin", ORIGINS[1])), StatusCode::FORBIDDEN),
        (Some(("x-studio-connect", "1")), StatusCode::FORBIDDEN),
        (None, StatusCode::BAD_REQUEST),
    ] {
        let builder = Request::builder()
            .uri("/api/v1/connect")
            .method("POST")
            .header("host", AUTHORITY)
            .header("origin", ORIGINS[0])
            .header("x-studio-connect", "1");
        let request = match header {
            Some((name, value)) => builder.header(name, value).body(Body::empty()),
            None => builder.body(Body::from("x")),
        }
        .checked()?;
        let response = dispatch(Arc::clone(&state), request).await;
        check_eq!(response.status(), expected);
        if matches!(header, Some(("origin", _))) {
            check!(!response.headers().contains_key("access-control-allow-origin"));
        }
        let bytes = bounded_body(response.into_body(), 4096).await.checked()?;
        let failure: Value = from_slice(&bytes).checked()?;
        check!(failure.get("capability").is_none());
        check!(failure.get("session_id").is_none());
    }
    check!(state.inner.lock().checked()?.jobs.summaries().is_empty());
    Ok(())
}

/// Foreign connect origin and missing operation capability are forbidden.
///
/// # Errors
/// Return request errors or unexpected authorization.
///
/// # Panics
/// The local Tokio test runtime requires the timer driver for request deadlines.
#[tokio::test]
async fn rejects_foreign_origin_and_missing_capability() -> Result<(), String> {
    let state = State::new(current_dir().checked()?)?;
    let bad = Request::builder()
        .uri("/api/v1/connect")
        .method("POST")
        .header("host", "127.0.0.1:8765")
        .header("origin", "https://evil.example")
        .header("x-studio-connect", "1")
        .body(Body::empty())
        .checked()?;
    check_eq!(dispatch(Arc::clone(&state), bad).await.status(), StatusCode::FORBIDDEN);
    let missing = Request::builder()
        .uri("/api/v1/jobs")
        .header("host", "127.0.0.1:8765")
        .header("origin", ORIGINS[0])
        .body(Body::empty())
        .checked()?;
    check_eq!(dispatch(state, missing).await.status(), StatusCode::FORBIDDEN);
    Ok(())
}

/// Explicit connect publishes credentials/no-store/CORS response without starting work.
///
/// # Errors
/// Return request errors, missing credentials or unexpected job, cache or origin state.
///
/// # Panics
/// The local Tokio test runtime requires the timer driver for request deadlines.
#[tokio::test]
async fn connect_is_explicit_and_does_not_start_jobs() -> Result<(), String> {
    let state = State::new(current_dir().checked()?)?;
    let connect = Request::builder()
        .uri("/api/v1/connect")
        .method("POST")
        .header("host", "127.0.0.1:8765")
        .header("origin", ORIGINS[1])
        .header("x-studio-connect", "1")
        .body(Body::empty())
        .checked()?;
    let response = dispatch(Arc::clone(&state), connect).await;
    check_eq!(response.status(), StatusCode::OK);
    check!(state.inner.lock().checked()?.jobs.summaries().is_empty());
    check_eq!(response.headers().get("cache-control").checked()?, "no-store");
    check_eq!(
        response.headers().get("access-control-allow-origin").checked()?,
        ORIGINS[1]
    );
    let bytes = bounded_body(response.into_body(), 4096).await.checked()?;
    let credentials: Value = from_slice(&bytes).checked()?;
    // Do not write a session credential to assertion output.
    check!(credentials.get("capability").and_then(Value::as_str) == Some(state.capability.as_str()));
    check_eq!(
        credentials.get("session_id").and_then(Value::as_str),
        Some(state.session.as_str())
    );
    Ok(())
}

/// Rejects absolute-form URIs, unexpected queries, duplicate authority and pre-restart capability; cursors retain
/// u64 precision.
///
/// # Errors
/// Return header or request errors, incorrect authority decisions or cursor changes.
///
/// # Panics
/// The local Tokio test runtime requires the timer driver for request deadlines.
#[tokio::test]
async fn duplicate_authority_query_and_restart_tokens_are_rejected() -> Result<(), String> {
    let state = State::new(current_dir().checked()?)?;
    let restarted = State::new(current_dir().checked()?)?;
    check!(state.capability != restarted.capability);
    check!(state.session != restarted.session);
    for (uri, expected) in [
        ("/api/v1/jobs?token=secret", StatusCode::BAD_REQUEST),
        ("http://127.0.0.1:8765/api/v1/jobs", StatusCode::FORBIDDEN),
    ] {
        let request = Request::builder()
            .uri(uri)
            .header("host", AUTHORITY)
            .header("origin", ORIGINS[0])
            .header("x-studio-capability", &state.capability)
            .body(Body::empty())
            .checked()?;
        check_eq!(dispatch(Arc::clone(&state), request).await.status(), expected);
    }
    let duplicate = Request::builder()
        .uri("/api/v1/jobs")
        .header("host", AUTHORITY)
        .header("host", AUTHORITY)
        .header("origin", ORIGINS[0])
        .header("x-studio-capability", &state.capability)
        .body(Body::empty())
        .checked()?;
    check_eq!(
        dispatch(Arc::clone(&state), duplicate).await.status(),
        StatusCode::FORBIDDEN
    );
    let repeated_token = Request::builder()
        .uri("/api/v1/jobs")
        .header("host", AUTHORITY)
        .header("origin", ORIGINS[0])
        .header("x-studio-capability", &state.capability)
        .header("x-studio-capability", &state.capability)
        .body(Body::empty())
        .checked()?;
    check_eq!(
        dispatch(Arc::clone(&state), repeated_token).await.status(),
        StatusCode::FORBIDDEN
    );
    let earlier_session = Request::builder()
        .uri("/api/v1/jobs")
        .header("host", AUTHORITY)
        .header("origin", ORIGINS[0])
        .header("x-studio-capability", &state.capability)
        .body(Body::empty())
        .checked()?;
    check_eq!(
        dispatch(restarted, earlier_session).await.status(),
        StatusCode::FORBIDDEN
    );
    check_eq!(
        poll_query(Some("after=9007199254740993&limit=128")),
        Ok(PollRequest {
            // The first integer above the exact contiguous binary64 range.
            after: 0x0020_0000_0000_0001,
            limit: 128
        })
    );
    check_eq!(poll_query(Some("after=0&after=1&limit=128")), Err(Error::Schema));
    check_eq!(poll_query(Some("after=0&limit=129")), Err(Error::Bounds));
    check_eq!(
        poll_query(Some("limit=1&after=18446744073709551615")),
        Ok(PollRequest {
            after: u64::MAX,
            limit: 1
        })
    );
    check_eq!(
        poll_query(Some("after=18446744073709551616&limit=1")),
        Err(Error::Schema)
    );
    Ok(())
}
