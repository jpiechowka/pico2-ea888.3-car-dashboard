//! Explicit loopback connection, bounded reads and one owned polling chain.
//!
//! Report fixed stage-specific failures. Raw JSON and browser exceptions can contain private payloads.
use core::time::Duration;

use dashboard_configurator::events::Severity;
use dashboard_configurator::helper_client::{
    BuildStorageView,
    Connection,
    DeviceSelection,
    JobFeed,
    MAX_RESPONSE_BYTES,
    PreparedBuild,
    verify_artifact_download,
};
use dashboard_helper_protocol::diagnostics::{REQUEST_BYTES, Response};
use dashboard_helper_protocol::{
    ArtifactSummary,
    BoundedVec,
    DeviceScanReport,
    EventBatch,
    JobList,
    JobSummary,
    OperationKind,
    ProjectUploadResponse,
    StageState,
    TerminalCause,
    Wire,
};
use num_traits::ToPrimitive as _;
use serde::de::DeserializeOwned;
use wasm_bindgen_futures::spawn_local;
use web_sys::{AbortController, Request};

use super::feedback::{self, Availability};
use super::{
    AnyView,
    AriaAttributes,
    Category,
    ClassAttribute,
    CollectView,
    ElementChild,
    Get,
    GetUntracked as _,
    GetValue as _,
    GlobalAttributes,
    IntoAny as _,
    IntoView,
    IsDisposed as _,
    LocalStorage,
    Memo,
    Notice,
    OnAttribute,
    PropAttribute,
    RwSignal,
    Set,
    SetValue,
    StoredValue,
    TimeoutHandle,
    Ui,
    Update,
    UpdateValue,
    With,
    WithUntracked,
    WithValue as _,
    component,
    event_target_checked,
    html,
    io,
    now,
    on_cleanup,
    set_timeout_with_handle,
    view,
};
/// Admitted firmware downloads and explicit flash controls.
mod artifacts;
/// Session-bound device selection and inspection acknowledgments.
mod devices;
/// Retained flash outcomes and explicit local-record cleanup.
mod history;
/// Read-only rendering of bounded installed-tool reports.
mod prerequisites;
/// Stage, status and evidence presentation shared with host tests.
mod progress;
/// Build-attempt storage inventory and explicit cleanup selection.
mod storage;
/// Bounded Fetch streams and cancellation-aware request options.
mod transport;
use transport::{fetch_bounded, request_init};

/// Fixed loopback helper API; capability authentication is held only in memory.
const BASE: &str = "http://127.0.0.1:8765/api/v1";
/// Last admitted helper observations; reconnecting to a new session clears them.
#[derive(Clone, Default)]
struct ViewState {
    /// Whether the current connection has also passed job-list validation.
    connected: bool,
    /// User-facing operation status or bounded failure description.
    message: String,
    /// A closed record returned by the job list must never emit a new completion notification.
    restored_closed: bool,
    /// Validated selected-job sequence and bounded retained events.
    feed: JobFeed,
    /// Schema-checked prerequisite JSON, with at most 64 checks.
    report: Option<serde_json::Value>,
    /// Most recent device scan from the current helper session.
    devices: Option<DeviceScanReport>,
    /// At most two validated artifacts available in the current session.
    artifacts: Vec<ArtifactSummary>,
    /// Bounded retained flash records; not evidence of a currently connected device.
    history: Option<dashboard_helper_protocol::FlashHistory>,
    /// Decoded build-attempt inventory, including malformed/unavailable status.
    storage: Option<BuildStorageView>,
}
/// Browser-owned helper request chain, immutable build snapshot and explicit device authority.
#[derive(Clone, Copy)]
pub(super) struct State {
    /// Reactive observations rendered by helper panels.
    view: RwSignal<ViewState>,
    /// Ephemeral capability and helper session identity.
    connection: StoredValue<Option<Connection>>,
    /// One foreground HTTP request is in flight.
    busy: RwSignal<bool>,
    /// Includes scheduled handoffs so an idle frame cannot steal a pending continuation.
    phase: RwSignal<Option<Action>>,
    /// A job-cancel request queued behind the current HTTP request.
    cancel: RwSignal<bool>,
    /// Checked reconnect generation; stale async results cannot publish.
    epoch: StoredValue<u64>,
    /// At most one scheduled next-step/poll callback.
    timer: StoredValue<Option<TimeoutHandle>>,
    /// `AbortController` for the current foreground request.
    abort: StoredValue<Option<AbortController>, LocalStorage>,
    /// Checked build-option generation; None permanently disables new builds.
    options_revision: RwSignal<Option<u64>>,
    /// Immutable project/options snapshot retained through upload authorization.
    prepared: StoredValue<Option<PreparedBuild>>,
    /// Validated upload identity used to authorize its matching build.
    uploaded: StoredValue<Option<ProjectUploadResponse>>,
    /// Artifact selected for bounded size/hash-checked download.
    download: StoredValue<Option<ArtifactSummary>>,
    /// Artifact selected for explicit reauthorized flash submission.
    flashing: StoredValue<Option<ArtifactSummary>>,
    /// Selected device, inspection identity and genuine-board acknowledgment.
    device: RwSignal<DeviceSelection>,
    /// Whether terminal job handling must fetch an inspection report.
    inspecting: StoredValue<bool>,
    /// Selected flash-attempt record for explicit cleanup.
    removing: StoredValue<Option<dashboard_helper_protocol::AttemptId>>,
    /// Selected build-attempt record for explicit cleanup.
    removing_build: StoredValue<Option<dashboard_helper_protocol::AttemptId>>,
}
impl State {
    /// Returns disconnected helper state with no capability, device acknowledgment or
    /// selected operation; creating state performs no network request.
    pub(super) fn new() -> Self {
        Self {
            view: RwSignal::new(ViewState {
                message: "Start the local helper, then connect explicitly.".into(),
                ..Default::default()
            }),
            connection: StoredValue::new(None),
            busy: RwSignal::new(false),
            phase: RwSignal::new(None),
            cancel: RwSignal::new(false),
            epoch: StoredValue::new(0),
            timer: StoredValue::new(None),
            abort: StoredValue::new_local(None),
            options_revision: RwSignal::new(Some(0)),
            prepared: StoredValue::new(None),
            uploaded: StoredValue::new(None),
            download: StoredValue::new(None),
            flashing: StoredValue::new(None),
            device: RwSignal::new(DeviceSelection::default()),
            inspecting: StoredValue::new(false),
            removing: StoredValue::new(None),
            removing_build: StoredValue::new(None),
        }
    }

    /// Registers owner cleanup to stop the poll timer, abort browser transport and
    /// retire pending capabilities/selections; native jobs continue until explicitly cancelled.
    pub(super) fn install(self) {
        on_cleanup(move || {
            if let Some(Some(timer)) = self.timer.try_get_value() {
                timer.clear();
            }
            if let Some(Some(abort)) = self.abort.try_get_value() {
                abort.abort();
            }
            self.epoch.update_value(|epoch| *epoch = epoch.saturating_add(1));
            if !self.connection.is_disposed() {
                self.connection.set_value(None);
            }
            if !self.prepared.is_disposed() {
                self.prepared.set_value(None);
            }
            if !self.uploaded.is_disposed() {
                self.uploaded.set_value(None);
            }
            if !self.download.is_disposed() {
                self.download.set_value(None);
            }
            if !self.flashing.is_disposed() {
                self.flashing.set_value(None);
            }
            if !self.removing.is_disposed() {
                self.removing.set_value(None);
            }
            if !self.removing_build.is_disposed() {
                self.removing_build.set_value(None);
            }
        });
    }
}
/// One foreground protocol step; successful responses choose the next step.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    /// Create an explicit capability session, then recover job status.
    Connect,
    /// Fetch up to 16 jobs and resume the first open event stream.
    Jobs,
    /// Request a native installed-tool check job.
    Check,
    /// Request a native BOOTSEL discovery job after clearing old selection.
    Scan,
    /// Read at most 128 events after the current feed cursor.
    Poll,
    /// Request cooperative cancellation of the selected native job.
    Cancel,
    /// Read the stored prerequisite report.
    Report,
    /// Read stored device scan results for this session.
    Devices,
    /// Upload the immutable converted project snapshot.
    Upload,
    /// Authorize a build against the exact accepted upload/options/project.
    Build,
    /// Read the current session artifact catalogue.
    Artifacts,
    /// Fetch and verify the selected artifact before browser download.
    Download,
    /// Request explicit inspection of the selected device.
    Inspect,
    /// Read the completed inspection into device authorization state.
    Inspection,
    /// Reauthorize and submit the selected artifact/device flash request.
    Flash,
    /// Read retained flash outcomes.
    History,
    /// Request removal of explicitly selected local flash records.
    Cleanup,
    /// Read build-attempt storage status.
    Storage,
    /// Request removal of explicitly selected build-attempt records.
    CleanupBuild,
}

impl Action {
    /// Return a fixed, payload-free foreground activity label.
    const fn label(self) -> &'static str {
        match self {
            Self::Connect => "Connecting",
            Self::Jobs => "Restoring jobs",
            Self::Check => "Starting check",
            Self::Scan => "Starting scan",
            Self::Poll => "Monitoring",
            Self::Cancel => "Requesting cancellation",
            Self::Report => "Reading checks",
            Self::Devices => "Reading devices",
            Self::Upload => "Uploading snapshot",
            Self::Build => "Starting build",
            Self::Artifacts => "Reading artifacts",
            Self::Download => "Checking download",
            Self::Inspect => "Starting inspection",
            Self::Inspection => "Reading inspection",
            Self::Flash => "Submitting flash",
            Self::History => "Reading history",
            Self::Cleanup | Self::CleanupBuild => "Starting cleanup",
            Self::Storage => "Checking storage",
        }
    }

    /// Return the only job kind admitted for a new job receipt, or None for other requests.
    const fn operation(self) -> Option<OperationKind> {
        match self {
            Self::Check => Some(OperationKind::PrerequisiteCheck),
            Self::Build => Some(OperationKind::Build),
            Self::Flash => Some(OperationKind::Flash),
            Self::Cleanup | Self::CleanupBuild => Some(OperationKind::Cleanup),
            Self::Inspect | Self::Scan => Some(OperationKind::DeviceScan),
            Self::Connect
            | Self::Jobs
            | Self::Poll
            | Self::Cancel
            | Self::Report
            | Self::Devices
            | Self::Upload
            | Self::Artifacts
            | Self::Download
            | Self::Inspection
            | Self::History
            | Self::Storage => None,
        }
    }
}
/// Request-lifetime deadline owner; disposal cancels browser transport, not native jobs.
struct ReadGuard {
    /// Foreground Fetch cancellation signal.
    abort: AbortController,
    /// Fifteen-second transport deadline cleared at request disposal.
    timer: TimeoutHandle,
}
impl Drop for ReadGuard {
    /// Clears the deadline and aborts the browser request on every exit path.
    fn drop(&mut self) {
        self.timer.clear();
        self.abort.abort();
    }
}

/// Return the method and relative path for `action` using selected identities in `state`.
///
/// # Errors
/// Reject an inspection, download or job request whose selection disappeared.
fn endpoint(
    state: &State,
    action: Action,
) -> Result<(&'static str, String), &'static str> {
    Ok(match action {
        Action::Connect => ("POST", "/connect".into()),
        Action::Jobs => ("GET", "/jobs".into()),
        Action::Check => ("POST", "/prerequisites/check".into()),
        Action::Scan => ("POST", "/devices/refresh".into()),
        Action::Report => ("GET", "/prerequisites".into()),
        Action::Devices => ("GET", "/devices".into()),
        Action::Upload => ("POST", "/projects".into()),
        Action::Build => ("POST", "/builds".into()),
        Action::Flash => ("POST", "/flashes".into()),
        Action::History => ("GET", "/flash-attempts".into()),
        Action::Cleanup => ("POST", "/flash-attempts/cleanup".into()),
        Action::Storage => ("GET", "/build-attempts".into()),
        Action::CleanupBuild => ("POST", "/build-attempts/cleanup".into()),
        Action::Artifacts => ("GET", "/artifacts".into()),
        Action::Inspect | Action::Inspection => {
            let device = state
                .device
                .with_untracked(|device_state| {
                    device_state
                        .selected()
                        .map(|selected_device| selected_device.device_id.clone())
                })
                .ok_or("Select a device first")?;
            if matches!(action, Action::Inspect) {
                ("POST", format!("/devices/{}/inspect", device.as_str()))
            } else {
                ("GET", format!("/devices/{}/inspection", device.as_str()))
            }
        }
        Action::Download => {
            (
                "GET",
                format!(
                    "/artifacts/{}/uf2",
                    state
                        .download
                        .get_value()
                        .ok_or("No artifact selected")?
                        .artifact_id
                        .as_str()
                ),
            )
        }
        Action::Poll | Action::Cancel => {
            state
                .view
                .with_untracked(|panel| -> Result<(&str, String), &'static str> {
                    let job = panel.feed.summary().ok_or("No helper job selected")?;
                    Ok(if matches!(action, Action::Cancel) {
                        ("POST", format!("/jobs/{}/cancel", job.job_id.as_str()))
                    } else {
                        (
                            "GET",
                            format!(
                                "/jobs/{}/events?after={}&limit=128",
                                job.job_id.as_str(),
                                panel.feed.after()
                            ),
                        )
                    })
                })?
        }
    })
}

/// Return optional MIME type and bytes for `action` after checking `ui` against `connection`.
///
/// # Errors
/// Reject missing selections, stale build or flash authority and encoding failures.
fn request_body(
    ui: &Ui,
    action: Action,
    connection: Option<&Connection>,
) -> Result<Option<(&'static str, Vec<u8>)>, &'static str> {
    let state = ui.helper;
    Ok(match action {
        Action::Cleanup | Action::CleanupBuild => {
            let attempt = if matches!(action, Action::CleanupBuild) {
                state.removing_build.get_value()
            } else {
                state.removing.get_value()
            }
            .ok_or("No local record selected")?;
            let command = dashboard_helper_protocol::CleanupRequest {
                attempts: BoundedVec::new(vec![attempt]).map_err(|_capacity| "Invalid cleanup selection")?,
            };
            Some((
                "application/json",
                dashboard_helper_protocol::encode(&command).map_err(|_encoding| "Cannot encode cleanup request")?,
            ))
        }
        Action::Flash => {
            if !ui.project_store.ready() {
                return Err("Project restore has not finished.");
            }
            let artifact = state.flashing.get_value().ok_or("No firmware selected")?;
            let session = connection.ok_or("Helper session lost")?;
            let command = ui.editor.with_untracked(|editor| {
                ui.build.with_untracked(|selection| {
                    let prepared = PreparedBuild::capture(editor, selection, 0)?;
                    state
                        .device
                        .with_untracked(|device| prepared.authorize_flash(&artifact, session, device))
                })
            })?;
            Some((
                "application/json",
                serde_json::to_vec(&command).map_err(|_encoding| "Cannot encode flash request")?,
            ))
        }
        Action::Upload => {
            Some((
                "application/octet-stream",
                state
                    .prepared
                    .with_value(|current_build| {
                        current_build
                            .as_ref()
                            .map(|prepared_build| prepared_build.bytes().to_vec())
                    })
                    .ok_or("Build snapshot was cancelled")?,
            ))
        }
        Action::Build => {
            let uploaded = state.uploaded.get_value().ok_or("Build upload is missing")?;
            let session = connection.ok_or("Helper session lost")?;
            let revision = state
                .options_revision
                .get_untracked()
                .ok_or("Build counter exhausted; reload Studio")?;
            let command = state.prepared.with_value(|current_build| {
                let prepared = current_build.as_ref().ok_or("Build snapshot was cancelled")?;
                ui.editor.with_untracked(|editor| {
                    ui.build
                        .with_untracked(|selection| prepared.authorize(&uploaded, session, editor, selection, revision))
                })
            })?;
            Some((
                "application/json",
                serde_json::to_vec(&command).map_err(|_encoding| "Cannot encode build request")?,
            ))
        }
        Action::Connect
        | Action::Jobs
        | Action::Check
        | Action::Scan
        | Action::Report
        | Action::Devices
        | Action::History
        | Action::Storage
        | Action::Artifacts
        | Action::Inspect
        | Action::Inspection
        | Action::Download
        | Action::Poll
        | Action::Cancel => None,
    })
}

/// Returns bounded response bytes for `action` using `ui`'s current capability and selected identities.
///
/// Reauthorizes build/flash immediately before encoding; a 15-second deadline or disposal aborts Fetch.
/// Missing authority, encoding, HTTP and stream errors return static messages; native work may already have
/// started on failure.
///
/// # Errors
/// Reject missing authority, invalid request encoding, timeout or transport failure.
// CLIPPY-LOCAL W002 — Helper requests await window-bound Fetch bodies.
#[expect(clippy::future_not_send, reason = "Helper requests await window-bound Fetch bodies")]
async fn request(
    ui: &Ui,
    action: Action,
) -> Result<Vec<u8>, &'static str> {
    let state = ui.helper;
    let connection = state.connection.get_value();
    let (method, path) = endpoint(&state, action)?;
    let abort = AbortController::new().map_err(|_browser_exception| "Browser cancellation is unavailable")?;
    state.abort.set_value(Some(abort.clone()));
    let deadline = abort.clone();
    let timer = set_timeout_with_handle(move || deadline.abort(), Duration::from_secs(15))
        .map_err(|_browser_exception| "Browser request timer is unavailable")?;
    let _guard = ReadGuard {
        abort: abort.clone(),
        timer,
    };
    let init = request_init(method, &abort);
    let payload = request_body(ui, action, connection.as_ref())?;
    if let Some(encoded) = payload.as_ref() {
        init.set_body(&js_sys::Uint8Array::from(encoded.1.as_slice()));
    }
    let request = Request::new_with_str_and_init(&format!("{BASE}{path}"), &init)
        .map_err(|_browser_exception| "Cannot create helper request")?;
    if matches!(action, Action::Connect) {
        request.headers().set("X-Studio-Connect", "1")
    } else {
        request.headers().set(
            "X-Studio-Capability",
            connection.as_ref().ok_or("Connect to the helper first")?.capability(),
        )
    }
    .map_err(|_browser_exception| "Cannot set helper request headers")?;
    if let Some((content_type, _)) = payload {
        request
            .headers()
            .set("Content-Type", content_type)
            .map_err(|_browser_exception| "Cannot set build content type")?;
    }
    let response = fetch_bounded(
        &request,
        if matches!(action, Action::Download) {
            dashboard_helper_protocol::MAX_UF2_BYTES
        } else {
            MAX_RESPONSE_BYTES
        },
        matches!(action, Action::Storage),
    )
    .await;
    if abort.signal().aborted() {
        return Err("15 s browser deadline expired. Reconnect to check whether the helper is still working.");
    }
    response
}

/// Returns `bytes` decoded as `T` only after its wire validation; malformed JSON or
/// invalid bounds/identities return a static error. Input size must already be bounded.
///
/// # Errors
/// Reject invalid JSON or a failed wire validation.
fn parse<T>(bytes: &[u8]) -> Result<T, &'static str>
where
    T: DeserializeOwned + Wire,
{
    let value: T = serde_json::from_slice(bytes).map_err(|_invalid_json| "Malformed helper response")?;
    value
        .validate()
        .map_err(|_validation| "Helper response failed validation")?;
    Ok(value)
}
/// Return the jobs request after installing the capability from the reply.
///
/// Failed requests retire their capability. Retain the same session's last known
/// evidence until its job list arrives, without restoring stale device authority.
///
/// # Errors
/// Reject invalid `bytes` or missing authority in `state`.
fn connect_reply(
    state: &State,
    bytes: &[u8],
) -> Result<Option<Action>, &'static str> {
    let conn = Connection::decode(bytes)?;
    if state
        .connection
        .with_value(|old| old.as_ref().is_none_or(|existing| existing.session() != conn.session()))
    {
        state.view.update(|panel| {
            progress::retain_session(&mut panel.feed, conn.session());
            panel.report = None;
            panel.devices = None;
            panel.artifacts.clear();
            panel.history = None;
            panel.storage = None;
        });
    }
    state.connection.set_value(Some(conn));
    state.view.update(|panel| {
        panel.connected = false;
        panel.message = "Checking the helper's retained jobs.".into();
    });
    Ok(Some(Action::Jobs))
}

/// Return the poll action for an open feed or refresh prerequisite evidence.
///
/// # Errors
/// Reject invalid `bytes` or missing authority in `state`.
fn jobs_reply(
    state: &State,
    bytes: &[u8],
) -> Result<Option<Action>, &'static str> {
    let conn = state.connection.get_value().ok_or("Helper session lost")?;
    let list = JobList {
        session_id: conn.session().clone(),
        jobs: serde_json::from_slice(bytes).map_err(|_invalid_json| "Invalid helper job list")?,
    };
    if let Some(job) = progress::resume(&list)? {
        state
            .view
            .try_update(|panel| {
                panel.feed.start(&conn, job.clone())?;
                panel.restored_closed = job.events_closed;
                panel.connected = true;
                panel.message = "Restored the latest job. No work was restarted.".into();
                Ok::<(), &'static str>(())
            })
            .ok_or("Helper panel unavailable")??;
        Ok(Some(Action::Poll))
    } else {
        state.view.update(|panel| {
            panel.feed = JobFeed::default();
            panel.connected = true;
            panel.message = "Connected. No retained jobs.".into();
        });
        Ok(Some(Action::Report))
    }
}

/// Return a poll after admitting the job and retiring the selection for `action`.
///
/// # Errors
/// Reject invalid `bytes` or missing authority in `state`.
fn started_reply(
    state: &State,
    action: Action,
    bytes: &[u8],
) -> Result<Option<Action>, &'static str> {
    let job = parse::<JobSummary>(bytes)?;
    if action.operation() != Some(job.operation) {
        return Err("Helper returned a different operation. Reconnect to review job status.");
    }
    let conn = state.connection.get_value().ok_or("Helper session lost")?;
    let mut result = Ok(());
    state.view.update(|panel| {
        result = panel.feed.start(&conn, job);
        if result.is_ok() {
            panel.restored_closed = false;
        }
        panel.message = "Job accepted. Waiting for the next helper update.".into();
    });
    result?;
    if matches!(action, Action::Cleanup) {
        state.removing.set_value(None);
    }
    if matches!(action, Action::CleanupBuild) {
        state.removing_build.set_value(None);
        state.view.update(|panel| panel.storage = None);
    }
    if matches!(action, Action::Flash) {
        state.flashing.set_value(None);
        state
            .device
            .try_update(|device_state| device_state.acknowledge(false))
            .ok_or("Device selection unavailable after flash admission")??;
    }
    if matches!(action, Action::Build) {
        state.prepared.set_value(None);
        state.uploaded.set_value(None);
    }
    Ok(Some(Action::Poll))
}

/// Return the build action only if the uploaded identity still matches the frozen build.
///
/// # Errors
/// Reject invalid `bytes` or missing authority in `ui`.
fn upload_reply(
    ui: &Ui,
    bytes: &[u8],
) -> Result<Option<Action>, &'static str> {
    let state = ui.helper;
    let uploaded = parse::<ProjectUploadResponse>(bytes)?;
    let connection = state.connection.get_value().ok_or("Helper session lost")?;
    let revision = state
        .options_revision
        .get_untracked()
        .ok_or("Build counter exhausted; reload Studio")?;
    let accepted = state.prepared.with_value(|current_build| {
        let prepared = current_build.as_ref().ok_or("Build snapshot was cancelled")?;
        ui.editor.with_untracked(|editor| {
            ui.build
                .with_untracked(|selection| prepared.authorize(&uploaded, &connection, editor, selection, revision))
        })
    });
    if let Err(message) = accepted {
        ui.event(&Notice {
            severity: Severity::Warn,
            ..Notice::info(Category::HostTools, "build.recipe_blocked", Some("Upload"), message)
        });
        state.view.update(|panel| panel.message = message.into());
        state.prepared.set_value(None);
        return Ok(None);
    }
    state.uploaded.set_value(Some(uploaded));
    state
        .view
        .update(|panel| panel.message = "Project uploaded and checked. Starting the build.".into());
    Ok(Some(Action::Build))
}

/// Return another poll, a post-job inspection or the report after consuming events.
///
/// # Errors
/// Reject invalid `bytes` or missing authority in `state`. Stop after the last
/// available page on a fatal ownership fault, even if the producer cannot seal.
fn poll_reply(
    state: &State,
    bytes: &[u8],
) -> Result<Option<Action>, &'static str> {
    let batch = parse::<EventBatch>(bytes)?;
    let next = batch.next;
    let mut result = Ok(());
    state.view.update(|panel| result = panel.feed.accept(batch));
    result?;
    if state
        .view
        .with_untracked(|panel| progress::ownership_fault(&panel.feed, next))
    {
        return Err("Native cleanup unconfirmed. Inspect the helper terminal and device before restarting the helper.");
    }
    if state.view.with_untracked(|panel| panel.feed.drained()) {
        state.view.update(|panel| {
            if panel.restored_closed {
                panel.message = "Retained job. Review the recorded outcome below. No work was restarted.".into();
                return;
            }
            panel.message = match panel.feed.summary().and_then(|summary| summary.terminal_cause) {
                Some(TerminalCause::Succeeded) => "Job completed. Review its stages and results below.",
                Some(TerminalCause::Cancelled) => {
                    "Job cancelled and cleanup completed. Review the write outcome before retrying."
                }
                Some(TerminalCause::Deadline) => {
                    "Job reached its deadline. Review the logs and write outcome before retrying."
                }
                _ => "Job failed. Review its stage details and logs before retrying.",
            }
            .into();
        });
        Ok(Some(if state.inspecting.get_value() {
            Action::Inspection
        } else {
            Action::Report
        }))
    } else {
        Ok(Some(Action::Poll))
    }
}

/// Return the next poll only after correlating cancellation with the current job.
///
/// # Errors
/// Reject invalid `bytes` or missing authority in `state`.
fn cancel_reply(
    state: &State,
    bytes: &[u8],
) -> Result<Option<Action>, &'static str> {
    let job = parse::<JobSummary>(bytes)?;
    state
        .view
        .try_update(|panel| {
            panel.feed.confirm_cancel(job)?;
            panel.message = "Cancellation requested. Waiting for native cleanup to finish.".into();
            Ok::<(), &'static str>(())
        })
        .ok_or("Helper panel unavailable")??;
    Ok(Some(Action::Poll))
}

/// Admits `bytes` for `action` into `ui`, returning the next request or None when the chain stops.
///
/// Validates protocol/session/job/artifact identities before publication; stale build snapshots stop before
/// build submission. Errors require caller cleanup.
///
/// # Errors
/// Reject malformed or mismatched replies. The caller must clean up the request chain.
fn apply(
    ui: &Ui,
    action: Action,
    bytes: &[u8],
) -> Result<Option<Action>, &'static str> {
    let state = ui.helper;
    match action {
        Action::Connect => connect_reply(&state, bytes),
        Action::Jobs => jobs_reply(&state, bytes),
        Action::Check
        | Action::Scan
        | Action::Build
        | Action::Inspect
        | Action::Flash
        | Action::Cleanup
        | Action::CleanupBuild => started_reply(&state, action, bytes),
        Action::Upload => upload_reply(ui, bytes),
        Action::Poll => poll_reply(&state, bytes),
        Action::Cancel => cancel_reply(&state, bytes),
        Action::Report => {
            let report: serde_json::Value =
                serde_json::from_slice(bytes).map_err(|_invalid_json| "Invalid prerequisite report")?;
            if report.get("schema_version").and_then(serde_json::Value::as_u64) != Some(1)
                || report
                    .get("checks")
                    .and_then(serde_json::Value::as_array)
                    .is_none_or(|checks| checks.len() > 64)
            {
                return Err("Unsupported prerequisite report");
            }
            state.view.update(|panel| panel.report = Some(report));
            Ok(Some(Action::Devices))
        }
        Action::Devices => {
            let report = parse::<DeviceScanReport>(bytes)?;
            if !state.connection.with_value(|stored_connection| {
                stored_connection
                    .as_ref()
                    .is_some_and(|connection| *connection.session() == report.session_id)
            }) {
                return Err("Device report belongs to another helper session");
            }
            state.view.update(|panel| panel.devices = Some(report));
            Ok(Some(Action::Artifacts))
        }
        Action::Artifacts => {
            let artifacts: BoundedVec<ArtifactSummary, 2> =
                serde_json::from_slice(bytes).map_err(|_invalid_json| "Invalid artifact list")?;
            let connection = state.connection.get_value().ok_or("Helper session lost")?;
            for artifact in artifacts.iter() {
                artifact.validate().map_err(|_validation| "Invalid artifact metadata")?;
                if artifact.session_id != *connection.session() {
                    return Err("Artifact belongs to another helper session");
                }
            }
            state
                .view
                .update(|panel| panel.artifacts = artifacts.iter().cloned().collect());
            Ok(Some(Action::History))
        }
        Action::History => {
            let history = parse::<dashboard_helper_protocol::FlashHistory>(bytes)?;
            state.view.update(|panel| panel.history = Some(history));
            Ok(Some(Action::Storage))
        }
        Action::Storage => {
            let storage = BuildStorageView::decode(bytes)?;
            state.view.update(|panel| panel.storage = Some(storage));
            Ok(None)
        }
        Action::Inspection => {
            let report = parse::<dashboard_helper_protocol::DeviceInspection>(bytes)?;
            let connection = state.connection.get_value().ok_or("Helper session lost")?;
            let mut result = Ok(());
            state
                .device
                .update(|device_state| result = device_state.accept(&connection, report));
            state.inspecting.set_value(false);
            result?;
            Ok(Some(Action::Report))
        }
        Action::Download => {
            let artifact = state
                .download
                .get_value()
                .ok_or("Artifact download selection changed")?;
            verify_artifact_download(&artifact, bytes)?;
            let prefix = artifact
                .artifact_id
                .as_str()
                .get(..12)
                .ok_or("Invalid artifact identifier")?;
            let name = format!("dashboard-{prefix}.uf2");
            io::download(ui, io::Download::Firmware, &name, "application/octet-stream", bytes)
                .map_err(|_browser_exception| "Browser could not save the UF2")?;
            state.download.set_value(None);
            state.view.update(|panel| {
                panel.message = "UF2 download started after checking its admitted size and SHA256. Downloading does \
                                 not program a device."
                    .into();
            });
            Ok(None)
        }
    }
}
/// Retire `ui` authority on a failed `action`, retaining last known job evidence.
///
/// Only static `message` text and observed request duration `ms` reach diagnostics.
/// A lost response cannot establish whether the helper performed a side effect.
fn stopped(
    ui: &Ui,
    action: Action,
    message: &'static str,
    ms: Option<u64>,
) {
    let state = ui.helper;
    let detail = if matches!(action, Action::Flash | Action::Poll | Action::Cancel) {
        format!(
            "{}: {message} A native job may still be running. Reconnect before retrying.",
            action.label()
        )
    } else {
        format!("{}: {message}", action.label())
    };
    ui.notice.error(detail.clone());
    state.view.update(|panel| {
        panel.connected = false;
        panel.message = detail;
    });
    state.phase.set(None);
    state.cancel.set(false);
    state.connection.set_value(None);
    state.prepared.set_value(None);
    state.uploaded.set_value(None);
    state.download.set_value(None);
    state.flashing.set_value(None);
    state.removing.set_value(None);
    state.removing_build.set_value(None);
    state.device.update(DeviceSelection::clear);
    state.inspecting.set_value(false);
    let cursor = if matches!(action, Action::Poll | Action::Cancel) {
        state.view.with_untracked(|panel| {
            panel
                .feed
                .summary()
                .map_or_default(|job| format!(" job={} after={}", job.job_id.as_str(), panel.feed.after()))
        })
    } else {
        String::new()
    };
    let duration = ms.map_or_default(|value| format!(" duration={value}ms"));
    let epoch = state.epoch.get_value();
    ui.event(&Notice {
        severity: Severity::Error,
        ..Notice::info(
            Category::HostTools,
            "helper.request_failed",
            Some(action.label()),
            format!("epoch={epoch}{cursor}{duration} {message}"),
        )
    });
}

/// Return a transition key for `panel`, excluding changing times, log lines and counters.
fn milestone(panel: &ViewState) -> Option<(usize, Option<StageState>, &'static str, bool)> {
    panel.feed.summary().map(|job| {
        let current = job
            .stages
            .iter()
            .enumerate()
            .rev()
            .find(|&(_, step)| !matches!(step.state, StageState::Pending | StageState::Skipped));
        (
            current.map_or(0, |(index, _)| index),
            current.map(|(_, step)| step.state),
            progress::phase(job, panel.feed.drained()),
            job.output_incomplete,
        )
    })
}

/// Emit one metadata-only observation for `ui` after a changed job milestone or restored job.
/// Never forward stage reasons or process output to browser diagnostics.
fn observed(ui: &Ui) {
    let notice = ui.helper.view.with_untracked(|panel| {
        let job = panel.feed.summary()?;
        let severity = match job.terminal_cause {
            _ if panel.restored_closed => Severity::Info,
            Some(TerminalCause::Failed | TerminalCause::Deadline | TerminalCause::OwnershipCleanupFatal) => {
                Severity::Error
            }
            _ if job.output_incomplete || job.cancel_requested => Severity::Warn,
            _ => Severity::Info,
        };
        let stage = job
            .stages
            .iter()
            .rev()
            .find(|step| !matches!(step.state, StageState::Pending | StageState::Skipped))
            .map_or_default(|step| format!("{:?} {:?}", step.stage, step.state));
        let code = match severity {
            Severity::Error => "helper.job_failed",
            Severity::Warn => "helper.job_warning",
            Severity::Trace | Severity::Debug | Severity::Info => "helper.job_progress",
        };
        Some(Notice {
            severity,
            ..Notice::info(
                Category::HostTools,
                code,
                Some(progress::operation(job.operation)),
                format!(
                    "{}{} {stage} write={:?} incomplete={}",
                    if panel.restored_closed {
                        "Retained history. "
                    } else {
                        ""
                    },
                    progress::headline(&panel.feed, true),
                    job.write_outcome,
                    job.output_incomplete
                ),
            )
        })
    });
    if let Some(event) = notice {
        ui.event(&event);
    }
}

/// Replaces `handles`' next foreground step with `action`, delayed 800 ms for polling
/// or zero otherwise; timer failure stops automatic progress with a reconnect notice.
fn schedule(
    handles: &Ui,
    action: Action,
) {
    let ui = *handles;
    let state = ui.helper;
    if let Some(timer) = state.timer.get_value() {
        timer.clear();
        state.timer.set_value(None);
    }
    state.phase.set(Some(action));
    let epoch = state.epoch.get_value();
    let delay = if matches!(action, Action::Poll) { 800 } else { 0 };
    if let Ok(timer) = set_timeout_with_handle(
        move || {
            if state.epoch.try_get_value() != Some(epoch) {
                return;
            }
            state.timer.set_value(None);
            dispatch(&ui, action);
        },
        Duration::from_millis(delay),
    ) {
        state.timer.set_value(Some(timer));
    } else {
        stopped(
            &ui,
            action,
            "Browser timer unavailable. Reconnect to check job status.",
            None,
        );
    }
}
/// Accept a new foreground `action` from `handles` only between request chains.
/// Cancellation can interrupt an idle polling delay but never the final log drain.
fn send(
    handles: &Ui,
    action: Action,
) {
    if super::untrack_with_diagnostics(|| action_state(handles, action)) == Availability::Ready {
        dispatch(handles, action);
    }
}

/// Launch one admitted or scheduled `action` in `handles` unless a request is busy.
///
/// Reconnect advances the checked epoch; disposed/stale responses are ignored. Success continues one timer
/// chain, prioritizing queued cancellation; failure clears pending authority.
fn dispatch(
    handles: &Ui,
    action: Action,
) {
    let ui = *handles;
    let state = ui.helper;
    if state.busy.get_untracked() {
        return;
    }
    if let Some(timer) = state.timer.get_value() {
        timer.clear();
        state.timer.set_value(None);
    }
    if matches!(action, Action::Connect) {
        let Some(next) = state.epoch.get_value().checked_add(1) else {
            stopped(&ui, action, "Connection counter exhausted. Reload Studio.", None);
            return;
        };
        state.epoch.set_value(next);
        state.cancel.set(false);
        state.view.update(|panel| panel.connected = false);
        state.device.update(DeviceSelection::clear);
        state.inspecting.set_value(false);
    }
    if matches!(action, Action::Scan) {
        state.device.update(DeviceSelection::clear);
        state.inspecting.set_value(false);
    }
    state.busy.set(true);
    state.phase.set(Some(action));
    let epoch = state.epoch.get_value();
    let started = now();
    spawn_local(async move {
        let response = request(&ui, action).await;
        if state.epoch.try_get_value() != Some(epoch) {
            return;
        }
        state.busy.set(false);
        state.abort.set_value(None);
        let before = state.view.with_untracked(milestone);
        let was_open = action == Action::Poll && state.view.with_untracked(|panel| !panel.feed.drained());
        let outcome = response.and_then(|bytes| apply(&ui, action, &bytes));
        match outcome {
            Ok(next) => {
                if was_open {
                    report_completion(&ui);
                }
                if action.operation().is_some()
                    || matches!(action, Action::Jobs | Action::Cancel)
                    || (matches!(action, Action::Poll) && state.view.with_untracked(milestone) != before)
                {
                    observed(&ui);
                }
                // Consume even when closure won the race. A later job must never
                // inherit a click queued for this poll.
                let queued = state.cancel.get_untracked();
                state.cancel.set(false);
                if queued
                    && matches!(action, Action::Poll)
                    && state.view.with_untracked(|panel| progress::cancellable(&panel.feed))
                {
                    schedule(&ui, Action::Cancel);
                    return;
                }
                if let Some(next_action) = next {
                    schedule(&ui, next_action);
                } else {
                    state.phase.set(None);
                }
            }
            Err(message) => stopped(&ui, action, message, (now() - started).to_u64()),
        }
    });
}

/// Advances `ui`'s checked build-options revision; exhaustion becomes None and
/// disables further builds until state is recreated.
pub(super) fn options_changed(ui: &Ui) {
    ui.helper
        .options_revision
        .update(|value| *value = value.and_then(|previous| previous.checked_add(1)));
}
/// Returns whether ordinary operations in `ui` are blocked by a request, build
/// sequence, disconnected state or active native job; Connect/Cancel admit separately.
fn operation_unavailable(ui: &Ui) -> bool {
    let state = ui.helper;
    state.phase.get().is_some() || state.view.with(|panel| !panel.connected || panel.feed.active())
}
/// Returns whether `ui` lacks idle helper authority, available option identity,
/// admitted editor state or normalized build options.
pub(super) fn build_disabled(ui: &Ui) -> bool {
    let state = ui.helper;
    operation_unavailable(ui)
        || state.options_revision.get().is_none()
        || ui.snapshot_blocked()
        || ui.build.with(|selection| selection.normalized().is_err())
}
/// Captures `ui`'s accepted project/options and starts its upload only when enabled; capture errors preserve
/// the project and report a message.
///
/// Later steps reauthorize that frozen snapshot before submitting a native build.
pub(super) fn start_build(ui: &Ui) {
    if build_disabled(ui) {
        return;
    }
    let state = ui.helper;
    let Some(revision) = state.options_revision.get_untracked() else {
        return;
    };
    let prepared = ui.editor.with_untracked(|editor| {
        ui.build
            .with_untracked(|selection| PreparedBuild::capture(editor, selection, revision))
    });
    match prepared {
        Ok(frozen) => {
            state.prepared.set_value(Some(frozen));
            state.uploaded.set_value(None);
            state.view.update(|panel| {
                panel.message = "Uploading the accepted project. Original artwork stays in Studio; only converted \
                                 pixels enter the build."
                    .into();
            });
            send(ui, Action::Upload);
        }
        Err(message) => {
            state.view.update(|panel| panel.message = message.into());
            ui.event(&Notice {
                severity: Severity::Warn,
                ..Notice::info(Category::HostTools, "build.recipe_blocked", Some("Snapshot"), message)
            });
        }
    }
}
/// Returns the user-facing label for `stage`, retaining a debug fallback for
/// protocol stages without a specialized label.
fn stage_label(stage: dashboard_helper_protocol::StageId) -> String {
    use dashboard_helper_protocol::{FirmwareStage, ProbeStage, StageId};
    match stage {
        StageId::Probe(ProbeStage::Prerequisites) => "Installed tools".into(),
        StageId::Probe(ProbeStage::DeviceDetection) => "BOOTSEL device discovery".into(),
        StageId::Cleanup(_) => "Remove selected local records".into(),
        StageId::Firmware(firmware_stage) => {
            match firmware_stage {
                FirmwareStage::Prerequisites => "Required tools",
                FirmwareStage::Snapshot => "Freeze project & source",
                FirmwareStage::Compilation => "Compile Pico 2 W firmware",
                FirmwareStage::Validation => "Validate firmware image",
                FirmwareStage::DeviceSelection => "Recheck selected Pico 2 W",
                FirmwareStage::Transfer => "Write firmware",
                FirmwareStage::Verification => "Verify written bytes",
                FirmwareStage::Reboot => "Request ARM reboot",
            }
            .into()
        }
        StageId::Setup(_) => format!("{stage:?}"),
    }
}

/// Returns `ui`'s live connected generation, or None when disconnected/disposed;
/// the relay owns its queue and cancellation lease without acquiring helper authority.
pub(super) fn relay_epoch(ui: &Ui) -> Option<u64> {
    if ui.helper.view.try_with(|panel| panel.connected).unwrap_or(false) {
        ui.helper.epoch.try_get_value()
    } else {
        None
    }
}
/// Returns the bounded diagnostic reply after posting `body` through `ui` at `epoch`, using caller-owned
/// `abort`.
///
/// Rejects bodies over 16 KiB, changed connections, request/header failures and transport errors; caller
/// owns deadline and reply parsing.
///
/// # Errors
/// Reject an oversized body, changed connection, invalid request or transport failure.
// CLIPPY-LOCAL W003 — Diagnostic posts await the current tab's Fetch stream.
#[expect(
    clippy::future_not_send,
    reason = "Diagnostic posts await the current tab's Fetch stream"
)]
pub(super) async fn relay_post(
    ui: &Ui,
    epoch: u64,
    body: &[u8],
    abort: &AbortController,
) -> Result<Vec<u8>, &'static str> {
    if body.len() > REQUEST_BYTES || relay_epoch(ui) != Some(epoch) {
        return Err("Diagnostic connection changed");
    }
    let connection = ui
        .helper
        .connection
        .get_value()
        .ok_or("Diagnostic connection unavailable")?;
    let init = request_init("POST", abort);
    init.set_body(&js_sys::Uint8Array::from(body));
    let request = Request::new_with_str_and_init(&format!("{BASE}/diagnostics"), &init)
        .map_err(|_browser_exception| "Cannot create diagnostic request")?;
    request
        .headers()
        .set("X-Studio-Capability", connection.capability())
        .map_err(|_browser_exception| "Cannot authenticate diagnostic request")?;
    request
        .headers()
        .set("Content-Type", "application/json")
        .map_err(|_browser_exception| "Cannot set diagnostic content type")?;
    let reply = fetch_bounded(&request, Response::MAX_BYTES, false).await?;
    if relay_epoch(ui) != Some(epoch) {
        return Err("Diagnostic connection changed");
    }
    Ok(reply)
}

#[cfg(feature = "browser-tests")]
/// Returns success when disconnected, truncated and aborted streams are rejected
/// using isolated test-origin endpoints; setup or assertion failures return JS errors.
///
/// # Errors
/// Fail if bounded, disconnected, truncated or aborted reads violate their expected outcome.
// CLIPPY-LOCAL W004 — The disconnect fixture awaits a local abort controller and Fetch body.
#[expect(
    clippy::future_not_send,
    reason = "The disconnect fixture awaits a local abort controller and Fetch body"
)]
pub(super) async fn browser_cases() -> Result<(), wasm_bindgen::JsValue> {
    let abort = AbortController::new()?;
    let init = request_init("GET", &abort);
    let origin = web_sys::window()
        .ok_or("Browser window unavailable")?
        .location()
        .origin()?;
    let marker = Request::new_with_str_and_init(&format!("{origin}/__test_environment"), &init)?;
    let expected = b"dashboard-studio-isolated-browser-tests-v1";
    if fetch_bounded(&marker, expected.len(), false).await?.as_slice() != expected
        || fetch_bounded(&marker, expected.len().saturating_sub(1), false).await
            != Err("Helper response exceeds the allowed size")
    {
        return Err("helper stream failed the exact length boundary".into());
    }
    let request = Request::new_with_str_and_init(&format!("{origin}/__disconnect"), &init)?;
    let result = fetch_bounded(&request, 1024, false).await;
    if result.is_ok() {
        return Err("disconnected helper reported success".into());
    }
    let partial = Request::new_with_str_and_init(&format!("{origin}/__partial"), &init)?;
    if fetch_bounded(&partial, 1024, false).await != Err("Helper response was interrupted") {
        return Err("truncated helper response was accepted or misclassified".into());
    }
    abort.abort();
    let aborted_result = fetch_bounded(&request, 1024, false).await;
    if aborted_result.is_ok() {
        return Err("aborted helper request reported success".into());
    }
    Ok(())
}

/// Announce a newly drained job once for `ui`. The stage list and write evidence remain authoritative.
fn report_completion(ui: &Ui) {
    ui.helper.view.with_untracked(|panel| {
        if panel.restored_closed || !panel.feed.drained() {
            return;
        }
        if let Some(job) = panel.feed.summary() {
            let name = progress::operation(job.operation);
            let detail = format!("{name}. {}", panel.message);
            match job.terminal_cause {
                Some(TerminalCause::Succeeded) if job.output_incomplete => {
                    ui.notice
                        .set(format!("{name} finished with incomplete output. Review Job logs."));
                }
                Some(TerminalCause::Succeeded) if job.operation == OperationKind::Flash => {
                    ui.notice
                        .set("Flash job finished. Review write verification and check the physical display.".into());
                }
                Some(TerminalCause::Succeeded) => ui.notice.success(format!("{name} completed.")),
                Some(TerminalCause::Cancelled) => ui.notice.set(detail),
                _ => ui.notice.error(detail),
            }
        }
    });
}

/// Return whether `state` has an active job with a cancellable polling handoff.
fn can_cancel(state: State) -> bool {
    matches!(state.phase.get(), Some(Action::Poll))
        && !state.cancel.get()
        && state
            .view
            .with(|panel| panel.connected && progress::cancellable(&panel.feed))
}

/// Return the available or working state of `action` under `ui`'s current helper request chain.
fn action_state(
    ui: &Ui,
    action: Action,
) -> Availability {
    let state = ui.helper;
    let phase = state.phase.get();
    if action == Action::Cancel {
        if state.cancel.get() || phase == Some(Action::Cancel) {
            return Availability::Busy;
        }
        return Availability::idle(!can_cancel(state));
    }
    if phase == Some(action)
        || action == Action::Build && phase == Some(Action::Upload)
        || matches!(phase, Some(Action::Poll | Action::Cancel))
            && action.operation().is_some_and(|kind| {
                state.view.with(|panel| {
                    !panel.restored_closed && panel.feed.summary().is_some_and(|job| job.operation == kind)
                })
            })
    {
        Availability::Busy
    } else {
        Availability::idle(if action == Action::Connect {
            phase.is_some()
        } else if action == Action::Build {
            build_disabled(ui)
        } else if matches!(action, Action::Upload | Action::Flash) {
            operation_unavailable(ui) || ui.snapshot_blocked()
        } else {
            operation_unavailable(ui)
        })
    }
}

/// Return `handles`' local helper controls, keeping cancellation independent of normal work.
fn controls(handles: &Ui) -> AnyView {
    let ui = *handles;
    let state = ui.helper;
    html::div()
        .class("helper-actions")
        .child(feedback::button(
            "primary",
            move || {
                if state.view.with(|panel| panel.connected) {
                    "Reconnect"
                } else {
                    "Connect local helper"
                }
            },
            "Connecting\u{2026}",
            move || action_state(&ui, Action::Connect),
            move || send(&ui, Action::Connect),
        ))
        .child(feedback::button(
            "check-tools",
            || "Check prerequisites",
            "Checking tools\u{2026}",
            move || action_state(&ui, Action::Check),
            move || send(&ui, Action::Check),
        ))
        .child(feedback::button(
            "scan-devices",
            || "Find BOOTSEL devices",
            "Checking devices\u{2026}",
            move || action_state(&ui, Action::Scan),
            move || send(&ui, Action::Scan),
        ))
        .child(feedback::button(
            "cancel-job",
            || "Cancel job",
            "Cancelling\u{2026}",
            move || action_state(&ui, Action::Cancel),
            move || {
                if state.busy.get_untracked() {
                    state.cancel.set(true);
                } else {
                    send(&ui, Action::Cancel);
                }
            },
        ))
        .into_any()
}

/// Return the shared build button for `handles`, from upload through final records.
pub(super) fn build_button(handles: &Ui) -> AnyView {
    let ui = *handles;
    feedback::button(
        "primary build-download",
        || "Build accepted project",
        "Building\u{2026}",
        move || action_state(&ui, Action::Build),
        move || start_build(&ui),
    )
}

/// Return the latest validated stage segments for `job`. Each segment has equal
/// width independent of cost. The adjacent list carries accessible names and states.
fn rail(job: &JobSummary) -> impl IntoView + use<> {
    let total = job.stages.len();
    let passed = progress::passed(job);
    html::div()
        .class("job-rail")
        .role("progressbar")
        .aria_label("Successful job stages")
        .aria_valuemin("0")
        .aria_valuemax(total.to_string())
        .aria_valuenow(passed.to_string())
        .aria_valuetext(format!("{passed} of {total} stages passed"))
        .child(
            job.stages
                .iter()
                .map(|step| html::span().class(progress::tone(step.state)))
                .collect_view(),
        )
}

/// Return the stage count, last measured activity and evidence limits for `state`.
/// Keep timing outside live announcements. A disconnected observation stays visible.
fn summary_view(state: State) -> impl IntoView {
    let headline = move || {
        state
            .view
            .with(|panel| progress::headline(&panel.feed, panel.connected))
    };
    let note = move || state.view.with(|panel| progress::evidence(&panel.feed));
    html::header()
        .class("job-overview")
        .child(html::strong().child(headline))
        .child(html::small().child(note))
}

/// Return the non-repeating helper connection or activity label for `state`.
fn activity(state: State) -> &'static str {
    if state.cancel.get() {
        return "Cancellation queued";
    }
    if let Some(action) = state.phase.get() {
        if action == Action::Poll && state.view.with(|panel| panel.restored_closed) {
            return "Reading history";
        }
        return action.label();
    }
    if state.view.with(|panel| panel.connected) {
        "Connected"
    } else {
        "Disconnected"
    }
}

/// Return the Panel view with `ui` bound to this mount.
pub(super) fn panel(ui: &Ui) -> impl IntoView + use<> {
    // CLIPPY-LOCAL V231 — Panel has both inherent and Leptos trait builder methods.
    #[expect(
        clippy::same_name_method,
        reason = "Panel has both inherent and Leptos trait builder methods"
    )]
    // CLIPPY-LOCAL V232 — TypedBuilder emits an uninhabited missing-prop marker for Panel.
    #[expect(
        clippy::empty_enums,
        reason = "TypedBuilder emits an uninhabited missing-prop marker for Panel"
    )]
    // CLIPPY-LOCAL V233 — Leptos rebinds the Panel props while unpacking the generated builder.
    #[expect(
        clippy::shadow_reuse,
        reason = "Leptos rebinds the Panel props while unpacking the generated builder"
    )]
    {
        /// Returns connection, explicit operation, stage/outcome and retained-log controls
        /// for `ui`; reconnect restores observation without restarting an interrupted write.
        #[component]
        fn Panel(
            /// Shared helper connection, request-chain and explicit build/flash action state.
            ui: Ui
        ) -> impl IntoView {
            let state = ui.helper;
            // CLIPPY-LOCAL V064 — The view macro qualifies its generated HTML paths.
            #[expect(
                clippy::absolute_paths,
                reason = "Leptos emits absolute element constructors for Panel (6 tags)"
            )]
            {
                view! {
                        <section class="build-card helper-panel" aria-labelledby="helper-title"><div class="build-section-title"><span>"LOCAL"</span><h2 id="helper-title">"Computer & devices"</h2></div>
                            <p>"If you started Studio with -IncludeHelper, connect here. Otherwise run this command in a second terminal. Connecting only reads status."</p><code class="helper-command">".\\configurator\\Studio.ps1 -Helper"</code>
                            {controls(&ui)}
                            <p class="helper-status" role="status"><span class="chip" class:working=move ||state.phase.get().is_some()>{move ||activity(state)}</span>{move ||state.view.with(|panel|panel.message.clone())}</p>
                            <small class="build-note">"Open Studio at localhost:8080 or 127.0.0.1:8080. The connection stays in memory. Reloading the page does not cancel a native job; reconnect to resume its status."</small>
                            {move ||state.view.with(|panel|panel.feed.summary().cloned()).map(|job|{
                // CLIPPY-LOCAL V065 — The view macro qualifies its generated HTML paths.
                #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for Panel (1 tag)")]
                { view!{<div class="helper-stages" class:historical=move ||!state.view.with(|panel|panel.connected)>{summary_view(state)}{rail(&job)}{job.stages.iter().enumerate().map(|(index,step)|{
                // CLIPPY-LOCAL V066 — The view macro qualifies its generated HTML paths.
                #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for Panel (4 tags)")]
                { view!{<div class=progress::tone(step.state)><strong>{format!("{:02}  {}",index.saturating_add(1),stage_label(step.stage))}</strong><span>{progress::timing(step,job.anomalies.elapsed_anomaly)}</span><small>{step.reason.as_ref().map_or_default(|reason|reason.as_str().to_owned())}</small></div>} }
                }).collect_view()}</div>} }
                })}
                            {move ||state.view.with(|panel|panel.report.clone()).map(|report|view!{{prerequisites::results(report)}})}
                            {move ||state.view.with(|panel|panel.feed.summary().cloned()).filter(|job|job.operation==dashboard_helper_protocol::OperationKind::Flash).map(|job| {
                                use dashboard_helper_protocol::WriteOutcome;
                                let status=match job.write_outcome {WriteOutcome::NotStarted=>"No write reported",WriteOutcome::InProgress=>"Write started, completion unconfirmed",WriteOutcome::TransferredUnverified=>"Transferred, verification unconfirmed",WriteOutcome::Verified=>"Written bytes verified",WriteOutcome::Unknown=>"Write result unknown \u{b7} inspect before retrying"};
                                // CLIPPY-LOCAL V067 — The view macro qualifies its generated HTML paths.
                #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for Panel (2 tags)")]
                { view!{<div class="helper-write-outcome" role="status"><strong>{status}</strong><small>"A successful reboot request does not prove that the firmware is running correctly. Check the physical display afterward."</small></div>} }
                            })}
                            {devices::panel(&ui)}
                            {artifacts::panel(&ui)}
                            {history::panel(&ui)}
                            {storage::panel(&ui)}
                            <details class="build-disclosure" open><summary>"Job logs"</summary><p>{move ||state.view.with(|panel|format!("{} retained events · {} omitted by bounded history",panel.feed.events().len(),panel.feed.omitted()))}</p><div class="helper-log" role="log" aria-live="off">{move ||state.view.with(|panel|panel.feed.events().iter().map(|event|{
                // CLIPPY-LOCAL V068 — The view macro qualifies its generated HTML paths.
                #[expect(clippy::absolute_paths, reason = "Leptos emits absolute element constructors for Panel (3 tags)")]
                { view!{<div class=match event.level{dashboard_helper_protocol::Level::Error=>"error",dashboard_helper_protocol::Level::Warning=>"warning",dashboard_helper_protocol::Level::Info=>"info"}><span>{progress::metadata(event)}</span><code>{event.text.as_str().to_owned()}</code></div>} }
                }).collect_view())}</div>
                                {io::Download::Log.button(&ui,"Download logs",move ||state.view.with(|panel|panel.feed.summary().is_none()), move ||{
                                    let text=state.view.with_untracked(|panel|progress::export(&panel.feed,panel.connected));
                                    if io::download(&ui,io::Download::Log,"studio-helper.log","text/plain;charset=utf-8",text.as_bytes()).is_err(){
                                        let message="Could not download job logs. Retained events are still available.";ui.notice.error(message.into());
                                        state.view.update(|panel|panel.message=message.into());
                                        ui.event(&Notice {severity:Severity::Error,..Notice::info(Category::HostTools,"export.rejected",Some("Job logs"),message)});
                                    }else{ui.notice.success("Job log download started.".into());}
                                })}
                            </details>
                        </section>
                    }
            }
        }

        // Erase the nested view once at the workspace boundary. Keeping the
        // full reactive tuple inline bloats the Wasm BuildFlash stack frame.
        view! { <Panel ui=*ui/> }.into_any()
    }
}
