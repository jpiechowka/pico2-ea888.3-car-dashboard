//! Browser frame handles and queue ownership, testable without a browser scheduler.
#![cfg_attr(doc, doc = include_str!("frame_callbacks/examples/queue.md"))]
use crate::simulator::CallbackGate;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Nonwrapping appearance identity local to one queue. Always return it to the issuing queue.
/// Independent queues can issue the same number.
#[cfg_attr(doc, doc = include_str!("frame_callbacks/examples/queue.md"))]
pub struct DrawRequest(
    /// Checked monotonically issued identifier; zero is never issued.
    u64,
);

/// The gate and both RAF slots share one lifetime. Retirement invalidates
/// callbacks and releases queue ownership even before a handle is installed.
#[cfg_attr(doc, doc = include_str!("frame_callbacks/examples/queue.md"))]
#[derive(Debug)]
pub struct FrameCallbacks<H> {
    /// Generation gate shared with simulation frame completions.
    gate: CallbackGate,
    /// Installed simulation-completion callback handle, if any.
    completion: Option<H>,
    /// Appearance reservation and its optionally installed scheduler handle.
    appearance: Option<(DrawRequest, Option<H>)>,
    /// Last issued appearance request; exhaustion permanently prevents new requests.
    next_draw: u64,
}

impl<H> Default for FrameCallbacks<H> {
    /// Return an empty callback owner with a fresh completion gate.
    ///
    /// A fresh queue accepts its first appearance request without a completion handle. See
    /// [`preview_defaults_isolate_invalid_drafts`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/state_contracts.rs).
    #[inline]
    fn default() -> Self { Self::new() }
}

impl<H> FrameCallbacks<H> {
    /// Returns a shared reference to the current generation gate for capturing or checking callbacks.
    #[cfg_attr(doc, doc = include_str!("frame_callbacks/examples/queue.md"))]
    #[must_use = "Check source and generation before delivery."]
    #[inline]
    pub const fn gate(&self) -> &CallbackGate { &self.gate }

    /// Returns whether a simulation completion handle is already installed.
    #[cfg_attr(doc, doc = include_str!("frame_callbacks/examples/queue.md"))]
    #[must_use = "Schedule at most one completion."]
    #[inline]
    pub const fn has_completion(&self) -> bool { self.completion.is_some() }

    /// Returns a mutable reference to the completion slot, empty when no handle is installed.
    /// Install a pending handle here or clear a delivered one.
    /// Retirement takes and cancels any handle still present.
    #[cfg_attr(doc, doc = include_str!("frame_callbacks/examples/queue.md"))]
    #[must_use = "Update only the slot owned by the active scheduler."]
    #[inline]
    pub const fn completion_mut(&mut self) -> &mut Option<H> { &mut self.completion }

    /// Return empty scheduler slots and an unretired completion gate.
    #[cfg_attr(doc, doc = include_str!("frame_callbacks/examples/queue.md"))]
    #[must_use = "Keep the slots for the lifetime of the browser frame queue."]
    #[inline]
    pub const fn new() -> Self {
        Self {
            gate: CallbackGate::new(),
            completion: None,
            appearance: None,
            next_draw: 0,
        }
    }

    /// Reserve the appearance slot and return its identity before scheduling.
    /// Return `None` without changing state if occupied or the counter is exhausted.
    #[cfg_attr(doc, doc = include_str!("frame_callbacks/examples/queue.md"))]
    #[inline]
    pub fn queue_appearance(&mut self) -> Option<DrawRequest> {
        if self.appearance.is_some() {
            return None;
        }
        self.next_draw = self.next_draw.checked_add(1)?;
        let request = DrawRequest(self.next_draw);
        self.appearance = Some((request, None));
        Some(request)
    }

    /// Install `handle` only for the current unfilled `request` reservation.
    /// Return `Err(handle)` unchanged on stale/duplicate installation so the caller
    /// can cancel the rejected callback; `Ok(())` transfers queue ownership.
    ///
    /// # Errors
    /// Return the uninstalled handle if the slot is absent, belongs to another request or is filled.
    #[cfg_attr(doc, doc = include_str!("frame_callbacks/examples/queue.md"))]
    #[inline]
    pub fn set_appearance_handle(
        &mut self,
        request: DrawRequest,
        handle: H,
    ) -> Result<(), H> {
        if let Some(reservation) = self.appearance.as_mut()
            && reservation.0 == request
            && reservation.1.is_none()
        {
            reservation.1 = Some(handle);
            Ok(())
        } else {
            Err(handle)
        }
    }

    /// Release the slot matching delivered `request`, returning whether it matched.
    /// A stale callback cannot clear a newer reservation. This does not cancel its handle.
    #[cfg_attr(doc, doc = include_str!("frame_callbacks/examples/queue.md"))]
    #[inline]
    pub fn finish_appearance(
        &mut self,
        request: DrawRequest,
    ) -> bool {
        if self
            .appearance
            .as_ref()
            .is_some_and(|reservation| reservation.0 == request)
        {
            self.appearance = None;
            true
        } else {
            false
        }
    }

    /// Retire the completion generation and remove both reservations, passing each
    /// installed handle to `cancel`. No handle exists for an unscheduled reservation.
    ///
    /// # Panics
    /// If `cancel` panics on the completion handle, the appearance slot may remain installed.
    #[cfg_attr(doc, doc = include_str!("frame_callbacks/examples/queue.md"))]
    #[inline]
    pub fn retire<Cancel>(
        &mut self,
        mut cancel: Cancel,
    ) where
        Cancel: FnMut(H),
    {
        self.gate.retire();
        if let Some(handle) = self.completion.take() {
            cancel(handle);
        }
        if let Some((_, Some(handle))) = self.appearance.take() {
            cancel(handle);
        }
    }
}
