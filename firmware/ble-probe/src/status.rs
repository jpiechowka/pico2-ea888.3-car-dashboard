//! Probe-only RGB policy. One atomic word prevents activity publication from
//! overwriting a concurrent fault. Only core1's Y recovery clears the latch.
use core::borrow::Borrow;
use core::sync::atomic::{AtomicU32, Ordering};

use dashboard_core::ble::termination::normal_reason;
#[cfg(test)]
use dashboard_core::discovery::ErrorLatch;
use dashboard_core::discovery::{
    Action,
    AdFields,
    Event,
    FaultLatch,
    InfoValue,
    Input,
    Probe,
    ProbeError,
    RadioPhase,
    ReadResult,
    ReportKind,
    Request,
    capture_ui as cap,
    collection,
    identity,
    info_length_valid,
};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel;

/// Activity bit for a fully clean live inspection, never a saved capture.
const CLEAN: u32 = 1 << 4;
/// Activity bit while a capture storage request awaits completion.
const CAPTURE: u32 = 1 << 5;
/// Nine fault-category bits retained independently from activity publication.
const ERRORS: u32 = 0x0001_FF00;
/// Encoded first-fault identity; later faults add bits without replacing it.
const FIRST: u32 = 0x00F0_0000;
/// Scan/advertisement faults use a slower red blink than terminal failure.
const SCAN_ERRORS: u32 = u32::from_le_bytes({
    let [low, high] = (Fault::Scan.bit() | Fault::Advertisement.bit()).to_le_bytes();
    [0, low, high, 0]
});

/// Returns the four-bit status code for `phase`, independent of Rust's enum representation.
const fn phase_code(phase: RadioPhase) -> u32 {
    match phase {
        RadioPhase::Starting => 0,
        RadioPhase::Scanning => 1,
        RadioPhase::Paused => 2,
        RadioPhase::Stopping => 3,
        RadioPhase::Connecting => 4,
        RadioPhase::Discovering => 5,
        RadioPhase::Disconnecting => 6,
        RadioPhase::Fault => 7,
    }
}

pub(crate) use dashboard_core::discovery::Fault;

/// Applies `change` to the latest observed value in `word`. Retries after a racing
/// update or spurious failure, so `change` must have no side effects.
///
/// The word contains the complete observation. It never publishes data through another location.
pub(crate) fn update_word<Change>(
    word: &AtomicU32,
    change: Change,
) where
    Change: Fn(u32) -> u32,
{
    let mut current = word.load(Ordering::Relaxed);
    loop {
        match word.compare_exchange_weak(current, change(current), Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => break,
            Err(observed) => current = observed,
        }
    }
}

/// Atomic phase/activity/fault word read by the sole RGB supervisor.
pub(crate) struct Status {
    /// Low phase bits, clean/capture flags, cumulative fault bits and first fault.
    word: AtomicU32,
}
impl Status {
    /// Returns Starting activity with no clean flag or retained fault.
    pub(crate) const fn new() -> Self {
        Self {
            word: AtomicU32::new(phase_code(RadioPhase::Starting)),
        }
    }

    /// Atomically latches `fault`, preserving an earlier first cause and concurrent
    /// activity/fault updates; does not clear or restart a radio operation.
    // Share the atomic retry loop across the radio, storage and UI error paths.
    #[inline(never)]
    pub(crate) fn record(
        &self,
        fault: Fault,
    ) {
        let bit = u32::from(fault.bit());
        // FaultLatch assigns one-based codes to successive single-bit masks.
        let code = bit.trailing_zeros().strict_add(1);
        update_word(&self.word, |word| {
            let first = if word & FIRST == 0 { code << 20_u32 } else { 0 };
            word | (bit << 8_u32) | first
        });
    }

    /// Atomic clear also removes the old green activity. A fault linearized
    /// after this operation survives every subsequent activity update.
    fn recover(&self) { self.word.store(phase_code(RadioPhase::Stopping), Ordering::Relaxed); }

    /// Host-test convenience applying live `input` at boot-relative `now_ms` to `model`, clearing the
    /// latch only for Recover and then observing resulting faults.
    ///
    /// Returns any new radio request; the caller publishes it to the sole radio owner.
    #[cfg(not(target_os = "none"))]
    pub(crate) fn input(
        &self,
        model: &mut Probe,
        input: Input,
        now_ms: u64,
    ) -> Option<Request> {
        self.input_observed(model, input, now_ms, now_ms)
    }

    /// Applies queued `input` observed at `observed_at_ms` at current `now_ms`.
    /// Preserves the edge timestamp through presentation admission and returns any
    /// checked request.
    ///
    /// Recovery alone clears the fault latch; old clicks do not confirm.
    /// `model` is the live probe mutated by the edge and then inspected for latched faults.
    pub(crate) fn input_observed(
        &self,
        model: &mut Probe,
        input: Input,
        observed_at_ms: u64,
        now_ms: u64,
    ) -> Option<Request> {
        if matches!(input, Input::Recover) {
            self.recover();
        }
        let request = model.input_observed(input, observed_at_ms, now_ms);
        self.observe_probe(model);
        request
    }

    /// Consumes at most one queue capacity from `channel` into `model` in FIFO order.
    /// Each receive releases the channel lock before the model or fault latch is touched.
    pub(crate) fn drain<const N: usize>(
        &self,
        model: &mut Probe,
        channel: &Channel<CriticalSectionRawMutex, Event, N>,
    ) {
        for _ in 0..N {
            let received = channel.try_receive();
            let Ok(event) = received.as_ref() else {
                break;
            };
            self.event(model, event);
        }
    }

    /// Applies `message` to `model`, rejecting stale generations before examining payloads.
    ///
    /// The caller can lend a queued event or hand off an owned row. Only admitted
    /// evidence is copied. No lock spans processing and no radio request is issued.
    pub(crate) fn event<Message>(
        &self,
        model: &mut Probe,
        message: Message,
    ) where
        Message: Borrow<Event>,
    {
        let event = message.borrow();
        let revision = match *event {
            Event::Report { revision, report: _ }
            | Event::State {
                revision,
                phase: _,
                error: _,
            }
            | Event::Item { revision, item: _ }
            | Event::Failure { revision, failure: _ }
            | Event::FailureContext { revision, context: _ }
            | Event::InspectionEnd {
                revision,
                at_ms: _,
                cleanup_complete: _,
                disconnect_reason: _,
            }
            | Event::Complete { revision, limited: _ } => revision,
        };
        if revision != model.state().request.revision {
            return;
        }
        if matches!(event, Event::Report { report, revision: _ }
            if model.state().request.action == Action::Scan(true)
            && report.kind != ReportKind::Other
            && (report.data.truncated || AdFields::new(report.data.as_slice()).any(|field| field.is_err())))
        {
            self.record(Fault::Advertisement);
        }
        // Retain only terminal flags across model admission, not another full
        // inventory/report event and its owned evidence payload.
        let cleanup_failed = matches!(
            event,
            Event::InspectionEnd {
                cleanup_complete: false,
                revision: _,
                at_ms: _,
                disconnect_reason: _
            }
        );
        let enumeration_ended = matches!(
            event,
            Event::Complete {
                revision: _,
                limited: _
            }
        );
        model.event_ref(event);
        self.observe_probe(model);
        if cleanup_failed && model.state().request.action.peer().is_some() {
            self.record(Fault::Probe);
        }
        if enumeration_ended && model.state().request.action.peer().is_some() && !model.state().inspection.complete {
            self.record(Fault::Probe);
        }
    }

    /// Latches errors and bounded-capacity omissions already represented by `model`;
    /// reading old counters can retain a fault but never creates a clean success.
    fn observe_probe(
        &self,
        model: &Probe,
    ) {
        let inspection = &model.state().inspection;
        if model.state().error != ProbeError::None
            || model.state().failure.is_some()
            || inspection.malformed != 0
            || inspection.values.iter().any(|reading| !valid_read(reading))
            || inspection.collection.as_ref().is_some_and(|collection| {
                collection.summary().fault.is_some()
                    || (collection.summary().ended_at_ms.is_some() && !collection.successful())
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
        {
            self.record(Fault::Probe);
        }
        if model.state().catalog.overflow_reports() != 0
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
        {
            self.record(Fault::Capacity);
        }
    }

    /// Applies capture `input` at `now_ms` with the supplied live `context` to `ui`.
    /// Returns the resulting action and latches any resulting storage fault.
    pub(crate) fn capture_input(
        &self,
        ui: &mut cap::CaptureUi,
        input: cap::Input,
        now_ms: u64,
        context: cap::Context,
    ) -> Option<cap::Action> {
        let action = ui.input(input, now_ms, context);
        self.observe_capture(ui);
        action
    }

    /// Advances capture `ui` with boot-relative `now_ms`, observes resulting
    /// faults, and returns a newly due action if any.
    pub(crate) fn capture_tick(
        &self,
        ui: &mut cap::CaptureUi,
        now_ms: u64,
    ) -> Option<cap::Action> {
        let action = ui.tick(now_ms);
        self.observe_capture(ui);
        action
    }

    /// Applies `completion` only if `id` still matches the pending request in
    /// `ui`; stale results do not latch their errors or alter the accepted screen.
    /// Byte-lease return is handled separately and must occur even for stale IDs.
    pub(crate) fn capture_complete(
        &self,
        ui: &mut cap::CaptureUi,
        id: cap::RequestId,
        completion: &cap::Completion,
    ) {
        if ui.complete_ref(id, completion) {
            if let Some(error) = completion.error() {
                self.capture_error(error);
            }
            self.observe_capture(ui);
        }
    }

    /// Latches storage faults from `ui` error state or blocked/corrupt slot rows;
    /// it does not load, erase, or reinterpret the underlying capture bytes.
    fn observe_capture(
        &self,
        ui: &cap::CaptureUi,
    ) {
        if let cap::Screen::Error(error) = ui.screen() {
            self.capture_error(error);
        }
        if ui.screen() == cap::Screen::Slots
            && ui.slots().iter().any(|slot| {
                matches!(
                    slot,
                    cap::Slot::Corrupt
                        | cap::Slot::Unsupported
                        | cap::Slot::Unavailable
                        | cap::Slot::SavedBlocked { generation: _ }
                )
            })
        {
            self.record(Fault::Storage);
        }
    }

    /// Latches a storage fault for `error` except empty, missing peer, busy and expired confirmation.
    /// Neutral feedback preserves an existing fault until recovery.
    pub(crate) fn capture_error(
        &self,
        error: cap::UiError,
    ) {
        // These are expected admission rejections, not a failed I/O operation.
        if !matches!(
            error,
            cap::UiError::Empty | cap::UiError::NoPeer | cap::UiError::Busy | cap::UiError::ConfirmationExpired
        ) {
            self.record(Fault::Storage);
        }
    }

    /// Latches Encoder only when `was_connected` was true; absence at startup is
    /// allowed because onboard controls remain available.
    pub(crate) fn encoder_failed(
        &self,
        was_connected: bool,
    ) {
        if was_connected {
            self.record(Fault::Encoder);
        }
    }

    /// Latches USB only if `session_current` is true; reset/unplug invalidation
    /// is ordinary cancellation and does not create a transfer fault.
    pub(crate) fn usb_failed(
        &self,
        session_current: bool,
    ) {
        // A bus reset/unplug is a normal session cancellation. A failed or
        // timed-out transfer on the still-current session is not.
        if session_current {
            self.record(Fault::Usb);
        }
    }

    /// Publishes phase/clean/capture activity from `model` and `ui`, atomically
    /// preserving every concurrent fault bit and first cause. Only a clean live
    /// inspection can set green eligibility; saved pages never do.
    pub(crate) fn publish(
        &self,
        model: &Probe,
        ui: &cap::CaptureUi,
    ) {
        let activity = phase_code(model.state().phase)
            | if ui.screen() == cap::Screen::Live && clean_probe(model) {
                CLEAN
            } else {
                0
            }
            | if ui.pending().is_some() { CAPTURE } else { 0 };
        // No associated non-atomic data is read by the consumer.
        update_word(&self.word, |word| (word & (ERRORS | FIRST)) | activity);
    }

    /// Electrical high levels for PIM715 R/G/B (active low), sampled at 50 ms.
    /// Returns electrical R/G/B levels at boot-relative `now_ms`; false means on.
    ///
    /// `terminal_fault` overrides all activity with a 250 ms red blink. Other
    /// faults, capture activity, scanning and clean paused inspection follow in
    /// priority order; these levels certify no vehicle or radio compatibility.
    pub(crate) fn levels(
        &self,
        now_ms: u64,
        terminal_fault: bool,
    ) -> [bool; 3] {
        let word = self.word.load(Ordering::Relaxed);
        if terminal_fault || word & 15 == phase_code(RadioPhase::Fault) {
            return [now_ms.rem_euclid(250) >= 125, true, true];
        }
        if word & ERRORS & !SCAN_ERRORS != 0 {
            return [false, true, true];
        }
        if word & SCAN_ERRORS != 0 {
            return [now_ms.rem_euclid(1000) >= 500, true, true];
        }
        if word & CAPTURE != 0 {
            return [false, true, false];
        }
        if word & 15 == phase_code(RadioPhase::Scanning) {
            return [true, true, false];
        }
        if word & 15 == phase_code(RadioPhase::Paused) {
            return if word & CLEAN != 0 {
                [true, false, true]
            } else {
                [false, false, true]
            };
        }
        [true, true, now_ms.rem_euclid(1000) >= 500]
    }

    /// Returns the coherent first cause and mask from a single relaxed read.
    ///
    /// # Panics
    /// Detects a nonempty atomic encoding with an invalid first source or mask.
    pub(crate) fn fault_latch(&self) -> FaultLatch {
        let word = self.word.load(Ordering::Relaxed);
        let [_, low, packed, _] = word.to_le_bytes();
        let mask = u16::from_le_bytes([low, packed & 1]);
        if mask != 0
            && let Some(latch) = FaultLatch::from_parts(mask, packed >> 4)
        {
            return latch;
        }
        assert!(word & (ERRORS | FIRST) == 0, "atomic fault evidence invariant");
        FaultLatch::EMPTY
    }

    #[cfg(test)]
    /// Returns the legacy coarse category of the same atomic fault snapshot.
    pub(crate) fn error_latch(&self) -> ErrorLatch { self.fault_latch().category() }
}

/// Returns whether `model` records a selected-peer live inspection with every
/// stage complete, acknowledged normal cleanup, matching termination evidence,
/// valid bounded values and link/timing metadata.
///
/// Saved data cannot satisfy this.
/// The identity image additionally requires a complete fault-free INFO session;
/// collection additionally requires all 28 complete positive replies and actual
/// cleanup. Standard inventory alone never establishes either success.
fn clean_probe(model: &Probe) -> bool {
    let inspection = &model.state().inspection;
    !model.cancel_collection()
        && model
            .state()
            .request
            .action
            .peer()
            .is_some_and(|peer| model.selected_device().is_some_and(|device| device.peer == peer))
        && model.state().error == ProbeError::None
        && model.state().failure.is_none()
        && inspection.complete
        && inspection.cleanup_complete
        && normal_reason(inspection.disconnect_reason)
        && model.state().failure_context.local_error.is_none()
        && model
            .state()
            .failure_context
            .disconnect_reason
            .is_none_or(|code| Some(code) == inspection.disconnect_reason)
        && inspection.stages.iter().all(|&done| done)
        && inspection.omitted == 0
        && inspection.malformed == 0
        && inspection.link.is_some_and(|link| link.att_mtu.is_some())
        && inspection
            .started_at_ms
            .zip(inspection.ended_at_ms)
            .is_some_and(|(start, end)| end >= start)
        && inspection
            .values
            .iter()
            .all(|reading| valid_read(reading) && !reading.value.truncated)
        && (!model.state().identity_mode || inspection.identity.as_ref().is_some_and(identity::Evidence::successful))
        && (!matches!(model.state().request.action, Action::Collect(_))
            || inspection
                .collection
                .as_ref()
                .is_some_and(collection::Evidence::successful))
}

/// Returns whether `value` succeeded without failure and has the allowed byte
/// length for its standard UUID; truncation is checked separately by callers.
fn valid_read(value: &InfoValue) -> bool {
    value.result == ReadResult::Ok
        && value.failure.is_none()
        && info_length_valid(value.uuid, value.value.as_slice().len())
}
