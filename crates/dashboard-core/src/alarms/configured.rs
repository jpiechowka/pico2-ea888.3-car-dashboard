//! Configured warning slots and their compact, per-widget episode state.
//!
//! Widget order selects the rule. Scalar readings come from the corresponding
//! sensor lane, while grouped ignition uses a separate four-member mask.
use dashboard_config::{Applicability, LimitMode, MAX_WIDGETS, ValidatedConfig};

use super::{
    ACKNOWLEDGED,
    ACTIVE,
    Alerts,
    CLEARED,
    Context,
    DEMO_RULES,
    DashboardSnapshot,
    DataMode,
    Inputs,
    LATCHED,
    Limit,
    PENDING,
    PENDING_CLEAR,
    Rule,
    RuleEngineState,
    SensorId,
    Source,
    State,
    Status,
    VALID,
    evaluate_channels,
    fmt,
    initial_status,
};
use crate::cache_diagnostics::{CacheExhaustionCause, CacheExhaustionStatus};
use crate::cylinders::{Cylinder, FRESHNESS_MS, IgnitionSnapshot};
use crate::warning_state::{Attention, CommandResult, WarningCommand, WarningEligibility};

/// One-byte status plus group marker and current four-cylinder membership.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PublishedStatus(
    /// Raw status in bits 0 through 2, member mask in bits 3 through 6, group marker in bit 7.
    u8,
);
impl PublishedStatus {
    /// Returns the encoded raw `status`; `group` selects grouped interpretation and `mask`
    /// supplies its bounded low-four membership bits. No scalar channel is implied.
    ///
    /// An active group with members one and three preserves mask 5 alongside its status.
    /// See [`adjacent_group_masks_are_independent`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/alarms/configured.rs).
    const fn new(
        status: Status,
        group: bool,
        mask: u8,
    ) -> Self {
        let raw = match status {
            Status::Disabled => 0_u8,
            Status::Unavailable => 1,
            Status::Normal => 2,
            Status::Pending => 3,
            Status::Active => 4,
        };
        Self(raw | ((mask & 15) << 3) | if group { 128 } else { 0 })
    }

    /// Returns the raw decision; impossible private encodings fail unavailable.
    ///
    /// Both groups decode as active even when their member bits differ.
    /// See [`adjacent_group_masks_are_independent`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/alarms/configured.rs).
    const fn status(self) -> Status {
        match self.0 & 7 {
            0 => Status::Disabled,
            2 => Status::Normal,
            3 => Status::Pending,
            4 => Status::Active,
            _ => Status::Unavailable,
        }
    }

    /// Return whether this slot carries a four-cylinder group.
    ///
    /// A published group in slot zero has no scalar channel.
    /// See [`adjacent_group_masks_are_independent`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/alarms/configured.rs).
    const fn group(self) -> bool { self.0 & 128 != 0 }

    /// Returns the published current group membership, independent of current age.
    ///
    /// Current masks 5 and 10 survive independent publication in adjacent slots.
    /// See [`adjacent_group_masks_are_independent`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/alarms/configured.rs).
    const fn mask(self) -> u8 { (self.0 >> 3) & 15 }
}

/// Position in the 64-slot widget bank, independent of the sensor channel.
///
/// Even a valid position may refer to an unused or disabled warning slot.
///
/// # Examples
///
/// ```
/// use dashboard_core::alarms::RuleIndex;
/// let last = RuleIndex::new(63);
/// assert_eq!(last.map(RuleIndex::index), Some(63), "final warning slot");
/// assert_eq!(RuleIndex::new(64), None, "no slot beyond the mask");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RuleIndex(
    /// Widget/rule index in `0..MAX_WIDGETS`; construction bounds it.
    u8,
);
impl RuleIndex {
    /// Returns a bounded rule index for `index` below `MAX_WIDGETS`, otherwise `None`.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::alarms::RuleIndex;
    /// const FIRST: Option<RuleIndex> = RuleIndex::new(0);
    /// assert_eq!(FIRST.map(RuleIndex::index), Some(0), "first position");
    /// assert_eq!(RuleIndex::new(usize::MAX), None, "reject before narrowing");
    /// ```
    #[inline]
    #[must_use = "Use the validated widget slot"]
    pub const fn new(index: usize) -> Option<Self> {
        if index < MAX_WIDGETS
            && let Ok(slot) = u8::try_from(index)
        {
            Some(Self(slot))
        } else {
            None
        }
    }

    /// Returns the validated zero-based widget/rule array index.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::alarms::RuleIndex;
    /// let position = RuleIndex::new(42);
    /// assert!(position.is_some(), "rule slot 42 is in range");
    /// if let Some(slot) = position {
    ///     assert_eq!(RuleIndex::index(slot), 42, "preserve the widget position");
    /// }
    /// ```
    #[inline]
    #[must_use = "Address the rule in widget order"]
    pub const fn index(self) -> usize { usize::from(self.0) }
}

/// Each byte contains two slots, with the even index in the low nibble.
const IDENTITY_BYTES: usize = MAX_WIDGETS.strict_div(2);
/// Rule slots, event masks and packed channel pairs must cover exactly the same range.
const _: () = assert!(
    MAX_WIDGETS == 64 && IDENTITY_BYTES == 32,
    "64 rule bits require 32 channel bytes"
);

/// Return the low or high nibble shift for the zero-based rule `slot`.
///
/// Slot zero uses shift zero and slot one uses shift four for the same byte.
/// See [`adjacent_group_masks_are_independent`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/alarms/configured.rs).
const fn nibble_shift(slot: usize) -> u32 { if slot & 1 == 0 { 0 } else { 4 } }

/// Replace one four-bit `identity` in `packed` at the parity of `slot` without changing its neighbour.
///
/// Clearing the low member mask changes 0xA5 to 0xA0 without disturbing the upper group.
/// See [`adjacent_group_masks_are_independent`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/alarms/configured.rs).
const fn write_identity(
    packed: &mut u8,
    slot: usize,
    identity: u8,
) {
    let shift = nibble_shift(slot);
    *packed = (*packed & !(15 << shift)) | ((identity & 15) << shift);
}

/// Remove and return the lowest enabled widget position in `mask`.
/// Return `None` for an empty mask. A nonzero 64-bit mask has at most 63 trailing zeroes.
///
/// A sparse mask containing bits 63, 2 and 0 yields positions 0, 2, 63 and then no more.
/// See [`rule_boundaries_and_mask_order`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/alarms/configured.rs).
fn next_enabled(mask: &mut u64) -> Option<usize> {
    if *mask == 0 {
        return None;
    }
    let slot = usize::try_from(mask.trailing_zeros()).ok()?;
    *mask &= mask.strict_sub(1);
    Some(slot)
}

/// Published raw rule states and the episodes retained for acknowledgment.
///
/// Compare snapshots for exact state changes. Use the owning
/// [`DashboardSnapshot`] to qualify availability and freshness when presenting a warning.
///
/// # Examples
///
/// ```
/// use dashboard_config::{default_config, validate};
/// use dashboard_core::alarms::{RuleAlerts, RuleEngine};
/// use dashboard_core::samples::DataMode;
/// let mut candidate = default_config();
/// candidate.widgets.clear();
/// let initial = validate(candidate)
///     .map(|config| RuleEngine::new(&config, DataMode::Vehicle, [None; 8]).snapshot());
/// assert_eq!(
///     initial,
///     Ok(RuleAlerts::DISABLED),
///     "an empty view has no rule identities"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RuleAlerts {
    /// Packed raw state/member bits per configured widget; unused slots are disabled.
    states: [PublishedStatus; MAX_WIDGETS],
    /// Inclusive raw-validity deadlines in monotonic milliseconds.
    expires: [u64; MAX_WIDGETS],
    /// Two slots per byte, each storing a scalar ID (0 to 7), an unused marker (8) or group membership.
    channels: [u8; IDENTITY_BYTES],
    /// Latest non-reversed raw-policy evaluation time in milliseconds.
    evaluated_at: u64,
    /// Remembered episode bits awaiting qualified clear and acknowledgment.
    latched: u64,
    /// Episode bits with qualified completed clear dwell.
    cleared: u64,
    /// Episode bits with accepted acknowledgment.
    acknowledged: u64,
    /// Episode bits with nonzero producer-managed snooze deadlines.
    snoozed: u64,
    /// Saturating activation watermark; MAX is terminal, not an issued episode ID.
    event_serial: u64,
    /// Last command result exposed to presentation, including rejected commands.
    result: CommandResult,
}
impl RuleAlerts {
    /// All rules disabled, no episodes, no command result and event watermark zero.
    pub const DISABLED: Self = Self {
        states: [PublishedStatus::new(Status::Disabled, false, 0); MAX_WIDGETS],
        expires: [0; MAX_WIDGETS],
        channels: [0x88; IDENTITY_BYTES],
        evaluated_at: 0,
        latched: 0,
        cleared: 0,
        acknowledged: 0,
        snoozed: 0,
        event_serial: 0,
        result: CommandResult::EMPTY,
    };

    /// Return the saturating event watermark associated with this publication.
    /// The terminal value disables acknowledgments without hiding active alarms.
    ///
    /// A newly active second cylinder at 200 ms advances the event watermark.
    /// See [`new_member_changes_episode_identity_and_preserves_fresh_sibling`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/tests/ignition_warnings.rs).
    pub(crate) const fn event_serial(&self) -> u64 { self.event_serial }

    /// Return the last command response, including rejected requests and cached replies.
    ///
    /// A request for absent widget 63 publishes the rejection with no accepted bits.
    /// See [`unbound_command_stays_rejected`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/alarms/configured.rs).
    pub(crate) const fn result(&self) -> CommandResult { self.result }

    /// Returns the packed scalar channel for widget `index`, or `None` for grouped
    /// widgets and unused positions. Disabled scalar widgets retain their identity.
    ///
    /// Mask 5 in an ignition group cannot be interpreted as a scalar sensor.
    /// See [`adjacent_group_masks_are_independent`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/alarms/configured.rs).
    pub(crate) fn channel(
        &self,
        index: RuleIndex,
    ) -> Option<SensorId> {
        let slot = index.index();
        if self.states.get(slot)?.group() {
            return None;
        }
        let channel = self.identity(slot)?;
        SensorId::ALL.get(usize::from(channel)).copied()
    }

    /// Return the four-bit scalar identity or group mask for `slot`, or `None` outside storage.
    ///
    /// When the packed byte is 0xA5, the odd slot retains member mask 10.
    /// See [`adjacent_group_masks_are_independent`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/alarms/configured.rs).
    fn identity(
        &self,
        slot: usize,
    ) -> Option<u8> {
        let packed = self.channels.get(slot >> 1_u32)?;
        Some((packed >> nibble_shift(slot)) & 15)
    }

    /// Returns current fresh group membership for `index` using coherent `samples`
    /// at `now` milliseconds; only raw Active statuses yield a nonzero mask.
    ///
    /// At 701 ms the still fresh second cylinder contributes mask 2.
    /// See [`new_member_changes_episode_identity_and_preserves_fresh_sibling`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/tests/ignition_warnings.rs).
    pub(crate) fn ignition_mask_at(
        &self,
        index: RuleIndex,
        samples: &DashboardSnapshot,
        now: u64,
    ) -> u8 {
        let Some(state) = self.states.get(index.index()) else {
            return 0;
        };
        if !state.group() || state.status() != Status::Active || now < self.evaluated_at {
            return 0;
        }
        Self::fresh_group_mask(state.mask(), samples, now)
    }

    /// Returns remembered episode members for group `index`, including faulted
    /// members; scalar/unused/unlatched slots return zero and imply no live data.
    ///
    /// The last two latched groups return independent remembered masks 5 and 10.
    /// See [`adjacent_group_masks_are_independent`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/alarms/configured.rs).
    pub(crate) fn ignition_latched_mask(
        &self,
        index: RuleIndex,
    ) -> u8 {
        let slot = index.index();
        if self.states.get(slot).is_some_and(|entry| entry.group()) && self.latched & (1_u64 << slot) != 0 {
            self.identity(slot).unwrap_or(0)
        } else {
            0
        }
    }

    /// Return the low four bits of `mask` filtered by demo mode, source and freshness
    /// in coherent `samples` at monotonic `now` milliseconds, without mutating dwell.
    ///
    /// At 701 ms the old first-cylinder sample drops out while the second remains fresh.
    /// See [`new_member_changes_episode_identity_and_preserves_fresh_sibling`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/tests/ignition_warnings.rs).
    fn fresh_group_mask(
        mask: u8,
        samples: &DashboardSnapshot,
        now: u64,
    ) -> u8 {
        let mut fresh = 0;
        for cylinder in Cylinder::ALL {
            let bit = 1 << cylinder.index();
            if mask & bit != 0 && samples.ignition().value_at(cylinder, samples.mode(), now).is_some() {
                fresh |= bit;
            }
        }
        fresh
    }

    /// Returns raw status qualified with `samples` at `now` milliseconds plus
    /// remembered flags for widget `index`. Reader does not advance/expire snoozes;
    /// producer ticking owns those deadlines.
    ///
    /// Acknowledging a full 64-rule bank leaves the last rule marked acknowledged.
    /// See [`all64_rules_and_rule63_commands_do_not_alias_channels`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/advanced_alarms.rs).
    pub(crate) fn eligibility(
        &self,
        index: RuleIndex,
        samples: &DashboardSnapshot,
        now: u64,
    ) -> WarningEligibility {
        let bit = 1_u64 << index.index();
        WarningEligibility {
            status: self.status_at(index, samples, now),
            latched: self.latched & bit != 0,
            cleared: self.cleared & bit != 0,
            acknowledged: self.acknowledged & bit != 0,
            attention_gate: if self.snoozed & bit != 0 {
                Attention::Snoozed
            } else {
                Attention::Enabled
            },
        }
    }

    /// Returns widget `index` status qualified by coherent `samples` at `now`
    /// milliseconds. Reversed time, expiry or absent channel value makes enabled
    /// status Unavailable; Disabled remains Disabled and dwell is never advanced.
    ///
    /// The group stays active with one fresh negative correction and a stale sibling.
    /// See [`new_member_changes_episode_identity_and_preserves_fresh_sibling`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/tests/ignition_warnings.rs).
    pub(crate) fn status_at(
        &self,
        index: RuleIndex,
        samples: &DashboardSnapshot,
        now: u64,
    ) -> Status {
        let slot = index.index();
        let Some(published) = self.states.get(slot) else {
            return Status::Unavailable;
        };
        let status = published.status();
        if published.group() {
            if status == Status::Disabled {
                return status;
            }
            let qualified = match status {
                Status::Active | Status::Pending => Self::fresh_group_mask(published.mask(), samples, now) != 0,
                Status::Normal => Self::fresh_group_mask(15, samples, now) == 15,
                Status::Disabled | Status::Unavailable => false,
            };
            return if now >= self.evaluated_at && qualified {
                status
            } else {
                Status::Unavailable
            };
        }
        if status != Status::Disabled
            && (now < self.evaluated_at
                || self.expires.get(slot).is_none_or(|deadline| now > *deadline)
                || self
                    .channel(index)
                    .and_then(|channel| samples.value_at(channel, now))
                    .is_none())
        {
            Status::Unavailable
        } else {
            status
        }
    }
}

/// One configured episode's raw dwell, activation identity and snooze deadline.
#[derive(Clone, Copy)]
pub(super) struct EpisodeState {
    /// Shared source/context/dwell state with remembered flags.
    raw: State,
    /// Nonzero activation identity, zero before activation or at terminal exhaustion.
    activation_serial: u64,
    /// Exclusive monotonic millisecond snooze expiry; zero means not snoozed.
    snooze_until_ms: u64,
}
impl Default for EpisodeState {
    /// Returns an empty unseen episode with no activation or snooze.
    ///
    /// A default episode has zero activation identity and no snooze deadline.
    /// See [`constant_episode_and_rule_storage_match_original_empty_fields`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/alarms/configured.rs).
    fn default() -> Self { Self::EMPTY }
}
impl EpisodeState {
    /// Empty constant episode for allocation-free fixed array initialization.
    const EMPTY: Self = Self {
        raw: State::EMPTY,
        activation_serial: 0,
        snooze_until_ms: 0,
    };
}

/// Updates `state` for shared group `warning` from independent `ignition` observations
/// at `now` milliseconds and owner raw `sequence`. Returns raw status/current
/// member mask.
///
/// Hysteresis uses strict negative-side trigger and inclusive
/// clear; only capture timestamps advance shared dwell. All four cylinders
/// must be fresh and clear to complete clearing, including a remembered latch.
/// Writes `expires` with the inclusive support deadline in monotonic milliseconds
/// before the sequence check. Missing support returns before changing the deadline.
///
/// All four fresh corrections must support clearing in
/// [`independent_hysteresis_and_all_cylinders_required_for_clear`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/tests/ignition_warnings.rs).
fn advance_ignition(
    state: &mut State,
    ignition: &IgnitionSnapshot,
    sequence: u64,
    warning: &dashboard_config::WarningSettings,
    now: u64,
    expires: &mut u64,
) -> (Status, u8) {
    let mut fresh = 0_u8;
    let mut clear = 0_u8;
    let mut hysteresis = state.group_hysteresis;
    let mut newest_active = 0_u64;
    let mut newest = 0_u64;
    let mut oldest = u64::MAX;
    for cylinder in Cylinder::ALL {
        let bit = 1 << cylinder.index();
        let Some((value, at)) = ignition
            .value_at(cylinder, DataMode::Demo, now)
            .zip(ignition.received_at_ms(cylinder))
        else {
            hysteresis &= !bit;
            continue;
        };
        fresh |= bit;
        newest = newest.max(at);
        oldest = oldest.min(at);
        if value >= warning.clear {
            clear |= bit;
            hysteresis &= !bit;
        }
        if value < warning.trigger {
            hysteresis |= bit;
        }
        if hysteresis & bit != 0 {
            newest_active = newest_active.max(at);
        }
    }
    if state
        .seen()
        .is_some_and(|(_, previous)| newest.checked_sub(previous).is_some_and(|gap| gap > FRESHNESS_MS))
    {
        state.invalidate();
        // A separated observation must trigger again, not inherit an old
        // cylinder's hysteresis through a period with no supporting samples.
        hysteresis = 0;
        for cylinder in Cylinder::ALL {
            if ignition
                .value_at(cylinder, DataMode::Demo, now)
                .is_some_and(|value| value < warning.trigger)
            {
                hysteresis |= 1 << cylinder.index();
            }
        }
    }
    state.group_hysteresis = hysteresis;
    let all_clear = fresh == 15 && clear == 15;
    if hysteresis == 0 && fresh != 15 {
        state.invalidate();
        return (Status::Unavailable, 0);
    }
    let clearing = all_clear && (state.flags & ACTIVE != 0 || state.flags & (LATCHED | CLEARED) == LATCHED);
    let condition_at = if clearing { newest } else { newest_active };
    let supported_until = if clearing { oldest } else { newest_active };
    *expires = supported_until.saturating_add(FRESHNESS_MS);
    if state.seen().is_some_and(|(seen, _)| sequence < seen) {
        state.invalidate();
        return (Status::Unavailable, 0);
    }
    let distinct = state.seen().is_none_or(|(seen, _)| sequence > seen);
    if distinct {
        let previous_at = state.at;
        state.record(sequence, previous_at.max(newest));
        state.flags |= VALID;
        if clearing || hysteresis != 0 && state.flags & ACTIVE == 0 {
            if state.flags & PENDING == 0 || (state.flags & PENDING_CLEAR != 0) != clearing {
                state.since = condition_at;
                state.flags |= PENDING;
                if clearing {
                    state.flags |= PENDING_CLEAR;
                } else {
                    state.flags &= !PENDING_CLEAR;
                }
            }
            if supported_until >= state.since
                && supported_until.strict_sub(state.since)
                    >= u64::from(if clearing { warning.off_ms } else { warning.on_ms })
            {
                if clearing {
                    state.flags &= !ACTIVE;
                    state.flags |= CLEARED;
                } else {
                    state.flags |= ACTIVE;
                    state.flags &= !CLEARED;
                }
                state.flags &= !(PENDING | PENDING_CLEAR);
            }
        } else {
            state.flags &= !(PENDING | PENDING_CLEAR);
        }
    }
    let status = state.status();
    let mask = if hysteresis != 0 {
        hysteresis
    } else if status == Status::Active || clearing && state.flags & LATCHED != 0 {
        state.group_members & fresh
    } else {
        0
    };
    (status, mask)
}

/// The legacy scalar view needs one status and deadline per sensor.
const _: () = assert!(
    MAX_WIDGETS >= SensorId::ALL.len(),
    "legacy state needs every sensor lane"
);

impl RuleEngineState {
    /// Empty construction storage; requires one immutable-policy initialization.
    pub(crate) const EMPTY: Self = Self {
        states: [EpisodeState::EMPTY; MAX_WIDGETS],
        alerts: RuleAlerts::DISABLED,
        sources: [None; 8],
        enabled: 0,
        last_ms: 0,
        last_command: WarningCommand {
            request_id: 0,
            run_id: 0,
            observed_event_serial: 0,
            rules: 0,
        },
        last_result: CommandResult::EMPTY,
    };

    /// Seed the legacy demo in an empty bank. Enabled channels start unavailable.
    /// No configured episode, command authority or vehicle source is installed.
    ///
    /// The newly initialized legacy bank matches the standalone synthetic rules before sampling.
    /// See [`channel_replay_preserves_dwell_expiry_and_isolates_widget_commands`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/acquisition.rs).
    pub(crate) fn initialize_demo(&mut self) {
        for (index, (rule, status)) in DEMO_RULES.iter().zip(&mut self.alerts.states).enumerate() {
            if rule.is_some() {
                self.enabled |= 1 << index;
            }
            *status = PublishedStatus::new(initial_status(*rule), false, 0);
        }
    }

    /// Return the legacy publication, retaining absolute millisecond deadlines.
    /// The widget budget covers every channel, checked at compile time.
    ///
    /// After 1000 ms of hot samples the published oil alarm is active.
    /// See [`channel_replay_preserves_dwell_expiry_and_isolates_widget_commands`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/acquisition.rs).
    pub(crate) fn legacy_snapshot(&self) -> Alerts {
        let mut result = Alerts::DISABLED;
        for (raw, published) in result.states.iter_mut().zip(&self.alerts.states) {
            *raw = published.status();
        }
        for (raw, published) in result.expires.iter_mut().zip(&self.alerts.expires) {
            *raw = *published;
        }
        result.evaluated_at = self.alerts.evaluated_at;
        result
    }

    /// Evaluate the fixed synthetic channels at `now` ms from qualified `inputs`
    /// and matching `contexts`. Return whether any raw status, expiry or clock
    /// changed, including a reversal that clears a pending dwell.
    ///
    /// A clock reversal from 1000 to 999 ms makes the previous oil activation unavailable.
    /// See [`channel_replay_preserves_dwell_expiry_and_isolates_widget_commands`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/acquisition.rs).
    pub(crate) fn update_demo(
        &mut self,
        inputs: &Inputs<'_>,
        contexts: &[Option<Context>; 8],
        now: u64,
    ) -> bool {
        let before = self.legacy_snapshot();
        let mut after = before;
        evaluate_channels(
            &DEMO_RULES,
            self.states.iter_mut().map(|episode| &mut episode.raw),
            &mut after,
            inputs,
            contexts,
            now,
        );
        if before == after {
            return false;
        }
        for (published, raw) in self.alerts.states.iter_mut().zip(after.states) {
            *published = PublishedStatus::new(raw, false, 0);
        }
        for (published, raw) in self.alerts.expires.iter_mut().zip(after.expires) {
            *published = raw;
        }
        self.alerts.evaluated_at = after.evaluated_at;
        true
    }

    /// Returns empty configured state bound to `config` rules applicable in `mode`
    /// with exact channel `sources`; caller preserves that configuration binding.
    ///
    /// A demo binding supplies the first boost rule but no rule at position 63 in the default view.
    /// See [`missing_widget_cannot_supply_a_rule`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/alarms/configured.rs).
    pub(crate) fn new(
        config: &ValidatedConfig,
        mode: DataMode,
        sources: [Option<Source>; 8],
    ) -> Self {
        let mut result = Self::EMPTY;
        result.initialize_bound_policy(config, mode, sources);
        result
    }

    // Construction only: mutate the already-present empty engine. The owner
    // supplies the configuration from its immutable stored handle.
    /// Initializes fresh empty storage from immutable `config`, explicit `mode`
    /// and exact `sources`. Enables Demo rules or `VehicleAndDemo` applicability;
    /// enabled slots begin Unavailable. Grouped rules admit Demo only and never
    /// acquire scalar identities. Construction-only; existing episodes are not reset.
    ///
    /// A vehicle binding leaves the synthetic ignition warning disabled.
    /// See [`group_warning_is_disabled_in_vehicle_mode`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/tests/ignition_warnings.rs).
    pub(crate) fn initialize_bound_policy(
        &mut self,
        config: &ValidatedConfig,
        mode: DataMode,
        sources: [Option<Source>; 8],
    ) {
        self.sources = sources;
        for (slot, (widget, status)) in config.config().widgets.iter().zip(&mut self.alerts.states).enumerate() {
            // The compile-time pairing invariant covers all MAX_WIDGETS slots.
            let Some(packed) = self.alerts.channels.get_mut(slot >> 1_u32) else {
                break;
            };
            let channel = widget.channel.scalar();
            let group = channel.is_none();
            let identity = match channel {
                Some(scalar) => {
                    let Ok(id) = u8::try_from(scalar.index()) else { continue };
                    id
                }
                None => 0,
            };
            write_identity(packed, slot, identity);
            let applicable = widget.warning.enabled
                && (mode == DataMode::Demo || widget.warning.applicability == Applicability::VehicleAndDemo)
                && (!group || mode == DataMode::Demo);
            let initial = if applicable {
                self.enabled |= 1_u64 << slot;
                Status::Unavailable
            } else {
                Status::Disabled
            };
            *status = PublishedStatus::new(initial, group, 0);
        }
    }

    /// Returns the current publication; does not tick raw freshness or snooze expiry.
    ///
    /// An empty view publishes a disabled bank without any event identity.
    /// See [`disabled_summary_excludes_configuration`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/alarms/configured.rs).
    pub(crate) const fn snapshot(&self) -> RuleAlerts { self.alerts }

    /// Returns whether any applicable configured rule exists, independent of data availability.
    ///
    /// An empty validated view has no active policy bits and prints a false enabled flag.
    /// See [`disabled_summary_excludes_configuration`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/alarms/configured.rs).
    pub(crate) const fn enabled(&self) -> bool { self.enabled != 0 }

    /// Drops group hysteresis supported by `unavailable` cylinder bits before
    /// replacement observations overwrite their prior ages. Losing every active
    /// supporter or any shared-clear evidence breaks raw dwell/activation while
    /// preserving episode membership and acknowledgment. Caller preflights the
    /// impending acquisition mutation and evaluates/publishes afterward.
    ///
    /// After a gap, a correction of -1.5 degrees cannot inherit the earlier -3 degree trigger.
    /// See [`stale_member_must_retrigger_even_with_a_fresh_negative_sibling`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/tests/ignition_warnings.rs).
    pub(crate) fn invalidate_ignition_support(
        &mut self,
        unavailable: u8,
    ) {
        if unavailable == 0 {
            return;
        }
        let mut enabled = self.enabled;
        while let Some(slot) = next_enabled(&mut enabled) {
            if !self.alerts.states.get(slot).is_some_and(|entry| entry.group()) {
                continue;
            }
            let Some(episode) = self.states.get_mut(slot) else {
                continue;
            };
            let state = &mut episode.raw;
            state.group_hysteresis &= !unavailable;
            if state.group_hysteresis == 0 || state.flags & PENDING_CLEAR != 0 {
                state.invalidate();
            }
        }
    }

    /// Return the source-bound scalar rule for `slot` in immutable `config`.
    /// Missing widgets, groups and channels without an admitted source return `None`.
    ///
    /// A lookup at the maximum machine index returns no scalar policy.
    /// See [`missing_widget_cannot_supply_a_rule`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/alarms/configured.rs).
    fn rule(
        &self,
        config: &ValidatedConfig,
        slot: usize,
    ) -> Option<Rule> {
        let widget = config.config().widgets.get(slot)?;
        let sensor = SensorId::from_channel(widget.channel.scalar()?);
        let source = (*sensor.lane(&self.sources))?;
        let warning = &widget.warning;
        let limit = match warning.mode {
            LimitMode::OutsideWindow => {
                Limit::OutsideWindow {
                    low_on: warning.trigger,
                    low_off: warning.clear,
                    high_on: warning.advanced.trigger_high,
                    high_off: warning.advanced.clear_high,
                }
            }
            LimitMode::InsideWindow => {
                Limit::InsideWindow {
                    low_on: warning.trigger,
                    low_off: warning.clear,
                    high_on: warning.advanced.trigger_high,
                    high_off: warning.advanced.clear_high,
                }
            }
            LimitMode::High => {
                Limit::High {
                    on: warning.trigger,
                    off: warning.clear,
                }
            }
            LimitMode::Low => {
                Limit::Low {
                    on: warning.trigger,
                    off: warning.clear,
                }
            }
            LimitMode::LambdaDeviation => {
                Limit::LambdaDeviation {
                    on: warning.trigger,
                    off: warning.clear,
                    min_load: warning.min_load_percent,
                }
            }
        };
        // The immutable validated document establishes numeric invariants;
        // admission still binds every measurement to this channel/source.
        Some(Rule {
            sensor,
            source,
            limit,
            on_ms: warning.on_ms.into(),
            off_ms: warning.off_ms.into(),
            reference: "configured user threshold",
        })
    }

    /// Evaluate qualified `samples` and verified optional `contexts` at monotonic
    /// `now` milliseconds against immutable `config`.
    ///
    /// Visit enabled slots in ascending order. New raw activations clear
    /// acknowledgment, optionally latch and interrupt every snooze. Reversal
    /// invalidates raw decisions and snoozes while retaining remembered episodes.
    /// The terminal event serial preserves visibility and disables acknowledgment.
    ///
    /// `ignition` supplies cylinder observations and the raw owner sequence.
    /// Each newly active member issues a fresh event so an older acknowledgment
    /// cannot cover it.
    ///
    /// A second negative cylinder at 200 ms withdraws the first member's acknowledgment.
    /// See [`new_member_changes_episode_identity_and_preserves_fresh_sibling`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/tests/ignition_warnings.rs).
    pub(crate) fn update_inputs(
        &mut self,
        config: &ValidatedConfig,
        samples: &Inputs<'_>,
        contexts: &[Option<Context>; 8],
        now: u64,
        ignition: (&IgnitionSnapshot, u64),
    ) {
        let backwards = now < self.last_ms;
        let mut interrupt_snoozes = backwards;
        if !backwards {
            self.last_ms = now;
            self.alerts.evaluated_at = now;
        }
        let mut enabled = self.enabled;
        while let Some(slot) = next_enabled(&mut enabled) {
            let rule = self.rule(config, slot);
            let Some(published) = self.alerts.states.get_mut(slot) else {
                continue;
            };
            let group = published.group();
            if !group && rule.is_none() {
                continue;
            }
            let Some(episode) = self.states.get_mut(slot) else {
                continue;
            };
            let Some(expires) = self.alerts.expires.get_mut(slot) else {
                continue;
            };
            let state = &mut episode.raw;
            let was_active = state.flags & ACTIVE != 0;
            let previous_members = state.group_members;
            let Some(widget) = config.config().widgets.get(slot) else {
                // Inconsistent group binding cannot establish a fresh member.
                state.invalidate();
                state.group_hysteresis = 0;
                *published = PublishedStatus::new(Status::Unavailable, group, 0);
                continue;
            };
            let (status, mask) = if backwards {
                if let Some(policy) = rule {
                    state.consume(policy, samples, now);
                }
                state.invalidate();
                state.group_hysteresis = 0;
                (Status::Unavailable, 0)
            } else if group {
                advance_ignition(state, ignition.0, ignition.1, &widget.warning, now, expires)
            } else {
                let Some(policy) = rule else { continue };
                let context = *policy.sensor.lane(contexts);
                (state.advance(policy, samples, context, now, expires), 0)
            };
            *published = PublishedStatus::new(status, group, mask);
            let new_member = group && mask & !previous_members != 0;
            if group && status == Status::Active {
                if !was_active && state.flags & LATCHED == 0 {
                    state.group_members = 0;
                }
                state.group_members |= state.group_hysteresis;
            }
            if status == Status::Active && (!was_active || new_member) {
                self.alerts.event_serial = self.alerts.event_serial.saturating_add(1);
                // MAX is a terminal watermark, never an issued episode identity.
                episode.activation_serial = if self.alerts.event_serial == u64::MAX {
                    0
                } else {
                    self.alerts.event_serial
                };
                state.flags &= !(ACKNOWLEDGED | CLEARED);
                if widget.warning.advanced.latch {
                    state.flags |= LATCHED;
                }
                interrupt_snoozes = true;
                continue;
            }
            if state.flags & (CLEARED | ACKNOWLEDGED) == CLEARED | ACKNOWLEDGED {
                state.flags &= !LATCHED;
            }
        }
        // Raw dwell and activation never read a snooze. No command can interleave,
        // so interrupt every view once before publishing the new episode masks.
        if interrupt_snoozes && self.alerts.snoozed != 0 {
            for item in &mut self.states {
                item.snooze_until_ms = 0;
            }
        }
        self.refresh_masks();
    }

    /// Rebuilds publication masks from episode flags/deadlines without advancing time.
    ///
    /// Two adjacent latch masks combine into 0xA5 and the last rule still sets bit 63.
    /// See [`adjacent_group_masks_are_independent`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/alarms/configured.rs).
    fn refresh_masks(&mut self) {
        self.alerts.latched = 0;
        self.alerts.cleared = 0;
        self.alerts.acknowledged = 0;
        self.alerts.snoozed = 0;
        for (slot, (item, published)) in self.states.iter_mut().zip(&self.alerts.states).enumerate() {
            let bit = 1_u64 << slot;
            if published.group() {
                if item.raw.flags & (LATCHED | ACTIVE) == 0 {
                    item.raw.group_members = 0;
                }
                if let Some(packed) = self.alerts.channels.get_mut(slot >> 1_u32) {
                    write_identity(packed, slot, item.raw.group_members);
                }
            }
            if item.raw.flags & CLEARED != 0 {
                self.alerts.cleared |= bit;
            }
            if item.raw.flags & LATCHED != 0 {
                self.alerts.latched |= bit;
            }
            if item.raw.flags & ACKNOWLEDGED != 0 {
                self.alerts.acknowledged |= bit;
            }
            if item.snooze_until_ms != 0 {
                self.alerts.snoozed |= bit;
            }
        }
    }

    /// Returns warning event/request exhaustion causes at terminal MAX counters;
    /// reporting does not change visibility, restore identities or retry commands.
    ///
    /// The terminal publication reports event exhaustion once to an observing reader.
    /// See [`event_exhaustion_preserves_visible_latch_and_disables_acknowledgment`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/alarms/configured.rs).
    pub(crate) const fn exhaustion_status(&self) -> CacheExhaustionStatus {
        let mut status = CacheExhaustionStatus::EMPTY;
        if self.alerts.event_serial == u64::MAX {
            status = status.union(CacheExhaustionStatus::from_cause(
                CacheExhaustionCause::WarningEventSerial,
            ));
        }
        if self.last_command.request_id == u64::MAX {
            status = status.union(CacheExhaustionStatus::from_cause(
                CacheExhaustionCause::WarningRequestId,
            ));
        }
        status
    }

    /// Clears snoozes due at `now` milliseconds, or all on reversal relative
    /// to the last raw evaluation. Returns whether the attention mask changed.
    /// Input evaluation and accepted commands already rebuilt the masks and
    /// packed membership. Expiry changes only deadlines and their matching bits.
    ///
    /// A saturated snooze remains active one millisecond before the maximum clock and expires there.
    /// See [`snooze_saturates_at_maximum_clock_and_expiry_resumes_attention`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/advanced_alarms.rs).
    pub(crate) fn expire(
        &mut self,
        now: u64,
    ) -> bool {
        let before = self.alerts.snoozed;
        let mut pending = before;
        while let Some(slot) = next_enabled(&mut pending) {
            let Some(item) = self.states.get_mut(slot) else {
                continue;
            };
            if now < self.last_ms || now >= item.snooze_until_ms {
                item.snooze_until_ms = 0;
                self.alerts.snoozed &= !(1_u64 << slot);
            }
        }
        before != self.alerts.snoozed
    }

    /// Applies fenced acknowledgment `command` using immutable `config`, current
    /// optional `run_id` and monotonic `now` milliseconds.
    ///
    /// Return accepted and rejected bit masks. Reject a wrong run, reversed
    /// clock, zero or stale request ID, or exhausted event serial. An otherwise
    /// valid exact repeat returns the cached result without extending snooze.
    /// Only observed active or latched episodes with a configured widget qualify.
    /// Acknowledgment after a qualified clear removes the latch. Snooze deadlines
    /// saturate at the maximum timestamp.
    ///
    /// An exact retry at 200 ms leaves the original 5100 ms snooze deadline unchanged.
    /// See [`exact_transport_retry_does_not_mutate_publication_or_snooze_deadline`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/advanced_alarms.rs).
    pub(crate) fn apply_command(
        &mut self,
        config: &ValidatedConfig,
        command: WarningCommand,
        run_id: Option<u64>,
        now: u64,
    ) -> CommandResult {
        let mut result = CommandResult::rejected(command);
        if now < self.last_ms
            || run_id != Some(command.run_id)
            || command.request_id == 0
            || self.alerts.event_serial == u64::MAX
        {
            self.alerts.result = result;
            return result;
        }
        if command.request_id == self.last_command.request_id && command == self.last_command {
            self.alerts.result = self.last_result;
            return self.last_result;
        }
        if command.request_id <= self.last_command.request_id {
            self.alerts.result = result;
            return result;
        }
        let bindings = self
            .states
            .iter_mut()
            .zip(&self.alerts.states)
            .zip(config.config().widgets.iter());
        for (slot, ((item, published), widget)) in bindings.enumerate() {
            let bit = 1_u64 << slot;
            if command.rules & bit == 0
                || item.activation_serial == 0
                || item.activation_serial > command.observed_event_serial
                || (published.status() != Status::Active && item.raw.flags & LATCHED == 0)
            {
                continue;
            }
            item.raw.flags |= ACKNOWLEDGED;
            if item.raw.flags & CLEARED != 0 {
                item.raw.flags &= !LATCHED;
            }
            let seconds = widget.warning.advanced.snooze_s;
            if seconds != 0 {
                item.snooze_until_ms = now.saturating_add(u64::from(seconds).strict_mul(1000));
            }
            result.accepted |= bit;
            result.rejected &= !bit;
        }
        self.last_command = command;
        self.last_result = result;
        self.alerts.result = result;
        self.refresh_masks();
        result
    }
}

/// Warning policy bound to one immutable validated configuration.
///
/// Construction records rule applicability and sensor identities. The acquisition
/// owner evaluates measurements separately and publishes their qualified status.
///
/// # Examples
///
/// ```
/// use dashboard_config::{default_config, validate};
/// use dashboard_core::alarms::{RuleAlerts, RuleEngine};
/// use dashboard_core::samples::DataMode;
/// let initial = validate(default_config())
///     .map(|config| RuleEngine::new(&config, DataMode::Vehicle, [None; 8]).snapshot());
/// assert!(initial.is_ok(), "default policy admitted");
/// assert_ne!(
///     initial,
///     Ok(RuleAlerts::DISABLED),
///     "configured scalar identities survive missing sources"
/// );
/// ```
pub struct RuleEngine<'policy> {
    /// Immutable validated document governing this state's entire lifetime.
    config: &'policy ValidatedConfig,
    /// Mutable episodes whose widget indices/sources refer to the bound document.
    state: RuleEngineState,
}
impl<'policy> RuleEngine<'policy> {
    /// Return an engine borrowing `config` for `mode` with eight candidate `sources` in sensor order.
    ///
    /// The caller supplies verified bindings. A missing source leaves its scalar
    /// rule without usable input. Construction neither ingests samples nor starts
    /// vehicle requests.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::alarms::RuleEngine;
    /// use dashboard_core::samples::DataMode;
    /// let position = validate(default_config()).map(|config| {
    ///     RuleEngine::new(&config, DataMode::Vehicle, [None; 8])
    ///         .configuration()
    ///         .config()
    ///         .boot_view
    /// });
    /// assert_eq!(position, Ok(1), "borrow the selected default view");
    /// ```
    #[inline]
    #[must_use = "Keep the engine bound to its validated configuration"]
    pub fn new(
        config: &'policy ValidatedConfig,
        mode: DataMode,
        sources: [Option<Source>; 8],
    ) -> Self {
        Self {
            config,
            state: RuleEngineState::new(config, mode, sources),
        }
    }

    /// Returns current raw alerts/episode flags, without present-time qualification.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::alarms::{RuleAlerts, RuleEngine};
    /// use dashboard_core::samples::DataMode;
    /// let mut candidate = default_config();
    /// candidate.widgets.clear();
    /// let initial = validate(candidate).map(|config| {
    ///     let engine = RuleEngine::new(&config, DataMode::Demo, [None; 8]);
    ///     RuleEngine::snapshot(&engine)
    /// });
    /// assert_eq!(
    ///     initial,
    ///     Ok(RuleAlerts::DISABLED),
    ///     "constructing without widgets creates no events"
    /// );
    /// ```
    #[inline]
    #[must_use = "Use the current raw warning publication"]
    pub const fn snapshot(&self) -> RuleAlerts { self.state.snapshot() }

    /// Returns the same immutable validated configuration used during construction.
    ///
    /// # Examples
    ///
    /// ```
    /// use core::ptr;
    ///
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::alarms::RuleEngine;
    /// use dashboard_core::samples::DataMode;
    /// let same_owner = validate(default_config()).map(|config| {
    ///     let engine = RuleEngine::new(&config, DataMode::Vehicle, [None; 8]);
    ///     ptr::eq(RuleEngine::configuration(&engine), ptr::from_ref(&config))
    /// });
    /// assert_eq!(same_owner, Ok(true), "no cloned configuration");
    /// ```
    #[inline]
    #[must_use = "Use the configuration bound to the policy"]
    pub const fn configuration(&self) -> &ValidatedConfig { self.config }
}

// Measured traced ARM candidate passes unchanged memory and named stack gates.
/// Upper bound on the borrowed engine, including its inline rule storage.
const _: () = assert!(
    size_of::<RuleEngine<'_>>() <= 4376,
    "configured warning owner exceeded its storage budget"
);
/// Upper bound on coherent publication copied through shared transport.
const _: () = assert!(
    size_of::<RuleAlerts>() <= 680,
    "warning publication exceeded its storage budget"
);

impl fmt::Debug for RuleEngine<'_> {
    /// Show whether rules are enabled without printing configuration or episodes.
    ///
    /// # Errors
    ///
    /// Returns any error writing this summary to `f`.
    ///
    /// An empty bank prints just its disabled flag and returns an error for a four-byte sink.
    /// See [`disabled_summary_excludes_configuration`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/alarms/configured.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("RuleEngine")
            .field("state_enabled", &self.state.enabled())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
/// Constant-construction and terminal warning-identity regression fixtures.
mod tests {
    use dashboard_config::{ControlAction, default_config, validate};

    use super::*;
    use crate::cache_diagnostics::CacheExhaustionSeen;
    use crate::samples::{Quality, SampleMeta};

    /// An empty valid configuration starts disabled and its debug text excludes settings and episodes.
    ///
    /// # Panics
    ///
    /// Panics if empty-view admission fails, the summary exceeds its buffer or the formatter leaks state.
    #[test]
    fn disabled_summary_excludes_configuration() {
        use heapless::String;

        use super::fmt::Write as _;
        let mut raw = default_config();
        raw.widgets.clear();
        let admitted = validate(raw);
        assert!(admitted.is_ok(), "empty overview accepted");
        if let Ok(config) = admitted {
            let engine = RuleEngine::new(&config, DataMode::Vehicle, [None; 8]);
            assert_eq!(engine.snapshot(), RuleAlerts::DISABLED, "no bound widgets");
            let mut summary = String::<64>::new();
            assert_eq!(write!(summary, "{engine:?}"), Ok(()), "bounded debug text");
            assert_eq!(
                summary.as_str(),
                "RuleEngine { state_enabled: false, .. }",
                "only the enabled flag"
            );
            let mut short = String::<4>::new();
            assert_eq!(write!(short, "{engine:?}"), Err(fmt::Error), "propagate sink failure");
        }
    }

    /// A widget lookup beyond the bound configuration cannot supply a policy.
    ///
    /// # Panics
    ///
    /// Panics if an invalid widget slot resolves to a different policy.
    #[test]
    fn missing_widget_cannot_supply_a_rule() {
        let admitted = validate(default_config());
        assert_eq!(
            admitted.map(|config| {
                let bank = RuleEngineState::new(&config, DataMode::Demo, [Some(Source::Demo); 8]);
                (
                    bank.rule(&config, 0).map(|rule| rule.sensor),
                    bank.rule(&config, 63).is_none(),
                    bank.rule(&config, usize::MAX).is_none(),
                )
            }),
            Ok((Some(SensorId::Boost), true, true)),
            "bound boost slot, unused slot and index outside storage"
        );
    }

    /// The last valid slot survives const admission. Sparse and full active masks visit each lane once.
    ///
    /// # Panics
    ///
    /// Panics if traversal skips a set bit, changes order, aliases the first slot or admits an out-of-range index.
    #[test]
    fn rule_boundaries_and_mask_order() {
        /// Final representable rule identity, constructed at compile time.
        const LAST: Option<RuleIndex> = RuleIndex::new(63);
        assert_eq!(LAST.map(RuleIndex::index), Some(63), "final slot");
        assert_eq!(RuleIndex::new(64), None, "past final slot");
        assert_eq!(RuleIndex::new(usize::MAX), None, "never truncate");
        let mut sparse = 0x8000_0000_0000_0005_u64;
        for slot in [0, 2, 63] {
            assert_eq!(next_enabled(&mut sparse), Some(slot), "lowest remaining position");
        }
        assert_eq!(next_enabled(&mut sparse), None, "mask exhausted");
        let mut full = u64::MAX;
        for slot in 0..MAX_WIDGETS {
            assert_eq!(next_enabled(&mut full), Some(slot), "visit each rule once");
            assert_eq!(RuleIndex::new(slot).map(RuleIndex::index), Some(slot), "lossless slot");
        }
        assert_eq!(full, 0, "no hidden set bits");
    }

    /// Neighbouring groups share a byte, even when both latch different active cylinder subsets.
    ///
    /// # Panics
    ///
    /// Panics on changed wire bits, aliased nibbles, lost episode membership or leakage into scalar lookup.
    #[test]
    fn adjacent_group_masks_are_independent() {
        let mut bank = RuleEngineState::EMPTY;
        for (slot, (episode, status)) in bank.states.iter_mut().zip(&mut bank.alerts.states).enumerate() {
            let members = if slot.is_multiple_of(2) { 0b0101 } else { 0b1010 };
            episode.raw.flags = LATCHED;
            episode.raw.group_members = members;
            *status = PublishedStatus::new(Status::Active, true, members);
        }
        bank.refresh_masks();
        assert_eq!(bank.alerts.latched, u64::MAX, "all episodes retained");
        assert_eq!(bank.alerts.channels, [0xA5; IDENTITY_BYTES], "low even, high odd");
        for (slot, published) in bank.alerts.states.iter().enumerate() {
            let index = RuleIndex::new(slot);
            let expected = if slot.is_multiple_of(2) { 0b0101 } else { 0b1010 };
            assert_eq!(published.status(), Status::Active, "raw status survived packing");
            assert_eq!(published.mask(), expected, "current membership");
            assert_eq!(
                index.map(|id| bank.alerts.ignition_latched_mask(id)),
                Some(expected),
                "remembered membership"
            );
            assert_eq!(index.and_then(|id| bank.alerts.channel(id)), None, "no scalar alias");
        }
        bank.states[0].raw.flags = 0;
        bank.refresh_masks();
        assert_eq!(bank.alerts.channels.first(), Some(&0xA0), "clearing even preserves odd");
        assert_eq!(bank.alerts.identity(MAX_WIDGETS), None, "reject overflow");
    }

    /// Expiring sparse and full snooze masks leaves packed cylinder identities and unrelated episode flags intact.
    ///
    /// # Panics
    ///
    /// Panics on early expiry, stale bits after reversal or collateral publication changes.
    #[test]
    fn snooze_expiry_touches_only_due_attention_bits() {
        let mut bank = RuleEngineState::EMPTY;
        bank.last_ms = 25;
        for (slot, (episode, status)) in bank.states.iter_mut().zip(&mut bank.alerts.states).enumerate() {
            let members = if slot.is_multiple_of(2) { 5 } else { 10 };
            episode.raw.flags = LATCHED | ACKNOWLEDGED;
            episode.raw.group_members = members;
            episode.snooze_until_ms = if slot.is_multiple_of(2) { 50 } else { 75 };
            *status = PublishedStatus::new(Status::Active, true, members);
        }
        bank.refresh_masks();
        let mut expected = bank.snapshot();
        assert_eq!(expected.snoozed, u64::MAX, "all deadlines admitted");
        assert_eq!(expected.channels, [0xA5; IDENTITY_BYTES], "packed even/odd members");
        for (now, mask) in [
            (49, u64::MAX),
            (50, 0xAAAA_AAAA_AAAA_AAAA),
            (74, 0xAAAA_AAAA_AAAA_AAAA),
            (24, 0),
            (75, 0),
        ] {
            assert_eq!(
                bank.expire(now),
                expected.snoozed != mask,
                "publish only a changed mask"
            );
            expected.snoozed = mask;
            assert_eq!(bank.snapshot(), expected, "only due snoozes may change at {now}");
            for (slot, item) in bank.states.iter().enumerate() {
                assert_eq!(
                    item.snooze_until_ms != 0,
                    mask & (1_u64 << slot) != 0,
                    "deadline and mask must agree at {now} in slot {slot}"
                );
            }
        }
    }

    /// An acknowledgment for an unused slot stays rejected even when a stale internal episode bit is present.
    ///
    /// # Panics
    ///
    /// Panics on a fixture validation error, a missing rejection or mutation of the absent rule.
    #[test]
    fn unbound_command_stays_rejected() {
        let admitted = validate(default_config());
        assert_eq!(
            admitted.map(|config| {
                let mut bank = RuleEngineState::EMPTY;
                bank.states[63].raw.flags = LATCHED;
                bank.states[63].activation_serial = 1;
                bank.alerts.event_serial = 1;
                let command = WarningCommand {
                    request_id: 1,
                    run_id: 5,
                    observed_event_serial: 1,
                    rules: 1_u64 << 63,
                };
                let response = bank.apply_command(&config, command, Some(5), 10);
                (
                    response.accepted,
                    response.rejected,
                    bank.alerts.result() == response,
                    bank.alerts.acknowledged,
                    bank.states[63].raw.flags,
                )
            }),
            Ok((0, 0x8000_0000_0000_0000_u64, true, 0, LATCHED)),
            "a dormant slot cannot acknowledge a warning"
        );
    }

    /// Returns unit after comparing empty episode/engine constants to original
    /// field values.
    ///
    /// # Panics
    ///
    /// Panics if construction changes counters, flags or bindings.
    #[test]
    fn constant_episode_and_rule_storage_match_original_empty_fields() {
        for episode in [EpisodeState::default(), EpisodeState::EMPTY] {
            assert_eq!(
                (
                    episode.raw.sequence,
                    episode.raw.at,
                    episode.raw.context_at,
                    episode.raw.since,
                    episode.raw.flags,
                    episode.activation_serial,
                    episode.snooze_until_ms
                ),
                (0, 0, 0, 0, 0, 0, 0)
            );
        }
        let engine = RuleEngineState::EMPTY;
        assert_eq!(engine.alerts, RuleAlerts::DISABLED);
        assert_eq!(engine.sources, [None; 8]);
        assert_eq!((engine.enabled, engine.last_ms), (0, 0));
        assert_eq!(
            (
                engine.last_command.request_id,
                engine.last_command.run_id,
                engine.last_command.observed_event_serial,
                engine.last_command.rules
            ),
            (0, 0, 0, 0)
        );
        assert_eq!(engine.last_result, CommandResult::EMPTY);
        for episode in engine.states {
            assert_eq!(
                (
                    episode.raw.sequence,
                    episode.raw.at,
                    episode.raw.context_at,
                    episode.raw.since,
                    episode.raw.flags,
                    episode.activation_serial,
                    episode.snooze_until_ms
                ),
                (0, 0, 0, 0, 0, 0, 0)
            );
        }
    }
    /// Returns unit after final serial overflow retains visible latch and rejects
    /// acknowledgment without issuing MAX.
    ///
    /// # Panics
    ///
    /// Panics on invalid fixture configuration, identity reuse or lost warning.
    #[test]
    fn event_exhaustion_preserves_visible_latch_and_disables_acknowledgment() {
        let mut raw = default_config();
        raw.widgets.truncate(1);
        let first = raw.widgets.first_mut();
        assert!(first.is_some(), "the demo must have its boost rule");
        if let Some(widget) = first {
            let warning = &mut widget.warning;
            warning.enabled = true;
            warning.trigger = 2.;
            warning.clear = 1.;
            warning.on_ms = 100;
            warning.advanced.latch = true;
        }
        raw.controls.screens[0].buttons[0].tap = ControlAction::AcknowledgeWarnings;
        let result = validate(raw);
        assert!(result.is_ok(), "invalid warning fixture");
        if let Ok(config) = result {
            let mut engine = RuleEngineState::new(&config, DataMode::Demo, [Some(Source::Demo); 8]);
            engine.alerts.event_serial = u64::MAX - 1;
            for at in [0_u64, 100] {
                let mut metadata = [SampleMeta::UNKNOWN; 8];
                metadata[0] = SampleMeta {
                    source: Source::Demo,
                    sequence: at.strict_add(1),
                    received_at_ms: Some(at),
                    status_at_ms: at,
                    quality: Quality::Valid,
                };
                engine.update_inputs(
                    &config,
                    &Inputs {
                        metadata: &metadata,
                        values: [Some(3.); 8],
                        freshness: &[500; 8],
                    },
                    &[None; 8],
                    at,
                    (&IgnitionSnapshot::EMPTY, 0),
                );
            }
            assert_eq!(engine.alerts.event_serial, u64::MAX);
            assert_eq!(
                engine.states[0].activation_serial, 0,
                "exhaustion is not an issued serial"
            );
            assert_eq!(engine.alerts.states[0].status(), Status::Active);
            assert_eq!(engine.alerts.latched, 1);
            let command = WarningCommand {
                request_id: 1,
                run_id: 1,
                observed_event_serial: u64::MAX,
                rules: 1,
            };
            assert_eq!(engine.apply_command(&config, command, Some(1), 100).rejected, 1);
            assert_eq!(engine.alerts.acknowledged, 0);
            assert_eq!(engine.alerts.latched, 1);
            let mut seen = CacheExhaustionSeen::new();
            assert_eq!(seen.observe(engine.exhaustion_status()).causes().count(), 1);
            assert_eq!(seen.observe(engine.exhaustion_status()).causes().count(), 0);
        }
    }
}
