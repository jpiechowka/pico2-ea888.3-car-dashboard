//! Completed-scene warning evidence and configurable RGB duty, independent of
//! the display board's active-low GPIO wiring.
use core::fmt;

use dashboard_config::{LedPattern, LedPatternKind, LedSettings, ValidatedConfig};

use crate::acquisition::DashboardSnapshot;
use crate::display::pipeline::FrameToken;
use crate::instrument_panel::Overlay;
use crate::pages::Page;
use crate::view_state::{WarningPager, scoped_warnings};

/// Immutable identity of the warning page whose pixels completed transmission.
///
/// # Examples
///
/// ```
/// use dashboard_core::status_led::PresentedWarning;
/// let empty = PresentedWarning::default();
/// assert_eq!(empty.rules, 0, "no displayed rules");
/// assert_eq!(empty.run_id, 0, "no producer");
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PresentedWarning {
    /// Widget/rule mask whose warning text was included in the frame; zero means none.
    pub rules: u64,
    /// Producer event frontier captured with those pixels, not the latest live frontier.
    pub event_serial: u64,
    /// Warning producer run identity; zero means unavailable/unbound.
    pub run_id: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Immutable LED/acknowledgment metadata captured for one rendered scene.
/// Only matching transfer completion promotes it to the visible scene; completion is not scanout proof.
///
/// # Examples
///
/// ```
/// use dashboard_core::status_led::PresentedScene;
/// assert_eq!(
///     PresentedScene::default(),
///     PresentedScene::EMPTY,
///     "no submitted scene"
/// );
/// ```
pub struct PresentedScene {
    /// Overlay encoded in the frame, including any frozen warning blink phase.
    pub overlay: Option<Overlay>,
    /// Acknowledgment evidence for warning text present in the frame.
    pub warning: PresentedWarning,
    /// Screen whose background-warning policy applies.
    pub page: Page,
    /// Any scoped visible warning, including snoozed or latched episodes.
    pub eligible: bool,
    /// Any scoped warning needing unsnoozed attention; distinct from LED eligibility.
    pub attention: bool,
}
impl PresentedScene {
    /// Dashboard scene without overlay, acknowledgment evidence or warning eligibility.
    pub const EMPTY: Self = Self {
        overlay: None,
        warning: PresentedWarning {
            rules: 0,
            event_serial: 0,
            run_id: 0,
        },
        page: Page::Dashboard,
        eligible: false,
        attention: false,
    };

    /// Returns Dashboard compatibility metadata for `overlay`, without configured eligibility/evidence.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::dashboard::Overlay;
    /// use dashboard_core::status_led::PresentedScene;
    /// let state = PresentedScene::legacy(Some(Overlay::Reset));
    /// assert_eq!(state.overlay, Some(Overlay::Reset), "retain feedback");
    /// assert_eq!(state.warning.rules, 0, "no configured warning");
    /// ```
    #[must_use = "associate the overlay with its transfer"]
    #[inline]
    pub const fn legacy(overlay: Option<Overlay>) -> Self { Self { overlay, ..Self::EMPTY } }

    /// Startup may indicate current warnings but never presents their text.
    /// Returns a scene stripped of overlay/acknowledgment evidence; `warning_led`
    /// gates preservation of the input scene's eligibility and attention flags.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::status_led::PresentedScene;
    /// let scene = PresentedScene {
    ///     eligible: true,
    ///     ..PresentedScene::EMPTY
    /// };
    /// assert!(scene.startup(true).eligible, "LED may indicate attention");
    /// assert_eq!(
    ///     scene.startup(false),
    ///     PresentedScene::EMPTY,
    ///     "no acknowledgment during startup"
    /// );
    /// ```
    #[must_use = "use the filtered scene during startup"]
    #[inline]
    pub const fn startup(
        self,
        warning_led: bool,
    ) -> Self {
        Self {
            eligible: warning_led && self.eligible,
            attention: warning_led && self.attention,
            ..Self::EMPTY
        }
    }

    /// Returns metadata for validated `config`, coherent `snapshot`, screen `page`,
    /// stable view ID `view`, rendered `overlay` and freshness clock `now` in ms.
    /// Scope filters eligibility by view; only a configured Warnings overlay carries
    /// acknowledgment bits. Caller must match snapshot/config/overlay to the actual
    /// rendered frame; this function does not verify pixels or complete a transfer.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::acquisition::DashboardSnapshot;
    /// use dashboard_core::pages::Page;
    /// use dashboard_core::status_led::PresentedScene;
    /// let admission = validate(default_config());
    /// assert!(admission.is_ok(), "admit stock widgets");
    /// if let Ok(config) = admission {
    ///     let state = PresentedScene::capture(
    ///         &config,
    ///         &DashboardSnapshot::EMPTY,
    ///         Page::Debug,
    ///         1,
    ///         None,
    ///         100,
    ///     );
    ///     assert_eq!(state.page, Page::Debug, "retain screen policy");
    ///     assert_eq!(state.warning.rules, 0, "no rendered rules");
    /// }
    /// ```
    #[must_use = "submit this captured evidence with the same frame"]
    #[inline]
    pub fn capture(
        config: &ValidatedConfig,
        snapshot: &DashboardSnapshot,
        page: Page,
        view: u8,
        overlay: Option<Overlay>,
        now: u64,
    ) -> Self {
        let Some(scope) = scoped_warnings(config, snapshot, view, now) else {
            return Self::EMPTY;
        };
        Self::from_scope(snapshot, page, overlay, scope)
    }

    /// Return Dashboard warning and LED evidence for `config`, `snapshot`
    /// and `view` at `now` ms. Advance `pager` using the captured `blink` phase.
    ///
    /// Call only after giving startup and user feedback precedence.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::acquisition::DashboardSnapshot;
    /// use dashboard_core::status_led::PresentedScene;
    /// use dashboard_core::view_state::WarningPager;
    /// if let Ok(config) = validate(default_config()) {
    ///     let scene = PresentedScene::paged(
    ///         &config,
    ///         &DashboardSnapshot::EMPTY,
    ///         1,
    ///         0,
    ///         true,
    ///         &mut WarningPager::new(),
    ///     );
    ///     assert_eq!(scene, PresentedScene::EMPTY, "no visible warning");
    /// }
    /// ```
    #[inline]
    #[must_use = "draw the returned overlay and submit the same evidence"]
    pub fn paged(
        config: &ValidatedConfig,
        snapshot: &DashboardSnapshot,
        view: u8,
        now: u64,
        blink: bool,
        pager: &mut WarningPager,
    ) -> Self {
        let Some(scope) = scoped_warnings(config, snapshot, view, now) else {
            return Self::EMPTY;
        };
        let warning = pager.select_scoped(config, snapshot, view, now, blink, scope.1);
        let overlay = Overlay::configured_for_page(Page::Dashboard, None, warning);
        Self::from_scope(snapshot, Page::Dashboard, overlay, scope)
    }

    /// Return `page` and its actual `overlay` with visibility and attention from `scope`.
    /// Only Dashboard popup rules carry acknowledgment identity from `snapshot`.
    fn from_scope(
        snapshot: &DashboardSnapshot,
        page: Page,
        overlay: Option<Overlay>,
        scope: (bool, u64),
    ) -> Self {
        let mut state = Self {
            overlay,
            page,
            eligible: scope.0,
            attention: scope.1 != 0,
            ..Self::EMPTY
        };
        if page == Page::Dashboard
            && let Some(rules) = overlay.and_then(Overlay::warning_rules)
        {
            state.warning = PresentedWarning {
                rules,
                event_serial: snapshot.warning_event_serial(),
                run_id: snapshot.warning_run_id().unwrap_or(0),
            };
        }
        state
    }
}
impl From<Option<Overlay>> for PresentedScene {
    /// Returns legacy Dashboard metadata for `overlay` without acknowledgment evidence.
    #[inline]
    fn from(overlay: Option<Overlay>) -> Self { Self::legacy(overlay) }
}
impl Default for PresentedScene {
    /// Returns [`Self::EMPTY`].
    #[inline]
    fn default() -> Self { Self::EMPTY }
}

/// Track the one in-flight request separately from the completed scene while
/// rendering the other buffer. No shared GPIO owner or extra task is required.
///
/// # Examples
///
/// ```
/// use dashboard_core::display::pipeline::{BufferId, FrameToken};
/// use dashboard_core::status_led::PresentedLed;
/// let token = FrameToken {
///     buffer: BufferId::First,
///     sequence: 1,
/// };
/// let mut led = PresentedLed::new();
/// assert!(!led.complete(token), "no pending submission");
/// assert!(led.submit(token, None), "first frame");
/// assert!(led.complete(token), "matched transfer");
/// ```
#[derive(Default)]
pub struct PresentedLed {
    /// Sole submitted frame token and immutable metadata awaiting completion.
    pending: Option<(FrameToken, PresentedScene)>,
    /// Metadata of the last exactly matched completed transfer.
    visible: PresentedScene,
    /// Highest admitted sequence, retained even when a pending source is retired.
    last_submitted: u64,
}

impl PresentedLed {
    /// Returns empty completed metadata with no in-flight frame and sequence high-water zero.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::status_led::{PresentedLed, PresentedScene};
    /// let led = PresentedLed::new();
    /// assert_eq!(led.visible(), PresentedScene::EMPTY, "no transfer yet");
    /// ```
    #[must_use = "retain the transfer tracker"]
    #[inline]
    pub const fn new() -> Self {
        Self {
            pending: None,
            visible: PresentedScene::EMPTY,
            last_submitted: 0,
        }
    }

    /// Returns `true` after retaining `state` for `token` if idle and its sequence
    /// exceeds all prior submissions. Returns `false` without mutation otherwise;
    /// completed metadata remains unchanged until exact-token completion.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::pipeline::{BufferId, FrameToken};
    /// use dashboard_core::status_led::PresentedLed;
    /// let token = FrameToken {
    ///     buffer: BufferId::First,
    ///     sequence: 1,
    /// };
    /// let mut led = PresentedLed::new();
    /// assert!(led.submit(token, None), "new token");
    /// assert!(!led.submit(token, None), "already pending");
    /// ```
    #[inline]
    pub fn submit<Scene>(
        &mut self,
        token: FrameToken,
        state: Scene,
    ) -> bool
    where
        Scene: Into<PresentedScene>,
    {
        if !self.can_submit(token) {
            return false;
        }
        let scene = state.into();
        self.last_submitted = token.sequence;
        self.pending = Some((token, scene));
        true
    }

    /// A read-only transport gate lets browser rendering preserve its last
    /// submitted buffers when submission is already known to be impossible.
    /// Returns whether `token` has a strictly newer sequence and no frame is pending.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::pipeline::{BufferId, FrameToken};
    /// use dashboard_core::status_led::PresentedLed;
    /// let token = FrameToken {
    ///     buffer: BufferId::First,
    ///     sequence: 1,
    /// };
    /// let mut led = PresentedLed::new();
    /// assert!(led.can_submit(token), "idle");
    /// assert!(led.submit(token, None), "enqueue");
    /// assert!(!led.can_submit(token), "cannot replace a pending frame");
    /// ```
    #[must_use = "check capacity and sequence before submission"]
    #[inline]
    pub const fn can_submit(
        &self,
        token: FrameToken,
    ) -> bool {
        self.pending.is_none() && token.sequence > self.last_submitted
    }

    /// Returns `true` and promotes pending metadata only when `token` matches both
    /// buffer and sequence. Stale, duplicate or mismatched completions return `false`
    /// without mutation. Caller must have already established transport completion.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::pipeline::{BufferId, FrameToken};
    /// use dashboard_core::status_led::PresentedLed;
    /// let token = FrameToken {
    ///     buffer: BufferId::First,
    ///     sequence: 1,
    /// };
    /// let mut led = PresentedLed::new();
    /// assert!(led.submit(token, None), "enqueue");
    /// assert!(
    ///     !led.complete(FrameToken {
    ///         buffer: BufferId::Second,
    ///         ..token
    ///     }),
    ///     "wrong buffer"
    /// );
    /// assert!(led.complete(token), "correct owner");
    /// assert!(!led.complete(token), "no duplicate completion");
    /// ```
    #[inline]
    pub fn complete(
        &mut self,
        token: FrameToken,
    ) -> bool {
        if let Some((expected, overlay)) = self.pending
            && expected == token
        {
            self.visible = overlay;
            self.pending = None;
            true
        } else {
            false
        }
    }

    /// Returns whether `state` exactly matches completed metadata while no frame
    /// is pending. Performs no promotion; caller separately proves unchanged pixels.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::pipeline::{BufferId, FrameToken};
    /// use dashboard_core::status_led::PresentedLed;
    /// let token = FrameToken {
    ///     buffer: BufferId::First,
    ///     sequence: 1,
    /// };
    /// let mut led = PresentedLed::new();
    /// assert!(led.unchanged(None), "idle empty scene");
    /// assert!(led.submit(token, None), "accepted");
    /// assert!(!led.unchanged(None), "wait for completion");
    /// ```
    #[inline]
    pub fn unchanged<Scene>(
        &mut self,
        state: Scene,
    ) -> bool
    where
        Scene: Into<PresentedScene>,
    {
        if self.pending.is_some() {
            return false;
        }
        self.visible == state.into()
    }

    /// An explicit synthetic source replacement retires delivery, not visible metadata.
    /// Sequence high-water is preserved so the retired token cannot be resubmitted.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::pipeline::{BufferId, FrameToken};
    /// use dashboard_core::status_led::PresentedLed;
    /// let token = FrameToken {
    ///     buffer: BufferId::First,
    ///     sequence: 1,
    /// };
    /// let mut led = PresentedLed::new();
    /// assert!(led.submit(token, None), "accepted");
    /// led.retire_pending();
    /// assert!(!led.complete(token), "old source");
    /// assert!(!led.can_submit(token), "sequence remains consumed");
    /// ```
    #[inline]
    pub const fn retire_pending(&mut self) { self.pending = None; }

    /// Returns warning acknowledgment evidence from the last completed Dashboard scene
    /// while visible. Debug and Logs cannot acknowledge stale popup metadata.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::status_led::PresentedLed;
    /// assert_eq!(
    ///     PresentedLed::new().warning().rules,
    ///     0,
    ///     "nothing to acknowledge"
    /// );
    /// ```
    #[must_use = "use only completed evidence for commands"]
    #[inline]
    pub const fn warning(&self) -> PresentedWarning {
        match self.visible.page {
            Page::Dashboard => self.visible.warning,
            Page::Debug | Page::Logs => PresentedScene::EMPTY.warning,
        }
    }

    /// Returns complete metadata from the last matching transfer completion.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::status_led::{PresentedLed, PresentedScene};
    /// assert_eq!(
    ///     PresentedLed::new().visible(),
    ///     PresentedScene::EMPTY,
    ///     "boot state"
    /// );
    /// ```
    #[must_use = "drive the indicator with the committed scene"]
    #[inline]
    pub const fn visible(&self) -> PresentedScene { self.visible }

    /// Returns whether `state` matches completed metadata with no pending transfer.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::status_led::{PresentedLed, PresentedScene};
    /// let shown = PresentedLed::new();
    /// assert!(shown.equivalent(PresentedScene::EMPTY), "boot");
    /// let pending = PresentedScene {
    ///     attention: true,
    ///     ..PresentedScene::EMPTY
    /// };
    /// assert!(!shown.equivalent(pending), "metadata differs");
    /// ```
    #[must_use = "never skip a changed scene"]
    #[inline]
    pub fn equivalent(
        &self,
        state: PresentedScene,
    ) -> bool {
        self.pending.is_none() && self.visible == state
    }

    /// Returns the legacy default-policy red/green/off projection of completed
    /// overlay metadata; `backlight_on` gates default visible-warning indication.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::status_led::{PresentedLed, StatusLed};
    /// assert_eq!(
    ///     PresentedLed::new().output(false),
    ///     StatusLed::Green,
    ///     "normal when dark"
    /// );
    /// ```
    #[must_use = "apply the projected color"]
    #[inline]
    pub fn output(
        &self,
        backlight_on: bool,
    ) -> StatusLed {
        StatusLed::for_overlay(
            self.visible.overlay,
            backlight_on && self.visible.page == Page::Dashboard,
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Legacy single-color projection; configurable RGB output uses [`LedDuty`].
///
/// # Examples
///
/// ```
/// use dashboard_core::status_led::StatusLed;
/// assert_eq!(
///     StatusLed::for_overlay(None, true),
///     StatusLed::Green,
///     "no visible warning"
/// );
/// ```
pub enum StatusLed {
    /// No emitted light, including the off phase of a visible warning blink.
    Off,
    /// Normal policy indication; not vehicle-health certification.
    Green,
    /// On phase of an indicated warning.
    Red,
}

impl StatusLed {
    /// Returns default-policy color for completed overlay `visible` and actual
    /// `backlight_on`. Uses a fresh epoch at zero; configurable RGB animations
    /// require a persistent [`LedController`] instead.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::dashboard::Overlay;
    /// use dashboard_core::samples::SensorId;
    /// use dashboard_core::status_led::StatusLed;
    /// let warning = Some(Overlay::Critical(SensorId::Water, true));
    /// assert_eq!(
    ///     StatusLed::for_overlay(warning, true),
    ///     StatusLed::Red,
    ///     "visible"
    /// );
    /// assert_eq!(
    ///     StatusLed::for_overlay(warning, false),
    ///     StatusLed::Green,
    ///     "backlight gate"
    /// );
    /// ```
    #[must_use = "apply the default policy color"]
    #[inline]
    pub fn for_overlay(
        visible: Option<Overlay>,
        backlight_on: bool,
    ) -> Self {
        // Compatibility projection of the shared default policy. Runtime adapters
        // retain their own LedController and consume all three channels.
        let duty = LedController::new().update(
            &LedSettings::DEFAULT,
            PresentedScene::legacy(visible),
            backlight_on,
            0,
            false,
        );
        if duty.red != 0 {
            Self::Red
        } else if duty.green != 0 {
            Self::Green
        } else {
            Self::Off
        }
    }
}

/// Per-channel emitted light, before the board's active-low inversion.
///
/// # Examples
///
/// ```
/// use dashboard_core::status_led::LedDuty;
/// let off = LedDuty::default();
/// assert_eq!(
///     (off.red, off.green, off.blue),
///     (0, 0, 0),
///     "zero emitted light"
/// );
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LedDuty {
    /// Red emitted-light duty in `0..=10000`, before electrical polarity inversion.
    pub red: u16,
    /// Green emitted-light duty in `0..=10000`, before electrical polarity inversion.
    pub green: u16,
    /// Blue emitted-light duty in `0..=10000`, before electrical polarity inversion.
    pub blue: u16,
}

/// One animation epoch follows completed normal/warning selection, never repaint cadence.
///
/// # Examples
///
/// ```
/// use dashboard_core::status_led::{LedController, LedDuty};
/// assert_eq!(
///     LedController::new().duty(),
///     LedDuty::default(),
///     "off before first update"
/// );
/// ```
#[derive(Default, Debug)]
pub struct LedController {
    /// Millisecond start of the current normal/warning selection's animation.
    epoch: u64,
    /// Last accepted update clock; backward clocks cannot change output or selection.
    last_ms: u64,
    /// Most recently computed emitted-light duty.
    duty: LedDuty,
    /// Whether the warning pattern is selected after screen/backlight policy gates.
    warning: bool,
    /// Whether the first update established an epoch and monotonic clock guard.
    initialized: bool,
}
impl LedController {
    /// Returns an uninitialized controller with zero emitted light until its first update.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::status_led::LedController;
    /// assert_eq!(LedController::new().duty().green, 0, "policy has not run");
    /// ```
    #[must_use = "retain the animation epoch"]
    #[inline]
    pub const fn new() -> Self {
        Self {
            epoch: 0,
            last_ms: 0,
            duty: LedDuty {
                red: 0,
                green: 0,
                blue: 0,
            },
            warning: false,
            initialized: false,
        }
    }

    /// Returns the last computed duty without advancing animation time.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::LedSettings;
    /// use dashboard_core::status_led::{LedController, PresentedScene};
    /// let mut led = LedController::new();
    /// let result = led.update(&LedSettings::DEFAULT, PresentedScene::EMPTY, true, 0, false);
    /// assert_eq!(led.duty(), result, "read the last result");
    /// ```
    #[must_use = "apply the computed channel intensities"]
    #[inline]
    pub const fn duty(&self) -> LedDuty { self.duty }

    /// Returns and stores emitted-light duty using `settings`, completed `scene`,
    /// actual `backlight_on`, monotonic `now_ms` and `reduced_motion`.
    /// Backward time returns the previous duty without mutation. Normal/warning
    /// selection changes restart the epoch; repaint or settings changes alone do not.
    /// Snoozed eligibility still selects warning policy. A committed overlay phase
    /// controls synchronized warning blink only on the lit Dashboard. Debug and Logs
    /// ignore any stray popup phase and use eligible background timing. Reduced motion makes breathing
    /// solid but preserves explicit blinking. Invalid raw periods/duties/brightness
    /// clamp to `200..=10000` ms, `10..=90` percent and at most 100 percent respectively.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::LedSettings;
    /// use dashboard_core::status_led::{LedController, PresentedScene};
    /// let mut led = LedController::new();
    /// let settings = LedSettings::DEFAULT;
    /// let warning = PresentedScene {
    ///     eligible: true,
    ///     ..PresentedScene::EMPTY
    /// };
    /// let duty = led.update(&settings, warning, true, 5, false);
    /// assert_eq!(duty.red, 10_000, "blink starts on");
    /// assert_eq!(
    ///     led.update(&settings, PresentedScene::EMPTY, true, 4, false),
    ///     duty,
    ///     "ignore clock reversal"
    /// );
    /// ```
    #[inline]
    pub fn update(
        &mut self,
        settings: &LedSettings,
        scene: PresentedScene,
        backlight_on: bool,
        now_ms: u64,
        reduced_motion: bool,
    ) -> LedDuty {
        if self.initialized && now_ms < self.last_ms {
            return self.duty;
        }
        // A diagnostic page can select a background warning, but has no
        // Dashboard popup to drive its blink or supply missing eligibility.
        let phase = match scene.page {
            Page::Dashboard => scene.overlay.and_then(Overlay::warning_phase),
            Page::Debug | Page::Logs => None,
        };
        let permitted = match scene.page {
            Page::Dashboard => scene.overlay.is_none() || phase.is_some() || settings.during_feedback,
            Page::Debug => settings.on_debug.enabled(),
            Page::Logs => settings.on_logs.enabled(),
        };
        let warning = (scene.eligible || phase.is_some()) && permitted && (backlight_on || settings.backlight_off);
        if !self.initialized || warning != self.warning {
            self.epoch = now_ms;
        }
        self.initialized = true;
        self.warning = warning;
        self.last_ms = now_ms;
        let pattern = if warning { settings.warning } else { settings.normal };

        let phase_override = if warning && settings.sync_warning_blink && backlight_on {
            phase
        } else {
            None
        };
        let amplitude = intensity(
            pattern,
            now_ms.saturating_sub(self.epoch),
            phase_override,
            reduced_motion,
        );
        let color = pattern.color.0;
        let channel = |value: u16, maximum: u32| {
            // 63 x 100 x 10,000 + 3150 fits u32. A full-brightness channel
            // never exceeds 10,000 before conversion to PWM compare ticks.
            let denominator = maximum.strict_mul(100);
            let scaled = u32::from(value)
                .strict_mul(u32::from(pattern.brightness_percent.min(100)))
                .strict_mul(amplitude)
                .strict_add(denominator.strict_div(2))
                .strict_div(denominator);
            u16::try_from(scaled).unwrap_or(0)
        };
        self.duty = LedDuty {
            red: channel((color >> 11) & 31, 31),
            green: channel((color >> 5) & 63, 63),
            blue: channel(color & 31, 31),
        };
        self.duty
    }
}

/// Return the 0..=10,000 duty of `pattern` after `elapsed_ms` from selection.
///
/// A visible warning's completed `phase` overrides only a blink. When `reduced`
/// is set, breathing becomes solid. See [policy and extreme-period tests](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/status_led.rs).
fn intensity(
    pattern: LedPattern,
    elapsed_ms: u64,
    phase: Option<bool>,
    reduced: bool,
) -> u32 {
    // All raw u16 periods are accepted. Clamping precedes both remainder and division.
    let period = u64::from(pattern.period_ms.clamp(200, 10_000));
    match pattern.kind {
        LedPatternKind::Off => 0,
        LedPatternKind::Solid => 10_000,
        LedPatternKind::Breathe if reduced => 10_000,
        LedPatternKind::Blink => {
            let on = phase.unwrap_or_else(|| {
                let elapsed = elapsed_ms.strict_rem(period);
                elapsed.strict_mul(100) < period.strict_mul(u64::from(pattern.on_percent.clamp(10, 90)))
            });
            if on { 10_000 } else { 0 }
        }
        LedPatternKind::Breathe => {
            // Triangular phase, then x*x*(3-2*x) in units of 1/10000.
            // Triangle <= period, x <= 10000 and the numerator <= 3,000,050,000,000.
            let elapsed = elapsed_ms.strict_rem(period);
            let triangle = elapsed.min(period.strict_sub(elapsed)).strict_mul(2);
            let level = triangle
                .strict_mul(10_000)
                .strict_add(period.strict_div(2))
                .strict_div(period);
            let curve = level
                .strict_mul(level)
                .strict_mul(30_000_u64.strict_sub(level.strict_mul(2)));
            u32::try_from(curve.strict_add(50_000_000).strict_div(100_000_000)).unwrap_or(0)
        }
    }
}

impl fmt::Debug for PresentedLed {
    /// Report presentation progress without mutating pending frame ownership.
    ///
    /// # Errors
    ///
    /// Returns any error writing this summary to `f`.
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("PresentedLed")
            .field("pending_is_some", &self.pending.is_some())
            .field("last_submitted", &self.last_submitted)
            .finish_non_exhaustive()
    }
}

/// One owner commits each output epoch and pattern phase.
impl !Copy for LedController {}
