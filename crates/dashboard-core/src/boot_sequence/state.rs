//! Completion-gated startup phases with bounded fallback deadlines and one-shot input consumption.
use super::{StartupProfile, StartupStatus};
use crate::controls::{ControlBatch, ControlGestures};
use crate::display::pipeline::FrameToken;
use crate::input_model::EncoderBatch;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Startup screen selection; acquisition and framebuffer ownership remain external.
///
/// # Examples
///
/// ```
/// use dashboard_core::startup::{Phase, Startup, StartupProfile};
/// assert_eq!(
///     Startup::preview(StartupProfile::DEFAULT, 600),
///     (Phase::Splash, 0),
///     "status duration reached"
/// );
/// ```
pub enum Phase {
    /// Optional brief or detailed initialization facts.
    Status,
    /// Optional procedural/custom artwork.
    Splash,
    /// Startup has ended or was disabled; normal selected screen is allowed.
    Dashboard,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Why startup stopped; initially disabled startup has no recorded exit reason.
///
/// # Examples
///
/// ```
/// use dashboard_core::startup::{Exit, Startup, StartupProfile};
/// let mut startup = Startup::new(StartupProfile::DEFAULT, 0);
/// startup.advance(StartupProfile::DEFAULT, 1, true, false);
/// assert_eq!(startup.exit(), Some(Exit::Fault), "fault exits status");
/// ```
pub enum Exit {
    /// Configured display duration or bounded transfer-stall fallback elapsed.
    Finished,
    /// Ordinary startup button/encoder gesture consumed as skip.
    Skip,
    /// Protected recovery gesture exits startup while retaining recovery handling.
    Recovery,
    /// Invalid profile or explicit runtime fault bypassed optional startup.
    Fault,
    /// Attention interrupted startup because the profile enables this policy.
    Attention,
    /// A recognized completion or active-loop clock moved backward.
    Clock,
}

/// At most one identity waits for its first completed phase frame. No buffer owner.
///
/// # Examples
///
/// ```
/// use dashboard_core::display::pipeline::{BufferId, FrameToken};
/// use dashboard_core::startup::{Phase, Startup, StartupProfile};
/// let token = FrameToken {
///     buffer: BufferId::First,
///     sequence: 1,
/// };
/// let mut startup = Startup::new(StartupProfile::DEFAULT, 0);
/// startup.submitted(token);
/// startup.completed(token, 25);
/// startup.advance(StartupProfile::DEFAULT, 625, false, false);
/// assert_eq!(startup.phase(), Phase::Splash, "status visible for 600 ms");
/// ```
#[derive(Debug)]
pub struct Startup {
    /// Current presentation phase; Dashboard is terminal for normal advance calls.
    phase: Phase,
    /// Millisecond entry time for the current phase's duration-plus-500-ms hard deadline.
    entered: u64,
    /// Last accepted loop/completion clock, or explicit finish time, in milliseconds.
    last: u64,
    /// First matching completion clock of this phase, if observed; not physical scanout.
    visible: Option<u64>,
    /// First submitted frame token awaiting exact completion for this phase.
    first: Option<FrameToken>,
    /// Last explicit exit reason, absent before an exit or for initially disabled startup.
    exit: Option<Exit>,
}
impl Startup {
    /// Returns startup selection for `profile` at millisecond origin `now`, skipping
    /// zero-duration/disabled stages. Invalid profiles immediately finish with Fault.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::startup::{Phase, Startup, StartupProfile};
    /// let startup = Startup::new(StartupProfile::DEFAULT, 30);
    /// assert_eq!(startup.phase(), Phase::Status, "default boot");
    /// ```
    #[inline]
    #[must_use = "Retain the startup timeline"]
    pub const fn new(
        profile: StartupProfile,
        now: u64,
    ) -> Self {
        let phase = if !matches!(profile.status, StartupStatus::Off) && profile.status_ms > 0 {
            Phase::Status
        } else if profile.duration_ms > 0 {
            Phase::Splash
        } else {
            Phase::Dashboard
        };
        let mut state = Self {
            phase,
            entered: now,
            last: now,
            visible: None,
            first: None,
            exit: None,
        };
        if !profile.valid() {
            state.finish(Exit::Fault);
        }
        state
    }

    /// A corrupt optional profile must never prevent dashboard recovery.
    /// Returns decoded `bytes` and state at millisecond origin `now`; malformed
    /// encoding returns the default profile paired with an already fault-ended state.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::startup::{Exit, Startup, StartupProfile};
    /// let (profile, startup) = Startup::from_encoded(&[], 30);
    /// assert_eq!(profile, StartupProfile::DEFAULT, "recover valid settings");
    /// assert_eq!(startup.exit(), Some(Exit::Fault), "skip corrupt startup");
    /// ```
    #[inline]
    #[must_use = "Use the decoded profile and state together"]
    pub fn from_encoded(
        bytes: &[u8],
        now: u64,
    ) -> (StartupProfile, Self) {
        let Some(profile) = StartupProfile::decode(bytes) else {
            let fallback = StartupProfile::DEFAULT;
            let mut state = Self::new(fallback, now);
            state.finish(Exit::Fault);
            return (fallback, state);
        };
        (profile, Self::new(profile, now))
    }

    /// Returns the current startup/normal-screen phase.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::startup::{Phase, Startup, StartupProfile};
    /// assert_eq!(
    ///     Startup::new(StartupProfile::DEFAULT, 0).phase(),
    ///     Phase::Status,
    ///     "initial phase"
    /// );
    /// ```
    #[inline]
    #[must_use = "Use the phase to select the next screen"]
    pub const fn phase(&self) -> Phase { self.phase }

    /// Returns whether startup still owns screen selection.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::startup::{Exit, Startup, StartupProfile};
    /// let mut startup = Startup::new(StartupProfile::DEFAULT, 0);
    /// startup.finish(Exit::Recovery);
    /// assert!(!startup.active(), "recovery bypasses splash");
    /// ```
    #[inline]
    #[must_use = "Check whether startup still owns screen selection"]
    pub const fn active(&self) -> bool { !matches!(self.phase, Phase::Dashboard) }

    /// Returns whether the active phase has neither a submitted first frame nor a completed one.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::startup::{Startup, StartupProfile};
    /// assert!(
    ///     Startup::new(StartupProfile::DEFAULT, 0).needs_first_frame(),
    ///     "queue status immediately"
    /// );
    /// ```
    #[inline]
    #[must_use = "Submit the first frame before starting visible dwell"]
    pub const fn needs_first_frame(&self) -> bool { self.active() && self.visible.is_none() && self.first.is_none() }

    /// Returns the explicit exit reason, or `None` before exit/when initially disabled.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::startup::{Exit, Startup, StartupProfile};
    /// let mut startup = Startup::new(StartupProfile::DEFAULT, 0);
    /// assert_eq!(startup.exit(), None, "no exit while showing status");
    /// startup.finish(Exit::Skip);
    /// assert_eq!(startup.exit(), Some(Exit::Skip), "recorded user input");
    /// ```
    #[inline]
    #[must_use = "The recorded reason distinguishes completion from interruption"]
    pub const fn exit(&self) -> Option<Exit> { self.exit }

    /// Returns the last stored millisecond clock once inactive, otherwise `None`.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::startup::{Exit, Startup, StartupProfile};
    /// let mut startup = Startup::new(StartupProfile::DEFAULT, 0);
    /// assert_eq!(startup.ended_at(), None, "no cutoff during status");
    /// startup.finish_at(Exit::Skip, 80);
    /// assert_eq!(startup.ended_at(), Some(80), "input cutoff in milliseconds");
    /// ```
    #[inline]
    #[must_use = "Use the cutoff to reject delayed input"]
    pub const fn ended_at(&self) -> Option<u64> { if self.active() { None } else { Some(self.last) } }

    /// Ends startup with `reason` and stores `now` milliseconds as its input cutoff.
    /// This explicit override does not reject clock regression or a prior terminal state.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::startup::{Exit, Startup, StartupProfile};
    /// let mut startup = Startup::new(StartupProfile::DEFAULT, 0);
    /// startup.finish_at(Exit::Recovery, 29);
    /// assert_eq!(startup.ended_at(), Some(29), "explicit recovery time");
    /// ```
    #[inline]
    pub const fn finish_at(
        &mut self,
        reason: Exit,
        now: u64,
    ) {
        self.last = now;
        self.finish(reason);
    }

    /// Ends startup with `reason`, discarding the tracked first token while retaining
    /// the last clock. Does not cancel DMA/release framebuffer ownership or alter acquisition.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::startup::{Exit, Phase, Startup, StartupProfile};
    /// let mut startup = Startup::new(StartupProfile::DEFAULT, 0);
    /// startup.finish(Exit::Skip);
    /// assert_eq!(startup.phase(), Phase::Dashboard, "skip both phases");
    /// ```
    #[inline]
    pub const fn finish(
        &mut self,
        reason: Exit,
    ) {
        self.phase = Phase::Dashboard;
        self.first = None;
        self.exit = Some(reason);
    }

    /// Consume startup gestures once, preserving protected recovery and rejecting late encoder observations.
    ///
    /// At `now` milliseconds, uses `buttons` and `encoder` to exit active startup;
    /// recovery takes priority, while skip clears ordinary button actions. Suppresses
    /// held inputs in `gestures` on either exit and drains the active encoder batch.
    /// After exit, removes only encoder observations at/before the recorded cutoff;
    /// recovery remains in `buttons` for the normal control owner to handle.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::controls::{ControlBatch, ControlGestures};
    /// use dashboard_core::input_model::EncoderBatch;
    /// use dashboard_core::startup::{Exit, Startup, StartupProfile};
    /// let mut startup = Startup::new(StartupProfile::DEFAULT, 0);
    /// let mut gestures = ControlGestures::new();
    /// let mut buttons = ControlBatch::default();
    /// let mut encoder = EncoderBatch {
    ///     delta: 1,
    ///     ..EncoderBatch::default()
    /// };
    /// startup.consume_inputs(&mut gestures, &mut buttons, &mut encoder, 45);
    /// assert_eq!(startup.exit(), Some(Exit::Skip), "motion skips startup");
    /// assert_eq!(encoder.delta, 0_i32, "motion consumed");
    /// ```
    #[inline]
    pub fn consume_inputs(
        &mut self,
        gestures: &mut ControlGestures,
        buttons: &mut ControlBatch,
        encoder: &mut EncoderBatch,
        now: u64,
    ) {
        if self.active() {
            let skip = buttons.startup_skip || encoder.delta != 0_i32 || encoder.presses != 0;
            if buttons.recovery.is_some() || skip {
                let reason = if buttons.recovery.is_some() {
                    Exit::Recovery
                } else {
                    buttons.actions.clear();
                    Exit::Skip
                };
                self.finish_at(reason, now);
                gestures.suppress_held();
            }
            *encoder = EncoderBatch::default();
        } else {
            let ended = self.last;
            let boundary = ended.saturating_mul(1000);
            if encoder
                .motion
                .is_some_and(|observation| observation.observed_us <= boundary)
            {
                encoder.delta = 0_i32;
                encoder.motion = None;
            }
            if encoder
                .button
                .is_some_and(|observation| observation.observed_us <= boundary)
            {
                encoder.presses = 0;
                encoder.button = None;
            }
        }
    }

    /// Retains `token` only as the first submission of an active, not-yet-visible
    /// phase. Additional submissions do not replace its completion identity.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::pipeline::{BufferId, FrameToken};
    /// use dashboard_core::startup::{Startup, StartupProfile};
    /// let token = FrameToken {
    ///     buffer: BufferId::First,
    ///     sequence: 1,
    /// };
    /// let mut startup = Startup::new(StartupProfile::DEFAULT, 0);
    /// startup.submitted(token);
    /// assert!(
    ///     !startup.needs_first_frame(),
    ///     "first transfer already pending"
    /// );
    /// ```
    #[inline]
    pub const fn submitted(
        &mut self,
        token: FrameToken,
    ) {
        if self.active() && self.visible.is_none() && self.first.is_none() {
            self.first = Some(token);
        }
    }

    /// Observes `token` completion at `now` milliseconds. Exact first-token match
    /// starts visible dwell and updates the monotonic clock; backward matching
    /// completion ends startup with Clock. Other/late tokens are inert.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::pipeline::{BufferId, FrameToken};
    /// use dashboard_core::startup::{Startup, StartupProfile};
    /// let token = FrameToken {
    ///     buffer: BufferId::First,
    ///     sequence: 1,
    /// };
    /// let mut startup = Startup::new(StartupProfile::DEFAULT, 0);
    /// startup.submitted(token);
    /// startup.completed(
    ///     FrameToken {
    ///         sequence: 2,
    ///         ..token
    ///     },
    ///     12,
    /// );
    /// assert_eq!(startup.elapsed(22), 0, "stale completion ignored");
    /// startup.completed(token, 30);
    /// assert_eq!(startup.elapsed(35), 5, "matching completion starts dwell");
    /// ```
    #[inline]
    pub fn completed(
        &mut self,
        token: FrameToken,
        now: u64,
    ) {
        if self.first == Some(token) {
            if now < self.last {
                self.finish(Exit::Clock);
            } else {
                self.last = now;
                self.visible = Some(now);
                self.first = None;
            }
        }
    }

    /// Called once per actual loop; a stalled transfer never releases ownership.
    ///
    /// Advances under `profile` at monotonic `now` milliseconds, with `fault` taking
    /// priority over optionally enabled `attention` interruption. A phase expires
    /// after its first completion plus duration, or entry plus duration+500 ms even
    /// without completion. At most one phase transition occurs per call; inactive
    /// state is unchanged, and invalid profile/backward time ends startup.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::startup::{Exit, Startup, StartupProfile};
    /// let mut startup = Startup::new(StartupProfile::DEFAULT, 10);
    /// startup.advance(StartupProfile::DEFAULT, 9, false, false);
    /// assert_eq!(startup.exit(), Some(Exit::Clock), "clock regression");
    /// ```
    #[inline]
    pub fn advance(
        &mut self,
        profile: StartupProfile,
        now: u64,
        fault: bool,
        attention: bool,
    ) {
        if !self.active() {
            return;
        }
        if now < self.last {
            self.finish(Exit::Clock);
            return;
        }
        self.last = now;
        if fault || !profile.valid() {
            self.finish(Exit::Fault);
            return;
        }
        if profile.interrupt_on_attention && attention {
            self.finish(Exit::Attention);
            return;
        }
        let duration = match self.phase {
            Phase::Status => profile.status_duration(),
            Phase::Splash => u64::from(profile.duration_ms),
            Phase::Dashboard => return,
        };
        let expired = self.visible.is_some_and(|start| now.saturating_sub(start) >= duration)
            || now.saturating_sub(self.entered) >= duration.strict_add(500);
        if expired {
            if self.phase == Phase::Status && profile.duration_ms > 0 {
                self.phase = Phase::Splash;
                self.entered = now;
                self.visible = None;
                self.first = None;
            } else {
                self.finish(Exit::Finished);
            }
        }
    }

    /// Returns milliseconds since this phase's first completion at `now`, saturating
    /// backward differences to zero; returns zero until completion. Finishing does
    /// not erase the stored completion, so callers normally use this only while active.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::pipeline::{BufferId, FrameToken};
    /// use dashboard_core::startup::{Startup, StartupProfile};
    /// let token = FrameToken {
    ///     buffer: BufferId::First,
    ///     sequence: 1,
    /// };
    /// let mut startup = Startup::new(StartupProfile::DEFAULT, 0);
    /// startup.submitted(token);
    /// startup.completed(token, 90);
    /// assert_eq!(startup.elapsed(89), 0, "no elapsed time before completion");
    /// ```
    #[inline]
    #[must_use = "Use elapsed time to select animation state"]
    pub fn elapsed(
        &self,
        now: u64,
    ) -> u64 {
        self.visible.map_or(0, |start| now.saturating_sub(start))
    }

    /// Appearance seeking has no physical-completion claim.
    ///
    /// Returns phase and phase-relative milliseconds for `profile` at overall
    /// `elapsed` milliseconds. Uses profile duration helpers without validating the
    /// raw profile; completed startup returns Dashboard and zero relative time.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::startup::{Phase, Startup, StartupProfile};
    /// assert_eq!(
    ///     Startup::preview(StartupProfile::DEFAULT, u64::MAX),
    ///     (Phase::Dashboard, 0),
    ///     "after all configured phases"
    /// );
    /// ```
    #[inline]
    #[must_use = "Preview does not change the live startup clock"]
    pub fn preview(
        profile: StartupProfile,
        elapsed: u64,
    ) -> (Phase, u64) {
        if elapsed < profile.status_duration() {
            (Phase::Status, elapsed)
        } else if elapsed < profile.total_duration() {
            (Phase::Splash, elapsed.strict_sub(profile.status_duration()))
        } else {
            (Phase::Dashboard, 0)
        }
    }
}

/// A startup frame and its completion belong to a single timeline.
impl !Copy for Startup {}

#[cfg(test)]
mod tests {
    //! Startup input suppression at the millisecond to microsecond clock boundary.
    use super::{ControlBatch, ControlGestures, EncoderBatch, Exit, Startup, StartupProfile};
    use crate::input_trace::Observation;

    /// A cutoff beyond representable microseconds must suppress even the latest possible observation.
    ///
    /// # Panics
    ///
    /// Panics if motion or its observation survives the saturated cutoff.
    #[test]
    fn delayed_motion_never_wraps_past_exit() {
        let mut startup = Startup::new(StartupProfile::DEFAULT, 0);
        startup.finish_at(Exit::Skip, u64::MAX);
        let mut encoder = EncoderBatch {
            delta: 1,
            motion: Some(Observation {
                observed_us: u64::MAX,
                accepted_us: u64::MAX,
                events: 1,
            }),
            ..EncoderBatch::default()
        };
        startup.consume_inputs(
            &mut ControlGestures::new(),
            &mut ControlBatch::default(),
            &mut encoder,
            u64::MAX,
        );
        assert_eq!(encoder.delta, 0_i32, "suppressed stale motion");
        assert_eq!(encoder.motion, None, "clear consumed trace");
    }
}
