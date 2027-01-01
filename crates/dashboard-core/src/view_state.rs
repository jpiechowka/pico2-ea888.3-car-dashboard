//! Core-0 view selection and wall-clock warning pages. No transport ownership.
use core::str;

use dashboard_config::{
    IgnitionWarningPresentation,
    MAX_WARNING_MESSAGE_BYTES,
    MAX_WIDGETS,
    Priority,
    ValidatedConfig,
    WarningMode,
    WarningScope,
    Widget,
};

use crate::acquisition::DashboardSnapshot;
use crate::alarms::{RuleIndex, Status};
use crate::backlight::{Backlight, EncoderEffect};
use crate::pages::Page;
use crate::popup::Popup;
use crate::warning_state::WarningEligibility;

/// Evaluate `samples` under `config` at `now` ms for `view`. Return scoped
/// visibility (including snoozed warnings) and global attention bits.
///
/// Reject indices outside the shared capacity without publishing partial evidence.
pub(crate) fn scoped_warnings(
    config: &ValidatedConfig,
    samples: &DashboardSnapshot,
    view: u8,
    now: u64,
) -> Option<(bool, u64)> {
    let mut visible = false;
    let mut attention = 0_u64;
    for (slot, widget) in config.config().widgets.iter().enumerate() {
        if config.config().warnings.scope == WarningScope::CurrentView && widget.view != view {
            continue;
        }
        let index = RuleIndex::new(slot)?;
        let event = samples.warning_eligibility(index, now);
        visible |= event.visible();
        if event.attention() {
            attention |= 1_u64 << index.index();
        }
    }
    Some((visible, attention))
}

/// At most twenty printable ASCII bytes for bounded view/warning feedback.
///
/// # Examples
///
/// ```
/// use dashboard_core::view_state::PopupText;
/// assert_eq!(
///     PopupText::new(""),
///     Some(PopupText::EMPTY),
///     "empty text is valid"
/// );
/// assert_eq!(PopupText::new("A\nB"), None, "control byte");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PopupText {
    /// Zero-filled backing storage; only the len prefix is displayed.
    bytes: [u8; MAX_WARNING_MESSAGE_BYTES],
    /// Initialized printable prefix length in 0..=20 bytes.
    len: u8,
}
impl PopupText {
    /// Empty printable text with all backing bytes zero.
    pub const EMPTY: Self = Self {
        bytes: [0; MAX_WARNING_MESSAGE_BYTES],
        len: 0,
    };

    /// Returns copied `text` when at most 20 bytes and every byte is printable ASCII
    /// 32..=126, including empty input; otherwise None without truncation/replacement.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::view_state::PopupText;
    /// assert!(
    ///     PopupText::new("01234567890123456789").is_some(),
    ///     "all 20 bytes fit"
    /// );
    /// assert_eq!(
    ///     PopupText::new("012345678901234567890"),
    ///     None,
    ///     "no truncation"
    /// );
    /// ```
    #[must_use = "reject labels outside the screen budget"]
    #[inline]
    pub fn new(text: &str) -> Option<Self> {
        if text.len() > MAX_WARNING_MESSAGE_BYTES || !text.bytes().all(|byte| (32..=126).contains(&byte)) {
            return None;
        }
        let mut result = Self::EMPTY;
        result.bytes.get_mut(..text.len())?.copy_from_slice(text.as_bytes());
        result.len = u8::try_from(text.len()).ok()?;
        Some(result)
    }

    /// Returns the initialized printable prefix; private construction guarantees valid UTF-8 and bounds.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::view_state::PopupText;
    /// let name = PopupText::new("Track");
    /// assert_eq!(
    ///     name.as_ref().map(PopupText::as_str),
    ///     Some("Track"),
    ///     "no padding"
    /// );
    /// ```
    #[must_use = "render the initialized prefix"]
    #[inline]
    pub fn as_str(&self) -> &str {
        self.bytes
            .get(..usize::from(self.len))
            .and_then(|prefix| str::from_utf8(prefix).ok())
            .unwrap_or("--")
    }
}

/// Named-view identity retained when leaving Dashboard; configuration defines ordering.
///
/// # Examples
///
/// ```
/// use dashboard_config::{default_config, validate};
/// use dashboard_core::view_state::ViewSelection;
/// let admission = validate(default_config());
/// assert!(admission.is_ok(), "admit stock views");
/// if let Ok(config) = admission {
///     assert_eq!(ViewSelection::new(&config).id(), 1, "stock view ID");
/// }
/// ```
#[derive(Debug, Clone, Copy)]
pub struct ViewSelection {
    /// Configured view ID, not its position in the view list.
    id: u8,
}
impl ViewSelection {
    /// Returns `config`'s validated boot view selection.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::view_state::ViewSelection;
    /// let admission = validate(default_config());
    /// assert!(admission.is_ok(), "admit stock views");
    /// if let Ok(config) = admission {
    ///     let start = ViewSelection::new(&config);
    ///     assert_eq!(start.id(), config.config().boot_view, "configured start");
    /// }
    /// ```
    #[must_use = "retain the view across screen changes"]
    #[inline]
    pub const fn new(config: &ValidatedConfig) -> Self {
        Self {
            id: config.config().boot_view,
        }
    }

    /// Returns the retained configured view identifier.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::view_state::ViewSelection;
    /// let admission = validate(default_config());
    /// assert!(admission.is_ok(), "admit stock views");
    /// if let Ok(config) = admission {
    ///     let selected = ViewSelection::new(&config);
    ///     assert!(
    ///         config
    ///             .config()
    ///             .views
    ///             .iter()
    ///             .any(|entry| entry.id == selected.id()),
    ///         "configured ID"
    ///     );
    /// }
    /// ```
    #[must_use = "use the ID instead of the vector position"]
    #[inline]
    pub const fn id(&self) -> u8 { self.id }

    /// Rotates by signed `delta` through `config` view order only on Dashboard `page`.
    /// Returns whether the ID changed; other pages, absent current ID and full-cycle
    /// movement return false. Widened modulo arithmetic handles every i32 delta.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::pages::Page;
    /// use dashboard_core::view_state::ViewSelection;
    /// let admission = validate(default_config());
    /// assert!(admission.is_ok(), "admit stock views");
    /// if let Ok(config) = admission {
    ///     let mut views = ViewSelection::new(&config);
    ///     assert!(
    ///         !views.rotate(&config, Page::Dashboard, i32::MIN),
    ///         "one view wraps to itself"
    ///     );
    ///     assert!(
    ///         !views.rotate(&config, Page::Debug, 1),
    ///         "no rotation on Debug"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn rotate(
        &mut self,
        config: &ValidatedConfig,
        page: Page,
        delta: i32,
    ) -> bool {
        if page != Page::Dashboard {
            return false;
        }
        let views = &config.config().views;
        let Some(index) = views.iter().position(|view| view.id == self.id) else {
            return false;
        };

        // View counts fit u8. Widen before adding the signed displacement so
        // both extreme i32 values wrap in the configured order.
        let next = i64::try_from(index)
            .ok()
            .and_then(|start| start.checked_add(i64::from(delta)))
            .and_then(|offset| offset.checked_rem_euclid(i64::try_from(views.len()).ok()?))
            .and_then(|position| views.get(usize::try_from(position).ok()?));
        let Some(view) = next else {
            return false;
        };
        let changed = self.id != view.id;
        self.id = view.id;
        changed
    }

    /// Motion interrupts only a previous shutdown; clicks then win feedback.
    /// A dark-screen rotation changes the selected view without waking it.
    /// `config` supplies view order, `backlight` receives shutdown/click effects,
    /// `delta` is signed rotation, `presses` the bounded click batch and `now`
    /// monotonic milliseconds. Returns click-priority feedback and `motion_applied` only
    /// if changed motion was visible before clicks; a later wake cannot retroactively expose it.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::backlight::Backlight;
    /// use dashboard_core::view_state::ViewSelection;
    /// let admission = validate(default_config());
    /// assert!(admission.is_ok(), "admit stock views");
    /// if let Ok(config) = admission {
    ///     let mut views = ViewSelection::new(&config);
    ///     let mut light = Backlight::new();
    ///     let effect = views.encoder(&config, &mut light, 1, 1, 10);
    ///     assert!(effect.press_applied, "click changes brightness");
    ///     assert!(!effect.motion_applied, "only one view");
    ///     assert_eq!(light.compare(), 5_000, "dim");
    /// }
    /// ```
    #[inline]
    pub fn encoder(
        &mut self,
        config: &ValidatedConfig,
        backlight: &mut Backlight,
        delta: i32,
        presses: u8,
        now: u64,
    ) -> EncoderEffect {
        let changed = self.rotate(config, Page::Dashboard, delta);
        if changed {
            backlight.interrupt_feedback();
        }
        let motion_visible = changed && backlight.compare() != 0;
        let mut effect = backlight.encoder(Page::Dashboard, 0, presses, now);
        effect.motion_applied = motion_visible;
        if effect.popup.is_none() && changed {
            effect.popup = Some(Popup::View(now));
        }
        effect
    }
}

/// Resolved warning page with exact rule identity, palette and status labels.
///
/// The pager owns space for three rows. The renderer can retain one row for
/// a single message, including a shared message for multiple cylinders.
///
/// # Examples
///
/// ```
/// use dashboard_core::view_state::{PopupText, WarningPage};
///
/// let sample = WarningPage::palette_sample(dashboard_config::WarningColors::default(), true);
/// assert_eq!(
///     sample.lines().first().map(PopupText::as_str),
///     Some("COLOUR PREVIEW"),
///     "only the palette sample"
/// );
/// assert_eq!(sample.rules(), 0, "no rule ownership");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WarningPage<const ROWS: usize = 3> {
    /// Up to three bounded warning messages; unused trailing rows are empty.
    lines: [PopupText; ROWS],
    /// Initialized row count in `1..=ROWS` for selected and sample pages.
    count: u8,
    /// One-based visible page number in the current eligible set.
    number: u8,
    /// Total ordinary pages plus dedicated grouped cylinder pages.
    total: u8,
    /// Caller-resolved blink phase, independent of rendered frame count.
    blink: bool,
    /// Per-rule palette for `CycleOne` and cylinder pages, shared `ListThree` palette otherwise.
    colors: dashboard_config::WarningColors,
    /// Widget-index rule mask for acknowledgment; duplicate messages retain distinct bits.
    rules: u64,
    /// Status label identity for each rendered row; included in retained equality keys.
    statuses: [WarningLabel; ROWS],
    /// Dedicated cylinder-page membership; zero selects ordinary stored rows.
    cylinders: u8,
}
impl WarningPage {
    /// Explicit preview sample; no alarm identity and never an acquisition result.
    /// Returns a single COLOUR PREVIEW row using `colors` and caller `blink` phase,
    /// with rule mask zero so it cannot acknowledge a live alarm.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::view_state::WarningPage;
    ///
    /// let page = WarningPage::palette_sample(dashboard_config::WarningColors::default(), false);
    /// assert_eq!(page.rules(), 0, "no live evidence");
    /// assert!(!page.blink(), "caller selected the dark phase");
    /// ```
    #[must_use = "the sample does not affect the live alarm engine"]
    #[inline]
    pub fn palette_sample(
        colors: dashboard_config::WarningColors,
        blink: bool,
    ) -> Self {
        Self {
            lines: [
                PopupText::new("COLOUR PREVIEW").unwrap_or(PopupText::EMPTY),
                PopupText::EMPTY,
                PopupText::EMPTY,
            ],
            count: 1,
            number: 1,
            total: 1,
            blink,
            colors,
            rules: 0,
            statuses: [WarningLabel::None; 3],
            cylinders: 0,
        }
    }

    /// Retain the single initialized message and all page evidence. Multi-row
    /// lists return `None` so their caller keeps the original page intact.
    pub(crate) const fn single(&self) -> Option<WarningPage<1>> {
        if self.count != 1 {
            return None;
        }
        Some(WarningPage {
            lines: [self.lines[0]],
            count: self.count,
            number: self.number,
            total: self.total,
            blink: self.blink,
            colors: self.colors,
            rules: self.rules,
            statuses: [self.statuses[0]],
            cylinders: self.cylinders,
        })
    }
}

impl<const ROWS: usize> WarningPage<ROWS> {
    /// Returns the one-based page number among currently eligible warnings.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::view_state::WarningPage;
    /// let colors = dashboard_config::WarningColors::default();
    /// let page = WarningPage::palette_sample(colors, false);
    /// assert_eq!(page.number(), 1, "preview starts on page one");
    /// ```
    #[must_use = "Show the selected page beside the total."]
    #[inline]
    pub const fn number(&self) -> u8 { self.number }

    /// Returns the total number of ordinary pages and dedicated cylinder pages.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::view_state::WarningPage;
    /// let colors = dashboard_config::WarningColors::default();
    /// let page = WarningPage::palette_sample(colors, false);
    /// assert_eq!(page.total(), 1, "the preview has one page");
    /// ```
    #[must_use = "Use the total from this selection."]
    #[inline]
    pub const fn total(&self) -> u8 { self.total }

    /// Returns the supplied blink phase. False exchanges the foreground and background colors.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::view_state::WarningPage;
    /// let colors = dashboard_config::WarningColors::default();
    /// let page = WarningPage::palette_sample(colors, false);
    /// assert!(!page.blink(), "the caller requested swapped colors");
    /// ```
    #[must_use = "Match the warning colors to the selected phase."]
    #[inline]
    pub const fn blink(&self) -> bool { self.blink }

    /// Returns the rule or list palette before the blink phase swaps its colors.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::view_state::WarningPage;
    /// let colors = dashboard_config::WarningColors::default();
    /// let page = WarningPage::palette_sample(colors, false);
    /// assert_eq!(page.colors(), colors, "keep the supplied preview palette");
    /// ```
    #[must_use = "Use the palette selected for this warning."]
    #[inline]
    pub const fn colors(&self) -> dashboard_config::WarningColors { self.colors }

    /// Returns the widget-index mask for acknowledgment. A fresh palette sample has no rule bits.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::view_state::WarningPage;
    /// let colors = dashboard_config::WarningColors::default();
    /// let page = WarningPage::palette_sample(colors, false);
    /// assert_eq!(page.rules(), 0, "no live evidence in a palette sample");
    /// ```
    #[must_use = "Associate the mask with its completed warning frame."]
    #[inline]
    pub const fn rules(&self) -> u64 { self.rules }

    /// Return this page's mutable palette. The blink phase, rules and source configuration remain intact.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{Color, WarningColors};
    /// use dashboard_core::view_state::WarningPage;
    /// let mut page = WarningPage::palette_sample(WarningColors::default(), true);
    /// let original = page;
    /// page.colors_mut().background = Color(0x07E0);
    /// assert_eq!(page.colors().background, Color(0x07E0), "green background");
    /// assert_ne!(page, original, "the retained page includes the palette");
    /// ```
    #[inline]
    pub const fn colors_mut(&mut self) -> &mut dashboard_config::WarningColors { &mut self.colors }

    /// Sets the widget-index mask to `rules` for a synthetic overlay. Every bit is retained, including zero.
    /// This does not publish an alarm or acknowledge a frame. Live callers should retain the pager's mask.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::view_state::WarningPage;
    /// let mut sample = WarningPage::palette_sample(dashboard_config::WarningColors::default(), false);
    /// sample.set_rules(1_u64 << 63);
    /// assert_eq!(sample.rules(), 1_u64 << 63, "retain the highest widget bit");
    /// sample.set_rules(0);
    /// assert_eq!(sample.rules(), 0, "remove all synthetic evidence");
    /// ```
    #[inline]
    pub const fn set_rules(
        &mut self,
        rules: u64,
    ) {
        self.rules = rules;
    }

    /// Return the fixed ASCII status for zero-based `row`. Unused rows have
    /// empty labels, as do indices outside the fixed storage. Iterate over
    /// [`Self::lines`] to select initialized rows.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::view_state::WarningPage;
    ///
    /// let page = WarningPage::palette_sample(dashboard_config::WarningColors::default(), false);
    /// assert_eq!(page.status(0), "", "no live status");
    /// assert_eq!(page.status(usize::MAX), "", "unavailable row");
    /// ```
    #[must_use = "the status belongs beside its own warning message"]
    #[inline]
    pub const fn status(
        &self,
        row: usize,
    ) -> &'static str {
        match self.statuses.split_at_checked(row) {
            Some((_, &[status, ..])) if row < usize::from(self.count) => status.text(),
            _ => "",
        }
    }

    /// Returns stored warning-message rows, at most three. A dedicated cylinder
    /// page stores one shared message and uses [`Self::cylinder_mask`] to generate its lines.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::view_state::{PopupText, WarningPage};
    ///
    /// let page = WarningPage::palette_sample(dashboard_config::WarningColors::default(), false);
    /// assert_eq!(page.lines().len(), 1, "one initialized message");
    /// assert_eq!(
    ///     page.lines().first().map(PopupText::as_str),
    ///     Some("COLOUR PREVIEW"),
    ///     "only the palette sample"
    /// );
    /// ```
    #[must_use = "each stored row has its own status label"]
    #[inline]
    pub fn lines(&self) -> &[PopupText] { self.lines.get(..usize::from(self.count)).unwrap_or_default() }

    /// Returns low-four cylinder bits for a dedicated group page, or zero for
    /// ordinary pages. Group pages store the shared message exactly once in [`Self::lines`].
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::view_state::WarningPage;
    ///
    /// let page = WarningPage::palette_sample(dashboard_config::WarningColors::default(), false);
    /// assert_eq!(page.cylinder_mask(), 0, "no cylinder evidence");
    /// ```
    #[must_use = "the mask controls whether to expand the shared warning into cylinder lines"]
    #[inline]
    pub const fn cylinder_mask(&self) -> u8 { self.cylinders }
}

/// Compact label identity, preserving latch/ack/staleness distinctions in render keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
enum WarningLabel {
    /// No status, used only by preview/unused rows.
    None,
    /// Qualified active warning without acknowledgment/latch label.
    Active,
    /// Active episode acknowledged by the producer.
    Acknowledged,
    /// Visible latched episode awaiting its configured clear/ack conditions.
    Latched,
    /// Latched warning whose source is unavailable.
    Stale,
    /// Latched trigger cleared but acknowledgment still required.
    Cleared,
}
impl WarningLabel {
    /// Returns the fixed ASCII label for this state; None returns empty text.
    const fn text(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Active => "ACTIVE",
            Self::Acknowledged => "ACTIVE / ACKNOWLEDGED",
            Self::Latched => "LATCHED",
            Self::Stale => "LATCHED / DATA STALE",
            Self::Cleared => "CLEARED / ACK",
        }
    }

    /// Returns label for eligible `event`, prioritizing unavailable latch, cleared latch,
    /// acknowledgment, latch, then active. Caller filters non-attention states first.
    /// See [label transitions](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/view_navigation.rs).
    const fn of(event: WarningEligibility) -> Self {
        if event.latched && matches!(event.status, Status::Unavailable) {
            Self::Stale
        } else if event.latched && event.cleared {
            Self::Cleared
        } else if event.acknowledged {
            Self::Acknowledged
        } else if event.latched {
            Self::Latched
        } else {
            Self::Active
        }
    }
}

/// Time-driven warning cursor with bounded catch-up and activation interruption.
///
/// # Examples
///
/// ```
/// use dashboard_config::{default_config, validate};
/// use dashboard_core::acquisition::DashboardSnapshot;
/// use dashboard_core::view_state::WarningPager;
/// let mut pager = WarningPager::new();
/// pager.pause(5);
/// let empty = DashboardSnapshot::EMPTY;
/// let admission = validate(default_config());
/// assert!(admission.is_ok(), "stock configuration");
/// if let Ok(config) = admission {
///     assert_eq!(
///         pager.select(&config, &empty, 1, 5, true),
///         None,
///         "no warnings before data"
///     );
/// }
/// ```
#[derive(Default, Debug)]
pub struct WarningPager {
    /// Retained first rule index of rotation page, absent after pause/empty set.
    cursor: Option<u8>,
    /// Last requested view ID; changing view restarts at the highest-priority eligible rule.
    view: u8,
    /// Current page interval origin in monotonic milliseconds.
    anchor: u64,
    /// Monotonic high-water mark, retained across pause.
    last_ms: u64,
    /// Last observed warning activation serial; change interrupts without resetting rotation time.
    event_serial: u64,
    /// Acquisition warning-owner identity; replacement restarts paging.
    run_id: Option<u64>,
    /// New activation temporarily shows the first eligible page over the retained rotation cursor.
    interrupted: bool,
}
impl WarningPager {
    /// Returns empty pager state with time zero and no acquisition run identity.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::acquisition::DashboardSnapshot;
    /// use dashboard_core::view_state::WarningPager;
    /// let admission = validate(default_config());
    /// assert!(admission.is_ok(), "admit stock views");
    /// if let Ok(config) = admission {
    ///     let samples = DashboardSnapshot::EMPTY;
    ///     let mut pager = WarningPager::new();
    ///     assert_eq!(
    ///         pager.select(&config, &samples, 1, 0, true),
    ///         None,
    ///         "empty at boot"
    ///     );
    /// }
    /// ```
    #[must_use = "retain the cursor across frame submissions"]
    #[inline]
    pub const fn new() -> Self {
        Self {
            cursor: None,
            view: 0,
            anchor: 0,
            last_ms: 0,
            event_serial: 0,
            run_id: None,
            interrupted: false,
        }
    }

    /// Feedback or leaving Dashboard restarts with the first current warning.
    /// Preserve the monotonic high-water mark even while obscured.
    /// `now` is monotonic milliseconds; older values cannot lower the retained clock.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::acquisition::DashboardSnapshot;
    /// use dashboard_core::view_state::WarningPager;
    /// let admission = validate(default_config());
    /// assert!(admission.is_ok(), "admit stock views");
    /// if let Ok(config) = admission {
    ///     let samples = DashboardSnapshot::EMPTY;
    ///     let mut pager = WarningPager::new();
    ///     pager.pause(50);
    ///     assert_eq!(
    ///         pager.select(&config, &samples, 1, 49, true),
    ///         None,
    ///         "backwards time"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn pause(
        &mut self,
        now: u64,
    ) {
        self.cursor = None;
        self.interrupted = false;
        self.anchor = now.max(self.last_ms);
        self.last_ms = self.anchor;
    }

    /// Appearance reconstructs a synthetic owner for each render. The caller
    /// resets this pager for configuration/source changes; no warning identity
    /// from this path may be submitted for acknowledgment.
    /// `config` supplies appearance rules, `samples` synthetic evidence, `view` the
    /// selected ID, `now` monotonic milliseconds and `blink` visual phase. Returns the
    /// selected page or None as in [`Self::select`], treating reconstructed sample owners as continuous.
    /// A regressed clock cannot replace the retained owner identity.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::acquisition::DashboardSnapshot;
    /// use dashboard_core::view_state::WarningPager;
    /// let admission = validate(default_config());
    /// assert!(admission.is_ok(), "admit stock views");
    /// if let Ok(config) = admission {
    ///     let samples = DashboardSnapshot::EMPTY;
    ///     let mut pager = WarningPager::new();
    ///     assert_eq!(
    ///         pager.select_appearance(&config, &samples, 1, 5, false),
    ///         None,
    ///         "empty preview"
    ///     );
    /// }
    /// ```
    #[inline]
    #[cfg(feature = "alloc")]
    pub fn select_appearance(
        &mut self,
        config: &ValidatedConfig,
        samples: &DashboardSnapshot,
        view: u8,
        now: u64,
        blink: bool,
    ) -> Option<WarningPage> {
        if now < self.last_ms {
            return None;
        }
        self.run_id = samples.warning_run_id();
        self.select(config, samples, view, now, blink)
    }

    /// Returns up to three eligible warnings from `samples` under `config` for
    /// selected `view`, monotonic `now` milliseconds and caller `blink` phase, or None
    /// for reversed time, unknown view or no attention. Order is priority, configured
    /// view, then widget order. New runs/views restart; new activations interrupt with
    /// the first eligible page without resetting the rotation deadline. Catch-up skips
    /// whole cycles arithmetically; a removed cursor uses its next surviving successor.
    /// `CylinderLines` groups always own a dedicated page, including in `ListThree`.
    /// Ordinary mixed pages still hold up to three messages and preserve rule indices.
    /// Caller resets this owner when replacing configuration and excludes feedback/off-screen periods via
    /// [`Self::pause`].
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::acquisition::AcquisitionModel;
    /// use dashboard_core::view_state::WarningPager;
    /// let admission = validate(default_config());
    /// assert!(admission.is_ok(), "admit stock views");
    /// if let Ok(config) = admission {
    ///     let mut model = AcquisitionModel::demo_configured(&config);
    ///     let mut pager = WarningPager::new();
    ///     let values = [1.0, 150.0, 95.0, 80.0, 30.0, 700.0, 13.8, 1.0];
    ///     for time in 0..=10_u64 {
    ///         assert!(
    ///             model.ingest_batch(values, time.strict_mul(100)),
    ///             "new demo batch"
    ///         );
    ///     }
    ///     let snapshot = model.snapshot();
    ///     let page = pager.select(&config, &snapshot, 1, 1000, true);
    ///     assert!(
    ///         page.is_some_and(|warning| warning.rules() != 0),
    ///         "persistent hot oil"
    ///     );
    ///     assert_eq!(
    ///         pager.select(&config, &snapshot, 1, 999, true),
    ///         None,
    ///         "reversed time"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn select(
        &mut self,
        config: &ValidatedConfig,
        samples: &DashboardSnapshot,
        view: u8,
        now: u64,
        blink: bool,
    ) -> Option<WarningPage> {
        let (_, attention) = scoped_warnings(config, samples, view, now)?;
        self.select_scoped(config, samples, view, now, blink, attention)
    }

    /// Return a page using `attention` from [`scoped_warnings`] for this exact
    /// `config`, `samples`, `view` and `now` ms, freezing `blink` for submission.
    /// Empty attention still advances the event frontier and pauses rotation.
    pub(crate) fn select_scoped(
        &mut self,
        config: &ValidatedConfig,
        samples: &DashboardSnapshot,
        view: u8,
        now: u64,
        blink: bool,
        attention: u64,
    ) -> Option<WarningPage> {
        if now < self.last_ms {
            return None;
        }
        self.last_ms = now;

        if !config.config().views.iter().any(|entry| entry.id == view) {
            self.pause(now);
            return None;
        }
        let new_run = self.run_id != samples.warning_run_id();
        let new_event = new_run || self.event_serial != samples.warning_event_serial();
        self.run_id = samples.warning_run_id();
        self.event_serial = samples.warning_event_serial();
        if attention == 0 {
            self.pause(now);
            return None;
        }
        let mut eligible = [0_u8; MAX_WIDGETS];
        // Reuse the rank scratch after finding the surviving successor.
        let mut scratch = [0_u8; MAX_WIDGETS];
        let (count, old_rank) = ordered_rules(config, attention, self.cursor, &mut eligible, &mut scratch)?;
        let rules = eligible.get(..count)?;
        let fresh = self.cursor.is_none() || view != self.view || new_run;
        let retained = rules.iter().position(|&rule| Some(rule) == self.cursor);
        let start = if fresh {
            self.anchor = now;
            self.interrupted = false;
            0
        } else {
            if new_event {
                self.interrupted = true;
            }
            retained
                .or_else(|| scratch.get(..count)?.iter().position(|&rank| rank > old_rank))
                .unwrap_or(0)
        };
        self.view = view;
        let period = u64::from(config.config().warnings.page_ms);
        let elapsed = now.checked_sub(self.anchor)?;
        let steps = elapsed.checked_div(period)?;
        let mut advance = steps;
        if steps != 0 {
            self.interrupted = false;
            // Advancing to the removed cursor's successor consumes the first due step.
            advance = steps.checked_sub(u64::from(!fresh && retained.is_none()))?;
            self.anchor = now.checked_sub(elapsed.checked_rem(period)?)?;
        }
        let mut position = scheduled(config, rules, start, advance, &mut scratch)?;
        if fresh || steps != 0 || retained.is_some() {
            self.cursor = Some(*rules.get(position.index)?);
        }
        // An event arriving exactly at the deadline interrupts only this selection.
        if self.interrupted || (new_event && !fresh) {
            position.index = 0;
            position.page = 0;
        }
        warning_page(config, samples, now, blink, rules, &position)
    }
}

/// Write eligible rule IDs into `rules` and their priority/view/widget positions
/// into `ranks`. Return the initialized count and previous `cursor` rank.
///
/// `attention` is already scoped. Rank all slots in `config` to retain the
/// removed cursor's successor. Bad indices or insufficient space fail closed.
/// See [interleaved views](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/view_navigation.rs).
fn ordered_rules(
    config: &ValidatedConfig,
    attention: u64,
    cursor: Option<u8>,
    rules: &mut [u8],
    ranks: &mut [u8],
) -> Option<(usize, u8)> {
    let source = config.config();
    let mut count = 0_usize;
    let mut old_rank = 0_u8;
    let mut rank = 0_u8;
    for priority in [Priority::Critical, Priority::High, Priority::Normal, Priority::Low] {
        for owner in &source.views {
            for (slot, widget) in source.widgets.iter().enumerate() {
                if widget.view != owner.id || widget.warning.advanced.priority != priority {
                    continue;
                }
                let index = u8::try_from(slot).ok()?;
                if cursor == Some(index) {
                    old_rank = rank;
                }
                if attention & (1_u64 << index) != 0 {
                    *rules.get_mut(count)? = index;
                    *ranks.get_mut(count)? = rank;
                    count = count.checked_add(1)?;
                }
                rank = rank.checked_add(1)?;
            }
        }
    }
    Some((count, old_rank))
}

/// Current zero-based rotation position. Ordinary lists may resume mid-page
/// after the previous first rule disappears.
struct Position {
    /// Offset into eligible rule order, always below the initialized count.
    index: usize,
    /// Zero-based displayed page.
    page: usize,
    /// Number of pages in a complete rotation.
    total: usize,
}

/// Return one row for `CycleOne` or three for `ListThree` under `mode`.
/// See [all 64 rules](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/view_navigation.rs).
const fn page_size(mode: WarningMode) -> usize {
    match mode {
        WarningMode::CycleOne => 1,
        WarningMode::ListThree => 3,
    }
}

/// Return whether `widget` needs a dedicated page even when grouped into a list.
/// See [grouped warnings](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/ignition_render.rs).
fn cylinder_lines(widget: &Widget) -> bool {
    widget.channel.scalar().is_none() && widget.advanced.ignition_warning == IgnitionWarningPresentation::CylinderLines
}

/// Return the exclusive end of the page at `start` in eligible `rules` under
/// `config`. A group occupies its own page. Ordinary rows stop before the next
/// group. Invalid starts and references return None.
///
/// See [paging tests](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/view_navigation.rs).
fn page_end(
    config: &ValidatedConfig,
    rules: &[u8],
    start: usize,
) -> Option<usize> {
    let source = config.config();
    let mut end = start;
    for &rule in rules.get(start..)?.iter().take(page_size(source.warnings.mode)) {
        if cylinder_lines(source.widgets.get(usize::from(rule))?) {
            return if start == end { start.checked_add(1) } else { Some(end) };
        }
        end = end.checked_add(1)?;
    }
    (end > start).then_some(end)
}

/// Schedule `advance` elapsed intervals from `start` in ordered `rules` for `config`.
/// Reuse `starts` for mixed-page offsets. No allocation or per-interval loop.
///
/// Empty lists and inconsistent indices return None. See [stall and churn tests](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/view_navigation.rs).
fn scheduled(
    config: &ValidatedConfig,
    rules: &[u8],
    start: usize,
    advance: u64,
    starts: &mut [u8],
) -> Option<Position> {
    let source = config.config();
    let size = page_size(source.warnings.mode);
    let count = rules.len();
    let grouped = rules
        .iter()
        .any(|&rule| source.widgets.get(usize::from(rule)).is_some_and(cylinder_lines));
    if grouped {
        let mut total = 0_usize;
        let mut offset = 0_usize;
        while offset < count {
            *starts.get_mut(total)? = u8::try_from(offset).ok()?;
            total = total.checked_add(1)?;
            offset = page_end(config, rules, offset)?;
        }
        let pages = starts.get(..total)?;
        let current = pages.iter().rposition(|&entry| usize::from(entry) <= start)?;
        let distance = usize::try_from(advance.checked_rem(u64::try_from(total).ok()?)?).ok()?;
        let page = current.checked_add(distance)?.checked_rem(total)?;
        return Some(Position {
            index: usize::from(*pages.get(page)?),
            page,
            total,
        });
    }
    let total = count.div_ceil(size);
    let to_wrap = u64::try_from(count.checked_sub(start)?.div_ceil(size)).ok()?;
    let index = if advance < to_wrap {
        start.checked_add(usize::try_from(advance).ok()?.checked_mul(size)?)?
    } else {
        let page = advance.checked_sub(to_wrap)?.checked_rem(u64::try_from(total).ok()?)?;
        usize::try_from(page).ok()?.checked_mul(size)?
    };
    Some(Position {
        index,
        page: index.checked_div(size)?,
        total,
    })
}

/// Materialize `position` in `rules` from `config` and `samples` at `now` ms.
///
/// Preserve `blink` and exact rule identities for acknowledgment. Invalid rows,
/// labels or masks return None before publication. See [palette and rule order](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/view_navigation.rs).
fn warning_page(
    config: &ValidatedConfig,
    samples: &DashboardSnapshot,
    now: u64,
    blink: bool,
    rules: &[u8],
    position: &Position,
) -> Option<WarningPage> {
    let source = config.config();
    let end = page_end(config, rules, position.index)?;
    let rows = rules.get(position.index..end)?;
    let first = source.widgets.get(usize::from(*rows.first()?))?;
    let dedicated = cylinder_lines(first);
    let mut result = WarningPage {
        lines: [PopupText::EMPTY; 3],
        count: u8::try_from(rows.len()).ok()?,
        number: u8::try_from(position.page.checked_add(1)?).ok()?,
        total: u8::try_from(position.total).ok()?,
        blink,
        colors: if source.warnings.mode == WarningMode::CycleOne || dedicated {
            first.colors.warning
        } else {
            source.warning_colors
        },
        rules: 0,
        statuses: [WarningLabel::None; 3],
        cylinders: 0,
    };
    for (row, &rule) in rows.iter().enumerate() {
        let slot = usize::from(rule);
        let index = RuleIndex::new(slot)?;
        *result.lines.get_mut(row)? = PopupText::new(&source.widgets.get(slot)?.warning.message)?;
        let eligibility = samples.warning_eligibility(index, now);
        if dedicated {
            result.cylinders = if eligibility.status == Status::Active {
                samples.ignition_warning_mask_at(index, now)
            } else {
                samples.ignition_warning_latched_mask(index)
            };
        }
        *result.statuses.get_mut(row)? = WarningLabel::of(eligibility);
        result.rules |= 1_u64.checked_shl(u32::from(rule))?;
    }
    Some(result)
}

/// The current displayed episode and completion token cannot be replayed.
impl !Copy for WarningPager {}

/// Browser appearance rendering must not mutate pager ownership on rejected clocks.
#[cfg(test)]
#[cfg(feature = "alloc")]
mod tests {
    use dashboard_config::{default_config, validate};

    use super::WarningPager;
    use crate::acquisition::AcquisitionOwner;

    /// A preview at 9 ms cannot replace the accepted run from 10 ms.
    ///
    /// # Panics
    /// Fails if admission, per-owner identity or timestamp ordering changes.
    #[test]
    fn backwards_preview_preserves_the_run_identity() {
        let admitted = validate(default_config());
        assert!(admitted.is_ok(), "admit stock settings");
        if let Ok(config) = admitted {
            let first = AcquisitionOwner::demo_configured(&config).snapshot();
            let second = AcquisitionOwner::demo_configured(&config).snapshot();
            assert_ne!(
                first.warning_run_id(),
                second.warning_run_id(),
                "independent preview sources"
            );
            let mut pager = WarningPager::new();
            assert_eq!(
                pager.select_appearance(&config, &first, 1, 10, true),
                None,
                "no active warnings"
            );
            assert_eq!(
                pager.select_appearance(&config, &second, 1, 9, true),
                None,
                "older preview"
            );
            assert_eq!(pager.run_id, first.warning_run_id(), "keep the accepted source");
        }
    }
}
