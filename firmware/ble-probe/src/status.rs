//! Probe RGB publication and active-low pin adapter. One atomic word prevents activity publication from
//! overwriting a concurrent fault. Only core1's Y recovery clears the latch.
#[cfg(not(target_os = "none"))]
use core::borrow::Borrow;
use core::sync::atomic::{AtomicU32, Ordering};

#[cfg(test)]
use dashboard_core::discovery::ErrorLatch;
use dashboard_core::discovery::{
    Advertisement,
    Event,
    FaultLatch,
    Input,
    Probe,
    ProbeActivity,
    Request,
    capture,
    capture_ui as cap,
    evidence_lost,
    inspection_failed,
};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel;

use crate::capture_reply::Mailbox;
use crate::reports::ScanReport;

/// Nine fault-category bits retained independently from activity publication.
const ERRORS: u32 = 0x0001_FF00;
/// Encoded first-fault identity; later faults add bits without replacing it.
const FIRST: u32 = 0x00F0_0000;
/// Returns fault evidence from the same atomic `word` as activity. Invalid
/// encodings cannot be interpreted as clean or change a saved fault source.
fn decode_faults(word: u32) -> Option<FaultLatch> {
    let [_, low, packed, _] = word.to_le_bytes();
    FaultLatch::from_parts(u16::from_le_bytes([low, packed & 1]), packed >> 4)
}

pub(crate) use dashboard_core::discovery::Fault;

/// Applies `change` to the latest observed value in `word`. Retries after a racing
/// update or spurious failure, so `change` must have no side effects.
///
/// Returning None commits no write and linearizes at the last observation.
/// The word contains the complete observation. It never publishes data through another location.
pub(crate) fn update_word<Change>(
    word: &AtomicU32,
    change: Change,
) where
    Change: Fn(u32) -> Option<u32>,
{
    let mut current = word.load(Ordering::Relaxed);
    while let Some(next) = change(current) {
        match word.compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => break,
            Err(observed) => current = observed,
        }
    }
}

/// Returns the next packed `word` for `activity` or None when already current.
/// Only the sole UI activity writer may use this shortcut. Fault latches and
/// recovery keep their unconditional atomic updates.
fn activity_change(
    word: u32,
    activity: ProbeActivity,
) -> Option<u32> {
    let updated = (word & (ERRORS | FIRST)) | u32::from(activity.code());
    (updated != word).then_some(updated)
}

/// Atomic phase/activity/fault word read by the sole RGB supervisor.
pub(crate) struct Status {
    /// Low activity byte, cumulative fault bits and first fault.
    word: AtomicU32,
}
impl Status {
    /// Returns Working activity without a retained fault.
    pub(crate) const fn new() -> Self {
        Self {
            word: AtomicU32::new(u32::from_le_bytes([ProbeActivity::Working.code(), 0, 0, 0])),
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
            Some(word | (bit << 8_u32) | first)
        });
    }

    /// Atomic clear also removes the old green activity. A fault linearized
    /// after this operation survives every subsequent activity update.
    fn recover(&self) {
        self.word
            .store(u32::from(ProbeActivity::Working.code()), Ordering::Relaxed);
    }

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

    /// Consume at most one capacity of `channel` in FIFO order. Only live producer
    /// capabilities `IDENTITY` and `COLLECTION` may contribute their respective evidence to `model`.
    /// Each receive releases the channel lock before the model or fault latch is touched.
    pub(crate) fn drain<const IDENTITY: bool, const COLLECTION: bool, const N: usize>(
        &self,
        model: &mut Probe,
        channel: &Channel<CriticalSectionRawMutex, Event, N>,
    ) {
        for _ in 0..N {
            let received = channel.try_receive();
            let Ok(event) = received.as_ref() else {
                break;
            };
            self.observe_event::<IDENTITY, COLLECTION>(model, event);
        }
    }

    /// Receives at most one capacity of `channel` in FIFO order after input
    /// publication. Each report belongs to one generation of the live `model`.
    /// No lock spans parsing or fault publication.
    pub(crate) fn drain_reports<const N: usize>(
        &self,
        model: &mut Probe,
        channel: &Channel<CriticalSectionRawMutex, ScanReport, N>,
    ) {
        for _ in 0..N {
            let Ok(entry) = channel.try_receive() else {
                break;
            };
            self.observe_report(model, entry.revision, &entry.report);
        }
    }

    /// Applies `message` to `model`, rejecting stale generations before examining payloads.
    ///
    /// The caller can lend a queued event or hand off an owned row. Only admitted
    /// evidence is copied. No lock spans processing and no radio request is issued.
    #[cfg(not(target_os = "none"))]
    pub(crate) fn event<Message>(
        &self,
        model: &mut Probe,
        message: Message,
    ) where
        Message: Borrow<Event>,
    {
        self.observe_event::<true, true>(model, message.borrow());
    }

    /// Enforce current revision and linked `IDENTITY` and `COLLECTION` capabilities
    /// before admitting `event` to `model`. Faults latch without changing radio intent.
    fn observe_event<const IDENTITY: bool, const COLLECTION: bool>(
        &self,
        model: &mut Probe,
        event: &Event,
    ) {
        if event.revision() != model.state().request.revision {
            return;
        }
        if let Event::Report { report, revision } = *event {
            self.observe_report(model, revision, &report);
            return;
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
        model.event_from::<IDENTITY, COLLECTION>(event);
        self.observe_probe(model);
        if cleanup_failed && model.state().request.action.peer().is_some() {
            self.record(Fault::Probe);
        }
        if enumeration_ended && model.state().request.action.peer().is_some() && !model.state().inspection.complete {
            self.record(Fault::Probe);
        }
    }

    /// Checks `revision` before reading the bounded `report`. Latch malformed
    /// advertising data before any resulting capacity fault in `model`.
    fn observe_report(
        &self,
        model: &mut Probe,
        revision: u32,
        report: &Advertisement,
    ) {
        if revision != model.state().request.revision {
            return;
        }
        model.scan_report(revision, report, Some(&|| self.record(Fault::Advertisement)));
        self.observe_probe(model);
    }

    /// Latches errors and bounded-capacity omissions already represented by `model`;
    /// reading old counters can retain a fault but never creates a clean success.
    fn observe_probe(
        &self,
        model: &Probe,
    ) {
        if inspection_failed(model) {
            self.record(Fault::Probe);
        }
        if evidence_lost(model) {
            self.record(Fault::Capacity);
        }
    }

    /// Check the owner deadline at boot-relative `now_ms` milliseconds before
    /// `ui` consumes an input, tick or queued reply. Hidden timeouts also latch once.
    pub(crate) fn check_owner(
        &self,
        ui: &mut cap::CaptureUi,
        now_ms: u64,
    ) {
        if ui.expire_operation(now_ms) {
            self.record(Fault::Storage);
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
        self.check_owner(ui, now_ms);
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
        self.check_owner(ui, now_ms);
        let action = ui.tick(now_ms);
        self.observe_capture(ui);
        action
    }

    /// Returns any payload from `mailbox` to `lease`, even for stale replies.
    /// Only a matching visible Load completed by `ui` may admit bytes for browsing.
    ///
    /// A stale reply without bytes cannot revoke an unrelated saved view.
    /// Returns the reply before decoding. A malformed reply, missing buffer or
    /// rejected payload latches a storage fault and retains the pending fence.
    /// A valid failed-operation reply still releases the owner normally.
    ///
    /// # Panics
    /// Receiving two byte leases or returning a second unacknowledged envelope
    /// violates exclusive storage ownership.
    pub(crate) fn receive_capture(
        &self,
        ui: &mut cap::CaptureUi,
        lease: &mut capture::SavedLease<'static>,
        mailbox: &Mailbox,
    ) {
        let mut load = None;
        let consumed = mailbox.consume(|reply| {
            if reply.buffer.is_none() && ui.pending() != Some(reply.id) {
                return;
            }
            let (_, bytes) = lease.parts();
            let returned_payload = reply.buffer.is_some();
            if let Some(returned) = reply.buffer.take() {
                assert!(bytes.is_none(), "storage returned a second byte lease");
                *bytes = Some(returned);
            }
            if bytes.is_none() {
                // Reset never takes a buffer. Every other operation must return it.
                self.record(Fault::Storage);
                return;
            }
            if ui.pending() == Some(reply.id)
                && ui.screen() == cap::Screen::Busy(cap::Operation::Load)
                && let Some(pages) = reply.completion.loaded_pages()
            {
                if returned_payload && pages > 0 {
                    // Copy only the scalar claim. Return the large directory
                    // envelope immediately, before decoding these bytes.
                    load = Some((reply.id, reply.length, pages));
                } else {
                    self.record(Fault::Storage);
                }
            } else {
                self.capture_complete(ui, reply.id, &reply.completion);
            }
        });
        if consumed && let Some((id, length, pages)) = load {
            if lease.admit(length) == Ok(pages) {
                self.capture_complete(ui, id, &cap::Completion::loaded(pages));
            } else {
                lease.dismiss();
                self.record(Fault::Storage);
            }
        }
    }

    /// Applies `completion` only if `id` still matches the pending request in
    /// `ui`; stale results do not latch their errors or alter the accepted screen.
    /// A malformed current reply latches immediately, retaining the owner's fence.
    /// Byte-lease return is handled separately and must occur even for stale IDs.
    pub(crate) fn capture_complete(
        &self,
        ui: &mut cap::CaptureUi,
        id: cap::RequestId,
        completion: &cap::Completion,
    ) {
        if ui.pending() != Some(id) {
            return;
        }
        if !ui.complete_ref(id, completion) || completion.storage_fault() {
            self.record(Fault::Storage);
        }
        self.observe_capture(ui);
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
        if ui.screen() == cap::Screen::Slots && ui.slots().iter().any(|slot| slot.storage_fault()) {
            self.record(Fault::Storage);
        }
    }

    /// Latches a storage fault for `error` except empty, missing peer, busy and expired confirmation.
    /// Neutral feedback preserves an existing fault until recovery.
    pub(crate) fn capture_error(
        &self,
        error: cap::UiError,
    ) {
        if error.storage_fault() {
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
        let activity = ProbeActivity::capture(model, ui);
        // No associated non-atomic data is read by the consumer.
        update_word(&self.word, |word| activity_change(word, activity));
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
        let Some(faults) = decode_faults(word) else {
            // Corrupt local state cannot suppress the terminal indication.
            return ProbeActivity::Terminal
                .rgb_at(FaultLatch::EMPTY, true, now_ms)
                .map(|on| !on);
        };
        ProbeActivity::from_code(word.to_le_bytes()[0])
            .rgb_at(faults, terminal_fault, now_ms)
            .map(|on| !on)
    }

    /// Returns the coherent first cause and mask from a single relaxed read.
    ///
    /// # Panics
    /// Detects a nonempty atomic encoding with an invalid first source or mask.
    pub(crate) fn fault_latch(&self) -> FaultLatch {
        let word = self.word.load(Ordering::Relaxed);
        if let Some(latch) = decode_faults(word) {
            return latch;
        }
        assert!(word & (ERRORS | FIRST) == 0, "atomic fault evidence invariant");
        FaultLatch::EMPTY
    }

    #[cfg(test)]
    /// Returns the legacy coarse category of the same atomic fault snapshot.
    pub(crate) fn error_latch(&self) -> ErrorLatch { self.fault_latch().category() }
}

#[cfg(test)]
/// Exercise the activity transition before the atomic compare/exchange loop.
mod tests {
    use super::{FaultLatch, ProbeActivity, activity_change, decode_faults};

    /// Each valid mask and first cause survives all six activity transitions.
    /// Exactly equal activity produces no write candidate.
    ///
    /// # Panics
    /// Fails for a missing transition, a needless write or a changed fault.
    #[test]
    fn activity_only_writes_a_changed_code_for_every_coherent_fault_latch() {
        for mask in 0_u16..=0x1FF {
            for first in 0_u8..=9 {
                let Some(latch) = FaultLatch::from_parts(mask, first) else {
                    continue;
                };
                let faults = (u32::from(mask) << 8_u32) | (u32::from(first) << 20_u32);
                for old in 0_u8..=5 {
                    let word = faults | u32::from(old);
                    assert_eq!(decode_faults(word), Some(latch));
                    for new in 0_u8..=5 {
                        let change = activity_change(word, ProbeActivity::from_code(new));
                        assert_eq!(change.is_none(), new == old);
                        let observed = change.unwrap_or(word);
                        assert_eq!(decode_faults(observed), Some(latch));
                        assert_eq!(observed.to_le_bytes()[0], new);
                    }
                }
            }
        }
    }
}
