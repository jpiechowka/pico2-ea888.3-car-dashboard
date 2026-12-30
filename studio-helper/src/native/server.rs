//! Authenticated loopback transport for explicit helper actions.
//!
//! Use the [Fetch CORS protocol](https://fetch.spec.whatwg.org/#http-cors-protocol)
//! with a separate per-session capability. Only explicit connect can disclose it.
//!
//! # Examples
//!
//! A path containing NUL fails before listening, even on a supported host.
//!
//! ```rust
//! use std::path::PathBuf;
//!
//! use studio_helper::server::serve;
//! let result = serve(PathBuf::from("invalid\0root"));
//! assert!(
//!     matches!(result, Err(reason) if !reason.is_empty()),
//!     "invalid root must not start a helper"
//! );
//! ```
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::sync::Arc;
use core::sync::atomic::{AtomicBool, Ordering};
use core::time::Duration;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::Mutex;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::http::{HeaderName, HeaderValue, Method, Request, Response, StatusCode};
use dashboard_helper_protocol::{
    ArtifactId,
    BuildStorage,
    DeviceId,
    DeviceInspection,
    DeviceScanReport,
    Error,
    JobId,
    JobSummary,
    PROJECT_UPLOAD_BYTES,
    PROTOCOL_VERSION,
    REQUEST_BYTES,
    SessionId,
    decode,
    diagnostics,
};
use hyper::server::conn::http1;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use serde_json::{Value, json, to_value};
use tokio::net::TcpListener;
use tokio::runtime::{Builder, Handle};
use tokio::signal::ctrl_c;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::task::{JoinHandle, JoinSet, spawn_blocking};
use tokio::time::{sleep, timeout};

use self::http::{
    empty_body,
    equal_capability,
    error,
    json_body,
    one,
    poll_query,
    request_bytes,
    response,
    store_error,
    valid_framing,
};
use self::operations::{current, owner, start_build, start_check, start_cleanup, start_flash};
use super::artifacts::Artifact;
use super::build_input::UploadedProject;
use super::{build_storage, devices, flash_intent, host, process, random_hex, relay, terminal};
use crate::jobs::JobStore;

mod http;
mod operations;
/// Fixed loopback listener and exact accepted Host authority.
const AUTHORITY: &str = "127.0.0.1:8765";
/// Explicit Studio development origins; no wildcard or alternate ports.
const ORIGINS: [&str; 2] = ["http://127.0.0.1:8080", "http://localhost:8080"];
/// Short-held serialized status/cache owner; filesystem and process work must run outside this mutex.
struct Inner {
    /// Authoritative job state and bounded retained event history.
    jobs: JobStore,
    /// Most recent prerequisite report, initially explicitly unchecked.
    cached: Value,
    /// Last descriptor scan; not proof of current device presence.
    devices: DeviceScanReport,
    /// Latest admitted converted-only upload; replacement retires its old token.
    project: Option<Arc<UploadedProject>>,
    /// Last two published artifacts and their immutable bytes/optional held source leases.
    artifacts: Vec<Artifact>,
    /// Explicit inspection evidence keyed by selected device; scans and completed flashes invalidate entries.
    inspections: BTreeMap<DeviceId, DeviceInspection>,
    /// Current or finished blocking operation, reaped before later operation admission.
    worker: Option<JoinHandle<()>>,
    /// Shutdown latch refusing new operations while producers are cancelled/joined.
    stopping: bool,
}
/// Per-helper session identity, authority and admission ownership shared by bounded HTTP connections.
struct State {
    /// Canonical repository root in production; tests may inject missing roots.
    repo: PathBuf,
    /// Random session identity invalidated by helper restart.
    session: SessionId,
    /// Random 256-bit lowercase hexadecimal capability returned only by explicit connect.
    capability: String,
    /// Optional metadata-only browser terminal relay.
    relay: relay::Relay,
    /// Serialized status state; poisoning quarantines stateful routes.
    inner: Mutex<Inner>,
    /// Sticky worker/ownership fault; read-only session status remains available.
    fatal: AtomicBool,
    /// Single permit covers native operations and blocking storage/project admission even after HTTP cancellation.
    activity: Arc<Semaphore>,
}

impl State {
    /// Returns fresh empty state for `repo`, random session/capability and detached diagnostic relay.
    ///
    /// # Errors
    /// Returns entropy/identity errors; does not validate the repository, bind a listener or start a native operation.
    /// Restart invalidates older tokens. See [`duplicate_authority_query_and_restart_tokens_are_rejected`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/tests.rs).
    fn new(repo: PathBuf) -> Result<Arc<Self>, String> {
        let session = SessionId::new(random_hex::<16>()?).map_err(|_identity| "invalid session")?;
        Ok(Arc::new(Self {
            repo,
            session: session.clone(),
            capability: random_hex::<32>()?,
            relay: relay::Relay::new(),
            fatal: AtomicBool::new(false),
            activity: Arc::new(Semaphore::new(1)),
            inner: Mutex::new(Inner {
                jobs: JobStore::new(session.clone()),
                devices: devices::empty(session, "Device scan not run"),
                cached: json!({"schema_version":1,"ready":false,"checks":[],"reason":"Check not run"}),
                project: None,
                artifacts: Vec::new(),
                inspections: BTreeMap::new(),
                worker: None,
                stopping: false,
            }),
        }))
    }

    /// Returns the sole owned activity permit.
    ///
    /// # Errors
    /// Return `Busy` while held/closed or `InvalidState` after a fatal fault.
    /// Dropping the permit releases admission; callers move it into blocking work so HTTP cancellation cannot release
    /// it early. See [`slow_storage_read_does_not_hold_status_owner`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/tests.rs).
    fn reserve(&self) -> Result<OwnedSemaphorePermit, Error> {
        if self.fatal.load(Ordering::SeqCst) {
            return Err(Error::InvalidState);
        }
        Arc::clone(&self.activity)
            .try_acquire_owned()
            .map_err(|_occupied| Error::Busy)
    }
}
/// Return active build attempt directory names for `artifacts` with retained leases.
/// A download-only entry has no lease and cannot prevent cleanup.
///
/// # Errors
/// A held path without a UTF-8 final component invalidates the whole observation.
/// The artifact download fixture exercises a cache with no native authority.
/// See [`artifact_download_requires_capability_and_uses_retained_bytes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/tests.rs).
fn protected_attempts(artifacts: &[Artifact]) -> Result<BTreeSet<String>, &'static str> {
    artifacts
        .iter()
        .filter_map(|artifact| artifact.lease.as_ref())
        .map(|lease| {
            lease
                .frozen()
                .attempt_root()
                .file_name()
                .and_then(|name| name.to_str())
                .map(str::to_owned)
                .ok_or("Invalid held attempt identity")
        })
        .collect()
}

/// Return the latest retained summary for `id` in `state` without changing the poll cursor.
///
/// # Errors
/// Return the owner or lookup error without resuming poisoned state. See
/// [`summary_rechecks_owner_after_dispatch_admission`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/admission_tests.rs).
#[cfg(test)]
fn summary(
    state: &State,
    id: &JobId,
) -> Result<JobSummary, Error> {
    current(&owner(state)?.jobs, id)
}

/// Return the storage report from `read` for `state` and its leased attempts outside the status mutex.
///
/// # Errors
/// Report contention, failed ownership or invalid storage. A dropped HTTP future
/// cannot release a running reader's permit. See [`slow_storage_read_does_not_hold_status_owner`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/tests.rs).
///
/// # Panics
/// A Tokio runtime is required for [`spawn_blocking`].
async fn read_build_storage<Read>(
    state: Arc<State>,
    read: Read,
) -> Result<BuildStorage, &'static str>
where
    Read: FnOnce(&Path, &BTreeSet<String>) -> Result<BuildStorage, String> + Send + 'static,
{
    let permit = state.reserve().map_err(|_busy| "BuildStorageBusy")?;
    spawn_blocking(move || {
        let _permit = permit;
        let protected = {
            let inner = owner(&state).map_err(|_poisoned| "BuildStorageUnavailable")?;
            if inner.worker.as_ref().is_some_and(|worker| !worker.is_finished()) {
                return Err("BuildStorageBusy");
            }
            protected_attempts(&inner.artifacts).map_err(|_invalid| "BuildStorageQuarantined")?
        };
        read(&state.repo, &protected).map_err(|_invalid| "BuildStorageQuarantined")
    })
    .await
    .map_err(|_join| "BuildStorageUnavailable")?
}

/// Return the single permitted origin for `request` or `None` if its authority is ambiguous.
///
/// Reject absolute targets, conflicting proxy headers and compressed bodies.
/// Credentials in an absolute URI never reach dispatch. See
/// [`duplicate_authority_query_and_restart_tokens_are_rejected`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/tests.rs).
fn accepted_origin(request: &Request<Body>) -> Option<&'static str> {
    let headers = request.headers();
    let candidate = one(headers, "origin")?;
    let uri = request.uri();
    if one(headers, "host") != Some(AUTHORITY)
        || uri.scheme().is_some()
        || uri.authority().is_some()
        || uri
            .path_and_query()
            .is_none_or(|target| !target.as_str().starts_with('/') || target.as_str().len() > 2048)
        || headers.contains_key("forwarded")
        || headers.contains_key("x-forwarded-host")
        || headers.contains_key("content-encoding")
    {
        return None;
    }
    ORIGINS.into_iter().find(|allowed| *allowed == candidate)
}

/// Return the CORS decision for `request` from admitted `origin` without issuing a token.
///
/// A query is legal only on a GET events poll with a valid job and cursor.
/// See [`browser_poll_preflight_and_typed_build_route`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/tests.rs).
fn preflight(
    request: &Request<Body>,
    origin: Option<&str>,
) -> Response<Body> {
    let headers = request.headers();
    let requested = one(headers, "access-control-request-method");
    let allowed_headers = one(headers, "access-control-request-headers").is_some_and(|values| {
        values.split(',').all(|header| {
            matches!(
                header.trim().to_ascii_lowercase().as_str(),
                "x-studio-connect" | "x-studio-capability" | "content-type"
            )
        })
    });
    let uri = request.uri();
    let valid_query = uri.query().is_none() || {
        let parts: Vec<_> = uri.path().split('/').collect();
        matches!(parts.as_slice(), &["", "api", "v1", "jobs", key, "events"]
            if requested == Some("GET") && JobId::new(key).is_ok() && poll_query(uri.query()).is_ok())
    };
    if !matches!(requested, Some("GET" | "POST")) || !allowed_headers || !valid_query {
        return error(StatusCode::FORBIDDEN, "Forbidden", origin);
    }
    let mut reply = response(StatusCode::NO_CONTENT, &Value::Null, origin);
    *reply.body_mut() = Body::empty();
    reply.headers_mut().extend([
        (
            Some(HeaderName::from_static("access-control-allow-methods")),
            HeaderValue::from_static("GET, POST"),
        ),
        (
            Some(HeaderName::from_static("access-control-allow-headers")),
            HeaderValue::from_static("X-Studio-Connect, X-Studio-Capability, Content-Type"),
        ),
    ]);
    reply
}

/// Answer `request` for `state` after exact authority, method and capability checks.
///
/// Only explicit POST connect may return credentials. A session ownership failure
/// preserves independent status and prevents new jobs. See
/// [`poisoned_worker_keeps_session_status_and_refuses_mutation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/operations.rs).
///
/// # Panics
/// Requires a Tokio runtime with timers for bounded body collection.
async fn dispatch(
    state: Arc<State>,
    request: Request<Body>,
) -> Response<Body> {
    let origin = accepted_origin(&request);
    if origin.is_none() {
        return error(StatusCode::FORBIDDEN, "Forbidden", None);
    }
    let method = request.method();
    let uri = request.uri();
    let path = uri.path();
    let headers = request.headers();
    if method == Method::OPTIONS {
        return preflight(&request, origin);
    }
    let connecting = path == "/api/v1/connect" && method == Method::POST;
    let authorized = if connecting {
        one(headers, "x-studio-connect") == Some("1")
    } else {
        one(headers, "x-studio-capability").is_some_and(|candidate| equal_capability(candidate, &state.capability))
    };
    if !authorized {
        return error(StatusCode::FORBIDDEN, "Forbidden", origin);
    }
    if method != Method::GET && method != Method::POST {
        return error(StatusCode::METHOD_NOT_ALLOWED, "MethodNotAllowed", origin);
    }
    if !path.ends_with("/events") && uri.query().is_some() {
        return error(StatusCode::BAD_REQUEST, "UnexpectedQuery", origin);
    }
    if !valid_framing(headers) {
        return error(StatusCode::BAD_REQUEST, "InvalidFraming", origin);
    }
    if state.fatal.load(Ordering::SeqCst) || state.inner.is_poisoned() {
        if method == Method::GET && path == "/api/v1/session" {
            return response(
                StatusCode::OK,
                &json!({"protocol_version":PROTOCOL_VERSION,"session_id":state.session,"ready":false,"reason":"Helper ownership fault; operations disabled. Restart explicitly after inspecting diagnostics."}),
                origin,
            );
        }
        if !connecting && (method != Method::GET || state.inner.is_poisoned()) {
            return error(StatusCode::SERVICE_UNAVAILABLE, "HelperOwnershipFault", origin);
        }
    }
    if method == Method::POST {
        match path {
            "/api/v1/projects" => return upload(state, request, origin).await,
            "/api/v1/flash-attempts/cleanup"
            | "/api/v1/build-attempts/cleanup"
            | "/api/v1/flashes"
            | "/api/v1/builds"
            | "/api/v1/diagnostics" => return json_action(state, request, origin).await,
            _ => {}
        }
    }
    if one(headers, "content-length").is_some_and(|length| length != "0") {
        return error(StatusCode::BAD_REQUEST, "ExpectedEmptyBody", origin);
    }
    let (parts, body) = request.into_parts();
    if !empty_body(body).await {
        return error(StatusCode::BAD_REQUEST, "ExpectedEmptyBody", origin);
    }
    if connecting {
        return response(
            StatusCode::OK,
            &json!({"protocol_version":PROTOCOL_VERSION,"session_id":state.session,"capability":state.capability}),
            origin,
        );
    }
    empty_action(
        state,
        parts.method.as_str(),
        parts.uri.path(),
        parts.uri.query(),
        origin,
    )
    .await
}

/// Return serialized `value` with `status` for `origin`. Never leak a serialization error's payload.
/// Successful empty job reads are arrays. See [`connect_is_explicit_and_does_not_start_jobs`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/tests.rs).
fn encoded(
    status: StatusCode,
    value: serde_json::Result<Value>,
    origin: Option<&str>,
) -> Response<Body> {
    match value {
        Ok(data) => response(status, &data, origin),
        Err(_invalid) => error(StatusCode::INTERNAL_SERVER_ERROR, "SerializationFailed", origin),
    }
}

/// Return an accepted job from `result`, or its precise admission error for `origin`.
///
/// A stale project token cannot create a build. See
/// [`build_rejects_stale_token_and_closes_prerequisite_failure_without_artifact`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/tests.rs).
fn accepted(
    result: Result<JobSummary, Error>,
    origin: Option<&str>,
) -> Response<Body> {
    match result {
        Ok(job) => encoded(StatusCode::ACCEPTED, to_value(job), origin),
        Err(failure) => store_error(failure, origin),
    }
}

/// Apply only the POST route in authorized `request` to `state`, returning a reply for `origin`.
///
/// Reject invalid JSON before attempting to open a job. Flash requires separate
/// artifact and device proof. See [`flash_route_requires_w_consent_before_artifact_lookup_or_work`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/tests.rs).
///
/// # Panics
/// Requires the listener's Tokio runtime for deadlines and workers.
async fn json_action(
    state: Arc<State>,
    request: Request<Body>,
    origin: Option<&str>,
) -> Response<Body> {
    let uri = request.uri().clone();
    let (maximum, code) = if uri.path() == "/api/v1/diagnostics" {
        (diagnostics::REQUEST_BYTES, "DiagnosticBound")
    } else {
        (REQUEST_BYTES, "RequestBound")
    };
    let bytes = match json_body(request, maximum, code).await {
        Ok(bytes) => bytes,
        Err((status, reason)) => return error(status, reason, origin),
    };
    let admitted = match uri.path() {
        "/api/v1/diagnostics" => {
            return match state.relay.admit(&bytes) {
                Ok(reply) => encoded(StatusCode::OK, to_value(reply), origin),
                Err(failure) => store_error(failure, origin),
            };
        }
        "/api/v1/builds" => {
            match decode(&bytes) {
                Ok(input) => start_build(state, input).await,
                Err(failure) => Err(failure),
            }
        }
        "/api/v1/flashes" => {
            match decode(&bytes) {
                Ok(input) => start_flash(state, input).await,
                Err(failure) => Err(failure),
            }
        }
        route @ ("/api/v1/build-attempts/cleanup" | "/api/v1/flash-attempts/cleanup") => {
            match decode(&bytes) {
                Ok(input) => start_cleanup(state, input, route == "/api/v1/build-attempts/cleanup").await,
                Err(failure) => Err(failure),
            }
        }
        _ => return error(StatusCode::NOT_FOUND, "NotFoundOrUnavailable", origin),
    };
    accepted(admitted, origin)
}

/// Admit one converted project in `request` for `state`. Return JSON for `origin` only after
/// the entire upload passed validation and its response can be encoded.
///
/// HTTP cancellation cannot release the permit while decoding. Interrupted bodies
/// preserve both prior token and allocation. See
/// [`interrupted_body_keeps_previous_upload_and_allows_explicit_retry`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/upload_failure_tests.rs).
///
/// # Panics
/// Requires Tokio body timers and a blocking pool.
async fn upload(
    state: Arc<State>,
    request: Request<Body>,
    origin: Option<&str>,
) -> Response<Body> {
    let bytes = match request_bytes(
        request,
        PROJECT_UPLOAD_BYTES,
        "ProjectBound",
        "ProjectBodyBound",
        "application/octet-stream",
        "ExpectedBinaryProject",
    )
    .await
    {
        Ok(bytes) => bytes,
        Err((status, code)) => return error(status, code, origin),
    };
    let permit = match state.reserve() {
        Ok(acquired) => acquired,
        Err(failure) => return store_error(failure, origin),
    };
    let session = state.session.clone();
    let (project, _permit) = match spawn_blocking(move || (UploadedProject::admit(session, bytes), permit)).await {
        Ok((Ok(value), held)) => (value, held),
        Ok((Err(_invalid), _held)) => return error(StatusCode::BAD_REQUEST, "InvalidConvertedProject", origin),
        Err(_join) => return error(StatusCode::SERVICE_UNAVAILABLE, "ProjectAdmissionUnavailable", origin),
    };
    let Ok(data) = to_value(project.response()) else {
        return error(StatusCode::INTERNAL_SERVER_ERROR, "SerializationFailed", origin);
    };
    let Ok(mut inner) = owner(&state) else {
        return error(StatusCode::SERVICE_UNAVAILABLE, "HelperOwnershipFault", origin);
    };
    if inner.stopping
        || state.fatal.load(Ordering::SeqCst)
        || inner.worker.as_ref().is_some_and(|worker| !worker.is_finished())
    {
        return store_error(Error::Busy, origin);
    }
    let prior = inner.project.replace(Arc::new(project));
    drop(inner);
    drop(prior);
    response(StatusCode::CREATED, &data, origin)
}
/// Return the response for an authorized bodyless `method`, `path` and `query` from `origin`.
/// Use `state` to distinguish cached reads from explicit asynchronous actions.
///
/// A missing selection cannot start an inspection. See [`device_inspection_requires_cached_selected_id`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/tests.rs).
///
/// # Panics
/// Requires the listener's Tokio runtime for blocking workers.
async fn empty_action(
    state: Arc<State>,
    method: &str,
    path: &str,
    query: Option<&str>,
    origin: Option<&str>,
) -> Response<Body> {
    match (method, path) {
        ("GET", "/api/v1/session") => {
            return response(
                StatusCode::OK,
                &json!({"protocol_version":PROTOCOL_VERSION,"session_id":state.session,"ready":false,"reason":"Checks, builds and explicit Flash available; Flash requires a validated artifact, fresh device inspection and genuine Pico 2 W acknowledgment"}),
                origin,
            );
        }
        ("GET", "/api/v1/build-attempts") => {
            return match read_build_storage(state, build_storage::list).await {
                Ok(report) => encoded(StatusCode::OK, to_value(report), origin),
                Err(reason) => error(StatusCode::CONFLICT, reason, origin),
            };
        }
        ("GET", "/api/v1/flash-attempts") => {
            let permit = match state.reserve() {
                Ok(acquired) => acquired,
                Err(failure) => return store_error(failure, origin),
            };
            return match spawn_blocking(move || {
                let _permit = permit;
                flash_intent::history(&state.repo)
            })
            .await
            {
                Ok(Ok(records)) => encoded(StatusCode::OK, to_value(records), origin),
                Ok(Err(_)) | Err(_) => error(StatusCode::CONFLICT, "FlashHistoryUnavailable", origin),
            };
        }
        ("POST", "/api/v1/devices/refresh") => return accepted(start_check(state, true, None).await, origin),
        ("POST", "/api/v1/prerequisites/check") => return accepted(start_check(state, false, None).await, origin),
        _ => {}
    }
    let parts: Vec<_> = path.split('/').collect();
    if let ("POST", &["", "api", "v1", "devices", key, "inspect"]) = (method, parts.as_slice()) {
        let Ok(id) = DeviceId::new(key) else {
            return store_error(Error::Schema, origin);
        };
        let selected = {
            let Ok(inner) = owner(&state) else {
                return error(StatusCode::SERVICE_UNAVAILABLE, "HelperOwnershipFault", origin);
            };
            inner
                .devices
                .devices
                .iter()
                .find(|device| device.device_id == id)
                .cloned()
        };
        return match selected {
            Some(device) => accepted(start_check(state, true, Some(device)).await, origin),
            None => store_error(Error::NotFoundOrUnavailable, origin),
        };
    }
    match cached(&state, method, &parts, query, origin) {
        Ok(reply) => reply,
        Err(failure) => store_error(failure, origin),
    }
}

/// Return cached JSON, a retained download or a cancellation receipt for `method`
/// and split path `parts`. Only event reads use `query`. Honor the admitted `origin`.
///
/// # Errors
/// Invalid keys, expired jobs, absent evidence and invalid polls fail before launching
/// work on `state`. No client path is opened. See [`artifact_download_requires_capability_and_uses_retained_bytes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/tests.rs).
fn cached(
    state: &State,
    method: &str,
    parts: &[&str],
    query: Option<&str>,
    origin: Option<&str>,
) -> Result<Response<Body>, Error> {
    let Ok(mut inner) = owner(state) else {
        return Ok(error(StatusCode::SERVICE_UNAVAILABLE, "HelperOwnershipFault", origin));
    };
    let value = match (method, parts) {
        ("GET", &["", "api", "v1", "prerequisites"]) => Ok(inner.cached.clone()),
        ("GET", &["", "api", "v1", "devices"]) => to_value(&inner.devices),
        ("GET", &["", "api", "v1", "artifacts"]) => {
            to_value(
                inner
                    .artifacts
                    .iter()
                    .map(|artifact| &artifact.summary)
                    .collect::<Vec<_>>(),
            )
        }
        ("GET", &["", "api", "v1", "jobs"]) => to_value(inner.jobs.summaries()),
        ("GET", &["", "api", "v1", "devices", key, "inspection"]) => {
            let id = DeviceId::new(key).map_err(|_invalid| Error::Schema)?;
            to_value(inner.inspections.get(&id).ok_or(Error::NotFoundOrUnavailable)?)
        }
        (_, &["", "api", "v1", "devices", key, _]) => {
            if DeviceId::new(key).is_err() {
                return Err(Error::Schema);
            }
            return Err(Error::NotFoundOrUnavailable);
        }
        ("GET", &["", "api", "v1", "artifacts", key] | &["", "api", "v1", "artifacts", key, _]) => {
            let id = ArtifactId::new(key).map_err(|_invalid| Error::Schema)?;
            let artifact = inner
                .artifacts
                .iter()
                .find(|entry| entry.summary.artifact_id == id)
                .ok_or(Error::NotFoundOrUnavailable)?;
            match parts.get(5) {
                None => to_value(&artifact.summary),
                Some(&"uf2") => {
                    let bytes = Arc::clone(&artifact.uf2);
                    drop(inner);
                    return Ok(download(bytes, origin));
                }
                _ => return Err(Error::NotFoundOrUnavailable),
            }
        }
        (_, &["", "api", "v1", "jobs", key, action]) => {
            let id = JobId::new(key)?;
            match (method, action) {
                ("GET", "events") => to_value(inner.jobs.poll(&id, poll_query(query)?)?),
                ("POST", "cancel") => {
                    inner.jobs.cancel(&id)?;
                    // Keep the worker owner until the signal and receipt are both
                    // published. The next install resets the same global latch.
                    process::request_cancel();
                    terminal::record(
                        terminal::Tone::Warning,
                        "job.cancel_requested",
                        &format!("job={} waiting for safe shutdown", id.as_str()),
                    );
                    to_value(current(&inner.jobs, &id)?)
                }
                _ => return Err(Error::NotFoundOrUnavailable),
            }
        }
        _ => return Ok(error(StatusCode::NOT_FOUND, "NotFoundOrUnavailable", origin)),
    };
    drop(inner);
    Ok(encoded(StatusCode::OK, value, origin))
}

/// Return the owned UF2 `bytes` for the admitted `origin` without a file reopen.
///
/// Keep the immutable allocation even if its cache entry is retired. See
/// [`artifact_download_requires_capability_and_uses_retained_bytes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/tests.rs).
fn download(
    bytes: Arc<[u8]>,
    origin: Option<&str>,
) -> Response<Body> {
    let mut reply = response(StatusCode::OK, &Value::Null, origin);
    if reply.status() != StatusCode::OK || origin.is_none() {
        return error(StatusCode::FORBIDDEN, "Forbidden", None);
    }
    reply.headers_mut().extend([
        (
            Some(HeaderName::from_static("content-type")),
            HeaderValue::from_static("application/octet-stream"),
        ),
        (
            Some(HeaderName::from_static("content-disposition")),
            HeaderValue::from_static("attachment; filename=dashboard.uf2"),
        ),
        (
            Some(HeaderName::from_static("content-length")),
            HeaderValue::from(bytes.len()),
        ),
    ]);
    *reply.body_mut() = Body::from(Bytes::from_owner(bytes));
    reply
}
/// Serve the authenticated loopback helper for owned `repo` until shutdown.
///
/// Creates a current-thread Tokio runtime with blocking workers. Listening
/// alone performs no device operation. Invoke outside another runtime.
///
/// # Errors
/// Return host, canonicalization, repository, entropy, runtime, listener, worker
/// or shutdown failure. Never retry interrupted work.
///
/// # Examples
///
/// ```rust
/// use std::path::PathBuf;
///
/// use studio_helper::server::serve;
/// let result = serve(PathBuf::from("invalid\0root"));
/// assert!(
///     matches!(result, Err(reason) if !reason.is_empty()),
///     "invalid root must not start a helper"
/// );
/// ```
#[inline]
pub fn serve(repo: PathBuf) -> Result<(), String> { launch(repo, false) }

/// Serve the helper and the fixed Trunk editor in one Windows console for `repo`.
///
/// Use the explicit launcher after tool preflight. Existing origin and capability
/// checks apply. The two editor origins are trusted even if a different local
/// program binds them. Stopping either service starts normal helper shutdown.
///
/// # Errors
/// Return an unsupported host, invalid checkout, listener, worker or editor failure.
///
/// # Examples
///
/// ```rust
/// use studio_helper::server::serve_with_editor;
/// let result = serve_with_editor("invalid\0root".into());
/// assert!(
///     result.is_err(),
///     "reject invalid roots before starting Trunk"
/// );
/// ```
#[inline]
pub fn serve_with_editor(repo: PathBuf) -> Result<(), String> { launch(repo, true) }

/// Return success after serving `repo` on an admitted host. Only `editor` mode can launch Trunk.
///
/// # Errors
/// Propagate all startup and shutdown errors. See [`serve`] and [`serve_with_editor`].
fn launch(
    mut repo: PathBuf,
    editor: bool,
) -> Result<(), String> {
    let (supported, host_info) = host::host();
    if !supported {
        return Err(format!("Unsupported native host: {host_info}"));
    }
    repo = repo.canonicalize().map_err(|_missing| "Repository not found")?;
    if !repo.join("studio-helper/Cargo.toml").is_file() {
        return Err("Not a Studio repository".into());
    }
    if Handle::try_current().is_ok() {
        return Err("Helper requires its own runtime".into());
    }
    let state = State::new(repo)?;
    let runtime = Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|failure| failure.to_string())?;
    let listener = runtime.block_on(bind(editor))?;
    if editor {
        #[cfg(windows)]
        return process::with_editor(&state.repo, |child| {
            runtime.block_on(session(Arc::clone(&state), listener, Some(child)))
        });
        #[cfg(not(windows))]
        return Err("The editor launcher requires Windows".into());
    }
    runtime.block_on(session(state, listener, None))
}

/// Bind the helper first and check editor port availability in combined `editor` mode.
///
/// # Errors
/// Return a bind error without touching any existing listener. See [`serve_with_editor`].
///
/// # Panics
/// Requires the Tokio I/O, signal and timer drivers installed by [`serve`].
async fn bind(editor: bool) -> Result<TcpListener, String> {
    let listener = TcpListener::bind(AUTHORITY)
        .await
        .map_err(|failure| format!("Could not bind {AUTHORITY}: {failure}"))?;
    if editor {
        // This is an availability probe, never authentication of an origin.
        drop(
            TcpListener::bind("127.0.0.1:8080")
                .await
                .map_err(|error| format!("Studio port 8080 unavailable: {error}"))?,
        );
    }
    Ok(listener)
}

/// Serve requests on `listener` using `state` until Ctrl+C, failure or owned `editor` exit.
///
/// Up to 32 connections, 64 headers, 16 KiB, 10 s for headers and 30 s total per connection.
/// Aborting a connection cannot abort the single worker. Only authenticated requests can start work.
/// See [`connect_is_explicit_and_does_not_start_jobs`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/tests.rs).
///
/// # Errors
/// Return reporting, child, connection or shutdown failures. See [`serve`].
///
/// # Panics
/// Requires the Tokio I/O, signal and timer drivers installed by [`serve`].
async fn session(
    state: Arc<State>,
    listener: TcpListener,
    mut editor: Option<&mut Child>,
) -> Result<(), String> {
    let (label, reset) = if terminal::use_color() {
        ("\x1b[1;32m", "\x1b[0m")
    } else {
        ("", "")
    };
    // The owned HTTP test client checks the first stderr line for its
    // exact loopback prefix before sending requests. Keep the prefix plain.
    writeln!(
        io::stderr(),
        "Studio helper listening at http://{AUTHORITY}; {label}OK helper.listen{reset} Connect from Studio on port \
         8080. No operation starts on connect."
    )
    .map_err(|failure| failure.to_string())?;
    let router = Router::new().fallback({
        let shared = Arc::clone(&state);
        move |request: Request<Body>| dispatch(Arc::clone(&shared), request)
    });
    let permits = Arc::new(Semaphore::new(32));
    let mut connections = JoinSet::new();
    let mut failure = None;
    loop {
        if let Some(child) = editor.as_deref_mut() {
            match child.try_wait() {
                Ok(None) => {}
                Ok(Some(status)) => {
                    if !status.success() {
                        failure = Some(format!(
                            "Trunk stopped ({status}). Check build and listener diagnostics."
                        ));
                    }
                    break;
                }
                Err(error) => {
                    failure = Some(format!("Cannot observe Trunk: {error}"));
                    break;
                }
            }
        }
        tokio::select! {
            result=ctrl_c()=>{
                if let Err(signal)=result {failure=Some(signal.to_string());}
                break;
            },
            ()=sleep(Duration::from_millis(100))=>{},
            joined=connections.join_next(), if !connections.is_empty()=>{
                if let Some(Err(join))=joined { failure=Some(join.to_string());break; }
            },
            accepted_socket=listener.accept()=>{
                let (socket,_) = match accepted_socket{
                    Ok(connected)=>connected,
                    Err(reason)=>{failure=Some(reason.to_string());break;}
                };
                let Ok(permit)=Arc::clone(&permits).try_acquire_owned() else{
                    drop(socket);
                    terminal::record(terminal::Tone::Warning,"http.busy","Connection limit reached (32). Socket dropped before dispatch.");
                    continue;
                };
                let service=TowerToHyperService::new(router.clone());
                drop(connections.spawn(async move {
                    let _permit=permit;
                    let mut http=http1::Builder::new();
                    let connection=http.timer(TokioTimer::new())
                        .header_read_timeout(Duration::from_secs(10))
                        .max_headers(64).max_header_size(16*1024).max_buf_size(16*1024)
                        .keep_alive(false).half_close(false)
                        .serve_connection(TokioIo::new(socket),service);
                    match timeout(Duration::from_secs(30),connection).await {
                        Ok(Ok(()))=>{},
                        Ok(Err(_protocol))=>terminal::event(true,"HTTP","Local connection failed"),
                        Err(_elapsed)=>terminal::event(true,"HTTP","Connection deadline expired")
                    }
                }));
            }
        }
        if let Ok(inner) = state.inner.lock() {
            if inner.stopping {
                break;
            }
        } else {
            state.fatal.store(true, Ordering::SeqCst);
        }
    }
    drop(listener);
    shutdown(&state, connections, failure).await
}

/// Return success after stopping admission on `state`, draining `connections` and joining outstanding work.
/// Preserve listener `failure` unless ownership or cleanup fails.
///
/// # Errors
/// Report unproven ownership even if the outstanding worker could be joined.
/// Only recover the handle from a poisoned mutex, never resume its state.
/// See [`poisoned_worker_keeps_session_status_and_refuses_mutation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/operations.rs).
async fn shutdown(
    state: &State,
    mut connections: JoinSet<()>,
    mut failure: Option<String>,
) -> Result<(), String> {
    let active = {
        let mut inner = match state.inner.lock() {
            Ok(held) => held,
            Err(poisoned) => {
                failure = Some("Helper owner poisoned; cleanup unproven".into());
                poisoned.into_inner()
            }
        };
        inner.stopping = true;
        if !state.inner.is_poisoned() {
            for job in inner.jobs.summaries() {
                if !job.events_closed && inner.jobs.cancel(&job.job_id).is_err() {
                    failure = Some("Job cancellation failed during shutdown".into());
                }
            }
        }
        process::request_cancel();
        inner.worker.take()
    };
    connections.abort_all();
    while let Some(joined) = connections.join_next().await {
        if let Err(join) = joined
            && !join.is_cancelled()
        {
            failure = Some(join.to_string());
        }
    }
    if let Some(worker) = active
        && worker.await.is_err()
    {
        failure = Some("Check worker failed".into());
    }
    if process::cleanup_failed() {
        Err("cleanup fatal: probe cleanup failed".into())
    } else if let Some(reason) = failure {
        Err(reason)
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod admission_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod upload_failure_tests;
