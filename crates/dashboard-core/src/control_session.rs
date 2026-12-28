//! Single render-owner control state; adapters own hardware and reset acknowledgment.
use dashboard_config::{ButtonId, ControlAction, ControlMap, RotationAction, ValidatedConfig};
use embassy_sync::blocking_mutex::raw::RawMutex;

use crate::backlight::Backlight;
use crate::controls::{ControlBatch, bindings};
use crate::input_model::{EncoderBatch, MAX_DELTA, MAX_PRESSES};
use crate::input_trace::Observation;
use crate::instrument_panel::Overlay;
use crate::logging::LogStore;
use crate::pages::Page;
use crate::popup::Popup;
use crate::redraw::FpsMode;
use crate::view_state::{PopupText, ViewSelection};
use crate::warning_state::WarningFeedback;

/// Navigation changes observed during one control transaction.
///
/// # Examples
///
/// ```
/// use dashboard_core::control_session::NavigationChanges;
/// let initial = NavigationChanges::default();
/// assert!(!initial.page && !initial.view, "no navigation yet");
/// ```
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct NavigationChanges {
    /// Effective page differs from transaction entry. Self-navigation has no effect.
    pub page: bool,
    /// The selected named view changed.
    pub view: bool,
}

/// Changes to user display preferences, independent of navigation.
///
/// # Examples
///
/// ```
/// use dashboard_core::control_session::PreferenceChanges;
/// let initial = PreferenceChanges::default();
/// assert!(!initial.units && !initial.fps, "no dirty preferences");
/// ```
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct PreferenceChanges {
    /// Physical bar/PSI preference changed. Fixed per-widget units stay fixed.
    pub units: bool,
    /// The FPS text mode advanced.
    pub fps: bool,
}

/// Bounded effects for hardware/producer adapters after one shared control transaction.
///
/// # Examples
///
/// ```
/// use dashboard_core::control_session::ControlEffects;
/// let idle = ControlEffects::default();
/// assert!(!idle.reset_requested, "idle cannot reset statistics");
/// assert_eq!(idle.observations, None, "no software latency claim");
/// ```
#[derive(Copy, Clone, Default, Debug)]
pub struct ControlEffects {
    /// Page and view transitions. A single input batch can affect both.
    pub navigation: NavigationChanges,
    /// Preferences changed in the batch, even when navigation also occurred.
    pub preferences: PreferenceChanges,
    /// Protected recovery applied Dashboard/Full, even when page was already Dashboard.
    pub recovered: bool,
    /// Adapter must request producer statistics reset; popup awaits acknowledgment.
    pub reset_requested: bool,
    /// Adapter must submit acknowledgment for the last completed warning presentation.
    pub acknowledge_requested: bool,
    /// Coalesced immediately applied input observations, excluding deferred statistics reset.
    pub observations: Option<Observation>,
    /// Reset-trigger observations retained for eventual producer acknowledgment/presentation.
    pub reset_observation: Option<Observation>,
    /// Saturating count of invalid, no-effect or precedence-discarded events.
    pub ignored: u32,
}

/// Return the event count, treating a malformed present `observation` as one discard.
/// See [missing encoder metadata](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/control_session.rs).
fn count(observation: Option<Observation>) -> u32 { observation.map_or(0, |event| event.events.max(1)) }

/// Return true for a nonempty ordered `event` through the end of the `now_ms` bucket.
/// Sub-millisecond input and render clocks differ in precision. See
/// [current bucket recovery](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/control_session.rs).
const fn timely(
    event: Observation,
    now_ms: u64,
) -> bool {
    event.events != 0 && event.observed_us <= event.accepted_us && event.accepted_us.strict_div(1000) <= now_ms
}

/// Return the union of `prior` and a validated `event`, or None on event count overflow.
/// Sources are independent, unlike the ordered publisher in [`Observation::merge`].
/// See [reverse-order aggregation](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/control_session.rs).
fn aggregate(
    prior: Option<Observation>,
    event: Observation,
) -> Option<Observation> {
    let Some(old) = prior else { return Some(event) };
    Some(Observation {
        observed_us: old.observed_us.min(event.observed_us),
        accepted_us: old.accepted_us.max(event.accepted_us),
        events: old.events.checked_add(event.events)?,
    })
}

/// Render-owner controls shared by firmware and simulator; adapters own reset/ack correlation and I/O.
///
/// # Examples
///
/// ```
/// use dashboard_config::{default_config, validate};
/// use dashboard_core::control_session::ControlSession;
/// use dashboard_core::render::FpsMode;
/// let admission = validate(default_config());
/// assert!(admission.is_ok(), "admit stock controls");
/// if let Ok(config) = admission {
///     let session = ControlSession::new(&config, FpsMode::Off, true);
///     assert_eq!(
///         session.view_id(),
///         config.config().boot_view,
///         "boot selection"
///     );
/// }
/// ```
#[derive(Debug)]
pub struct ControlSession {
    /// Current Dashboard/Debug/Logs page.
    page: Page,
    /// Named view retained across screen changes and recovery.
    views: ViewSelection,
    /// Requested/applied brightness and presentation-gated shutdown state.
    backlight: Backlight,
    /// Current optional frame-rate overlay mode.
    fps: FpsMode,
    /// Physical unit toggle: true PSI, false bar for `FollowBoost` displays.
    boost_psi: bool,
    /// Latest button feedback with precedence over dashboard warning overlays.
    popup: Option<Popup>,
    /// Frozen log sequence anchor, or None for live/newest view.
    log_anchor: Option<u64>,
    /// Last admitted control/feedback time in monotonic milliseconds.
    last_ms: u64,
    /// Reset requested but adapter acknowledgment not yet accepted; independent of current page.
    reset_pending: bool,
}
impl ControlSession {
    /// Returns Dashboard at `config`'s boot view and Full brightness, initial `fps`
    /// mode and physical `boost_psi` toggle. Caller must keep the supplied configuration
    /// compatible with the retained view identity in subsequent operations.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::control_session::ControlSession;
    /// use dashboard_core::render::FpsMode;
    /// let admission = validate(default_config());
    /// assert!(admission.is_ok(), "admit stock controls");
    /// if let Ok(config) = admission {
    ///     let session = ControlSession::new(&config, FpsMode::Off, true);
    ///     assert_eq!(
    ///         session.backlight().compare(),
    ///         10_000,
    ///         "start at full brightness"
    ///     );
    /// }
    /// ```
    #[must_use = "retain the session for later observations"]
    #[inline]
    pub const fn new(
        config: &ValidatedConfig,
        fps: FpsMode,
        boost_psi: bool,
    ) -> Self {
        Self {
            page: Page::Dashboard,
            views: ViewSelection::new(config),
            backlight: Backlight::new(),
            fps,
            boost_psi,
            popup: None,
            log_anchor: None,
            last_ms: 0,
            reset_pending: false,
        }
    }

    /// Returns the active screen.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::control_session::ControlSession;
    /// use dashboard_core::pages::Page;
    /// use dashboard_core::render::FpsMode;
    /// let admission = validate(default_config());
    /// assert!(admission.is_ok(), "admit stock controls");
    /// if let Ok(config) = admission {
    ///     let session = ControlSession::new(&config, FpsMode::Off, true);
    ///     assert_eq!(session.page(), Page::Dashboard, "initial page");
    /// }
    /// ```
    #[must_use = "select the active screen"]
    #[inline]
    pub const fn page(&self) -> Page { self.page }

    /// Returns retained named-view selection, independent of active screen.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::control_session::ControlSession;
    /// use dashboard_core::render::FpsMode;
    /// let admission = validate(default_config());
    /// assert!(admission.is_ok(), "admit stock controls");
    /// if let Ok(config) = admission {
    ///     let session = ControlSession::new(&config, FpsMode::Off, true);
    ///     assert_eq!(
    ///         session.view_selection().id(),
    ///         session.view_id(),
    ///         "same selected view"
    ///     );
    /// }
    /// ```
    #[must_use = "keep the retained view across screens"]
    #[inline]
    pub const fn view_selection(&self) -> &ViewSelection { &self.views }

    /// Returns the retained configuration view identifier, not a positional index.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::control_session::ControlSession;
    /// use dashboard_core::render::FpsMode;
    /// let admission = validate(default_config());
    /// assert!(admission.is_ok(), "admit stock controls");
    /// if let Ok(config) = admission {
    ///     let session = ControlSession::new(&config, FpsMode::Off, true);
    ///     assert_eq!(session.view_id(), 1, "stock Overview ID");
    /// }
    /// ```
    #[must_use = "match this identifier to the validated configuration"]
    #[inline]
    pub const fn view_id(&self) -> u8 { self.views.id() }

    /// Returns brightness policy, including pending feedback/clear-frame shutdown gates.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::backlight::Brightness;
    /// use dashboard_core::control_session::ControlSession;
    /// use dashboard_core::render::FpsMode;
    /// let admission = validate(default_config());
    /// assert!(admission.is_ok(), "admit stock controls");
    /// if let Ok(config) = admission {
    ///     let session = ControlSession::new(&config, FpsMode::Off, true);
    ///     assert_eq!(
    ///         session.backlight().brightness(),
    ///         Brightness::Full,
    ///         "boot preset"
    ///     );
    /// }
    /// ```
    #[must_use = "inspect the current display policy"]
    #[inline]
    pub const fn backlight(&self) -> &Backlight { &self.backlight }

    /// Returns exclusive policy access for adapter presentation acknowledgments and recovery.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::control_session::ControlSession;
    /// use dashboard_core::pages::Page;
    /// use dashboard_core::render::FpsMode;
    /// let admission = validate(default_config());
    /// assert!(admission.is_ok(), "admit stock controls");
    /// if let Ok(config) = admission {
    ///     let mut session = ControlSession::new(&config, FpsMode::Off, true);
    ///     let input = session.backlight_mut().encoder(Page::Dashboard, 0, 1, 10);
    ///     assert!(input.press_applied, "accepted click");
    ///     assert_eq!(session.backlight().compare(), 5_000, "dim until recovery");
    ///     session.backlight_mut().wake_full();
    ///     assert_eq!(session.backlight().compare(), 10_000, "wake");
    /// }
    /// ```
    #[inline]
    pub const fn backlight_mut(&mut self) -> &mut Backlight { &mut self.backlight }

    /// Returns current FPS text mode.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::control_session::ControlSession;
    /// use dashboard_core::render::FpsMode;
    /// let admission = validate(default_config());
    /// assert!(admission.is_ok(), "admit stock controls");
    /// if let Ok(config) = admission {
    ///     let session = ControlSession::new(&config, FpsMode::Off, true);
    ///     assert!(!session.fps().is_visible(), "start with FPS disabled");
    /// }
    /// ```
    #[must_use = "choose the matching frame-rate text"]
    #[inline]
    pub const fn fps(&self) -> FpsMode { self.fps }

    /// Returns true for the physical PSI preference, false for bar.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::control_session::ControlSession;
    /// use dashboard_core::render::FpsMode;
    /// let admission = validate(default_config());
    /// assert!(admission.is_ok(), "admit stock controls");
    /// if let Ok(config) = admission {
    ///     let session = ControlSession::new(&config, FpsMode::Off, true);
    ///     assert!(session.boost_psi(), "physical PSI preference");
    /// }
    /// ```
    #[must_use = "apply to widgets following the physical setting"]
    #[inline]
    pub const fn boost_psi(&self) -> bool { self.boost_psi }

    /// Returns current feedback without checking expiry or proving it was presented.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::control_session::ControlSession;
    /// use dashboard_core::render::FpsMode;
    /// let admission = validate(default_config());
    /// assert!(admission.is_ok(), "admit stock controls");
    /// if let Ok(config) = admission {
    ///     let session = ControlSession::new(&config, FpsMode::Off, true);
    ///     assert_eq!(session.popup(), None, "no feedback until input");
    /// }
    /// ```
    #[must_use = "include feedback in the presented frame"]
    #[inline]
    pub const fn popup(&self) -> Option<Popup> { self.popup }

    /// Returns frozen log sequence anchor, or None for live/newest log view.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::control_session::ControlSession;
    /// use dashboard_core::render::FpsMode;
    /// let admission = validate(default_config());
    /// assert!(admission.is_ok(), "admit stock controls");
    /// if let Ok(config) = admission {
    ///     let session = ControlSession::new(&config, FpsMode::Off, true);
    ///     assert_eq!(session.log_anchor(), None, "start at live logs");
    /// }
    /// ```
    #[must_use = "scroll relative to the retained sequence"]
    #[inline]
    pub const fn log_anchor(&self) -> Option<u64> { self.log_anchor }

    /// Replace feedback with `popup`, cancelling pending shutdown before showing the new overlay.
    /// See [pending Off interruption](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/control_session.rs).
    const fn feedback(
        &mut self,
        popup: Popup,
    ) {
        self.backlight.interrupt_feedback();
        self.popup = Some(popup);
    }

    /// Changes to `page`, cancelling shutdown feedback and returning logs to live;
    /// retains named view, unit/FPS choices and outstanding producer reset.
    /// See [view round trip](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/control_session.rs).
    const fn navigate(
        &mut self,
        page: Page,
    ) {
        self.backlight.interrupt_feedback();
        self.popup = None;
        self.log_anchor = None;
        self.page = page;
    }

    /// Expires feedback at monotonic `now_ms`, delegating brightness presentation
    /// gates. Reversed time is ignored; pending/busy warning-command feedback persists
    /// until replaced by its producer result rather than timing out.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::control_session::ControlSession;
    /// use dashboard_core::render::FpsMode;
    /// use dashboard_core::warning_state::WarningFeedback;
    /// let admission = validate(default_config());
    /// assert!(admission.is_ok(), "admit stock controls");
    /// if let Ok(config) = admission {
    ///     let mut session = ControlSession::new(&config, FpsMode::Off, true);
    ///     session.warning_feedback(WarningFeedback::Busy, 1);
    ///     session.expire_feedback(5_000);
    ///     assert!(session.popup().is_some(), "producer still busy");
    ///     session.warning_feedback(WarningFeedback::Accepted, 5_001);
    ///     session.expire_feedback(8_001);
    ///     assert_eq!(session.popup(), None, "result expired");
    /// }
    /// ```
    #[inline]
    pub fn expire_feedback(
        &mut self,
        now_ms: u64,
    ) {
        if now_ms < self.last_ms {
            return;
        }
        self.last_ms = now_ms;
        if matches!(
            self.popup,
            Some(Popup::Warnings(_, WarningFeedback::Pending | WarningFeedback::Busy))
        ) {
            return;
        }
        if let Some(popup) = self.popup
            && self.backlight.expire_popup(popup, now_ms)
        {
            self.popup = None;
        }
    }

    /// Accepts adapter-qualified reset acknowledgment at monotonic `now_ms`. Clears
    /// pending state and shows Reset only on Dashboard; no pending request or reversed
    /// time is ignored. Adapter must correlate generation before calling this method.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::control_session::ControlSession;
    /// use dashboard_core::render::FpsMode;
    /// let admission = validate(default_config());
    /// assert!(admission.is_ok(), "admit stock controls");
    /// if let Ok(config) = admission {
    ///     let mut session = ControlSession::new(&config, FpsMode::Off, true);
    ///     session.statistics_acknowledged(10);
    ///     assert_eq!(
    ///         session.popup(),
    ///         None,
    ///         "unsolicited receipt cannot confirm reset"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn statistics_acknowledged(
        &mut self,
        now_ms: u64,
    ) {
        if now_ms < self.last_ms || !self.reset_pending {
            return;
        }
        self.last_ms = now_ms;
        self.reset_pending = false;
        if self.page == Page::Dashboard {
            self.feedback(Popup::Reset(now_ms));
        }
    }

    /// Publishes `feedback` at monotonic `now` milliseconds only on Dashboard;
    /// reversed time is ignored. Accepted timestamps advance even on other screens.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::control_session::ControlSession;
    /// use dashboard_core::popup::Popup;
    /// use dashboard_core::render::FpsMode;
    /// use dashboard_core::warning_state::WarningFeedback;
    /// let admission = validate(default_config());
    /// assert!(admission.is_ok(), "admit stock controls");
    /// if let Ok(config) = admission {
    ///     let mut session = ControlSession::new(&config, FpsMode::Off, true);
    ///     session.warning_feedback(WarningFeedback::Pending, 5);
    ///     session.warning_feedback(WarningFeedback::Rejected, 4);
    ///     assert_eq!(
    ///         session.popup(),
    ///         Some(Popup::Warnings(5, WarningFeedback::Pending)),
    ///         "reject reversed time"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn warning_feedback(
        &mut self,
        feedback: WarningFeedback,
        now: u64,
    ) {
        if now < self.last_ms {
            return;
        }
        self.last_ms = now;
        if self.page == Page::Dashboard {
            self.feedback(Popup::Warnings(now, feedback));
        }
    }

    /// Resolve current feedback against `config`. Missing feedback, an absent
    /// selected view or a label outside [`PopupText`]'s bounds returns None.
    /// The caller handles expiration and warning priority.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::control_session::ControlSession;
    /// use dashboard_core::render::FpsMode;
    /// use dashboard_core::warning_state::WarningFeedback;
    /// use dashboard_core::dashboard::Overlay;
    /// let admission = validate(default_config());
    /// assert!(admission.is_ok(), "admit stock controls");
    /// if let Ok(config) = admission {
    ///     let mut session = ControlSession::new(&config, FpsMode::Off, true);
    ///     assert_eq!(session.overlay(&config), None, "no button feedback");
    ///     session.warning_feedback(WarningFeedback::Rejected, 15);
    ///     assert!(matches!(session.overlay(&config), Some(Overlay::View(label)) if label.as_str() == "ACK REJECTED"), "preserve failure reason");
    /// }
    /// ```
    #[must_use = "draw only feedback available for this configuration"]
    #[inline]
    pub fn overlay(
        &self,
        config: &ValidatedConfig,
    ) -> Option<Overlay> {
        Some(match self.popup? {
            Popup::Reset(_) => Overlay::Reset,
            Popup::Warnings(_, feedback) => Overlay::View(PopupText::new(feedback.label())?),
            Popup::Fps(_) => Overlay::Fps(self.fps),
            Popup::BoostUnit(_) => Overlay::BoostUnit(self.boost_psi),
            Popup::Brightness(_, brightness) => Overlay::Brightness(brightness),
            Popup::View(_) => {
                let view = config.config().views.iter().find(|view| view.id == self.view_id())?;
                Overlay::View(PopupText::new(&view.name)?)
            }
        })
    }

    /// Applies compatible `action` using `config` and bounded `logs` at `now`
    /// milliseconds, updating `effects`. Returns true for an applied effect, false for
    /// incompatible/no-op actions. The caller handles page navigation separately.
    /// Reset and acknowledgment set intents, as exercised by
    /// [the action matrix](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/control_session.rs).
    fn action<Mutex>(
        &mut self,
        config: &ValidatedConfig,
        action: ControlAction,
        logs: &LogStore<Mutex>,
        now: u64,
        effects: &mut ControlEffects,
    ) -> bool
    where
        Mutex: RawMutex,
    {
        if !action.allowed_on(self.page) {
            return false;
        }
        match action {
            ControlAction::AcknowledgeWarnings => effects.acknowledge_requested = true,
            ControlAction::NextView | ControlAction::PreviousView => {
                if !self.views.rotate(
                    config,
                    self.page,
                    if action == ControlAction::NextView { 1 } else { -1 },
                ) {
                    return false;
                }
                effects.navigation.view = true;
                self.feedback(Popup::View(now));
            }
            ControlAction::ToggleBoostUnits => {
                self.boost_psi = !self.boost_psi;
                effects.preferences.units = true;
                self.feedback(Popup::BoostUnit(now));
            }
            ControlAction::CycleFps => {
                self.fps = self.fps.next();
                effects.preferences.fps = true;
                self.feedback(Popup::Fps(now));
            }
            ControlAction::ResetStatistics => {
                self.reset_pending = true;
                effects.reset_requested = true;
            }
            ControlAction::CycleBrightness => return self.brightness(Page::Dashboard, 0, 1, now),
            ControlAction::ToggleBacklight => return self.brightness(Page::Debug, 0, 1, now),
            ControlAction::BrightnessUp => return self.brightness(Page::Debug, 1, 0, now),
            ControlAction::BrightnessDown => return self.brightness(Page::Debug, -1, 0, now),
            ControlAction::ScrollOlder | ControlAction::ScrollNewer => {
                let old = self.log_anchor;
                if !logs.scroll(
                    &mut self.log_anchor,
                    if action == ControlAction::ScrollOlder { -1 } else { 1 },
                ) || self.log_anchor == old
                {
                    return false;
                }
            }
            ControlAction::LogsLive => {
                if self.log_anchor.take().is_none() {
                    return false;
                }
            }

            // All real navigation has already been resolved against the entry screen.
            ControlAction::NextScreen
            | ControlAction::PreviousScreen
            | ControlAction::Dashboard
            | ControlAction::Debug
            | ControlAction::Logs
            | ControlAction::None => return false,
        }
        true
    }

    /// Apply `delta` detents and `presses` at `now` ms for `page`. Publish a popup only
    /// when the backlight accepted a change and return whether it did so.
    /// See [saturated clicks](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/control_session.rs).
    fn brightness(
        &mut self,
        page: Page,
        delta: i32,
        presses: u8,
        now: u64,
    ) -> bool {
        let effect = self.backlight.encoder(page, delta, presses, now);
        if effect.motion_applied || effect.press_applied {
            self.popup = effect.popup;
            true
        } else {
            false
        }
    }

    /// Consume `event` for `action` at the current admitted millisecond using `config` and `logs`.
    /// Check count capacity before mutating state. Keep deferred reset evidence separate in `result`.
    /// See [overflow and reversal](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/control_session.rs).
    fn dispatch<Mutex>(
        &mut self,
        config: &ValidatedConfig,
        logs: &LogStore<Mutex>,
        action: ControlAction,
        event: Observation,
        result: &mut ControlEffects,
    ) where
        Mutex: RawMutex,
    {
        let reset = action == ControlAction::ResetStatistics;
        let prior = if reset {
            result.reset_observation
        } else {
            result.observations
        };
        if timely(event, self.last_ms)
            && let Some(candidate) = aggregate(prior, event)
            && self.action(config, action, logs, self.last_ms, result)
        {
            if reset {
                result.reset_observation = Some(candidate);
            } else {
                result.observations = Some(candidate);
            }
        } else {
            result.ignored = result.ignored.saturating_add(event.events.max(1));
        }
    }

    /// Apply `rotation` to admitted `delta` detents on the captured screen using
    /// `config` and `logs`. Return false for a disabled or unchanged target.
    /// Record view feedback in `result`. See [view and brightness ordering](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/control_session.rs).
    fn rotate<Mutex>(
        &mut self,
        config: &ValidatedConfig,
        logs: &LogStore<Mutex>,
        rotation: RotationAction,
        delta: i32,
        result: &mut ControlEffects,
    ) -> bool
    where
        Mutex: RawMutex,
    {
        match rotation {
            RotationAction::Views => {
                let moved = self.views.rotate(config, self.page, delta);
                if moved {
                    result.navigation.view = true;
                    self.feedback(Popup::View(self.last_ms));
                }
                moved
            }
            RotationAction::Brightness => self.brightness(Page::Debug, delta, 0, self.last_ms),
            RotationAction::Logs => {
                let old = self.log_anchor;
                logs.scroll(&mut self.log_anchor, delta) && old != self.log_anchor
            }
            RotationAction::None => false,
        }
    }

    /// Resolve `buttons` and `encoder` under `map` on the entry page at `now_ms`.
    ///
    /// `config` supplies view order and `logs` provides bounded scrolling.
    /// Return adapter intents and counts. Recovery precedes A/B/X/Y navigation
    /// then encoder navigation. Other actions execute A/B/X/Y, motion, clicks.
    /// A reversed or overflowing millisecond clock rejects the entire batch.
    /// Acceptance within the current millisecond is valid. Reset effects await acknowledgment.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{ControlMap, default_config, validate};
    /// use dashboard_core::control_session::ControlSession;
    /// use dashboard_core::controls::ControlBatch;
    /// use dashboard_core::input_model::EncoderBatch;
    /// use dashboard_core::input_trace::Observation;
    /// use dashboard_core::logging::LogStore;
    /// use dashboard_core::render::FpsMode;
    /// use embassy_sync::blocking_mutex::raw::NoopRawMutex;
    /// let admission = validate(default_config());
    /// assert!(admission.is_ok(), "admit stock controls");
    /// if let Ok(config) = admission {
    ///     let mut session = ControlSession::new(&config, FpsMode::Off, true);
    ///
    ///     let clicks = EncoderBatch {
    ///         presses: 1,
    ///         button: Observation::new(0, 1_500),
    ///         ..EncoderBatch::default()
    ///     };
    ///     let logs = LogStore::<NoopRawMutex>::new();
    ///     let map = ControlMap::default();
    ///     let early = session.apply(&config, &map, ControlBatch::default(), clicks, &logs, 0);
    ///     assert_eq!(early.ignored, 1, "future click");
    ///     let accepted = session.apply(&config, &map, ControlBatch::default(), clicks, &logs, 1);
    ///     assert_eq!(accepted.observations, clicks.button, "current millisecond");
    ///     assert_eq!(session.backlight().compare(), 5_000, "one accepted click");
    /// }
    /// ```
    #[inline]
    pub fn apply<Mutex>(
        &mut self,
        config: &ValidatedConfig,
        map: &ControlMap,
        buttons: ControlBatch,
        encoder: EncoderBatch,
        logs: &LogStore<Mutex>,
        now_ms: u64,
    ) -> ControlEffects
    where
        Mutex: RawMutex,
    {
        let mut result = ControlEffects {
            ignored: buttons.discarded,
            ..ControlEffects::default()
        };
        let motion_count = count(encoder.motion).max(u32::from(encoder.delta != 0_i32));
        let click_count = count(encoder.button).max(u32::from(encoder.presses));
        let encoder_count = motion_count.saturating_add(click_count);
        let actions = buttons.actions;
        let action_count = actions
            .iter()
            .fold(0_u32, |sum, event| sum.saturating_add(event.observation.events.max(1)));
        let button_count = action_count.saturating_add(count(buttons.recovery));
        if now_ms < self.last_ms || now_ms.checked_mul(1000).is_none() {
            result.ignored = result
                .ignored
                .saturating_add(button_count)
                .saturating_add(encoder_count);
            return result;
        }
        self.last_ms = now_ms;
        if let Some(recovery) = buttons.recovery.filter(|event| timely(*event, now_ms)) {
            result.navigation.page = self.page != Page::Dashboard;
            self.navigate(Page::Dashboard);
            self.backlight.wake_full();
            result.recovered = true;
            result.observations = Some(recovery);
            result.ignored = result
                .ignored
                .saturating_add(action_count)
                .saturating_add(encoder_count);
            return result;
        }
        let page = self.page;
        let screen = bindings(map, page);
        // Stable ordering also covers hand-built batches and duplicate keys.
        let ordered = ButtonId::ALL.into_iter().flat_map(|button| {
            actions
                .iter()
                .enumerate()
                .filter(move |&(_, event)| event.button == button)
        });
        if let Some((selected, destination, observed)) = ordered.clone().find_map(|(index, event)| {
            let target = event.action.destination(page)?;
            (target != page && timely(event.observation, now_ms)).then_some((index, target, event.observation))
        }) {
            self.navigate(destination);
            result.navigation.page = true;
            result.observations = Some(observed);
            // Adding the rejected counts individually avoids subtracting from a saturated total.
            result.ignored = actions.iter().enumerate().filter(|&(index, _)| index != selected).fold(
                result
                    .ignored
                    .saturating_add(count(buttons.recovery))
                    .saturating_add(encoder_count),
                |sum, (_, event)| sum.saturating_add(event.observation.events.max(1)),
            );
            return result;
        }
        let click = screen.encoder_click;
        let click_event = encoder.button.filter(|event| {
            (1..=MAX_PRESSES).contains(&encoder.presses)
                && timely(*event, now_ms)
                && event.events == u32::from(encoder.presses)
                && click.allowed_on(page)
        });
        if let Some(event) = click_event
            && let Some(target) = click.destination(page).filter(|target| *target != page)
        {
            self.navigate(target);
            result.navigation.page = true;
            result.observations = Some(Observation { events: 1, ..event });
            result.ignored = result
                .ignored
                .saturating_add(button_count)
                .saturating_add(motion_count)
                .saturating_add(click_count.saturating_sub(1));
            return result;
        }
        result.ignored = result.ignored.saturating_add(count(buttons.recovery));
        for (_, event) in ordered {
            self.dispatch(config, logs, event.action, event.observation, &mut result);
        }
        let rotation = screen.encoder_rotation;
        if encoder.delta != 0_i32
            && (-MAX_DELTA..=MAX_DELTA).contains(&encoder.delta)
            && rotation.allowed_on(page)
            && let Some(motion) = encoder.motion.filter(|event| timely(*event, now_ms))
            && let Some(candidate) = aggregate(result.observations, motion)
            && self.rotate(config, logs, rotation, encoder.delta, &mut result)
        {
            result.observations = Some(candidate);
        } else {
            result.ignored = result.ignored.saturating_add(motion_count);
        }
        if let Some(event) = click_event {
            for _ in 0..encoder.presses {
                self.dispatch(config, logs, click, Observation { events: 1, ..event }, &mut result);
            }
        } else {
            result.ignored = result.ignored.saturating_add(click_count);
        }
        result
    }
}
