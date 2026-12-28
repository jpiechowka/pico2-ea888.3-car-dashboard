#![feature(
    marked_unchecked_type_aliases,
    multiple_supertrait_upcastable,
    must_not_suspend,
    non_exhaustive_omitted_patterns_lint,
    strict_provenance_lints,
    supertrait_item_shadowing,
    unqualified_local_imports
)]
#![cfg_attr(doc, feature(rustdoc_missing_doc_code_examples))]
#![cfg_attr(doc, deny(rustdoc::missing_doc_code_examples))]
#![doc(test(attr(deny(warnings))))]
#![deny(clippy::print_stderr, clippy::print_stdout, unsafe_code)]
//! Two-buffer lease ownership, immutable presentation identity and delayed completion guards.

/// Shared assertions and checked extraction retain the caller and observed error.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;

#[cfg(test)]
mod tests {
    //! Exercise ownership from render admission through delayed completion or quarantine.
    use core::cell::Cell;
    use core::future::poll_fn;
    use core::task::{Context, Poll, Waker};
    use std::pin::pin;

    use dashboard_host_validation::display::pipeline::{BufferId, BufferState, FrameLifecycle, after_first_poll};

    use super::checks::{Checked as _, check, check_eq};

    /// Rendering may overlap the other buffer's transfer, but in-flight storage cannot be reacquired.
    ///
    /// # Errors
    /// Returns an error on reuse or loss of an in-flight framebuffer while rendering overlaps transfer.
    #[test]
    fn two_buffers_overlap_but_inflight_storage_cannot_be_reacquired() -> Result<(), String> {
        let mut lifecycle = FrameLifecycle::new();
        let primary = lifecycle.begin(BufferId::First).checked()?;
        check!(lifecycle.begin(BufferId::First).is_err());
        lifecycle.ready(primary).checked()?;
        lifecycle.queue(primary).checked()?;
        check!(lifecycle.complete(primary).is_err());
        lifecycle.started(primary).checked()?;
        let secondary = lifecycle.begin(BufferId::Second).checked()?;
        lifecycle.ready(secondary).checked()?;
        check!(lifecycle.queue(secondary).is_err());
        check_eq!(lifecycle.state(BufferId::First), BufferState::InFlight(primary));
        check!(lifecycle.begin(BufferId::First).is_err());
        lifecycle.complete(primary).checked()?;
        lifecycle.queue(secondary).checked()?;
        lifecycle.started(secondary).checked()?;
        lifecycle.complete(secondary).checked()?;
        check!(lifecycle.begin(BufferId::First).is_ok());
        Ok(())
    }

    /// Wrong, duplicate and stale lifecycle events cannot release or advance a current buffer lease.
    ///
    /// # Errors
    /// Returns an error on an obsolete completion that changes ownership or advances presentation.
    #[test]
    fn old_wrong_duplicate_and_out_of_order_events_leave_ownership_unchanged() -> Result<(), String> {
        let mut lifecycle = FrameLifecycle::new();
        let primary = lifecycle.begin(BufferId::First).checked()?;
        let secondary = lifecycle.begin(BufferId::Second).checked()?;
        check!(lifecycle.queue(primary).is_err());
        check!(lifecycle.started(primary).is_err());
        lifecycle.ready(primary).checked()?;
        check!(lifecycle.ready(primary).is_err());
        lifecycle.queue(primary).checked()?;
        check!(lifecycle.started(secondary).is_err());
        check!(lifecycle.complete(secondary).is_err());
        lifecycle.started(primary).checked()?;
        check!(lifecycle.started(primary).is_err());
        lifecycle.complete(primary).checked()?;
        check!(lifecycle.complete(primary).is_err());
        let next_a = lifecycle.begin(BufferId::First).checked()?;
        lifecycle.ready(next_a).checked()?;
        lifecycle.queue(next_a).checked()?;
        lifecycle.started(next_a).checked()?;
        check!(lifecycle.complete(primary).is_err());
        check_eq!(lifecycle.state(BufferId::First), BufferState::InFlight(next_a));
        Ok(())
    }

    /// Timeout quarantines queued or started storage and blocks further transfers until reset.
    ///
    /// # Errors
    /// Returns an error on a timed-out transfer whose exact buffer escapes quarantine.
    #[test]
    fn timeout_quarantines_the_exact_buffer_without_releasing_it() -> Result<(), String> {
        for started in [false, true] {
            let mut lifecycle = FrameLifecycle::new();
            let primary = lifecycle.begin(BufferId::First).checked()?;
            lifecycle.ready(primary).checked()?;
            lifecycle.queue(primary).checked()?;
            if started {
                lifecycle.started(primary).checked()?;
            }
            lifecycle.quarantine(primary).checked()?;
            check!(lifecycle.complete(primary).is_err());
            check!(lifecycle.begin(BufferId::First).is_err());
            check_eq!(lifecycle.state(BufferId::First), BufferState::Quarantined(primary));
            let secondary = lifecycle.begin(BufferId::Second).checked()?;
            lifecycle.ready(secondary).checked()?;
            // A fault requires resetting the peripheral; no new transfers may start.
            check!(lifecycle.queue(secondary).is_err());
        }
        Ok(())
    }

    /// Start notification runs once after the first payload poll for both immediate and delayed completion.
    ///
    /// # Panics
    /// Fails if the notification precedes the first payload or is emitted twice.
    #[test]
    fn started_callback_runs_after_the_first_payload_poll_once() {
        for immediate in [false, true] {
            let polls = Cell::new(0_i32);
            let callbacks = Cell::new(0_i32);
            let complete = Cell::new(immediate);
            let payload = poll_fn(|_| {
                polls.set(polls.get() + 1_i32);
                if complete.get() {
                    Poll::Ready(17_i32)
                } else {
                    Poll::Pending
                }
            });
            let mut transfer = pin!(after_first_poll(payload, || {
                assert_eq!(polls.get(), 1_i32);
                callbacks.set(callbacks.get() + 1_i32);
            }));
            let mut context = Context::from_waker(Waker::noop());
            assert_eq!(polls.get(), 0_i32);
            assert_eq!(callbacks.get(), 0_i32);
            assert_eq!(
                transfer.as_mut().poll(&mut context),
                if immediate { Poll::Ready(17_i32) } else { Poll::Pending }
            );
            assert_eq!(callbacks.get(), 1_i32);
            if !immediate {
                assert_eq!(transfer.as_mut().poll(&mut context), Poll::Pending);
                complete.set(true);
                assert_eq!(transfer.as_mut().poll(&mut context), Poll::Ready(17_i32));
                assert_eq!(callbacks.get(), 1_i32);
            }
        }
    }

    /// A bounded channel moves the exclusive lease and retains completion while the other buffer changes.
    ///
    /// # Errors
    /// Returns an error on loss of the affine lease under queue pressure.
    #[test]
    fn bounded_channel_moves_the_lease_and_retains_delayed_completion() -> Result<(), String> {
        use dashboard_host_validation::display::FrameBuffer;
        use dashboard_host_validation::display::pipeline::FrameLease;
        use dashboard_host_validation::display::telemetry::RenderTrace;
        use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
        use embassy_sync::channel::Channel;
        let mut first_storage = Box::new(FrameBuffer::new());
        let mut second_storage = Box::new(FrameBuffer::new());
        let [mut primary, mut secondary] = FrameLease::pair(&mut first_storage, &mut second_storage);
        *primary.buffer().first_mut().checked()? = 123;
        let mut lifecycle = FrameLifecycle::new();
        let token = lifecycle.begin(primary.id()).checked()?;
        lifecycle.ready(token).checked()?;
        lifecycle.queue(token).checked()?;
        let requests = Channel::<CriticalSectionRawMutex, _, 1>::new();
        let completions = Channel::<CriticalSectionRawMutex, _, 1>::new();
        check!(
            requests
                .try_send(primary.submit(token, RenderTrace::instant(10)))
                .is_ok()
        );
        let request = requests.try_receive().checked()?;
        lifecycle.started(request.token()).checked()?;
        for _ in 0_i32..100_i32 {
            check!(completions.try_receive().is_err());
            check!(lifecycle.begin(BufferId::First).is_err());
            let pixel = secondary.buffer().first_mut().checked()?;
            *pixel = pixel.wrapping_add(1);
            check_eq!(request.pixels().first(), Some(&123));
        }
        check!(completions.try_send(request).is_ok());
        // Completion remains available until consumed; there is no latest-wins slot.
        let completed = completions.try_receive().checked()?;
        lifecycle.complete(completed.token()).checked()?;
        let mut returned = completed.into_lease();
        *returned.buffer().first_mut().checked()? = 55;
        check!(completions.try_receive().is_err());
        check_eq!(returned.buffer().first(), Some(&55));
        Ok(())
    }

    /// Queued orientation survives new UI selection and discarded later renders until its own completion.
    ///
    /// # Errors
    /// Returns an error on a queued rotation replaced by a later orientation decision.
    #[test]
    fn queued_orientation_survives_new_selection_and_delayed_completion() -> Result<(), String> {
        use dashboard_config::Orientation;
        use dashboard_host_validation::display::FrameBuffer;
        use dashboard_host_validation::display::damage::{DamagePlan, PanelHistory};
        use dashboard_host_validation::display::pipeline::FrameLease;
        use dashboard_host_validation::display::telemetry::RenderTrace;
        let mut first_storage = Box::<FrameBuffer>::default();
        let mut second_storage = Box::<FrameBuffer>::default();
        let [primary, _b] = FrameLease::pair(&mut first_storage, &mut second_storage);
        let mut lifecycle = FrameLifecycle::new();
        let mut history = PanelHistory::new();
        let token = lifecycle.begin(primary.id()).checked()?;
        let mut desired = Orientation::Portrait;
        history.begin_render_in(token, desired).checked()?;
        lifecycle.ready(token).checked()?;
        lifecycle.queue(token).checked()?;
        history.queue(token, None).checked()?;
        let request = primary.submit_plan_in(
            token,
            RenderTrace::instant(10),
            DamagePlan::full_in(desired.geometry()),
            desired,
        );
        desired = Orientation::LandscapeInverted;
        check_eq!(request.orientation(), Orientation::Portrait);
        lifecycle.started(token).checked()?;
        // Rendering and discarding a newer maintenance frame cannot change the old
        // submitted orientation, completed history, or ownership.
        let discarded = lifecycle.begin(BufferId::Second).checked()?;
        history.begin_render_in(discarded, desired).checked()?;
        lifecycle.ready(discarded).checked()?;
        lifecycle.discard(discarded).checked()?;
        check!(history.complete(discarded).is_err());
        check_eq!(history.panel_orientation(), None);
        lifecycle.complete(request.token()).checked()?;
        history.complete(request.token()).checked()?;
        check_eq!(history.panel_orientation(), Some(Orientation::Portrait));
        check_eq!(history.reference_for(desired), None);
        check_eq!(desired, Orientation::LandscapeInverted);
        Ok(())
    }

    /// Submission panics when immutable orientation and damage-plan geometry disagree.
    ///
    /// # Panics
    /// Fails if the geometry check accepts an orientation mismatch or reports a different invariant.
    #[test]
    #[should_panic(expected = "frame orientation and plan geometry differ")]
    fn queued_request_rejects_geometry_mismatch() {
        use dashboard_config::Orientation;
        use dashboard_host_validation::display::FrameBuffer;
        use dashboard_host_validation::display::damage::DamagePlan;
        use dashboard_host_validation::display::pipeline::{FrameLease, FrameToken};
        use dashboard_host_validation::display::telemetry::RenderTrace;
        let mut first_storage = Box::<FrameBuffer>::default();
        let mut second_storage = Box::<FrameBuffer>::default();
        let [primary, _b] = FrameLease::pair(&mut first_storage, &mut second_storage);
        let token = FrameToken {
            buffer: primary.id(),
            sequence: 1,
        };
        let request = primary.submit_plan_in(
            token,
            RenderTrace::instant(10),
            DamagePlan::full(),
            Orientation::Portrait,
        );
        assert_eq!(request.plan().geometry(), request.orientation().geometry());
    }

    /// Off waits for the rotated clear frame; old popup completions and post-recovery completions cannot darken it.
    ///
    /// # Errors
    /// Returns an error on a shutdown bound to the wrong orientation or completion.
    #[test]
    fn dark_transition_remains_bound_to_the_rotated_clear_frame() -> Result<(), String> {
        use dashboard_config::Orientation;
        use dashboard_host_validation::backlight::Backlight;
        use dashboard_host_validation::display::damage::PanelHistory;
        use dashboard_host_validation::pages::Page;
        let mut lifecycle = FrameLifecycle::new();
        let mut history = PanelHistory::new();
        let mut light = Backlight::new();
        let popup = light.encoder(Page::Dashboard, 0, 2, 100).popup.checked()?;
        let popup_token = lifecycle.begin(BufferId::First).checked()?;
        history.begin_render_in(popup_token, Orientation::Landscape).checked()?;
        lifecycle.ready(popup_token).checked()?;
        history.queue(popup_token, None).checked()?;
        lifecycle.queue(popup_token).checked()?;
        light.frame_submitted(popup_token);
        lifecycle.started(popup_token).checked()?;
        lifecycle.complete(popup_token).checked()?;
        history.complete(popup_token).checked()?;
        light.frame_completed(popup_token, 200);
        check!(light.expire_popup(popup, 2200));
        let clear_token = lifecycle.begin(BufferId::Second).checked()?;
        history
            .begin_render_in(clear_token, Orientation::PortraitInverted)
            .checked()?;
        check_eq!(history.reference_for(Orientation::PortraitInverted), None);
        lifecycle.ready(clear_token).checked()?;
        history.queue(clear_token, None).checked()?;
        lifecycle.queue(clear_token).checked()?;
        light.frame_submitted(clear_token);
        lifecycle.started(clear_token).checked()?;
        light.frame_completed(popup_token, 2201);
        check!(light.compare() != 0, "stale frame darkened the panel");
        check_eq!(history.panel_orientation(), Some(Orientation::Landscape));
        lifecycle.complete(clear_token).checked()?;
        history.complete(clear_token).checked()?;
        light.frame_completed(clear_token, 2300);
        check_eq!(light.compare(), 0);
        check_eq!(history.panel_orientation(), Some(Orientation::PortraitInverted));
        light.wake_full();
        light.frame_completed(clear_token, 2301);
        check!(light.compare() != 0, "stale frame darkened the panel"); // Protected wake cannot be undone by stale completion.
        Ok(())
    }
}
