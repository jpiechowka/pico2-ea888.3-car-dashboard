//! Fixed synthetic fixtures and injection outcomes. No vehicle qualification.
use core::ops::Range;

use dashboard_config::{Channel, ControlPage, WidgetChannel};
use dashboard_core::acquisition::DashboardSnapshot;
use dashboard_core::samples::{Quality, Sample, SampleError, SensorId};
use dashboard_core::status_led::{LedDuty, PresentedWarning};

#[cfg(test)]
use super::ControlSimulator;
use crate::transactions::AcceptedConfigKey;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
/// Explicit deterministic fixture selection; dropped completion/reset-delay behavior is applied by the browser
/// transport adapter.
#[cfg_attr(doc, doc = include_str!("examples/projection.md"))]
pub enum Scenario {
    #[default]
    /// Shared synthetic batch generator, including explicit demo operating context.
    Normal,
    /// Bounded elapsed schedule targeting one configured warning witness at a time.
    Warnings,
    /// Alternate channel domain minima/maxima every two simulated seconds.
    MinMax,
    /// Same typed extreme schedule, presented as a text-width inspection fixture.
    WidthStress,
    /// Advance control/time without publishing any sample.
    Missing,
    /// Seed once, then advance time without refreshing readings.
    Stale,
    /// Seed once, then inject coolant transport-error quality.
    SourceFault,
    /// Normal typed readings while the UI defers statistics-reset acknowledgement.
    DelayedResetAck,
    /// Normal typed readings while the UI withholds display completion.
    DroppedCompletion,
}
impl Scenario {
    /// Stable scenario selector order.
    pub const ALL: [Self; 9] = [
        Self::Normal,
        Self::Warnings,
        Self::MinMax,
        Self::WidthStress,
        Self::Missing,
        Self::Stale,
        Self::SourceFault,
        Self::DelayedResetAck,
        Self::DroppedCompletion,
    ];

    /// Returns the visible synthetic-scenario label.
    #[cfg_attr(doc, doc = include_str!("examples/projection.md"))]
    #[must_use = "Display the current fixture or injection result."]
    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Normal => "Normal demo",
            Self::Warnings => "Warnings",
            Self::MinMax => "Channel minima/maxima",
            Self::WidthStress => "Width stress",
            Self::Missing => "Missing data",
            Self::Stale => "Stale data",
            Self::SourceFault => "Source fault",
            Self::DelayedResetAck => "Delayed reset acknowledgment",
            Self::DroppedCompletion => "Dropped display completion",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Scenario/startup action refusal, distinct from per-sensor admission results.
#[cfg_attr(doc, doc = include_str!("examples/scenarios.md"))]
pub enum SimulationError {
    /// Captured project dashboard failed decode or differs from this accepted owner.
    InvalidProject,
    /// Required source generation or owner identity cannot be issued.
    Exhausted,
    /// Requested scenario time precedes accepted simulation time.
    Backdated,
    /// Unapplied/invalid inspection has no accepted source-mutation authority.
    InspectionOnly,
}
#[derive(Clone, Copy, Debug, PartialEq)]
/// Explicit typed synthetic injection; raw samples retain their supplied provenance for shared-gate testing.
#[cfg_attr(doc, doc = include_str!("examples/inject.md"))]
pub enum SimulationInput {
    /// Construct a Demo sample with next checked sequence for one canonical channel.
    Channel {
        /// Channel selecting canonical quantity/unit and metadata sequence.
        channel: Channel,
        /// Canonical bar, Celsius, volts or dimensionless lambda value; shared admission checks validity.
        value: f32,
        /// Synthetic receipt milliseconds; the observation clock advances to at least this time.
        at_ms: u64,
    },
    /// Submit an exact sample against current simulation time, including future/source/sequence rejection cases.
    Sample(
        /// Supplied quantity, receipt timestamp, sequence and source.
        Sample,
    ),
    /// Mark quality unavailable/error without fabricating a numeric reading.
    Fault {
        /// Affected sensor metadata slot.
        sensor: SensorId,
        /// Shared fault-quality observation.
        quality: Quality,
        /// Fault observation milliseconds; backdated owner updates may be rejected.
        at_ms: u64,
    },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Local input result, preserving parsing/policy failure separately from shared sample admission.
#[cfg_attr(doc, doc = include_str!("examples/outcome.md"))]
pub enum InputOutcome {
    /// Shared owner admitted the sample or fault observation.
    Accepted,
    /// Shared owner refused sample/fault admission.
    Rejected(
        /// Value, timestamp, ordering or provenance rejection; faults map refusal to `OutOfOrder`.
        SampleError,
    ),
    /// Trimmed text could not parse as f32.
    Parse,
    /// Ordinary input parsed as infinity or NaN.
    NotFinite,
    /// Ordinary input falls outside the channel's synthetic testing domain.
    TestingRange,
    /// Input exceeds the 64-byte UTF-8 text allowance.
    TooLong,
    /// Required time/sample/source identity cannot advance safely.
    Exhausted,
    /// Candidate/invalid inspection cannot dispatch accepted acquisition input.
    InspectionOnly,
}

/// Retains only bounded text. An oversized visible edit revokes dispatch of
/// the previous value until a subsequent bounded edit is observed.
#[cfg_attr(doc, doc = include_str!("examples/text.md"))]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BoundedText<const N: usize> {
    /// Last admitted text, at most N UTF-8 bytes; oversize edits retain it only for display, not dispatch.
    text: String,
    /// Current visible edit exceeded N, revoking dispatch of retained text.
    blocked: bool,
}
impl<const N: usize> BoundedText<N> {
    /// Observes `text`; returns true after replacing retained bytes within N, false after blocking an oversized edit.
    /// An oversized edit leaves prior text intact but `admitted`() unavailable; a later bounded edit clears the block.
    #[cfg_attr(doc, doc = include_str!("examples/text.md"))]
    #[inline]
    pub fn observe(
        &mut self,
        text: &str,
    ) -> bool {
        self.blocked = text.len() > N;
        if self.blocked {
            return false;
        }
        self.text.clear();
        self.text.push_str(text);
        true
    }

    /// Returns last bounded text for display, even when a newer oversized edit revoked its dispatch authority.
    #[cfg_attr(doc, doc = include_str!("examples/text.md"))]
    #[must_use = "Use retained text for display only."]
    #[inline]
    pub fn text(&self) -> &str { &self.text }

    /// Returns whether the most recently observed edit exceeded the byte bound.
    #[cfg_attr(doc, doc = include_str!("examples/text.md"))]
    #[must_use = "Check whether this edit revoked dispatch."]
    #[inline]
    pub const fn is_blocked(&self) -> bool { self.blocked }

    /// Returns retained text only while the latest edit is bounded, otherwise None; empty initial text is admitted.
    #[cfg_attr(doc, doc = include_str!("examples/text.md"))]
    #[must_use = "Only dispatch text while the visible edit is bounded."]
    #[inline]
    pub fn admitted(&self) -> Option<&str> { (!self.blocked).then_some(self.text.as_str()) }
}
impl InputOutcome {
    /// Returns a fixed explanatory label without embedding potentially private/raw input text.
    #[cfg_attr(doc, doc = include_str!("examples/outcome.md"))]
    #[must_use = "Display the current fixture or injection result."]
    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Accepted => "Accepted synthetic sample",
            Self::Rejected(SampleError::InvalidValue) => "Rejected by shared gate: invalid value",
            Self::Rejected(SampleError::OutOfOrder) => "Rejected by shared gate: out of order",
            Self::Rejected(SampleError::Future) => "Rejected by shared gate: future timestamp",
            Self::Rejected(SampleError::Source) => "Rejected by shared gate: source mismatch",
            Self::Parse => "Enter a Rust decimal number",
            Self::NotFinite => "Ordinary input must be finite",
            Self::TestingRange => "Input outside synthetic testing range",
            Self::TooLong => "Input exceeds 64 UTF-8 bytes",
            Self::Exhausted => "Simulation identity exhausted",
            Self::InspectionOnly => "Inspection only; input not dispatched",
        }
    }
}
/// A synthetic warning candidate with the channel defining its units.
/// The simulator produces only finite values within the selected test domain.
///
/// # Examples
///
/// ```
/// use dashboard_config::{Channel, WidgetChannel};
/// use dashboard_configurator::simulator::WarningWitness;
///
/// let witness = WarningWitness {
///     channel: WidgetChannel::Oil,
///     value: 120.0,
/// };
/// assert_eq!(
///     witness.channel.scalar(),
///     Some(Channel::Oil),
///     "oil sensor identity"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WarningWitness {
    /// Channel to receive this synthetic sample.
    pub channel: WidgetChannel,
    /// Canonical value in the captured channel's units.
    pub value: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
/// Availability of one synthetic warning witness, never a vehicle operating recommendation.
#[cfg_attr(doc, doc = include_str!("examples/warning-fixture.md"))]
pub enum WarningFixture {
    /// Missing widget or disabled warning rule.
    Disabled,
    /// Finite candidate inside the channel test domain; actual warning still needs shared context/dwell admission.
    Available(
        /// Candidate used to select the scalar or cylinder injection path.
        WarningWitness,
    ),
    /// Required context or a finite bounded witness is unavailable.
    Unavailable(
        /// Static reason shown beside the synthetic scenario.
        &'static str,
    ),
}
#[derive(Clone, Copy, Debug)]
/// Immutable UI projection joining accepted acquisition evidence with current displayed control/inspection state.
#[cfg_attr(doc, doc = include_str!("examples/projection.md"))]
pub struct SimulatorProjection {
    /// Selected synthetic fixture.
    pub scenario: Scenario,
    /// Local source generation or None at exhaustion; not full callback authority.
    pub source_epoch: Option<u64>,
    /// Accepted acquisition milliseconds, not necessarily inspection display time.
    pub now_ms: u64,
    /// Coherent accepted acquisition publication.
    pub snapshot: DashboardSnapshot,
    /// Displayed accepted/inspection control page.
    pub page: ControlPage,
    /// Displayed accepted/inspection view ID.
    pub view: u8,
    /// Candidate/invalid inspection is active and cannot dispatch accepted source effects.
    pub invalid: bool,
    /// Exact pending statistics-reset token, or None.
    pub reset_token: Option<u64>,
    /// Accepted completed warning identity, not a candidate warning projection.
    pub completed_warning: PresentedWarning,
    /// Accepted completed-scene logical RGB duty.
    pub led: LedDuty,
    /// Latest per-channel input attempt results; absent until recorded.
    pub outcomes: [Option<InputOutcome>; 8],
}

/// Checked callback identity, separate from source and optimization cache identities.
#[cfg_attr(doc, doc = include_str!("examples/callbacks.md"))]
#[derive(Debug)]
pub struct CallbackGate {
    /// Retirable epochs, with the current epoch at the start. None permanently after overflow.
    epoch: Option<Range<u64>>,
}
#[derive(Clone, Copy, Debug)]
/// Captured callback epoch and exact source, optionally bound to accepted editor lineage.
#[cfg_attr(doc, doc = include_str!("examples/callbacks.md"))]
pub struct CallbackToken {
    /// Gate lifetime at capture.
    epoch: u64,
    /// Opaque simulator owner/generation authority.
    source: super::SourceSessionKey,
    /// Accepted editor configuration lineage when captured for browser work; None for source-only callbacks.
    editor: Option<AcceptedConfigKey>,
}
impl Default for CallbackGate {
    /// Returns an epoch-zero callback gate.
    ///
    /// Retiring the default generation invalidates a previously captured token. See
    /// [`preview_defaults_isolate_invalid_drafts`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/state_contracts.rs).
    #[inline]
    fn default() -> Self { Self::new() }
}
impl CallbackGate {
    /// Returns a live epoch-zero gate with no callback allocation or scheduling.
    #[cfg_attr(doc, doc = include_str!("examples/callbacks.md"))]
    #[must_use = "Keep the callback gate for this UI lifetime."]
    #[inline]
    pub const fn new() -> Self {
        Self {
            epoch: Some(0..u64::MAX),
        }
    }

    /// Returns a callback capability for available `source`, or None if source/gate identity is exhausted.
    /// Does not schedule work or retire prior captures in the same epoch.
    #[cfg_attr(doc, doc = include_str!("examples/callbacks.md"))]
    #[must_use = "A callback needs a live source and gate."]
    #[inline]
    pub fn capture(
        &self,
        source: Option<super::SourceSessionKey>,
    ) -> Option<CallbackToken> {
        Some(CallbackToken {
            epoch: self.epoch.as_ref()?.start,
            source: source?,
            editor: None,
        })
    }

    /// Returns a capability bound to exact `source` and accepted `editor` lineage, or None for unavailable source/gate
    /// identity.
    #[cfg_attr(doc, doc = include_str!("examples/callbacks.md"))]
    #[must_use = "Retain the exact source and accepted editor lineage."]
    #[inline]
    pub fn capture_for_editor(
        &self,
        source: Option<super::SourceSessionKey>,
        editor: AcceptedConfigKey,
    ) -> Option<CallbackToken> {
        let mut token = self.capture(source)?;
        token.editor = Some(editor);
        Some(token)
    }

    /// Returns whether `token` matches current gate, exact `source` and accepted `editor` lineage; source-only tokens
    /// fail.
    #[cfg_attr(doc, doc = include_str!("examples/callbacks.md"))]
    #[must_use = "Check editor lineage before consuming pixels."]
    #[inline]
    pub fn is_current_for_editor(
        &self,
        token: CallbackToken,
        source: Option<super::SourceSessionKey>,
        editor: AcceptedConfigKey,
    ) -> bool {
        token.editor == Some(editor) && self.is_current(token, source)
    }

    /// Returns whether `token` matches this gate and exact available `source`; missing identities never compare as
    /// authority.
    #[cfg_attr(doc, doc = include_str!("examples/callbacks.md"))]
    #[must_use = "Ignore obsolete callbacks."]
    #[inline]
    pub fn is_current(
        &self,
        token: CallbackToken,
        source: Option<super::SourceSessionKey>,
    ) -> bool {
        self.epoch.as_ref().is_some_and(|epochs| epochs.start == token.epoch) && source == Some(token.source)
    }

    /// Invalidates previous callbacks with checked increment; exhaustion permanently disables capture/admission.
    #[cfg_attr(doc, doc = include_str!("examples/callbacks.md"))]
    #[inline]
    pub fn retire(&mut self) {
        if let Some(epochs) = self.epoch.as_mut()
            && epochs.next().is_none()
        {
            self.epoch = None;
        }
    }
}

#[cfg(test)]
/// Callback retirement at the counter boundary never revives previously captured authority.
mod callback_limits {
    use alloc::format;

    use dashboard_config::{default_config, validate};

    use super::*;
    use crate::fixture_checks::{Checked as _, check};
    /// Gate exhaustion rejects old token and every subsequent capture, including repeated retire calls.
    ///
    /// # Errors
    /// Returns an error if the final callback remains usable after retirement.
    #[test]
    fn exhausted_callback_epoch_never_reissues_an_old_capability() -> Result<(), String> {
        let sim = ControlSimulator::new(validate(default_config()).checked()?);
        let mut gate = CallbackGate {
            epoch: Some(u64::MAX..u64::MAX),
        };
        let token = gate.capture(sim.source_key()).checked()?;
        gate.retire();
        check!(!gate.is_current(token, sim.source_key()));
        check!(gate.capture(sim.source_key()).is_none());
        gate.retire();
        check!(gate.capture(sim.source_key()).is_none());

        Ok(())
    }
}
