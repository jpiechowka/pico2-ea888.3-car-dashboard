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
//! Reproducible state interleavings. Seeds and step numbers identify every failure.
//! These exercise software ownership and clocks, not DMA or physical scanout.
/// Shared seed and case context for returned errors and panic unwinding.
#[path = "../../test-support/generated.rs"]
pub mod generated;

/// Shared assertions and checked extraction retain the caller and observed error.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;

#[cfg(test)]
mod tests {
    //! Check the generated sequence or its expected ownership state against the recorded scenarios.
    use dashboard_config::Orientation;
    use dashboard_core::backlight::Backlight;
    use dashboard_core::display::damage::PanelHistory;
    use dashboard_core::display::pipeline::{BufferId, BufferState, FrameLifecycle, FrameToken};
    use dashboard_core::pages::Page;
    use dashboard_core::startup::{Exit, Phase, Startup, StartupProfile, StartupStatus};

    use super::checks::{Checked as _, check, check_eq};
    use super::generated;

    /// Deterministic xorshift64 generator for repeatable state interleavings.
    struct Generator(
        /// Current generator state; zero remains the all-zero stream.
        u64,
    );
    impl Generator {
        /// Advances the xorshift state and returns its next raw 64-bit value.
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13_i32;
            self.0 ^= self.0 >> 7_i32;
            self.0 ^= self.0 << 17_i32;
            self.0
        }

        /// Advances state and returns a value in 0..`bound`; modulo-biased and panics when `bound` is zero.
        fn below(
            &mut self,
            bound: u64,
        ) -> u64 {
            self.next().rem_euclid(bound)
        }
    }

    /// Returns an unchecked identity from `sequence` and physical `buffer`, including deliberately stale fixtures.
    fn token(
        sequence: u64,
        buffer: BufferId,
    ) -> FrameToken {
        FrameToken { buffer, sequence }
    }
    /// Returns buffer A/B ownership states from immutable `lifecycle` in that order.
    fn states(lifecycle: &FrameLifecycle) -> [BufferState; 2] {
        [lifecycle.state(BufferId::First), lifecycle.state(BufferId::Second)]
    }

    /// Returns success if fabricated, stale and wrong-buffer events preserve ownership and pixels in every
    /// legal lifecycle phase.
    ///
    /// # Errors
    /// Reports the cycle and phase where a stale event changed ownership or the retained frame.
    #[test]
    fn stale_and_wrong_buffer_events_never_release_a_live_generation() -> Result<(), String> {
        // Mutation target: removing token equality or freeing on rejected completion.
        // A legal two-buffer cycle is perturbed at every phase with fabricated,
        // previous-generation and wrong-buffer events. Its final ownership is literal.
        for seed in 1_u64..=64 {
            generated::Case::run("runtime", seed, 0, || {
                let mut rng = Generator(seed);
                let mut owner = FrameLifecycle::new();
                let mut history = PanelHistory::new();
                let mut previous = None;
                for cycle in 0_usize..64 {
                    generated::Case::run("pipeline", seed, cycle, || {
                        let buffer = if cycle.is_multiple_of(2) {
                            BufferId::First
                        } else {
                            BufferId::Second
                        };
                        let orientation = *[
                            Orientation::Landscape,
                            Orientation::Portrait,
                            Orientation::LandscapeInverted,
                            Orientation::PortraitInverted,
                        ]
                        .get(usize::try_from(rng.below(4)).checked()?)
                        .checked()?;
                        let current = owner.begin(buffer).checked()?;
                        history.begin_render_in(current, orientation).checked()?;
                        for phase in 0..4 {
                            generated::Case::run("phase", seed, phase, || {
                                let before = states(&owner);
                                let reference = history.reference();
                                let panel = history.panel_orientation();
                                for event_index in 0..8 {
                                    generated::Case::run("perturbation", seed, event_index, || {
                                        let wrong = match rng.below(3) {
                                            0 => {
                                                token(
                                                    current.sequence,
                                                    if buffer == BufferId::First {
                                                        BufferId::Second
                                                    } else {
                                                        BufferId::First
                                                    },
                                                )
                                            }
                                            1 => previous.unwrap_or_else(|| token(0, buffer)),
                                            _ => token(current.sequence.saturating_add(1 + rng.below(100)), buffer),
                                        };
                                        check!(
                                            wrong != current,
                                            "generated event unexpectedly reused the active token"
                                        );
                                        check!(owner.ready(wrong).is_err(), "seed={seed} cycle={cycle} phase={phase}");
                                        check!(owner.started(wrong).is_err());
                                        check!(owner.complete(wrong).is_err());
                                        check!(owner.discard(wrong).is_err());
                                        check!(owner.quarantine(wrong).is_err());
                                        check!(history.complete(wrong).is_err());
                                        check_eq!(states(&owner), before, "seed={seed} cycle={cycle} phase={phase}");
                                        check_eq!(history.reference(), reference);
                                        check_eq!(history.panel_orientation(), panel);
                                        Ok(())
                                    })?;
                                }
                                match phase {
                                    0 => owner.ready(current).checked()?,
                                    1 => {
                                        owner.queue(current).checked()?;
                                        history.queue(current, None).checked()?;
                                    }
                                    2 => owner.started(current).checked()?,
                                    _ => {
                                        owner.complete(current).checked()?;
                                        history.complete(current).checked()?;
                                    }
                                }
                                Ok(())
                            })?;
                        }
                        check_eq!(states(&owner), [BufferState::Free; 2]);
                        check_eq!(history.reference_for(orientation), Some(current));
                        check_eq!(history.panel_orientation(), Some(orientation));
                        previous = Some(current);
                        Ok(())
                    })?;
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    /// Returns success if late events leave storage quarantined and block the other buffer from starting a
    /// transfer.
    ///
    /// # Errors
    /// Reports the seed and first late event that released quarantined storage or started another transfer.
    #[test]
    fn quarantine_is_absorbing_despite_arbitrary_late_events() -> Result<(), String> {
        // Mutation target: a timeout/late success accidentally makes storage reusable.
        for seed in 1_u64..=64 {
            generated::Case::run("runtime", seed, 0, || {
                let mut rng = Generator(seed);
                let mut owner = FrameLifecycle::new();
                let active = owner.begin(BufferId::First).checked()?;
                owner.ready(active).checked()?;
                owner.queue(active).checked()?;
                if seed.is_multiple_of(2) {
                    owner.started(active).checked()?;
                }
                owner.quarantine(active).checked()?;
                let other = owner.begin(BufferId::Second).checked()?;
                owner.ready(other).checked()?;
                for step in 0..256 {
                    generated::Case::run("quarantine", seed, step, || {
                        let event = match rng.below(3) {
                            0 => active,
                            1 => other,
                            _ => token(rng.next(), BufferId::First),
                        };
                        match rng.below(5) {
                            0 => {
                                check!(owner.complete(event).is_err());
                            }
                            1 => {
                                check!(owner.started(event).is_err());
                            }
                            2 => {
                                check!(owner.queue(event).is_err());
                            }
                            3 => {
                                check!(owner.ready(event).is_err());
                            }
                            _ => {
                                check!(owner.begin(BufferId::First).is_err());
                            }
                        }
                        check_eq!(
                            owner.state(BufferId::First),
                            BufferState::Quarantined(active),
                            "seed={seed} step={step}"
                        );
                        check_eq!(owner.state(BufferId::Second), BufferState::Ready(other));
                        Ok(())
                    })?;
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    /// Returns success if Off requires its completed two-second popup and matching clear token across
    /// randomized delays and recovery.
    ///
    /// # Errors
    /// Reports the seed and failed popup or clear check, including the sampled delay index.
    #[test]
    fn off_requires_visible_feedback_then_its_own_clear_completion() -> Result<(), String> {
        // Mutation target: starting the timer at click/submit, or accepting stale clear.
        for seed in 1_u64..=256 {
            generated::Case::run("runtime", seed, 0, || {
                let mut rng = Generator(seed);
                let mut light = Backlight::new();
                let click = 100 + rng.below(10_000);
                let popup = light.encoder(Page::Dashboard, 0, 2, click).popup.checked()?;
                check_eq!(light.compare(), 5000);
                let feedback = token(1, BufferId::First);
                let clear = token(2, BufferId::Second);
                let visible = click + rng.below(30_000);
                light.frame_submitted(feedback);
                // Even a long unpresented interval cannot consume the visible two seconds.
                check!(!light.expire_popup(popup, visible));
                light.frame_completed(token(0, BufferId::First), visible);
                check!(!light.expire_popup(popup, visible));
                light.frame_completed(feedback, visible);
                for event_index in 0..32 {
                    generated::Case::run("popup-age", seed, event_index, || {
                        let age = rng.below(2000);
                        check!(!light.expire_popup(popup, visible + age), "seed={seed} age={age}");
                        check_eq!(light.compare(), 5000);
                        Ok(())
                    })?;
                }
                check!(light.expire_popup(popup, visible + 2000));
                check_eq!(light.compare(), 5000);
                light.frame_submitted(clear);
                for event_index in 0..32 {
                    generated::Case::run("stale-clear", seed, event_index, || {
                        light.frame_completed(feedback, visible + 2000 + rng.below(10_000));
                        check_eq!(light.compare(), 5000);
                        Ok(())
                    })?;
                }
                if seed.is_multiple_of(3) {
                    light.wake_full();
                    light.frame_completed(clear, visible + 12_000);
                    check_eq!(light.compare(), 10000, "recovery seed={seed}");
                } else if seed.rem_euclid(3) == 1 {
                    light.interrupt_feedback();
                    light.frame_completed(clear, visible + 12_000);
                    check_eq!(light.compare(), 5000, "replacement seed={seed}");
                } else {
                    light.frame_completed(clear, visible + 12_000);
                    check_eq!(light.compare(), 0);
                    check!(light.encoder(Page::Dashboard, 0, 1, visible + 12_001).press_applied);
                    light.frame_completed(clear, visible + 12_002);
                    check_eq!(light.compare(), 10000);
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    /// Random poll cadences preserve startup deadlines measured from matching first-frame completion.
    ///
    /// # Errors
    /// Returns the seed and first disagreement between splash deadlines and frame completion.
    #[test]
    fn startup_deadlines_follow_completed_frames_across_random_poll_cadences() -> Result<(), String> {
        // Mutation target: counting frames instead of elapsed time or accepting an
        // unrelated completion. Small deadlines also exercise the entry timeout.
        for seed in 1_u64..=256 {
            generated::Case::run("runtime", seed, 0, || {
                let mut rng = Generator(seed);
                let duration = *[1, 34, 500, 2500, 10_000]
                    .get(usize::try_from(rng.below(5)).checked()?)
                    .checked()?;
                let profile = StartupProfile {
                    status: StartupStatus::Off,
                    duration_ms: duration,
                    ..StartupProfile::DEFAULT
                };
                let start = 1000;
                let delay = rng.below(500);
                let visible = start + delay;
                let mut state = Startup::new(profile, start);
                let first = token(1, BufferId::First);
                state.submitted(first);
                state.completed(token(1, BufferId::Second), visible);
                check_eq!(state.elapsed(visible + 100), 0);
                state.completed(first, visible);
                let mut now = visible;
                let deadline = visible + u64::from(duration);
                while now < deadline {
                    state.advance(profile, now, false, true);
                    check_eq!(state.phase(), Phase::Splash, "seed={seed} now={now}");
                    check_eq!(state.elapsed(now), now - visible, "seed={seed} now={now}");
                    now = (now + 1 + rng.below(97)).min(deadline);
                }
                state.advance(profile, deadline, false, true);
                check_eq!((state.phase(), state.exit()), (Phase::Dashboard, Some(Exit::Finished)));
                // A late completion cannot resurrect startup or change its finished reason.
                state.completed(first, deadline + 1);
                state.advance(profile, u64::MAX, false, true);
                check_eq!((state.phase(), state.exit()), (Phase::Dashboard, Some(Exit::Finished)));
                Ok(())
            })?;
        }
        Ok(())
    }

    /// Returns success if missing completions lead to bounded startup fallback and clock reversal and
    /// explicit faults produce distinct exits.
    ///
    /// # Errors
    /// Identifies the stalled duration case with the incorrect timeout, clock or fault exit.
    #[test]
    fn stalled_startup_and_clock_faults_are_bounded_without_completion() -> Result<(), String> {
        for (index, duration) in [0, 1, 500, 10_000].into_iter().enumerate() {
            generated::Case::run("stalled-startup", 0, index, || {
                let profile = StartupProfile {
                    status: StartupStatus::Detailed,
                    status_ms: 2000,
                    duration_ms: duration,
                    ..StartupProfile::DEFAULT
                };
                let mut state = Startup::new(profile, 100);
                state.submitted(token(1, BufferId::First));
                state.advance(profile, 2599, false, false);
                check_eq!(state.phase(), Phase::Status);
                state.advance(profile, 2600, false, false);
                if duration > 0 {
                    check_eq!(state.phase(), Phase::Splash);
                    state.submitted(token(2, BufferId::Second));
                    state.completed(token(1, BufferId::First), 2601);
                    check_eq!(state.elapsed(3000), 0);
                    state.advance(profile, 2600 + u64::from(duration) + 500, false, false);
                }
                check_eq!((state.phase(), state.exit()), (Phase::Dashboard, Some(Exit::Finished)));
                let mut backwards = Startup::new(profile, u64::MAX - 1);
                backwards.advance(profile, 0, false, false);
                check_eq!(backwards.exit(), Some(Exit::Clock));
                let mut fault = Startup::new(profile, 100);
                fault.advance(profile, 100, true, false);
                check_eq!(fault.exit(), Some(Exit::Fault));
                Ok(())
            })?;
        }
        Ok(())
    }
}
