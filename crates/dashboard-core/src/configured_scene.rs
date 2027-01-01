//! Bounded view geometry and one widget renderer for device and browser.
//!
//! # Examples
//!
//! ```
//! use dashboard_config::{default_config, validate};
//! use dashboard_core::configured_scene::Layout;
//! let admission = validate(default_config());
//! assert!(admission.is_ok(), "default passes validation");
//! if let Ok(config) = admission {
//!     assert_eq!(
//!         Layout::new(&config, config.config().boot_view, false).map(|view| view.name().len()),
//!         Some(8),
//!         "Overview title"
//!     );
//! }
//! ```
use core::convert::Infallible;

use dashboard_config::{
    AdvancedDisplay,
    Band,
    Channel,
    Color,
    Fuel,
    Geometry,
    GraphRange,
    Readout,
    ReferenceMode,
    Span,
    ValidatedConfig,
    View,
    Widget,
    WidgetColors,
};
use embedded_graphics::mono_font::ascii::FONT_4X6;
use embedded_graphics::mono_font::{MonoFont, MonoTextStyle};
use embedded_graphics::pixelcolor::Rgb565;
use embedded_graphics::pixelcolor::raw::RawU16;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{PrimitiveStyle, Rectangle};
use embedded_graphics::text::Text;

use crate::acquisition::DashboardSnapshot;
use crate::alarms::RuleIndex;
use crate::instrument_panel::DashboardScene;
use crate::readouts::{Unit, format_value, number};
use crate::samples::{DataMode, Quality, SensorId};
use crate::ui::{CENTERED, LABEL_FONT, LEFT_ALIGNED, RED, RIGHT_ALIGNED, TITLE_STYLE_WHITE, WHITE};
use crate::warning_state::{Attention, WarningEligibility};
use crate::widgets::cell_text::CellText;
use crate::widgets::primitives::{ValueOutline, draw_history_graph, draw_trend_arrow};
use crate::widgets::value_text::{ValueRun, fit_value};
use crate::widgets::{cell_text, gauge, ignition};

/// Only the visible badge identity is retained, never another warning owner.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum WarningMarker {
    /// No persistent acknowledgment badge; an active unsnoozed rule can still blink.
    None,
    /// Active condition already acknowledged.
    ActiveAck,
    /// Acknowledged active condition inside its snooze interval.
    ActiveSnoozed,
    /// Retained condition requiring acknowledgment.
    Latched,
    /// Retained condition already acknowledged.
    LatchedAck,
    /// Retained condition inside its snooze interval.
    LatchedSnoozed,
    /// Qualified cleared condition still requiring the configured acknowledgment.
    Cleared,
}
impl WarningMarker {
    /// Returns the fixed badge text, or an empty string when no badge is needed.
    ///
    /// A stale latched condition keeps its LATCHED badge beside the availability label.
    /// See [`acknowledged_snoozed_and_stale_latch_badges_fit_every_style_span_and_both_buffers`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/widget_warnings.rs).
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::None => "",
            Self::ActiveAck => "ACTIVE / ACK",
            Self::ActiveSnoozed => "ACTIVE ACK SNOOZE",
            Self::Latched => "LATCHED",
            Self::LatchedAck => "LATCHED / ACK",
            Self::LatchedSnoozed => "LATCH ACK SNOOZE",
            Self::Cleared => "CLEARED ACK DUE",
        }
    }
}

/// Presentation-only projection of one rule; does not acknowledge or advance it.
pub(crate) struct WidgetWarning {
    /// Persistent badge selected independently of the instantaneous blink phase.
    pub marker: WarningMarker,
    /// A latched rule currently lacks qualified data; retain its badge and explain the gap.
    pub unavailable: bool,
    /// Current valid active warning should use the warning palette this frame.
    pub blink: bool,
}
impl WidgetWarning {
    /// Returns the badge from `eligibility`; `valid` gates live blinking and
    /// `blink_on` selects its already computed phase. Unavailable latched data
    /// never becomes a qualified cleared condition here.
    ///
    /// An unacknowledged active sample at 100 ms can blink without a persistent badge.
    /// See [`ordinary_unacknowledged_warning_keeps_blink_and_unavailability`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/widget_warnings.rs).
    pub(crate) fn new(
        eligibility: WarningEligibility,
        valid: bool,
        blink_on: bool,
    ) -> Self {
        use crate::alarms::Status;
        let active = eligibility.status == Status::Active;
        let marker = if !eligibility.visible() {
            WarningMarker::None
        } else if active && eligibility.acknowledged {
            if eligibility.attention_gate == Attention::Snoozed {
                WarningMarker::ActiveSnoozed
            } else {
                WarningMarker::ActiveAck
            }
        } else if eligibility.latched {
            if eligibility.status != Status::Unavailable && eligibility.cleared {
                WarningMarker::Cleared
            } else if eligibility.attention_gate == Attention::Snoozed {
                WarningMarker::LatchedSnoozed
            } else if eligibility.acknowledged {
                WarningMarker::LatchedAck
            } else {
                WarningMarker::Latched
            }
        } else {
            WarningMarker::None
        };
        Self {
            marker,
            unavailable: eligibility.latched && eligibility.status == Status::Unavailable,
            blink: valid && active && eligibility.attention() && blink_on,
        }
    }
}

/// Validated lookup table for one view. No configuration copy or repeated
/// 64-widget search is needed while drawing its eight visible slots.
///
/// # Examples
///
/// ```
/// use dashboard_config::{default_config, validate};
/// use dashboard_core::configured_scene::Layout;
/// let admission = validate(default_config());
/// assert!(admission.is_ok(), "default passes validation");
/// if let Ok(config) = admission {
///     assert_eq!(
///         Layout::new(&config, 1, true).map(|layout| (layout.id(), layout.fault())),
///         Some((1, true)),
///         "retain fallback flag"
///     );
/// }
/// ```
#[derive(Clone, Copy, Debug)]
pub struct Layout<'config> {
    /// Immutable validated owner of all indices and display policy.
    configuration: &'config ValidatedConfig,
    /// Selected view borrowed directly from the validated configuration.
    view: &'config View,
    /// Global widget indices in configuration order; only `count` entries are live.
    widgets: [u8; 8],
    /// Number of visible widgets, at most eight.
    count: usize,
    /// Show fallback configuration diagnostics without replacing transport status.
    fault: bool,
    /// Selected glyph treatment. A single variant occupies no firmware RAM.
    outline: ValueOutline,
}

/// The view reference occupies the previous index word on 32-bit firmware.
#[cfg(target_pointer_width = "32")]
const _: () = assert!(size_of::<Layout<'static>>() <= 24, "bounded eight-slot layout");

impl<'config> Layout<'config> {
    /// Return the caller's fallback flag independently of live radio status.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::configured_scene::Layout;
    /// let fallback = validate(default_config())
    ///     .is_ok_and(|config| Layout::new(&config, 1, true).is_some_and(|layout| layout.fault()));
    /// assert!(fallback, "fallback banner retained on the boot view");
    /// ```
    #[inline]
    #[must_use = "Preserve the fallback indication when presenting the layout."]
    pub const fn fault(&self) -> bool { self.fault }

    /// Returns the lookup for stable view ID `view` in `configuration`, retaining
    /// `fault` for the header. Returns `None` for an unknown view or more than
    /// eight matching widgets (the latter is excluded by normal validation).
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::configured_scene::Layout;
    /// let admission = validate(default_config());
    /// assert!(admission.is_ok(), "default passes validation");
    /// if let Ok(config) = admission {
    ///     assert_eq!(
    ///         Layout::new(&config, 1, false).map(|layout| Layout::count(&layout)),
    ///         Some(8),
    ///         "all widgets"
    ///     );
    ///     assert!(Layout::new(&config, 0, false).is_none(), "unknown view");
    /// }
    /// ```
    #[inline]
    #[must_use = "Use the validated view or handle a missing ID"]
    pub fn new(
        configuration: &'config ValidatedConfig,
        view: u8,
        fault: bool,
    ) -> Option<Self> {
        let selected = configuration
            .config()
            .views
            .iter()
            .find(|candidate| candidate.id == view)?;
        let mut layout = Self {
            configuration,
            view: selected,
            widgets: [0; 8],
            count: 0,
            fault,
            outline: ValueOutline::default(),
        };
        for (index, widget) in configuration.config().widgets.iter().enumerate() {
            if widget.view == view {
                // Nonoverlapping validated placements occupy at least one of
                // eight grid cells, proving at most eight widgets per view.
                *layout.widgets.get_mut(layout.count)? = u8::try_from(index).ok()?;
                layout.count = layout.count.strict_add(1);
            }
        }
        Some(layout)
    }

    /// Return this projection using `outline` for newly rendered glyphs.
    /// Preview only. Configuration identity and sample policy are unchanged.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::configured_scene::Layout;
    /// use dashboard_core::view_config::{default_config, validate};
    /// use dashboard_core::widgets::primitives::ValueOutline;
    /// let cfg = validate(default_config()).ok();
    /// let view = cfg.as_ref().and_then(|c| Layout::new(c, 1, false));
    /// assert_eq!(
    ///     view.map(|v| v.with_outline(ValueOutline::Detailed).id()),
    ///     Some(1)
    /// );
    /// ```
    #[cfg(feature = "alloc")]
    #[must_use = "Draw the selected outline from the returned layout."]
    #[inline]
    pub const fn with_outline(
        mut self,
        outline: ValueOutline,
    ) -> Self {
        self.outline = outline;
        self
    }

    /// Return the outline bound to this projection, including the firmware build default.
    pub(crate) const fn outline(&self) -> ValueOutline { self.outline }

    /// Returns the selected view's validated borrowed label.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::configured_scene::Layout;
    /// let admission = validate(default_config());
    /// assert!(admission.is_ok(), "default passes validation");
    /// if let Ok(config) = admission {
    ///     let selected = Layout::new(&config, 1, false);
    ///     assert!(selected.is_some(), "overview exists");
    ///     if let Some(layout) = selected {
    ///         assert_eq!(Layout::name(&layout), "Overview", "validated title");
    ///     }
    /// }
    /// ```
    #[inline]
    #[must_use = "Use the selected view name"]
    pub fn name(&self) -> &str { &self.view.name }

    /// Returns the stable view ID, not its table position.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::configured_scene::Layout;
    /// let admission = validate(default_config());
    /// assert!(admission.is_ok(), "default passes validation");
    /// if let Ok(config) = admission {
    ///     let selected = Layout::new(&config, 1, false);
    ///     assert!(selected.is_some(), "overview exists");
    ///     if let Some(layout) = selected {
    ///         assert_eq!(Layout::id(&layout), 1, "stable overview ID");
    ///     }
    /// }
    /// ```
    #[inline]
    #[must_use = "Use the stable view ID"]
    pub const fn id(&self) -> u8 { self.view.id }

    /// Returns whether visible `slot` has an active qualified rule in `samples`
    /// at monotonic milliseconds `now`; absent slots/rules return false.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// use dashboard_core::configured_scene::Layout;
    /// let admission = validate(default_config());
    /// assert!(admission.is_ok(), "default passes validation");
    /// if let Ok(config) = admission {
    ///     let selected = Layout::new(&config, 1, false);
    ///     assert!(selected.is_some(), "overview exists");
    ///     if let Some(layout) = selected {
    ///         let snapshot = AcquisitionOwner::new().snapshot();
    ///         assert!(
    ///             !Layout::alarm_active(&layout, 8, &snapshot, 0),
    ///             "absent slot has no alarm"
    ///         );
    ///     }
    /// }
    /// ```
    #[inline]
    #[must_use = "Use the current warning state"]
    pub fn alarm_active(
        &self,
        slot: usize,
        samples: &DashboardSnapshot,
        now: u64,
    ) -> bool {
        self.rule_index(slot)
            .and_then(RuleIndex::new)
            .is_some_and(|index| samples.rule_active_at(index, now))
    }

    /// Returns the immutable validated configuration backing this lookup.
    ///
    /// # Examples
    ///
    /// ```
    /// use core::ptr;
    ///
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::configured_scene::Layout;
    /// let admission = validate(default_config());
    /// assert!(admission.is_ok(), "default passes validation");
    /// if let Ok(config) = admission {
    ///     let selected = Layout::new(&config, 1, false);
    ///     assert!(selected.is_some(), "overview exists");
    ///     if let Some(layout) = selected {
    ///         assert!(
    ///             ptr::eq(Layout::configuration(&layout), ptr::from_ref(&config)),
    ///             "owner borrowed in place"
    ///         );
    ///     }
    /// }
    /// ```
    #[inline]
    #[must_use = "Read the validated configuration"]
    pub const fn configuration(&self) -> &'config ValidatedConfig { self.configuration }

    /// Returns the number of occupied widget slots, in `0..=8`.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::configured_scene::Layout;
    /// let admission = validate(default_config());
    /// assert!(admission.is_ok(), "default passes validation");
    /// if let Ok(config) = admission {
    ///     let selected = Layout::new(&config, 1, false);
    ///     assert!(selected.is_some(), "overview exists");
    ///     if let Some(layout) = selected {
    ///         assert_eq!(Layout::count(&layout), 8, "overview fills all cells");
    ///     }
    /// }
    /// ```
    #[inline]
    #[must_use = "Use the number of visible widgets"]
    pub const fn count(&self) -> usize { self.count }

    /// Returns the widget at view-local `slot`, or `None` outside `0..count()`.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::configured_scene::Layout;
    /// let admission = validate(default_config());
    /// assert!(admission.is_ok(), "default passes validation");
    /// if let Ok(config) = admission {
    ///     let selected = Layout::new(&config, 1, false);
    ///     assert!(selected.is_some(), "overview exists");
    ///     if let Some(layout) = selected {
    ///         assert_eq!(
    ///             Layout::widget(&layout, 0),
    ///             config.config().widgets.first(),
    ///             "first configured widget"
    ///         );
    ///         assert_eq!(Layout::widget(&layout, 8), None, "no ninth slot");
    ///     }
    /// }
    /// ```
    #[inline]
    #[must_use = "Use the selected widget if present"]
    pub fn widget(
        &self,
        slot: usize,
    ) -> Option<&'config Widget> {
        self.configuration.config().widgets.get(self.rule_index(slot)?)
    }

    /// Returns the global widget/rule table index for view-local `slot`, or
    /// `None` outside `0..count()`; this does not imply its rule is enabled.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::configured_scene::Layout;
    /// let admission = validate(default_config());
    /// assert!(admission.is_ok(), "default passes validation");
    /// if let Ok(config) = admission {
    ///     let selected = Layout::new(&config, 1, false);
    ///     assert!(selected.is_some(), "overview exists");
    ///     if let Some(layout) = selected {
    ///         assert_eq!(
    ///             Layout::rule_index(&layout, 7),
    ///             Some(7),
    ///             "eighth global rule"
    ///         );
    ///         assert_eq!(
    ///             Layout::rule_index(&layout, usize::MAX),
    ///             None,
    ///             "out of range"
    ///         );
    ///     }
    /// }
    /// ```
    #[inline]
    #[must_use = "Use the global index for warning state"]
    pub fn rule_index(
        &self,
        slot: usize,
    ) -> Option<usize> {
        self.widgets.get(..self.count)?.get(slot).copied().map(usize::from)
    }
}

/// Exact strings used both for pixels and retained equality. Units convert
/// presentation only. Histories, configured bounds and alarms stay canonical.
///
/// Returns six text lanes for `widget` using qualified `snapshot` data at
/// monotonic milliseconds `now`. `psi` resolves `FollowBoost`; `stoich` is the
/// validated AFR conversion ratio and `fuel` supplies its assumption label.
///
/// # Examples
///
/// ```
/// use dashboard_config::{default_config, validate};
/// use dashboard_core::acquisition::AcquisitionOwner;
/// use dashboard_core::configured_scene::{Layout, widget_text};
/// let admission = validate(default_config());
/// assert!(admission.is_ok(), "default passes validation");
/// if let Ok(config) = admission {
///     let selected = Layout::new(&config, 1, false);
///     assert!(selected.is_some(), "overview exists");
///     if let Some(layout) = selected {
///         let first = layout.widget(0);
///         assert!(first.is_some(), "first cell occupied");
///         if let Some(widget) = first {
///             let snapshot = AcquisitionOwner::new().snapshot();
///             let text = widget_text(
///                 widget,
///                 &snapshot,
///                 0,
///                 false,
///                 config.stoich(),
///                 &config.config().fuel,
///             );
///             assert_eq!(text.0[0].as_str(), "--", "missing measurement");
///             assert!(!text.0[5].is_empty(), "quality remains visible");
///         }
///     }
/// }
/// ```
#[inline]
#[must_use = "Use the prepared display text"]
pub fn widget_text(
    widget: &Widget,
    snapshot: &DashboardSnapshot,
    now: u64,
    psi: bool,
    stoich: f32,
    fuel: &Fuel,
) -> CellText {
    widget_text_with_value(
        widget,
        snapshot,
        now,
        psi,
        stoich,
        fuel,
        widget
            .channel
            .scalar()
            .and_then(|channel| snapshot.value_at(SensorId::from_channel(channel), now)),
    )
}

/// Format canonical presentation current while statistics remain in the snapshot.
///
/// Returns primary, secondary, average, minimum, maximum and provenance lanes
/// for `widget`. `snapshot` supplies raw statistics and quality at monotonic
/// milliseconds `now`; `current` supplies the canonical display value, possibly
/// smoothed, or `None` for `--` plus a quality label. `psi` resolves `FollowBoost`;
/// `stoich` and `fuel` describe the validated AFR assumption, not an ECU target.
/// Decimal precision is capped at three; unrepresentable AFR becomes `AFR --`.
///
/// # Examples
///
/// ```
/// use dashboard_config::{default_config, validate};
/// use dashboard_core::acquisition::AcquisitionOwner;
/// use dashboard_core::configured_scene::{Layout, widget_text_with_value};
/// let admission = validate(default_config());
/// assert!(admission.is_ok(), "default passes validation");
/// if let Ok(config) = admission {
///     let selected = Layout::new(&config, 1, false);
///     assert!(selected.is_some(), "overview exists");
///     if let Some(layout) = selected {
///         let first = layout.widget(0);
///         assert!(first.is_some(), "first cell occupied");
///         if let Some(widget) = first {
///             let snapshot = AcquisitionOwner::new().snapshot();
///             let text = widget_text_with_value(
///                 widget,
///                 &snapshot,
///                 0,
///                 false,
///                 config.stoich(),
///                 &config.config().fuel,
///                 None,
///             );
///             assert_eq!(text.0[0].as_str(), "--", "missing measurement");
///             assert!(!text.0[5].is_empty(), "quality remains visible");
///         }
///     }
/// }
/// ```
#[inline]
#[must_use = "Use the formatted display text"]
pub fn widget_text_with_value(
    widget: &Widget,
    snapshot: &DashboardSnapshot,
    now: u64,
    psi: bool,
    stoich: f32,
    fuel: &Fuel,
    current: Option<f32>,
) -> CellText {
    let Some(channel) = widget.channel.scalar() else {
        return ignition::text(widget, snapshot, now);
    };
    let CellText(mut text) = CellText::default();
    let id = SensorId::from_channel(channel);
    let Some(value) = current else {
        text[0] = cell_text::label("--");
        text[5] = cell_text::label(snapshot.quality(id, now).label());
        return CellText(text);
    };
    let state = snapshot.sensor(id);
    let unit = Unit::resolve(widget.advanced.readout, psi);
    let suffix = if channel == Channel::Boost { "" } else { unit.suffix() };
    let decimals = usize::from(widget.display.decimals.min(3));
    let prefix = if unit == Unit::Afr { "AFR " } else { "" };
    format_value(&mut text[0], value, unit, stoich, decimals, prefix, suffix);
    if unit == Unit::Afr && !(0.01..=999.99).contains(&unit.value(value, stoich)) {
        text[0].clear();
        text[0] = cell_text::label("AFR --");
    }
    if widget.capabilities().secondary {
        if let Some(secondary) = Unit::secondary(widget.advanced.secondary, unit) {
            format_value(&mut text[1], value, secondary, stoich, decimals, "", secondary.suffix());
        }
        if widget.advanced.readout == Readout::LambdaAndAfr {
            if (0.01..=999.99).contains(&Unit::Afr.value(value, stoich)) {
                format_value(&mut text[1], value, Unit::Afr, stoich, 2, "AFR ", "");
            } else {
                text[1] = cell_text::label("AFR --");
            }
        }
    }
    if unit == Unit::Afr || (widget.capabilities().secondary && widget.advanced.readout.includes_afr()) {
        match *fuel {
            Fuel::EquivalentGasoline => number(&mut text[5], "EQ ", stoich, 2, ""),
            Fuel::Stoichiometric { ratio: _ } => number(&mut text[5], "S ", stoich, 2, ""),
            Fuel::MassBlend {
                inputs: blend,
                origin: _,
            }
            | Fuel::VolumeBlend {
                inputs: blend,
                origin: _,
            } => {
                number(&mut text[5], "E", blend.percent, 2, " EST");
            }
        }
    }
    if widget.shows_average()
        && let Some(average) = state.get_average()
    {
        format_value(&mut text[2], average, unit, stoich, decimals, "AVG ", suffix);
    }
    if widget.shows_extrema() {
        if let Some(minimum) = state.minimum() {
            format_value(&mut text[3], minimum, unit, stoich, decimals, "MIN ", suffix);
        }
        if let Some(maximum) = state.maximum() {
            format_value(&mut text[4], maximum, unit, stoich, decimals, "MAX ", suffix);
        }
    }
    CellText(text)
}

/// Returns an unscaled font fitting ASCII `text` within pixel `width` and
/// `height`, or the 4x6 fallback even when it cannot fit. Callers still clip.
///
/// # Examples
///
/// ```
/// use dashboard_core::configured_scene::fitted_font;
/// use embedded_graphics::geometry::Size;
/// assert_eq!(
///     fitted_font("88", 1, 1).character_size,
///     Size::new(4, 6),
///     "smallest fallback"
/// );
/// ```
#[inline]
#[must_use = "Use the chosen font for drawing"]
pub fn fitted_font(
    text: &str,
    width: u32,
    height: u32,
) -> &'static MonoFont<'static> {
    fit_value(text, Size::new(width, height), 1).map_or(&FONT_4X6, |value| value.font)
}

/// Paints the 26-pixel header on `display` using `scene` telemetry, `layout`
/// identity and fault state, and a complete or hidden `fps` label.
///
/// A fault alongside DEMO leaves both the view name and FPS intact.
/// See [`configuration_fault_keeps_mode_visible_and_repairs_both_headers`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/configured_scene.rs).
pub(crate) fn draw_header<D>(
    display: &mut D,
    scene: &DashboardScene<'_>,
    layout: &Layout<'_>,
    fps: &str,
) where
    D: DrawTarget<Color = Rgb565, Error = Infallible>,
{
    if target_geometry(display) == Geometry::Portrait {
        draw_portrait_header(display, scene, layout, fps);
        return;
    }
    let Ok(()) = Rectangle::new(Point::zero(), Size::new(320, 26))
        .into_styled(PrimitiveStyle::with_fill(RED))
        .draw(display);
    let status = if scene.measurements.mode() == DataMode::Demo {
        "DEMO"
    } else {
        scene.status.label()
    };
    let small = MonoTextStyle::new(LABEL_FONT, WHITE);
    let status_bounds = Rectangle::new(Point::new(4, 0), Size::new(58, 26));
    // The fallback fault must not hide the synthetic-data or transport status.
    // Two short lines fit the status lane without displacing the view or FPS.
    let Ok(_) = Text::with_text_style(
        status,
        Point::new(4, if layout.fault { 10 } else { 17 }),
        small,
        LEFT_ALIGNED,
    )
    .draw(&mut display.clipped(&status_bounds));
    if layout.fault {
        let Ok(_) = Text::with_text_style("CONFIG!", Point::new(4, 22), small, LEFT_ALIGNED)
            .draw(&mut display.clipped(&status_bounds));
    }
    let title_bounds = Rectangle::new(Point::new(64, 0), Size::new(168, 26));
    let Ok(_) = Text::with_text_style(layout.name(), Point::new(148, 19), TITLE_STYLE_WHITE, CENTERED)
        .draw(&mut display.clipped(&title_bounds));
    let fps_bounds = Rectangle::new(Point::new(236, 0), Size::new(80, 26));
    let Ok(_) =
        Text::with_text_style(fps, Point::new(315, 17), small, RIGHT_ALIGNED).draw(&mut display.clipped(&fps_bounds));
}

/// One synchronous borrow of the comparison key published by the current draw.
pub(crate) struct WidgetContent<'text> {
    /// Formatted scalar text or cylinder lanes. Unavailable scalar keys omit text.
    pub text: &'text CellText,
    /// Effective data quality at the scene clock.
    pub quality: Quality,
    /// Qualified marker, latch and blink state independent of the label content.
    pub warning: WidgetWarning,
}

/// Paints view-local `slot` from matching `layout` and `scene` into clipped
/// `display` bounds. `prepared` borrows this frame's key. Absent slots do nothing.
///
/// Extreme input values remain clipped to the selected span, including 1x1 cells.
/// See [`every_span_and_display_option_stays_inside_its_declared_rectangle`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/configured_scene.rs).
pub(crate) fn draw_widget<D>(
    display: &mut D,
    scene: &DashboardScene<'_>,
    slot: usize,
    layout: &Layout<'_>,
    prepared: Option<WidgetContent<'_>>,
) where
    D: DrawTarget<Color = Rgb565, Error = Infallible>,
{
    let Some(widget) = layout.widget(slot) else {
        return;
    };
    draw_widget_palette(display, scene, slot, layout, widget.colors, None, prepared);
}

/// Browser-only diagnostic projection: geometry still comes from a validated
/// isolated widget.
///
/// Arbitrary RGB565 colours cannot affect bounds or work, and
/// remain visible under the caller's explicit INVALID watermark.
/// Paints `slot` from coherent `scene` into `display` using `colors` and up to
/// three `band_colors`; missing replacement colours retain validated colours.
/// Missing layout, prepared reading or slot leaves the surface unchanged. Numeric settings and
/// labels must remain those of the validated scene.
///
/// # Examples
///
/// ```
/// use dashboard_config::{Color, default_config, validate};
/// use dashboard_core::acquisition::AcquisitionOwner;
/// use dashboard_core::configured_scene::{Layout, draw_diagnostic_widget};
/// use dashboard_core::dashboard::DashboardScene;
/// use dashboard_core::display::{FrameBuffer, St7789Renderer};
/// use dashboard_core::render::FpsMode;
/// use dashboard_core::vehicle_status::VehicleStatus;
/// use embedded_graphics::pixelcolor::Rgb565;
/// use embedded_graphics::prelude::RgbColor as _;
/// let admission = validate(default_config());
/// assert!(admission.is_ok(), "default passes validation");
/// if let Ok(config) = admission {
///     let selected = Layout::new(&config, 1, false);
///     assert!(selected.is_some(), "overview exists");
///     if let Some(layout) = selected {
///         let first = layout.widget(0);
///         assert!(first.is_some(), "first cell occupied");
///         if let Some(widget) = first {
///             let snapshot = AcquisitionOwner::demo().snapshot();
///             let scene = DashboardScene {
///                 readings: None,
///                 layout: Some(layout),
///                 measurements: &snapshot,
///                 now_ms: 0,
///                 status: VehicleStatus::Demo,
///                 blink_on: false,
///                 boost_psi: false,
///                 fps_mode: FpsMode::Combined,
///                 fps_instant: 0.0,
///                 fps_average: 0.0,
///                 backgrounds: [Rgb565::BLACK; 8],
///                 overlay: None,
///             };
///             let mut frame = FrameBuffer::new();
///             let mut colors = widget.colors;
///             colors.background = Color(0x5678);
///             let pixels = {
///                 draw_diagnostic_widget(
///                     &mut St7789Renderer::new(&mut frame),
///                     &scene,
///                     0,
///                     colors,
///                     &[],
///                 );
///                 frame.as_slice()
///             };
///             assert!(
///                 pixels.as_chunks::<2>().0.contains(&[0x56, 0x78]),
///                 "custom background in panel order"
///             );
///         }
///     }
/// }
/// ```
#[inline]
pub fn draw_diagnostic_widget<D>(
    display: &mut D,
    scene: &DashboardScene<'_>,
    slot: usize,
    colors: WidgetColors,
    band_colors: &[Color],
) where
    D: DrawTarget<Color = Rgb565, Error = Infallible>,
{
    if let Some(layout) = scene.layout.as_ref() {
        let Some(widget) = layout.widget(slot) else {
            return;
        };
        // Only bounded colours cross this diagnostic boundary. Every numeric,
        // label and geometry field still comes from the validated projection.
        let mut advanced = widget.advanced;
        let mut bands = [Band::EMPTY; 3];
        let Some(active) = bands.get_mut(..advanced.bands().len()) else {
            return;
        };
        active.copy_from_slice(advanced.bands());
        for (band, color) in active.iter_mut().zip(band_colors) {
            band.color = *color;
        }
        if advanced.set_bands(active).is_err() {
            return;
        }
        draw_widget_palette(display, scene, slot, layout, colors, Some(&advanced), None);
    }
}

/// Returns the native RGB565 pixel with the same packed bits as `color`.
///
/// Configured boost band colours survive conversion in the sampled gauge frames.
/// See [`advanced_gauge_markers_use_prepared_raw_peaks_and_static_bands_in_every_span`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/gauge_rendering.rs).
pub(crate) fn panel_color(color: Color) -> Rgb565 { Rgb565::from(RawU16::new(color.0)) }

/// Paints `slot` from the matching `layout` and `scene` into `display`.
///
/// Use `palette` and optional colour-only `diagnostic_advanced` decorations.
/// `prepared` borrows an optional current cached projection, including the exact
/// warning phase. Check placement and readings before any panel writes.
///
/// Slot zero with readings for an absent view leaves every original byte intact.
/// See [`missing_prepared_slot_preserves_pixels`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/configured_scene.rs).
fn draw_widget_palette<D>(
    display: &mut D,
    scene: &DashboardScene<'_>,
    slot: usize,
    layout: &Layout<'_>,
    palette: WidgetColors,
    diagnostic_advanced: Option<&AdvancedDisplay>,
    prepared: Option<WidgetContent<'_>>,
) where
    D: DrawTarget<Color = Rgb565, Error = Infallible>,
{
    let Some(widget) = layout.widget(slot) else { return };
    let geometry = target_geometry(display);
    let Some(rect) = widget.placement.rect_in(geometry) else {
        return;
    };
    let (quality, indication, cached) = if let Some(key) = prepared {
        // Even a completely unqualified ignition group has four formatted
        // cylinder labels. Only scalar keys can leave unavailable lanes empty.
        let has_text = key.quality == Quality::Valid || widget.channel.scalar().is_none();
        (key.quality, key.warning, has_text.then_some(key.text))
    } else {
        let quality = scene.quality(slot);
        let Some(warning) = scene.widget_warning(slot, quality) else {
            return;
        };
        (quality, warning, None)
    };
    let mut formatted;
    let text = if let Some(lanes) = cached {
        lanes
    } else {
        let Some(current) = scene.configured_text(slot) else {
            return;
        };
        formatted = current;
        if widget.channel.scalar().is_some() && quality != Quality::Valid {
            formatted.0[5] = cell_text::label(quality.label());
        }
        &formatted
    };
    let outer = Rectangle::new(
        Point::new(i32::from(rect.x), i32::from(rect.y)),
        Size::new(u32::from(rect.width), u32::from(rect.height)),
    );
    let mut clipped = display.clipped(&outer);
    let Ok(()) = clipped.clear(panel_color(palette.background));
    let Ok(()) = outer
        .into_styled(PrimitiveStyle::with_stroke(panel_color(palette.border), 1))
        .draw(&mut clipped);
    let interior = Rectangle::new(
        Point::new(outer.top_left.x.strict_add(2), outer.top_left.y.strict_add(2)),
        Size::new(outer.size.width.strict_sub(4), outer.size.height.strict_sub(4)),
    );
    // The strict inset is contained by outer. Intersect directly with the
    // caller's target, preserving any external clip without filtering twice.
    let mut content = display.clipped(&interior);
    if indication.blink && palette.warning.background != palette.background {
        let Ok(()) = content.clear(panel_color(palette.warning.background));
    }
    let Some(channel) = widget.channel.scalar() else {
        let mut group = palette;
        if indication.blink {
            group.background = palette.warning.background;
            group.label = palette.warning.foreground;
            group.value = palette.warning.foreground;
        }
        let Ok(()) = ignition::draw(&mut content, interior, &widget.label, group, text, &indication);
        return;
    };
    let paint = ScalarPaint {
        scene,
        slot,
        widget,
        outline: layout.outline(),
        interior,
        indication: &indication,
        palette,
        quality,
        sensor: SensorId::from_channel(channel),
        decorations: diagnostic_advanced.unwrap_or(&widget.advanced),
        stoich: layout.configuration().stoich(),
    };
    match geometry {
        Geometry::Portrait => draw_portrait_widget(&mut content, &paint, text),
        Geometry::Landscape => draw_landscape_widget(&mut content, &paint, text),
    }
}

/// One scalar cell's validated styling and snapshot references for a single render.
struct ScalarPaint<'frame> {
    /// Coherent view and clock, borrowed only during painting.
    scene: &'frame DashboardScene<'frame>,
    /// View-local index with a prepared warning and readable text.
    slot: usize,
    /// Selected scalar in the validated layout.
    widget: &'frame Widget,
    /// Physical outline of this scene's numeric and gauge values.
    outline: ValueOutline,
    /// Inset by two pixels on all four sides.
    interior: Rectangle,
    /// Persistent marker and current blink state.
    indication: &'frame WidgetWarning,
    /// Base roles and blink colours, possibly overridden for diagnostics.
    palette: WidgetColors,
    /// Raw sample availability evaluated at the scene clock.
    quality: Quality,
    /// Source of history and peak timing.
    sensor: SensorId,
    /// Validated settings with optional diagnostic band colours.
    decorations: &'frame AdvancedDisplay,
    /// Validated stoichiometric air-to-fuel mass ratio.
    stoich: f32,
}
impl ScalarPaint<'_> {
    /// Return the foreground for `color` after applying the current blink phase.
    ///
    /// A live blink uses the warning foreground until the sample becomes unavailable.
    /// See [`ordinary_unacknowledged_warning_keeps_blink_and_unavailability`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/widget_warnings.rs).
    fn foreground(
        &self,
        color: Color,
    ) -> Rgb565 {
        panel_color(if self.indication.blink {
            self.palette.warning.foreground
        } else {
            color
        })
    }

    /// Return the foreground for text lane `index`, highlighting fresh extrema on valid samples.
    ///
    /// A new maximum returns to its regular colour after the elapsed highlight interval.
    /// See [`peak_highlight_expires_on_elapsed_time_without_a_new_sample`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/configured_scene.rs).
    fn detail_color(
        &self,
        index: usize,
    ) -> Rgb565 {
        let state = self.scene.measurements.sensor(self.sensor);
        self.foreground(match index {
            2 => self.palette.average,
            3 | 4 if self.quality == Quality::Valid && state.is_new_peak_at(self.scene.now_ms) => self.palette.peak,
            3 => self.palette.minimum,
            4 => self.palette.maximum,
            _ => self.palette.secondary,
        })
    }

    /// Return the number of enabled reference and band legend rows, at most four.
    ///
    /// A compact boost gauge omits the band labels reserved for 2x2 widgets.
    /// See [`advanced_gauge_markers_use_prepared_raw_peaks_and_static_bands_in_every_span`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/gauge_rendering.rs).
    fn legend(&self) -> (bool, u32) {
        let enabled = self.widget.capabilities().markers() && self.decorations.reference_mode != ReferenceMode::Off;
        let bands = if self.widget.capabilities().band_labels() {
            self.decorations
                .bands()
                .iter()
                .fold(0_u32, |count, _| count.strict_add(1))
        } else {
            0
        };
        (enabled, bands)
    }

    /// Draw a gauge and its `primary` value in `lane` on `display`, using the geometry-specific
    /// `track` colour. A missing gauge reading cannot be interpreted as a zero value.
    ///
    /// The prepared boost peak retains its original position alongside static bands.
    /// See [`advanced_gauge_markers_use_prepared_raw_peaks_and_static_bands_in_every_span`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/gauge_rendering.rs).
    fn gauge<D>(
        &self,
        display: &mut D,
        primary: &str,
        lane: Rectangle,
        track: Rgb565,
    ) where
        D: DrawTarget<Color = Rgb565, Error = Infallible>,
    {
        let Some(reading) = self.scene.gauge_reading(self.slot) else {
            return;
        };
        let palette = self.palette;
        gauge::draw_with_value(
            display,
            self.widget.gauge.kind,
            lane,
            reading,
            ValueRun::new(primary, self.outline),
            false,
            gauge::Paint {
                colors: (
                    self.foreground(palette.value),
                    self.foreground(palette.gauge),
                    track,
                    self.foreground(palette.ticks),
                ),
                decorations: Some(gauge::Decorations {
                    settings: self.decorations,
                    unit: Unit::resolve(self.widget.advanced.readout, self.scene.boost_psi),
                    stoich: self.stoich,
                    peak_color: self.foreground(palette.peak),
                }),
            },
        );
    }

    /// Draw the raw history into `lane` on `display` using the configured scaling policy.
    ///
    /// A portrait ten-second plot keeps curve pixels separate from the duration label.
    /// See [`portrait_numeric_history_keeps_curve_variation_separate_from_duration`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/orientation_render.rs).
    fn history<D>(
        &self,
        display: &mut D,
        lane: Rectangle,
    ) where
        D: DrawTarget<Color = Rgb565, Error = Infallible>,
    {
        let history = self.scene.measurements.sensor(self.sensor).history();
        let bounds = match self.widget.display.graph_range {
            GraphRange::Auto => history.bounds(),
            GraphRange::Fixed { min, max } => Some((min, max)),
        };
        draw_history_graph(display, lane, history, bounds, |_| self.foreground(self.palette.graph));
    }
}

/// Draw the landscape header, optional badge and trend on `display` for `paint`.
/// Return the first free pixel row at the supplied horizontal `center`.
///
/// An unavailable latch adds a second eight-pixel line to the first badge.
/// See [`acknowledged_snoozed_and_stale_latch_badges_fit_every_style_span_and_both_buffers`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/widget_warnings.rs).
fn landscape_header<D>(
    display: &mut D,
    paint: &ScalarPaint<'_>,
    center: i32,
) -> i32
where
    D: DrawTarget<Color = Rgb565, Error = Infallible>,
{
    let palette = paint.palette;
    let interior = paint.interior;
    let style = MonoTextStyle::new(LABEL_FONT, paint.foreground(palette.label));
    let mut y = interior.top_left.y.strict_add(1);
    let Ok(_) = Text::with_text_style(
        &paint.widget.label,
        Point::new(center, y.strict_add(8)),
        style,
        CENTERED,
    )
    .draw(display);
    y = y.strict_add(12);
    let indication = paint.indication;
    if indication.marker != WarningMarker::None {
        let height = if indication.unavailable { 16_u16 } else { 8 };
        let Ok(()) = display.fill_solid(
            &Rectangle::new(
                Point::new(interior.top_left.x, y),
                Size::new(interior.size.width, u32::from(height)),
            ),
            panel_color(palette.warning.background),
        );
        let badge = MonoTextStyle::new(&FONT_4X6, panel_color(palette.warning.foreground));
        let Ok(_) = Text::with_text_style(
            indication.marker.label(),
            Point::new(center, y.strict_add(6)),
            badge,
            CENTERED,
        )
        .draw(display);
        if indication.unavailable {
            let label = if paint.quality == Quality::Stale {
                "DATA STALE"
            } else {
                "UNAVAILABLE"
            };
            let Ok(_) =
                Text::with_text_style(label, Point::new(center, y.strict_add(14)), badge, CENTERED).draw(display);
        }
        y = y.strict_add(i32::from(height));
    }
    if paint.widget.shows_trend() {
        if paint.quality == Quality::Valid
            && let Some(rising) = paint
                .scene
                .measurements
                .sensor(paint.sensor)
                .get_trend_at(paint.scene.now_ms)
        {
            draw_trend_arrow(
                display,
                center,
                y.strict_add(4),
                rising,
                paint.foreground(palette.trend),
            );
        }
        y = y.strict_add(10);
    }
    y
}

/// Draw reference labels and optional colour swatches for `paint` on `display`.
/// Start at `top` and return the next free pixel row under horizontal `center`.
///
/// A 2x2 boost gauge reserves eight pixels per displayed band.
/// See [`advanced_gauge_markers_use_prepared_raw_peaks_and_static_bands_in_every_span`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/gauge_rendering.rs).
fn landscape_legend<D>(
    display: &mut D,
    paint: &ScalarPaint<'_>,
    center: i32,
    top: i32,
) -> i32
where
    D: DrawTarget<Color = Rgb565, Error = Infallible>,
{
    let mut y = top;
    let (reference, bands) = paint.legend();
    let style = MonoTextStyle::new(&FONT_4X6, paint.foreground(paint.palette.label));
    if reference {
        let label = if paint.decorations.reference_mode == ReferenceMode::Manual {
            "MAN REF"
        } else {
            "ZERO REF"
        };
        let Ok(_) = Text::with_text_style(label, Point::new(center, y.strict_add(6)), style, CENTERED).draw(display);
        y = y.strict_add(8);
    }
    if bands != 0 {
        for band in paint.decorations.bands() {
            let Ok(()) = display.fill_solid(
                &Rectangle::new(Point::new(center.strict_sub(18), y.strict_add(1)), Size::new(5, 5)),
                panel_color(band.color),
            );
            let Ok(_) = Text::with_text_style(
                band.label(),
                Point::new(center.strict_sub(9), y.strict_add(6)),
                style,
                LEFT_ALIGNED,
            )
            .draw(display);
            y = y.strict_add(8);
        }
    }
    y
}

/// Draw scalar `text` in landscape on the inset `display` with `paint` supplying snapshot and palette.
///
/// Large positive and negative readings leave adjacent cells untouched.
/// See [`every_span_and_display_option_stays_inside_its_declared_rectangle`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/configured_scene.rs).
fn draw_landscape_widget<D>(
    display: &mut D,
    paint: &ScalarPaint<'_>,
    text: &CellText,
) where
    D: DrawTarget<Color = Rgb565, Error = Infallible>,
{
    let interior = paint.interior;
    let center = interior
        .top_left
        .x
        .strict_add(interior.size.width.strict_div(2).cast_signed());
    let top = landscape_header(display, paint, center);
    let bottom = interior
        .top_left
        .y
        .strict_add(interior.size.height.cast_signed())
        .strict_sub(1);
    let graph = paint.quality == Quality::Valid && paint.widget.shows_graph();
    let (reference, bands) = paint.legend();
    let legend = bands.strict_add(u32::from(reference)).strict_mul(8).cast_signed();
    let footers = || text.iter().enumerate().skip(2).filter(|pair| !pair.1.is_empty());
    let footer_top = bottom.strict_sub(footers().fold(0_i32, |height, _| height.strict_add(10)));
    let secondary: i32 = if text.0[1].is_empty() { 0 } else { 10 };
    let reserved = legend.strict_add(secondary).strict_add(if graph { 17 } else { 0 });
    let available = footer_top
        .strict_sub(top)
        .strict_sub(reserved)
        .max(0_i32)
        .cast_unsigned();
    let lane = Rectangle::new(
        Point::new(interior.top_left.x, top),
        Size::new(interior.size.width, available),
    );
    let palette = paint.palette;
    let height = if paint.widget.gauge.kind.is_numeric() {
        let scale = match paint.widget.placement.span {
            Span::OneByOne => 1,
            Span::TwoByOne => 2,
            Span::TwoByTwo => 3,
        };
        ValueRun::new(&text.0[0], paint.outline).draw(display, lane, scale, paint.foreground(palette.value))
    } else {
        let track = if paint.indication.blink {
            palette.warning.background
        } else {
            palette.track
        };
        paint.gauge(display, &text.0[0], lane, panel_color(track));
        available
    };
    let mut y = landscape_legend(display, paint, center, top.strict_add(height.cast_signed()));
    if secondary != 0_i32 {
        let Ok(_) = Text::with_text_style(
            &text.0[1],
            Point::new(center, y.strict_add(8)),
            footer_style(&text.0[1], interior.size.width, paint.foreground(palette.secondary)),
            CENTERED,
        )
        .draw(display);
        y = y.strict_add(10);
    }
    if graph {
        paint.history(
            display,
            Rectangle::new(
                Point::new(interior.top_left.x.strict_add(3), y),
                Size::new(
                    interior.size.width.strict_sub(6),
                    footer_top.strict_sub(y).max(0_i32).cast_unsigned(),
                ),
            ),
        );
    }
    let mut row_top = footer_top;
    for (index, row) in footers() {
        let Ok(_) = Text::with_text_style(
            row,
            Point::new(center, row_top.strict_add(8)),
            footer_style(row, interior.size.width, paint.detail_color(index)),
            CENTERED,
        )
        .draw(display);
        row_top = row_top.strict_add(10);
    }
}

/// Returns a `color` style using 6x10 when byte-counted ASCII `text` fits pixel
/// `width`, otherwise 4x6; the smaller fallback still requires clipping.
///
/// Long extrema in a single cell must remain inside its inset.
/// See [`every_span_and_display_option_stays_inside_its_declared_rectangle`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/configured_scene.rs).
fn footer_style(
    text: &str,
    width: u32,
    color: Rgb565,
) -> MonoTextStyle<'static, Rgb565> {
    let font = if text
        .len()
        .checked_mul(6)
        .is_some_and(|length| u32::try_from(length).is_ok_and(|pixels| pixels <= width))
    {
        LABEL_FONT
    } else {
        &FONT_4X6
    };
    MonoTextStyle::new(font, color)
}
/// Returns portrait only when `display` is exactly 240x320 pixels; every other
/// target size selects landscape before clipped lanes are constructed.
///
/// # Examples
///
/// ```
/// use dashboard_config::Geometry;
/// use dashboard_core::configured_scene::target_geometry;
/// use embedded_graphics::prelude::{Point, Size};
/// use embedded_graphics::primitives::Rectangle;
/// let bounds = Rectangle::new(Point::zero(), Size::new(240, 320));
/// assert_eq!(
///     target_geometry(&bounds),
///     Geometry::Portrait,
///     "native portrait"
/// );
/// ```
#[inline]
#[must_use = "Match layout to the rendering surface"]
pub fn target_geometry<D>(display: &D) -> Geometry
where
    D: Dimensions,
{
    if display.bounding_box().size == Size::new(240, 320) {
        Geometry::Portrait
    } else {
        Geometry::Landscape
    }
}

/// Paints the fixed 240x26 header in `display` from `scene` telemetry,
/// `layout` name/fault status and a complete or hidden `fps` label.
///
/// A fourteen-character view name stays centered below the transport status.
/// See [`every_portrait_gauge_span_flags_draws_bottom_row_and_matches_retained`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/orientation_render.rs).
fn draw_portrait_header<D>(
    display: &mut D,
    scene: &DashboardScene<'_>,
    layout: &Layout<'_>,
    fps: &str,
) where
    D: DrawTarget<Color = Rgb565, Error = Infallible>,
{
    let area = Rectangle::new(Point::zero(), Size::new(240, 26));
    let Ok(()) = display.fill_solid(&area, RED);
    let tiny = MonoTextStyle::new(&FONT_4X6, WHITE);
    let status = if scene.measurements.mode() == DataMode::Demo {
        "DEMO"
    } else {
        scene.status.label()
    };
    let Ok(_) = Text::new(status, Point::new(4, 7), tiny).draw(display);
    if layout.fault {
        let Ok(_) = Text::new("CONFIG!", Point::new(68, 7), tiny).draw(display);
    }
    let Ok(_) = Text::with_text_style(fps, Point::new(235, 7), tiny, RIGHT_ALIGNED).draw(display);
    let Ok(_) = Text::with_text_style(
        layout.name(),
        Point::new(120, 22),
        MonoTextStyle::new(LABEL_FONT, WHITE),
        CENTERED,
    )
    .draw(display);
}

/// Measured portrait content budget. Each text index has an independent lane;
/// overflow is explicit and never removes the primary lane or history area.
///
/// # Examples
///
/// ```
/// use dashboard_core::configured_scene::{PortraitContentLayout, portrait_content_layout};
/// use embedded_graphics::prelude::{Point, Size};
/// use embedded_graphics::primitives::Rectangle;
/// let bounds = Rectangle::new(Point::zero(), Size::new(116, 70));
/// let lanes =
///     portrait_content_layout(bounds, ["42", "", "", "", "", ""], 0, true, true, 0, false);
/// assert!(
///     matches!(
///         lanes,
///         PortraitContentLayout {
///             fits: true,
///             text: _,
///             graph: _,
///             legend: _
///         }
///     ),
///     "digits fit"
/// );
/// assert_eq!(lanes.legend.size.height, 0, "no legends");
/// assert_eq!(lanes.graph.size.height, 16, "history reserve");
/// assert_eq!(lanes.text[0].size.height, 47, "title and history excluded");
/// ```
#[derive(Clone, Copy, Debug)]
pub struct PortraitContentLayout {
    /// Absolute lanes for primary, secondary, average, minimum, maximum and provenance.
    pub text: [Rectangle; 6],
    /// Bottom history lane, zero height when disabled or layout admission failed.
    pub graph: Rectangle,
    /// Reference and band-label rows immediately below the primary lane.
    pub legend: Rectangle,
    /// Original measured layout fits all strings; false can still retain fallback lanes.
    pub fits: bool,
}

/// Measure paired detail strings in `text` and assign `lanes` at the width of `bounds`.
///
/// Return the used height in pixels. With `compact`, equal halves keep two long values visible
/// as fit indicators. The caller has already checked the six 64-byte strings and 320-pixel limit.
///
/// At 116 pixels, oversized paired strings share compact rows to preserve history.
/// See [`compact_numeric_lanes_keep_primary_and_history_with_maximum_warning_content`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/orientation_render.rs).
fn detail_height(
    bounds: Rectangle,
    text: [&str; 6],
    lanes: &mut [Rectangle; 6],
    compact: bool,
) -> u32 {
    let [_, secondary, average, minimum, maximum, provenance] = text;
    let [
        _,
        ref mut second,
        ref mut mean,
        ref mut low,
        ref mut high,
        ref mut source,
    ] = *lanes;
    let width = bounds.size.width;
    let left = bounds.top_left.x;
    let mut offset = 0_u16;
    for (first, first_lane, other) in [
        (secondary, second, Some((provenance, source))),
        (average, mean, None),
        (minimum, low, Some((maximum, high))),
    ] {
        let full = Rectangle::new(Point::new(left, i32::from(offset)), Size::new(width, 7));
        if let Some((last, last_lane)) = other
            && !last.is_empty()
        {
            if first.is_empty() {
                *last_lane = full;
            } else {
                // Both strings have at most 64 bytes, so each width is at most 256.
                let first_width = u32::try_from(first.len()).unwrap_or(u32::MAX).saturating_mul(4);
                let last_width = u32::try_from(last.len()).unwrap_or(u32::MAX).saturating_mul(4);
                let total = first_width.saturating_add(last_width);
                if compact || total.saturating_add(4) <= width {
                    let split = if compact {
                        width.strict_div(2)
                    } else {
                        first_width.strict_add(width.strict_sub(total).strict_div(2))
                    };
                    let remainder = if compact { split } else { width.strict_sub(split) };
                    *first_lane = Rectangle::new(full.top_left, Size::new(split, 7));
                    *last_lane = Rectangle::new(
                        Point::new(left.strict_add(split.cast_signed()), full.top_left.y),
                        Size::new(remainder, 7),
                    );
                } else {
                    *first_lane = full;
                    offset = offset.strict_add(7);
                    *last_lane = Rectangle::new(Point::new(left, i32::from(offset)), full.size);
                }
            }
        } else if first.is_empty() {
            continue;
        } else {
            *first_lane = full;
        }
        offset = offset.strict_add(7);
    }
    u32::from(offset)
}

/// Returns absolute content lanes inside `bounds` for six ASCII `text` strings.
///
/// `warning_rows` is 0..=2, `legend_rows` 0..=4; `graph` reserves 16 pixels,
/// `numeric` selects an 8-pixel rather than 28-pixel primary minimum, and `trend`
/// reserves 12 pixels beside the value. Bounds dimensions must be <=320,
/// origins in -320..=320 and each string <=64 bytes; invalid inputs or an
/// impossible compact height return empty lanes with `fits=false`. Width or
/// original height overflow retains compact lanes but reports `fits=false`.
///
/// # Examples
///
/// ```
/// use dashboard_core::configured_scene::portrait_content_layout;
/// use embedded_graphics::prelude::{Point, Size};
/// use embedded_graphics::primitives::Rectangle;
/// let bounds = Rectangle::new(Point::zero(), Size::new(116, 70));
/// let lanes =
///     portrait_content_layout(bounds, ["42", "", "", "", "", ""], 0, false, true, 0, true);
/// assert_eq!(lanes.text[0].size.width, 104, "leave room for trend");
/// let invalid = portrait_content_layout(bounds, [""; 6], 3, false, true, 0, false);
/// assert!(!invalid.fits, "at most two warning lines");
/// assert_eq!(
///     invalid.text[0].size,
///     Size::zero(),
///     "reject unsupported budget"
/// );
/// ```
#[inline]
#[must_use = "Check the fit and draw the computed lanes"]
pub fn portrait_content_layout(
    bounds: Rectangle,
    text: [&str; 6],
    warning_rows: u32,
    graph: bool,
    numeric: bool,
    legend_rows: u32,
    trend: bool,
) -> PortraitContentLayout {
    let mut layout = portrait_lanes(bounds, text, warning_rows, graph, numeric, legend_rows, trend);
    if layout.fits {
        let primary = layout.text[0];
        let value_size = if numeric {
            primary.size
        } else {
            gauge::value_lane(primary).map_or(Size::zero(), |lane| lane.size)
        };
        layout.fits = fit_value(text[0], value_size, 3).is_some()
            && text.iter().zip(&layout.text).skip(1).all(|(value, lane)| {
                u32::try_from(value.len()).is_ok_and(|bytes| bytes.strict_mul(4) <= lane.size.width)
            });
    }
    layout
}

/// Allocates lanes in pixel `bounds` for six bounded `text` rows, up to two
/// `warning_rows`, four `legend_rows`, and optional `graph` and `trend` space.
///
/// The `numeric` primary needs eight pixels, a gauge needs 28. Invalid inputs return
/// empty lanes. Here `fits` describes original height only. Public admission checks
/// widths separately, while painting fits each string once in its actual lane.
pub(crate) fn portrait_lanes(
    bounds: Rectangle,
    text: [&str; 6],
    warning_rows: u32,
    graph: bool,
    numeric: bool,
    legend_rows: u32,
    trend: bool,
) -> PortraitContentLayout {
    let empty = Rectangle::new(Point::zero(), Size::zero());
    let invalid = PortraitContentLayout {
        text: [empty; 6],
        graph: empty,
        legend: empty,
        fits: false,
    };
    if bounds.size.width > 320
        || bounds.size.height > 320
        || warning_rows > 2
        || legend_rows > 4
        || !(-320_i32..=320_i32).contains(&bounds.top_left.x)
        || !(-320_i32..=320_i32).contains(&bounds.top_left.y)
        || text.iter().any(|value| value.len() > 64)
    {
        return invalid;
    }

    let mut lanes = [empty; 6];
    let top = warning_rows.strict_add(1).strict_mul(7);
    let legend_height = legend_rows.strict_mul(7);
    let graph_height = if graph { 16 } else { 0 };
    let fixed = top.strict_add(legend_height).strict_add(graph_height);
    let minimum = if numeric { 8 } else { 28 };
    let available = bounds.size.height.saturating_sub(fixed);
    let measured = detail_height(bounds, text, &mut lanes, false);
    let fits_height = measured.strict_add(minimum) <= available;
    let detail = if fits_height {
        measured
    } else {
        detail_height(bounds, text, &mut lanes, true)
    };
    if detail.strict_add(minimum) > available {
        return invalid;
    }
    let height = available.strict_sub(detail);
    // Each admitted offset is a sum of nonoverlapping heights bounded by the 320-pixel surface.
    let origin = bounds.top_left;
    let primary_top = origin.y.strict_add(top.cast_signed());
    lanes[0] = Rectangle::new(
        Point::new(origin.x, primary_top),
        Size::new(bounds.size.width.saturating_sub(if trend { 12 } else { 0 }), height),
    );
    let legend_top = primary_top.strict_add(height.cast_signed());
    let details_top = legend_top.strict_add(legend_height.cast_signed());
    for lane in lanes.iter_mut().skip(1) {
        if lane.size.height > 0 {
            lane.top_left.y = lane.top_left.y.strict_add(details_top);
        }
    }
    let legend = Rectangle::new(
        Point::new(origin.x, legend_top),
        Size::new(bounds.size.width, legend_height),
    );
    let graph_lane = Rectangle::new(
        Point::new(origin.x, details_top.strict_add(detail.cast_signed())),
        Size::new(bounds.size.width, graph_height),
    );
    PortraitContentLayout {
        text: lanes,
        graph: graph_lane,
        legend,
        fits: fits_height,
    }
}

/// Paints ASCII `text` centered in `lane` on `display` using `color` and 4x6
/// glyphs.
///
/// Empty text/zero height does nothing and width overflow becomes `FIT!`.
/// Does not create a clip itself; callers supply one. Raster writes are infallible.
///
/// The 4x6 warning text remains clipped within a portrait 1x1 tile.
/// See [`acknowledged_snoozed_and_stale_latch_badges_fit_every_style_span_and_both_buffers`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/widget_warnings.rs).
pub(crate) fn compact_text<D>(
    display: &mut D,
    text: &str,
    lane: Rectangle,
    color: Rgb565,
) where
    D: DrawTarget<Color = Rgb565, Error = Infallible>,
{
    if text.is_empty() || lane.size.height == 0 {
        return;
    }
    let visible = if text
        .len()
        .checked_mul(4)
        .is_some_and(|length| u32::try_from(length).is_ok_and(|width| width <= lane.size.width))
    {
        text
    } else {
        "FIT!"
    };
    let Ok(_) = Text::with_text_style(
        visible,
        Point::new(lane.center().x, lane.top_left.y.strict_add(5)),
        MonoTextStyle::new(&FONT_4X6, color),
        CENTERED,
    )
    .draw(display);
}

/// Paint the portrait title and `warning_rows` badge rows from `paint` on clipped `display`.
///
/// A stale latched portrait widget keeps a second line for data quality.
/// See [`acknowledged_snoozed_and_stale_latch_badges_fit_every_style_span_and_both_buffers`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/widget_warnings.rs).
fn portrait_header<D>(
    display: &mut D,
    paint: &ScalarPaint<'_>,
    warning_rows: u32,
) where
    D: DrawTarget<Color = Rgb565, Error = Infallible>,
{
    let interior = paint.interior;
    let palette = paint.palette;
    compact_text(
        display,
        &paint.widget.label,
        Rectangle::new(interior.top_left, Size::new(interior.size.width, 7)),
        paint.foreground(palette.label),
    );
    if warning_rows == 0 {
        return;
    }
    let lane = Rectangle::new(
        Point::new(interior.top_left.x, interior.top_left.y.strict_add(7)),
        Size::new(interior.size.width, warning_rows.strict_mul(7)),
    );
    let Ok(()) = display.fill_solid(&lane, panel_color(palette.warning.background));
    let color = panel_color(palette.warning.foreground);
    compact_text(display, paint.indication.marker.label(), lane, color);
    if paint.indication.unavailable {
        compact_text(
            display,
            if paint.quality == Quality::Stale {
                "DATA STALE"
            } else {
                "UNAVAILABLE"
            },
            Rectangle::new(
                Point::new(lane.top_left.x, lane.top_left.y.strict_add(7)),
                Size::new(lane.size.width, 7),
            ),
            color,
        );
    }
}

/// Render scalar `text` in portrait on clipped `display` with `paint` supplying snapshot and palette.
///
/// Even with a warning and statistics, the ten-second plot keeps visible curve rows.
/// See [`portrait_numeric_history_keeps_curve_variation_separate_from_duration`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/orientation_render.rs).
fn draw_portrait_widget<D>(
    display: &mut D,
    paint: &ScalarPaint<'_>,
    text: &CellText,
) where
    D: DrawTarget<Color = Rgb565, Error = Infallible>,
{
    let valid = paint.quality == Quality::Valid;
    let widget = paint.widget;
    let palette = paint.palette;
    let interior = paint.interior;
    let warning_rows = if paint.indication.marker == WarningMarker::None {
        0
    } else {
        1_u32.strict_add(u32::from(paint.indication.unavailable))
    };
    let (reference, bands) = paint.legend();
    let lanes = portrait_lanes(
        interior,
        text.0.each_ref().map(heapless::String::as_str),
        warning_rows,
        valid && widget.shows_graph(),
        widget.gauge.kind.is_numeric(),
        bands.strict_add(u32::from(reference)),
        widget.shows_trend(),
    );
    portrait_header(display, paint, warning_rows);
    let primary = text.0[0].as_str();
    if widget.gauge.kind.is_numeric() {
        ValueRun::new(primary, paint.outline).draw_or_error(display, lanes.text[0], 3, paint.foreground(palette.value));
    } else {
        paint.gauge(display, primary, lanes.text[0], panel_color(palette.track));
    }
    if valid
        && widget.shows_trend()
        && let Some(rising) = paint
            .scene
            .measurements
            .sensor(paint.sensor)
            .get_trend_at(paint.scene.now_ms)
    {
        draw_trend_arrow(
            display,
            interior
                .top_left
                .x
                .strict_add(interior.size.width.cast_signed())
                .strict_sub(6),
            lanes.text[0].top_left.y.strict_add(4),
            rising,
            paint.foreground(palette.trend),
        );
    }
    for (index, (row, lane)) in text.iter().zip(lanes.text).enumerate().skip(1) {
        compact_text(display, row, lane, paint.detail_color(index));
    }
    let mut legend = lanes.legend;
    legend.size.height = 7;
    if reference {
        compact_text(
            display,
            if paint.decorations.reference_mode == ReferenceMode::Zero {
                "REF ZERO"
            } else {
                "REF MANUAL"
            },
            legend,
            paint.foreground(palette.label),
        );
        legend.top_left.y = legend.top_left.y.strict_add(7);
    }
    if bands > 0 {
        for band in paint.decorations.bands() {
            compact_text(display, band.label(), legend, panel_color(band.color));
            legend.top_left.y = legend.top_left.y.strict_add(7);
        }
    }
    if lanes.graph.size.height > 0 {
        paint.history(display, lanes.graph);
    }
}

#[cfg(test)]
mod tests {
    //! Diagnostic renders must reject incomplete preparation before touching panel pixels.
    use dashboard_config::{default_config, validate};
    use embedded_graphics::pixelcolor::Rgb565;
    use embedded_graphics::prelude::RgbColor as _;

    use super::{DashboardScene, Layout, draw_diagnostic_widget};
    use crate::acquisition::AcquisitionOwner;
    use crate::display::{FrameBuffer, St7789Renderer};
    use crate::readouts::PresentationState;
    use crate::redraw::FpsMode;
    use crate::vehicle_status::VehicleStatus;

    /// A frame prepared for a missing view cannot supply widget zero of the default view.
    ///
    /// # Errors
    ///
    /// Returns an error if the built-in overview disappears or a diagnostic render alters the surface.
    #[test]
    fn missing_prepared_slot_preserves_pixels() -> Result<(), (&'static str, Option<dashboard_config::ValidationError>)>
    {
        let config = validate(default_config()).map_err(|error| ("invalid default", Some(error)))?;
        let layout = Layout::new(&config, 1, false).ok_or(("missing overview", None))?;
        let widget = layout.widget(0).ok_or(("missing widget", None))?;
        let snapshot = AcquisitionOwner::demo().snapshot();
        let mut state = PresentationState::new();
        let readings = state.prepare(&config, &snapshot, 0, 0, false);
        let scene = DashboardScene {
            readings: Some(&readings),
            layout: Some(layout),
            measurements: &snapshot,
            now_ms: 0,
            status: VehicleStatus::Demo,
            blink_on: true,
            boost_psi: false,
            fps_mode: FpsMode::Combined,
            fps_instant: 0.0,
            fps_average: 0.0,
            backgrounds: [Rgb565::BLACK; 8],
            overlay: None,
        };
        let mut frame = FrameBuffer::new();
        frame.fill(0x55);
        draw_diagnostic_widget(&mut St7789Renderer::new(&mut frame), &scene, 0, widget.colors, &[]);
        if frame.iter().all(|byte| *byte == 0x55) {
            Ok(())
        } else {
            Err(("incomplete reading changed panel pixels", None))
        }
    }
}
