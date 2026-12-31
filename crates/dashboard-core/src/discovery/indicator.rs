//! Live probe LED decisions shared by the device and host simulation.
//! No GPIO, wall clock, saved capture, or transport authority crosses this boundary.

use super::{
    Action,
    ErrorLatch,
    FaultLatch,
    InfoValue,
    Probe,
    ProbeError,
    RadioPhase,
    ReadResult,
    Screen,
    capture_ui,
    info_length_valid,
};
use crate::ble::termination::normal_reason;

/// Current operation before latched faults and supervisor health take priority.
/// Capture on the model owner, then sample the same snapshot at any display cadence.
///
/// ```
/// use dashboard_core::discovery::capture_ui::CaptureUi;
/// use dashboard_core::discovery::{FaultLatch, Probe, ProbeActivity};
/// let state = ProbeActivity::capture(&Probe::new(), &CaptureUi::new());
/// assert_eq!(state, ProbeActivity::Working, "radio initializing");
/// assert_eq!(
///     state.rgb_at(FaultLatch::EMPTY, false, 500),
///     [false; 3],
///     "blink off"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProbeActivity {
    /// Starting, stopping, inspecting or awaiting link cleanup.
    Working,
    /// Scanning, including while a user decision is pending.
    Scanning,
    /// Radio paused outside a qualified live result.
    Paused,
    /// Paused on the live details of this completed, clean attempt.
    Complete,
    /// Local capture owner outstanding, even after leaving its page.
    Storage,
    /// Terminal radio failure. Overrides even pending storage.
    Terminal,
}

impl ProbeActivity {
    /// Returns the activity represented by live `probe` and local capture `ui`.
    /// A confirmation, list or saved screen never inherits the prior result's green.
    /// Apply current faults separately with [`Self::rgb_at`].
    ///
    /// ```
    /// use dashboard_core::discovery::capture_ui::CaptureUi;
    /// use dashboard_core::discovery::{Probe, ProbeActivity, RadioPhase};
    /// let mut probe = Probe::new();
    /// probe.state_mut().phase = RadioPhase::Paused;
    /// assert_eq!(
    ///     ProbeActivity::capture(&probe, &CaptureUi::new()),
    ///     ProbeActivity::Paused,
    ///     "no result"
    /// );
    /// ```
    #[inline]
    #[must_use = "Publish or sample the current activity."]
    pub fn capture(
        probe: &Probe,
        ui: &capture_ui::CaptureUi,
    ) -> Self {
        match probe.state().phase {
            RadioPhase::Fault => Self::Terminal,
            _ if ui.pending().is_some() => Self::Storage,
            RadioPhase::Scanning => Self::Scanning,
            RadioPhase::Paused => {
                if ui.screen() == capture_ui::Screen::Live
                    && probe.state().screen == Screen::Details
                    && clean_inspection(probe)
                {
                    Self::Complete
                } else {
                    Self::Paused
                }
            }
            RadioPhase::Starting
            | RadioPhase::Stopping
            | RadioPhase::Connecting
            | RadioPhase::Discovering
            | RadioPhase::Disconnecting => Self::Working,
        }
    }

    /// Returns the low byte used for a single atomic activity and fault snapshot.
    /// This is volatile state only.
    ///
    /// ```
    /// use dashboard_core::discovery::ProbeActivity;
    /// assert_eq!(ProbeActivity::Working.code(), 0, "zero initializes busy");
    /// ```
    #[inline]
    #[must_use = "Keep activity and faults in the same snapshot."]
    pub const fn code(self) -> u8 {
        match self {
            Self::Working => 0,
            Self::Scanning => 1,
            Self::Paused => 2,
            Self::Complete => 3,
            Self::Storage => 4,
            Self::Terminal => 5,
        }
    }

    /// Returns activity for the low byte `code` of a snapshot. Reserved codes signal terminal failure.
    ///
    /// ```
    /// use dashboard_core::discovery::ProbeActivity;
    /// assert_eq!(
    ///     ProbeActivity::from_code(255),
    ///     ProbeActivity::Terminal,
    ///     "invalid state"
    /// );
    /// ```
    #[inline]
    #[must_use = "Use the decoded activity for indication."]
    pub const fn from_code(code: u8) -> Self {
        match code {
            0 => Self::Working,
            1 => Self::Scanning,
            2 => Self::Paused,
            3 => Self::Complete,
            4 => Self::Storage,
            _ => Self::Terminal,
        }
    }

    /// Returns logical red, green and blue emission at boot-relative `now_ms` in milliseconds.
    /// True lights a channel. `terminal_fault` overrides `faults`, which override activity.
    /// Half-periods are 125 ms for terminal red and 500 ms for scan errors or work.
    ///
    /// ```
    /// use dashboard_core::discovery::{Fault, FaultLatch, ProbeActivity};
    /// let error = FaultLatch::single(Fault::Storage);
    /// assert_eq!(
    ///     ProbeActivity::Complete.rgb_at(error, false, 500),
    ///     [true, false, false],
    ///     "red wins"
    /// );
    /// ```
    #[inline]
    #[must_use = "Apply the sampled RGB channels."]
    pub const fn rgb_at(
        self,
        faults: FaultLatch,
        terminal_fault: bool,
        now_ms: u64,
    ) -> [bool; 3] {
        let slow = now_ms.rem_euclid(1000) < 500;
        let activity = if terminal_fault { Self::Terminal } else { self };
        match (activity, faults.category()) {
            (Self::Terminal, _) => [now_ms.rem_euclid(250) < 125, false, false],
            (_, ErrorLatch::Other) => [true, false, false],
            (_, ErrorLatch::ScanOnly) => [slow, false, false],
            (Self::Working, ErrorLatch::None) => [false, false, slow],
            (Self::Scanning, ErrorLatch::None) => [false, false, true],
            (Self::Paused, ErrorLatch::None) => [true, true, false],
            (Self::Complete, ErrorLatch::None) => [false, true, false],
            (Self::Storage, ErrorLatch::None) => [true, false, true],
        }
    }
}

/// Returns whether `value` completed and satisfies its standard UUID's length constraint.
/// Truncation independently records lost capacity.
fn valid_read(value: &InfoValue) -> bool {
    value.result == ReadResult::Ok
        && value.failure.is_none()
        && info_length_valid(value.uuid, value.value.as_slice().len())
}

/// Returns whether `probe` includes a live failure worth latching.
/// An unfinished extension can still complete. A failed read cannot be undone by a retry.
///
/// ```
/// use dashboard_core::discovery::{Probe, ProbeError, inspection_failed};
/// let mut probe = Probe::new();
/// probe.state_mut().error = ProbeError::Timeout;
/// assert!(inspection_failed(&probe), "timeout");
/// ```
// One out-of-line validator for both live publication and event admission.
// Inlining here duplicates the vendor-read and terminal checks across codegen units.
#[inline(never)]
#[must_use = "Latch failures before processing the next event."]
pub fn inspection_failed(probe: &Probe) -> bool {
    let state = probe.state();
    let inspection = &state.inspection;
    state.error != ProbeError::None
        || state.failure.is_some()
        || inspection.malformed != 0
        || inspection.values.iter().any(|reading| !valid_read(reading))
        || inspection.collection.as_ref().is_some_and(|collection| {
            collection.summary().fault.is_some()
                || (collection.summary().ended_at_ms.is_some() && !collection.live_successful())
        })
        || inspection.identity.as_ref().is_some_and(|identity| {
            identity.metadata().fault.is_some()
                || (identity.metadata().ended_at_ms.is_some() && !identity.successful())
                || identity
                    .metadata()
                    .vendor_values
                    .iter()
                    .flatten()
                    .any(|reading| reading.result != ReadResult::Ok || reading.failure.is_some())
        })
}

/// Returns whether `probe` lost catalogue or inspection evidence to a capacity bound.
/// Lifetime counters from earlier recoveries do not contribute.
///
/// ```
/// use dashboard_core::discovery::{Probe, evidence_lost};
/// let mut probe = Probe::new();
/// probe.state_mut().inspection.omitted = 1;
/// assert!(evidence_lost(&probe), "missing inventory row");
/// ```
#[inline]
#[must_use = "Latch capacity loss before replacing evidence."]
pub fn evidence_lost(probe: &Probe) -> bool {
    let inspection = &probe.state().inspection;
    probe.state().catalog.overflow_reports() != 0
        || inspection.omitted != 0
        || inspection.values.iter().any(|reading| reading.value.truncated)
        || inspection.identity.as_ref().is_some_and(|identity| {
            identity
                .metadata()
                .vendor_values
                .iter()
                .flatten()
                .any(|reading| reading.value.truncated)
                || (identity.metadata().ended_at_ms.is_some() && identity.raw_incomplete())
        })
}

/// Returns whether `probe` has a coherent peer, inventory, link, extension and actual cleanup.
/// The live owner publishes connection and extension observations inside the inspection window.
fn clean_inspection(probe: &Probe) -> bool {
    let state = probe.state();
    let inspection = &state.inspection;
    let (Some(start), Some(end), Some(link)) = (inspection.started_at_ms, inspection.ended_at_ms, inspection.link)
    else {
        return false;
    };
    if probe.cancel_collection()
        || !inspection.complete
        || !inspection.cleanup_complete
        || !normal_reason(inspection.disconnect_reason)
        || state.failure_context.local_error.is_some()
        || state
            .failure_context
            .disconnect_reason
            .is_some_and(|code| Some(code) != inspection.disconnect_reason)
        || !inspection.stages.iter().all(|&done| done)
        || link.att_mtu.is_none()
        || !link.mtu_valid()
        || !link.within(Some(start), Some(end))
        || state
            .request
            .action
            .peer()
            .is_none_or(|peer| probe.selected_device().is_none_or(|device| device.peer != peer))
        || evidence_lost(probe)
        || inspection_failed(probe)
    {
        return false;
    }
    let identity_ok = inspection
        .identity
        .as_ref()
        .map_or(!state.identity_mode && !state.collection_enabled, |trial| {
            state.identity_mode
                && trial.metadata().started_at_ms >= start
                && trial.metadata().ended_at_ms.is_some_and(|at| at <= end)
        });
    identity_ok
        && match state.request.action {
            Action::Scan(_) => false,
            Action::Inspect(_) => inspection.collection.is_none(),
            Action::Collect(_) => {
                state.identity_mode
                    && state.collection_enabled
                    && inspection.collection.as_ref().is_some_and(|trial| {
                        trial.summary().started_at_ms >= start
                            && trial.summary().ended_at_ms.is_some_and(|at| at <= end)
                    })
            }
        }
}
