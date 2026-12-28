//! Debounced onboard gestures and deterministic transaction precedence.
use core::fmt::Write as _;

use dashboard_config::{ButtonId, ControlAction, ControlMap, ControlPage, ScreenBindings};

use crate::input_model::{BUTTON_HOLD_MS, DEBOUNCE_MS};
use crate::input_trace::Observation;

/// Return bindings in dashboard/debug/log order for `page` of `map`.
///
/// The default Dashboard tap of Y advances to Debug in
/// [the navigation tests](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/control_gestures.rs).
pub(crate) const fn bindings(
    map: &ControlMap,
    page: ControlPage,
) -> &ScreenBindings {
    let [dashboard, debug, logs] = map.screens.each_ref();
    match page {
        ControlPage::Dashboard => dashboard,
        ControlPage::Debug => debug,
        ControlPage::Logs => logs,
    }
}

/// A bounded factual route from the actual current-page map, followed by the
/// immutable recovery gesture.
///
/// No route is invented for unreachable/raw maps.
/// Returns ASCII guidance for `requested` from `page` using `map`: prefer matching
/// onboard tap/hold, then encoder click; otherwise show the first actual transition.
/// Always includes fixed Y recovery. Output is at most 52 bytes. No mapping is executed.
///
/// # Examples
///
/// ```
/// use dashboard_config::{ControlMap, ControlPage};
/// use dashboard_core::controls::navigation_hint;
/// let hint = navigation_hint(
///     &ControlMap::default(),
///     ControlPage::Dashboard,
///     ControlPage::Debug,
/// );
/// assert_eq!(
///     hint.as_str(),
///     "Y tap:Debug | Y hold 2s:Dash/Full",
///     "reserved hold remains visible"
/// );
/// ```
#[must_use = "show only routes available from this page"]
#[inline]
pub fn navigation_hint(
    map: &ControlMap,
    page: ControlPage,
    requested: ControlPage,
) -> heapless::String<52> {
    /// Protected fallback shown even when the map has no navigation bindings.
    const RECOVERY: &str = "Y hold 2s:Dash/Full";
    let screen = bindings(map, page);
    let mut fallback = None;
    let mut selected = None;
    for hold in [false, true] {
        for (button, binding) in ButtonId::ALL.into_iter().zip(screen.buttons) {
            if hold && button == ButtonId::YGp15 {
                continue;
            }
            let action = if hold { binding.hold } else { binding.tap };
            if !action.allowed_on(page) {
                continue;
            }
            if let Some(destination) = action.destination(page).filter(|target| *target != page) {
                let route = (button.label(), if hold { "hold" } else { "tap" }, destination);
                if fallback.is_none() {
                    fallback = Some(route);
                }
                if selected.is_none() && destination == requested {
                    selected = Some(route);
                }
            }
        }
    }
    if screen.encoder_click.allowed_on(page)
        && let Some(destination) = screen.encoder_click.destination(page).filter(|target| *target != page)
    {
        let route = ("Enc", "tap", destination);
        if fallback.is_none() {
            fallback = Some(route);
        }
        if selected.is_none() && destination == requested {
            selected = Some(route);
        }
    }
    let mut text = heapless::String::<52>::new();
    // Finite labels: longest dynamic part plus separator is 16 ASCII bytes.
    // Fixed recovery has its own budget and can never be truncated by a label.
    if let Some((input, gesture, destination)) = selected.or(fallback) {
        let label = match destination {
            ControlPage::Dashboard => "Dash",
            ControlPage::Debug => "Debug",
            ControlPage::Logs => "Logs",
        };
        if write!(text.as_mut_view(), "{input} {gesture}:{label} | ").is_err() {
            text.clear();
        }
    }
    if text.push_str(RECOVERY).is_err() {
        return heapless::String::try_from(RECOVERY).unwrap_or_default();
    }
    text
}

/// One qualified onboard gesture, already resolved against the captured page's mapping.
///
/// # Examples
///
/// ```
/// use dashboard_config::{ButtonId, ControlAction};
/// use dashboard_core::controls::ControlEvent;
/// use dashboard_core::input_trace::Observation;
/// let tap = Observation::new(1_000, 52_000).map(|observation| {
///     ControlEvent {
///         button: ButtonId::BGp13,
///         action: ControlAction::ResetStatistics,
///         observation,
///     }
/// });
/// assert_eq!(
///     tap.map(|event| event.observation.events),
///     Some(1),
///     "one qualified tap"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ControlEvent {
    /// Physical A/B/X/Y identity; defines deterministic precedence.
    pub button: ButtonId,
    /// Finite mapped action, checked for compatibility by gesture and session owners.
    pub action: ControlAction,
    /// First press observation and gesture acceptance in microseconds, normally one event.
    pub observation: Observation,
}

/// At most one event per button, after recovery/navigation precedence and startup filtering.
///
/// # Examples
///
/// ```
/// use dashboard_config::ControlPage;
/// use dashboard_core::controls::ControlBatch;
/// let idle = ControlBatch::default();
/// assert_eq!(
///     idle.transition(ControlPage::Debug),
///     None,
///     "no startup navigation"
/// );
/// ```
#[derive(Default, Debug)]
pub struct ControlBatch {
    /// Qualified startup gesture, including a button mapped to None.
    pub startup_skip: bool,
    /// Surviving actions in A/B/X/Y order, bounded to four.
    pub actions: heapless::Vec<ControlEvent, 4>,
    /// Protected two-second Y hold, independent of user mappings.
    pub recovery: Option<Observation>,
    /// Events dropped for invalid mapping/time conversion or competing precedence.
    pub discarded: u32,
}
impl ControlBatch {
    /// The first surviving navigation that actually changes the captured page.
    /// Returns a destination different from `page`, or None; recovery on Dashboard
    /// still suppresses other actions but needs no page transition. Does not validate timestamps.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::ControlPage;
    /// use dashboard_core::controls::ControlBatch;
    /// use dashboard_core::input_trace::Observation;
    /// let recovery = ControlBatch {
    ///     recovery: Observation::new(10, 2_000_010),
    ///     ..ControlBatch::default()
    /// };
    /// assert_eq!(
    ///     recovery.transition(ControlPage::Logs),
    ///     Some(ControlPage::Dashboard),
    ///     "recovery exits Logs"
    /// );
    /// assert_eq!(
    ///     recovery.transition(ControlPage::Dashboard),
    ///     None,
    ///     "no self-transition"
    /// );
    /// ```
    #[must_use = "apply at most one page transition"]
    #[inline]
    pub fn transition(
        &self,
        page: ControlPage,
    ) -> Option<ControlPage> {
        if self.recovery.is_some() {
            return (page != ControlPage::Dashboard).then_some(ControlPage::Dashboard);
        }
        self.actions.iter().find_map(|event| {
            event
                .action
                .destination(page)
                .filter(|destination| *destination != page)
        })
    }
}

/// A key starts suppressed if already down. Stable release arms the next press.
/// One accepted hold consumes the gesture until that release.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
enum Gesture {
    /// Initial or cancelled contact awaiting a stable release.
    #[default]
    Suppressed,
    /// A hold or tap may still fire.
    Armed,
    /// A hold already fired for the current debounced press.
    Fired,
}

/// Physical tap versus hold, before resolving a mapping or recovery.
#[derive(Clone, Copy)]
enum Edge {
    /// Released after an armed press.
    Tap,
    /// Still pressed at its threshold.
    Hold,
}

/// Raw candidate, debounced level and original press timestamp of one key.
#[derive(Clone, Copy, Default, Debug)]
struct ButtonState {
    /// Pressed after 50 ms of stable samples.
    stable: bool,
    /// Latest raw pressed level.
    candidate: bool,
    /// Candidate onset in monotonic milliseconds.
    candidate_at: u64,
    /// Press onset in milliseconds before debounce.
    press_at: u64,
    /// Release and one-shot gate.
    gesture: Gesture,
}

impl ButtonState {
    /// Record a changed raw `level` at monotonic `now_ms`, retaining identical samples' origin.
    /// See [candidate bounce](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/control_gestures.rs).
    const fn observe(
        &mut self,
        level: bool,
        now_ms: u64,
    ) {
        if self.candidate != level {
            self.candidate = level;
            self.candidate_at = now_ms;
        }
    }

    /// Return one qualified edge after sampling `level` at monotonic `now_ms`.
    /// `hold_ms` is measured from the first press candidate, or absent for tap-only keys.
    /// A sampled release cannot trigger a delayed hold. A cancelled press candidate
    /// must still observe 50 ms of release before rearming.
    /// See [release and hold boundaries](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/control_gestures.rs).
    fn sample(
        &mut self,
        level: bool,
        now_ms: u64,
        hold_ms: Option<u64>,
    ) -> Option<Edge> {
        self.observe(level, now_ms);
        if now_ms.saturating_sub(self.candidate_at) >= DEBOUNCE_MS {
            if !level {
                let tapped = self.stable && self.gesture == Gesture::Armed;
                self.stable = false;
                self.gesture = Gesture::Armed;
                return tapped.then_some(Edge::Tap);
            }
            if !self.stable {
                self.stable = true;
                self.press_at = self.candidate_at;
            }
        }
        if level
            && self.stable
            && self.gesture == Gesture::Armed
            && hold_ms.is_some_and(|threshold| now_ms.saturating_sub(self.press_at) >= threshold)
        {
            self.gesture = Gesture::Fired;
            return Some(Edge::Hold);
        }
        None
    }
}

/// Four-key sampled gesture owner; screen changes preserve release debounce while cancelling old presses.
///
/// # Examples
///
/// ```
/// use dashboard_config::{ControlMap, ControlPage};
/// use dashboard_core::controls::ControlGestures;
/// let mut gestures = ControlGestures::new();
/// let map = ControlMap::default();
/// let page = ControlPage::Dashboard;
/// let boot = gestures.update(&map, page, [true; 4], 0);
/// assert!(boot.actions.is_empty(), "held keys do not execute at boot");
/// assert!(boot.recovery.is_none(), "Y also needs release");
/// ```
#[derive(Default, Debug)]
pub struct ControlGestures {
    /// Fixed A/B/X/Y state, with no dynamic input allocation.
    buttons: [ButtonState; 4],
    /// Screen associated with prior samples; None before initial synchronization.
    page: Option<ControlPage>,
    /// Last accepted sample time in monotonic milliseconds; reversal is ignored.
    last_ms: Option<u64>,
}
impl ControlGestures {
    /// Returns an unsynchronized owner that suppresses any key held on its first sample.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{ControlMap, ControlPage};
    /// use dashboard_core::controls::ControlGestures;
    /// let mut gestures = ControlGestures::new();
    /// let map = ControlMap::default();
    /// let page = ControlPage::Dashboard;
    /// let empty = gestures.update(&map, page, [false; 4], 500);
    /// assert_eq!(empty.discarded, 0, "sync is not a rejected gesture");
    /// ```
    #[must_use = "retain the owner between samples"]
    #[inline]
    pub fn new() -> Self { Self::default() }

    /// Maintenance requires a fresh release before any held button can act.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{ControlMap, ControlPage};
    /// use dashboard_core::controls::ControlGestures;
    /// let mut gestures = ControlGestures::new();
    /// let map = ControlMap::default();
    /// let page = ControlPage::Dashboard;
    /// let held = [false, false, false, true];
    /// let initial = gestures.update(&map, page, [false; 4], 0);
    /// assert!(initial.recovery.is_none(), "initial synchronization");
    /// let press = gestures.update(&map, page, held, 1);
    /// assert!(press.recovery.is_none(), "press alone cannot recover");
    /// gestures.reset();
    /// assert!(
    ///     gestures.update(&map, page, held, 2_001).recovery.is_none(),
    ///     "held across maintenance"
    /// );
    /// ```
    #[inline]
    pub fn reset(&mut self) { *self = Self::new(); }

    /// Retain debounce history while cancelling presses spanning startup exit.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{ControlMap, ControlPage};
    /// use dashboard_core::controls::ControlGestures;
    /// let mut gestures = ControlGestures::new();
    /// let map = ControlMap::default();
    /// let page = ControlPage::Dashboard;
    /// let held = [false, false, false, true];
    /// let initial = gestures.update(&map, page, [false; 4], 0);
    /// assert!(initial.recovery.is_none(), "initial synchronization");
    /// let press = gestures.update(&map, page, held, 1);
    /// assert!(press.recovery.is_none(), "press alone cannot recover");
    /// gestures.suppress_held();
    /// assert!(
    ///     gestures.update(&map, page, held, 2_001).recovery.is_none(),
    ///     "cancel startup contact"
    /// );
    /// ```
    #[inline]
    pub fn suppress_held(&mut self) {
        for state in &mut self.buttons {
            if state.stable || state.candidate {
                state.gesture = Gesture::Suppressed;
            }
        }
    }

    /// Samples A/B/X/Y `pressed` levels for `page` using `map` at monotonic `now_ms`.
    /// Returns `startup_skip` for a qualified ordinary gesture, even mapped None; fixed Y
    /// recovery survives and ordinary actions are omitted. Uses the same debounce/order guards as update.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{ControlMap, ControlPage};
    /// use dashboard_core::controls::ControlGestures;
    /// let mut gestures = ControlGestures::new();
    /// let map = ControlMap::default();
    /// let page = ControlPage::Dashboard;
    /// let key = [true, false, false, false];
    /// for (time, levels) in [(0, [false; 4]), (1, key), (51, key), (52, [false; 4])] {
    ///     assert!(
    ///         !gestures
    ///             .update_startup(&map, page, levels, time)
    ///             .startup_skip,
    ///         "no stable release yet"
    ///     );
    /// }
    /// let release = gestures.update_startup(&map, page, [false; 4], 102);
    /// assert!(release.startup_skip, "skip on stable release");
    /// assert!(
    ///     release.actions.is_empty(),
    ///     "skip does not toggle boost units"
    /// );
    /// ```
    #[inline]
    pub fn update_startup(
        &mut self,
        map: &ControlMap,
        page: ControlPage,
        pressed: [bool; 4],
        now_ms: u64,
    ) -> ControlBatch {
        self.update_context(map, page, pressed, now_ms, true)
    }

    /// Samples A/B/X/Y `pressed` levels for captured `page` using `map` at monotonic
    /// `now_ms`. Returns bounded events after 50 ms debounce, tap-on-release or one-shot
    /// configured hold (clamped to 400..=1500 ms); Y hold is fixed at 2000 ms. Holds require the
    /// current raw level still pressed. Reversal/initial-page synchronization produces no actions.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{ControlMap, ControlPage};
    /// use dashboard_core::controls::ControlGestures;
    /// let mut gestures = ControlGestures::new();
    /// let map = ControlMap::default();
    /// let page = ControlPage::Dashboard;
    /// let held = [false, false, false, true];
    /// let initial = gestures.update(&map, page, [false; 4], 0);
    /// assert!(initial.recovery.is_none(), "initial synchronization");
    /// let press = gestures.update(&map, page, held, 1);
    /// assert!(press.recovery.is_none(), "press alone cannot recover");
    /// assert!(
    ///     gestures.update(&map, page, held, 2_000).recovery.is_none(),
    ///     "one millisecond early"
    /// );
    /// assert!(
    ///     gestures.update(&map, page, held, 2_001).recovery.is_some(),
    ///     "exact threshold"
    /// );
    /// assert!(
    ///     gestures.update(&map, page, held, 4_001).recovery.is_none(),
    ///     "one shot"
    /// );
    /// ```
    #[inline]
    pub fn update(
        &mut self,
        map: &ControlMap,
        page: ControlPage,
        pressed: [bool; 4],
        now_ms: u64,
    ) -> ControlBatch {
        self.update_context(map, page, pressed, now_ms, false)
    }

    /// Resolves `pressed` A/B/X/Y samples under `map` and captured `page` at `now_ms`
    /// monotonic milliseconds; `startup` converts ordinary gestures to skip feedback.
    /// Returns recovery before navigation before other actions, with discarded counts.
    /// Page changes cancel spanning presses; failed microsecond conversion discards the
    /// gesture. No hold is synthesized on a sampled release, even after a long stall.
    /// See [the release-before-threshold case](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/control_gestures.rs).
    fn update_context(
        &mut self,
        map: &ControlMap,
        page: ControlPage,
        pressed: [bool; 4],
        now_ms: u64,
        startup: bool,
    ) -> ControlBatch {
        let mut batch = ControlBatch::default();
        if self.last_ms.is_some_and(|last| now_ms < last) {
            return batch;
        }
        self.last_ms = Some(now_ms);

        if self.page != Some(page) {
            self.synchronize(page, pressed, now_ms);
            return batch;
        }
        let screen = bindings(map, page);
        for (((button, state), level), binding) in ButtonId::ALL
            .into_iter()
            .zip(&mut self.buttons)
            .zip(pressed)
            .zip(screen.buttons)
        {
            let recovery = button == ButtonId::YGp15;
            let threshold = if recovery {
                Some(BUTTON_HOLD_MS)
            } else {
                (binding.hold != ControlAction::None).then_some(u64::from(map.hold_ms.clamp(400, 1500)))
            };
            let Some(edge) = state.sample(level, now_ms, threshold) else {
                continue;
            };
            let Some(observation) = state
                .press_at
                .checked_mul(1000)
                .zip(now_ms.checked_mul(1000))
                .and_then(|(observed, accepted)| Observation::new(observed, accepted))
            else {
                batch.discarded = batch.discarded.saturating_add(1);
                continue;
            };
            if recovery && matches!(edge, Edge::Hold) {
                batch.recovery = Some(observation);
            } else if startup {
                batch.startup_skip = true;
            } else {
                let action = match edge {
                    Edge::Tap => binding.tap,
                    Edge::Hold => binding.hold,
                };
                if !action.allowed_on(page)
                    || (action != ControlAction::None
                        && batch
                            .actions
                            .push(ControlEvent {
                                button,
                                action,
                                observation,
                            })
                            .is_err())
                {
                    batch.discarded = batch.discarded.saturating_add(1);
                }
            }
        }
        // Keep only the first real transition unless recovery takes priority.
        if batch.recovery.is_some() || batch.transition(page).is_some() {
            let mut retain_transition = batch.recovery.is_none();
            batch.actions.retain(|event| {
                if retain_transition && event.action.destination(page).is_some_and(|target| target != page) {
                    retain_transition = false;
                    true
                } else {
                    batch.discarded = batch.discarded.saturating_add(1);
                    false
                }
            });
            self.suppress_held();
        }
        batch
    }

    /// Align `pressed` A/B/X/Y levels with `page` at `now_ms`. Boot-held keys are
    /// suppressed. On navigation retain release debounce so a bouncing key cannot
    /// rearm on its new screen. See [page-change traces](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/control_gestures.rs).
    fn synchronize(
        &mut self,
        page: ControlPage,
        pressed: [bool; 4],
        now_ms: u64,
    ) {
        let bootstrap = self.page.is_none();
        self.page = Some(page);
        for (state, level) in self.buttons.iter_mut().zip(pressed) {
            if bootstrap {
                *state = ButtonState {
                    stable: level,
                    candidate: level,
                    candidate_at: now_ms,
                    gesture: if level { Gesture::Suppressed } else { Gesture::Armed },
                    ..ButtonState::default()
                };
            } else {
                if state.stable || state.candidate || level {
                    state.gesture = Gesture::Suppressed;
                }
                state.observe(level, now_ms);
                state.press_at = now_ms;
            }
        }
    }
}

/// Gesture arming must not be replayed from a copied button state.
impl !Copy for ControlGestures {}
