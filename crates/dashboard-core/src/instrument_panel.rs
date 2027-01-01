//! Hardware-independent dashboard scene used by the device and replay tests.
//!
//! # Examples
//!
//! ```
//! use dashboard_core::acquisition::AcquisitionOwner;
//! use dashboard_core::dashboard::DashboardScene;
//! use dashboard_core::render::FpsMode;
//! use dashboard_core::vehicle_status::VehicleStatus;
//! use embedded_graphics::pixelcolor::Rgb565;
//! use embedded_graphics::prelude::RgbColor as _;
//! let snapshot = AcquisitionOwner::demo().snapshot();
//! let scene = DashboardScene {
//!     readings: None,
//!     layout: None,
//!     measurements: &snapshot,
//!     status: VehicleStatus::Demo,
//!     now_ms: 0,
//!     blink_on: true,
//!     boost_psi: false,
//!     fps_mode: FpsMode::Off,
//!     fps_instant: 0.0,
//!     fps_average: 0.0,
//!     backgrounds: [Rgb565::BLACK; 8],
//!     overlay: None,
//! };
//!
//! assert_eq!(
//!     scene.cell_sensor(1),
//!     Some(7),
//!     "second legacy slot is lambda"
//! );
//! ```
use core::array::from_fn;
use core::convert::Infallible;
use core::fmt;

use dashboard_config::{ConfigCacheIdentity, Geometry, Placement};
use embedded_graphics::mono_font::MonoTextStyle;
use embedded_graphics::mono_font::ascii::FONT_4X6;
use embedded_graphics::pixelcolor::Rgb565;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::Rectangle;
use embedded_graphics::text::Text;

use crate::GraphCacheIdentity;
use crate::acquisition::DashboardSnapshot;
use crate::alarms::{Alerts, RuleIndex};
use crate::backlight::Brightness;
use crate::config::{COL_WIDTH, HEADER_HEIGHT, ROW_HEIGHT};
use crate::configured_scene::{self, Layout};
use crate::cylinders::Cylinder;
use crate::pages::Page;
use crate::readouts::{DisplayReadings, Unit};
use crate::redraw::{FpsMode, FpsText, format_fps};
use crate::samples::{DataMode, Quality, SensorId, Source};
use crate::sensor_state::SensorSnapshot;
use crate::thresholds::BOOST_EASTER_EGG_BAR;
use crate::ui::{BLACK, CENTERED, LABEL_STYLE_WHITE, VALUE_STYLE_WHITE, WHITE};
use crate::vehicle_status::VehicleStatus;
use crate::view_state::{PopupText, WarningPage};
use crate::widgets::cell_text::{self, CellText};
use crate::widgets::primitives::ValueOutline;
use crate::widgets::{
    BoostDisplay,
    CellBounds,
    CellStyle,
    SensorDisplayData,
    draw_batt_cell,
    draw_boost_cell,
    draw_boost_unit_popup,
    draw_brightness_popup,
    draw_critical_popup,
    draw_dividers,
    draw_formatted_status_header,
    draw_fps_toggle_popup,
    draw_lambda_cell,
    draw_reset_popup,
    draw_temp_cell,
    draw_view_popup,
    draw_warning_page,
    gauge,
    ignition,
    primitives,
    temp_uses_medium_font,
    value_text,
};

/// Legacy cell-to-SensorId index map: boost, lambda, battery, coolant, oil, DSG, IAT, EGT.
pub const CELL_SENSORS: [usize; 8] = [0, 7, 6, 2, 1, 3, 4, 5];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Immutable popup content, captured together with the frame's presentation identity.
///
/// # Examples
///
/// ```
/// use dashboard_core::dashboard::Overlay;
/// use dashboard_core::samples::SensorId;
///
/// let warning = Overlay::Critical(SensorId::Water, false);
/// assert_eq!(warning.warning_phase(), Some(false), "active warning phase");
/// assert_eq!(Overlay::Reset.warning_phase(), None, "reset is feedback");
/// ```
pub enum Overlay {
    /// Producer-confirmed statistics reset feedback.
    Reset,
    /// Selected FPS-label mode feedback.
    Fps(
        /// Mode whose static label is shown.
        FpsMode,
    ),
    /// Physical boost-unit preference feedback.
    BoostUnit(
        /// True selects PSI, false selects bar.
        bool,
    ),
    /// Requested brightness feedback; completion timing remains external.
    Brightness(
        /// Selected Full/Dim/Off or Debug percentage state.
        Brightness,
    ),
    /// Legacy one-sensor warning page.
    Critical(
        /// Canonical sensor receiving the warning.
        SensorId,
        /// Captured blink phase, not evaluated by the renderer.
        bool,
    ),
    /// A single warning message, possibly shared by multiple cylinders.
    SingleWarning(
        /// Captured text, status, palette, page number and acknowledgment mask.
        WarningPage<1>,
    ),
    /// Configured warning list with rule mask and status rows.
    Warnings(
        /// Immutable page content selected by the warning pager.
        WarningPage,
    ),
    /// Named-view selection feedback.
    View(
        /// Bounded validated view name.
        PopupText,
    ),
}

impl Overlay {
    /// Return `page` with only the rows needed for rendering. Preserve every
    /// rule bit and the original blink phase, including for cylinder groups.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::dashboard::Overlay;
    /// use dashboard_core::view_state::WarningPage;
    ///
    /// let page = WarningPage::palette_sample(dashboard_config::WarningColors::default(), false);
    /// let overlay = Overlay::warnings(page);
    /// assert!(
    ///     matches!(overlay, Overlay::SingleWarning(_)),
    ///     "compact warning page"
    /// );
    /// assert_eq!(
    ///     overlay.warning_phase(),
    ///     Some(false),
    ///     "blink phase survives compaction"
    /// );
    /// ```
    #[must_use = "capture alone does not display or acknowledge the warning"]
    #[inline]
    pub const fn warnings(page: WarningPage) -> Self {
        match page.single() {
            Some(single) => Self::SingleWarning(single),
            None => Self::Warnings(page),
        }
    }

    /// Return the acknowledgment mask of the captured configured page. Legacy
    /// warnings and user feedback have no configured rule identity.
    ///
    /// A compact warning retains the complete rule mask. See
    /// [`only_warning_overlays_retain_rules`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/instrument_panel.rs).
    pub(crate) const fn warning_rules(self) -> Option<u64> {
        match self {
            Self::SingleWarning(page) => Some(page.rules()),
            Self::Warnings(page) => Some(page.rules()),
            Self::Reset
            | Self::Fps(_)
            | Self::BoostUnit(_)
            | Self::Brightness(_)
            | Self::Critical(..)
            | Self::View(_) => None,
        }
    }

    /// Returns the permitted overlay for screen `page`: Dashboard prefers `user`
    /// over configured `warning`, Debug permits only percentage brightness feedback,
    /// and Logs permits none. Does not select another warning or mutate timing.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::dashboard::Overlay;
    /// use dashboard_core::pages::Page;
    ///
    /// assert_eq!(
    ///     Overlay::configured_for_page(Page::Logs, Some(Overlay::Reset), None),
    ///     None,
    ///     "logs reject feedback"
    /// );
    /// ```
    #[must_use = "apply the selected overlay to the requested screen"]
    #[inline]
    pub fn configured_for_page(
        page: Page,
        user: Option<Self>,
        warning: Option<WarningPage>,
    ) -> Option<Self> {
        match page {
            Page::Dashboard => user.or_else(|| warning.map(Self::warnings)),
            Page::Debug => user.filter(|overlay| matches!(overlay, Self::Brightness(Brightness::Percent(_)))),
            Page::Logs => None,
        }
    }

    /// Returns the captured blink phase for warning overlays, otherwise `None`.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::dashboard::Overlay;
    /// use dashboard_core::samples::SensorId;
    ///
    /// let popup = Overlay::Critical(SensorId::Egt, true);
    /// assert_eq!(popup.warning_phase(), Some(true), "active blink phase");
    /// assert_eq!(Overlay::Reset.warning_phase(), None, "reset has no phase");
    /// ```
    #[must_use = "use the captured phase to synchronize the warning indicator"]
    #[inline]
    pub const fn warning_phase(self) -> Option<bool> {
        match self {
            Self::Critical(_, phase) => Some(phase),
            Self::SingleWarning(page) => Some(page.blink()),
            Self::Warnings(page) => Some(page.blink()),
            Self::Reset | Self::Fps(_) | Self::BoostUnit(_) | Self::Brightness(_) | Self::View(_) => None,
        }
    }

    /// Returns `user` feedback if present, otherwise the highest-priority legacy
    /// sensor in `alerts` with captured phase `blink`, or `None` without alerts.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::alarms::Alerts;
    /// use dashboard_core::dashboard::Overlay;
    ///
    /// let popup = Overlay::prioritize(Some(Overlay::Reset), Alerts::DISABLED, true);
    /// assert_eq!(popup, Some(Overlay::Reset), "user feedback wins");
    /// assert_eq!(
    ///     Overlay::prioritize(None, Alerts::DISABLED, true),
    ///     None,
    ///     "disabled alerts"
    /// );
    /// ```
    #[must_use = "prioritizing alerts does not display the resulting overlay"]
    #[inline]
    pub fn prioritize(
        user: Option<Self>,
        alerts: Alerts,
        blink: bool,
    ) -> Option<Self> {
        user.or_else(|| alerts.priority().map(|id| Self::Critical(id, blink)))
    }

    /// Warnings belong to the dashboard; diagnostic pages stay unobstructed.
    /// Returns policy for screen `page`, prioritizing `user` over `alerts` on
    /// Dashboard with warning phase `blink`; Debug allows only percentage brightness,
    /// and Logs suppresses every overlay.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::alarms::Alerts;
    /// use dashboard_core::dashboard::Overlay;
    /// use dashboard_core::pages::Page;
    ///
    /// let popup = Overlay::for_page(Page::Debug, Some(Overlay::Reset), Alerts::DISABLED, false);
    /// assert_eq!(popup, None, "debug rejects reset");
    /// ```
    #[must_use = "apply the selected feedback to the requested screen"]
    #[inline]
    pub fn for_page(
        page: Page,
        user: Option<Self>,
        alerts: Alerts,
        blink: bool,
    ) -> Option<Self> {
        match page {
            Page::Dashboard => Self::prioritize(user, alerts, blink),
            Page::Debug => user.filter(|overlay| matches!(overlay, Self::Brightness(Brightness::Percent(_)))),
            Page::Logs => None,
        }
    }

    /// Draws this captured popup into an infallible software surface `display`.
    /// Does not acknowledge warning visibility, start timers or alter hardware state.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::dashboard::Overlay;
    /// use dashboard_core::display::{FrameBuffer, St7789Renderer};
    ///
    /// let mut frame = FrameBuffer::new();
    /// Overlay::Reset.draw(&mut St7789Renderer::new(&mut frame));
    /// assert!(frame.iter().any(|byte| *byte != 0), "visible reset overlay");
    /// ```
    #[inline]
    pub fn draw<D>(
        self,
        display: &mut D,
    ) where
        D: DrawTarget<Color = Rgb565, Error = Infallible>,
    {
        match self {
            Self::Reset => draw_reset_popup(display),
            Self::Fps(mode) => draw_fps_toggle_popup(display, mode),
            Self::BoostUnit(psi) => draw_boost_unit_popup(display, psi),
            Self::Brightness(value) => draw_brightness_popup(display, value),
            Self::Critical(sensor, blink) => draw_critical_popup(display, sensor, blink),
            Self::SingleWarning(page) => draw_warning_page(display, page),
            Self::Warnings(page) => draw_warning_page(display, page),
            Self::View(name) => draw_view_popup(display, name.as_str()),
        }
    }
}

/// Borrowed immutable inputs for one frame; caller binds layout/readings/snapshot,
/// clock and geometry coherently before rendering or retaining cache keys.
///
/// # Examples
///
/// ```
/// use dashboard_core::acquisition::AcquisitionOwner;
/// use dashboard_core::dashboard::DashboardScene;
/// use dashboard_core::render::FpsMode;
/// use dashboard_core::vehicle_status::VehicleStatus;
/// use embedded_graphics::pixelcolor::Rgb565;
/// use embedded_graphics::prelude::RgbColor as _;
/// let snapshot = AcquisitionOwner::demo().snapshot();
/// let scene = DashboardScene {
///     readings: None,
///     layout: None,
///     measurements: &snapshot,
///     status: VehicleStatus::Demo,
///     now_ms: 0,
///     blink_on: true,
///     boost_psi: false,
///     fps_mode: FpsMode::Off,
///     fps_instant: 0.0,
///     fps_average: 0.0,
///     backgrounds: [Rgb565::BLACK; 8],
///     overlay: None,
/// };
///
/// assert_eq!(scene.cell_sensor(0), Some(0), "boost first");
/// assert!(
///     scene.configured_text(0).is_none(),
///     "no configured text in a legacy scene"
/// );
/// ```
pub struct DashboardScene<'frame> {
    /// Prepared once per configured frame; None uses raw snapshot fallbacks, including legacy fixtures.
    pub readings: Option<&'frame DisplayReadings<'frame>>,
    /// None retains the original fixed scene for historical replay contracts.
    /// Device and browser use the same validated configurable path.
    pub layout: Option<Layout<'frame>>,
    /// Raw coherent acquisition snapshot, retained for quality, warnings, history and extrema.
    pub measurements: &'frame DashboardSnapshot,
    /// Already derived source/adapter status for header display.
    pub status: VehicleStatus,
    /// Monotonic presentation/freshness clock in milliseconds.
    pub now_ms: u64,
    /// Captured warning/decorative blink phase, shared across all cells in this frame.
    pub blink_on: bool,
    /// Physical boost-unit preference; fixed configured units remain independent.
    pub boost_psi: bool,
    /// Header FPS-label selection.
    pub fps_mode: FpsMode,
    /// Instantaneous completed-transfer rate per second; invalid values display unavailable.
    pub fps_instant: f32,
    /// Window-average completed-transfer rate per second; not scanout FPS.
    pub fps_average: f32,
    /// Colors already evaluated by the time-based transition owner, in cell order.
    pub backgrounds: [Rgb565; 8],
    /// Already selected configured overlay; legacy scenes additionally derive raw warning priority.
    pub overlay: Option<Overlay>,
}

impl fmt::Debug for DashboardScene<'_> {
    /// Write the clock and display policy to `f` without exposing vehicle samples.
    ///
    /// # Errors
    ///
    /// Return the first write error. No rendering or transfer occurs.
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("DashboardScene")
            .field("now_ms", &self.now_ms)
            .field("blink_on", &self.blink_on)
            .field("boost_psi", &self.boost_psi)
            .finish_non_exhaustive()
    }
}
impl DashboardScene<'_> {
    /// Returns visible warning marker/stale/blink state for configured slot `cell`
    /// at the scene's effective `quality`.
    ///
    /// Uses prepared eligibility when supplied, otherwise raw snapshot rules at the
    /// scene clock; missing layout/rule/prepared slot returns `None`.
    ///
    /// Blinking a warning preserves unavailability. See
    /// [`ordinary_unacknowledged_warning_keeps_blink_and_unavailability`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/widget_warnings.rs).
    pub(crate) fn widget_warning(
        &self,
        cell: usize,
        quality: Quality,
    ) -> Option<configured_scene::WidgetWarning> {
        let eligibility = match self.readings {
            Some(readings) => readings.widget(cell)?.warning,
            None => {
                self.measurements
                    .warning_eligibility(RuleIndex::new(self.layout.as_ref()?.rule_index(cell)?)?, self.now_ms)
            }
        };
        Some(configured_scene::WidgetWarning::new(
            eligibility,
            quality == Quality::Valid,
            self.blink_on,
        ))
    }

    /// Returns exact visible text lanes for configured slot `cell`, using prepared
    /// current value when present and raw snapshot statistics. Missing layout/widget/
    /// prepared slot returns `None`; units follow configuration and the physical toggle.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// use dashboard_core::configured_scene::Layout;
    /// use dashboard_core::dashboard::DashboardScene;
    /// use dashboard_core::render::FpsMode;
    /// use dashboard_core::vehicle_status::VehicleStatus;
    /// use embedded_graphics::pixelcolor::Rgb565;
    /// use embedded_graphics::prelude::RgbColor as _;
    /// let snapshot = AcquisitionOwner::new().snapshot();
    /// let admission = validate(default_config());
    /// assert!(admission.is_ok(), "default configuration");
    /// if let Ok(config) = admission {
    ///     let scene = DashboardScene {
    ///         readings: None,
    ///         layout: Layout::new(&config, 1, false),
    ///         measurements: &snapshot,
    ///         status: VehicleStatus::Demo,
    ///         now_ms: 0,
    ///         blink_on: true,
    ///         boost_psi: false,
    ///         fps_mode: FpsMode::Off,
    ///         fps_instant: 0.0,
    ///         fps_average: 0.0,
    ///         backgrounds: [Rgb565::BLACK; 8],
    ///         overlay: None,
    ///     };
    ///
    ///     assert!(scene.configured_text(0).is_some(), "first configured cell");
    ///     assert!(scene.configured_text(8).is_none(), "missing cell");
    /// }
    /// ```
    #[inline]
    #[must_use = "draw the formatted cell lanes"]
    pub fn configured_text(
        &self,
        cell: usize,
    ) -> Option<CellText> {
        let layout = self.layout.as_ref()?;
        let widget = layout.widget(cell)?;
        let Some(channel) = widget.channel.scalar() else {
            return Some(ignition::text(widget, self.measurements, self.now_ms));
        };
        let current = match self.readings {
            Some(readings) => readings.widget(cell)?.value,
            None => self.measurements.value_at(SensorId::from_channel(channel), self.now_ms),
        };
        Some(configured_scene::widget_text_with_value(
            widget,
            self.measurements,
            self.now_ms,
            self.boost_psi,
            layout.configuration().stoich(),
            &layout.configuration().config().fuel,
            current,
        ))
    }

    /// Returns converted current/scale/raw-held-peak data for configured slot `cell`.
    /// Prepared current/peak values are preferred; fallback uses the widget's global
    /// rule index. Missing layout/widget/prepared slot returns `None`; unavailable
    /// measurements remain absent inside an otherwise valid reading. Cylinder groups
    /// return None because they have four observations and no scalar gauge.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// use dashboard_core::configured_scene::Layout;
    /// use dashboard_core::dashboard::DashboardScene;
    /// use dashboard_core::render::FpsMode;
    /// use dashboard_core::vehicle_status::VehicleStatus;
    /// use embedded_graphics::pixelcolor::Rgb565;
    /// use embedded_graphics::prelude::RgbColor as _;
    /// let snapshot = AcquisitionOwner::new().snapshot();
    /// let admission = validate(default_config());
    /// assert!(admission.is_ok(), "default configuration");
    /// if let Ok(config) = admission {
    ///     let scene = DashboardScene {
    ///         readings: None,
    ///         layout: Layout::new(&config, 1, false),
    ///         measurements: &snapshot,
    ///         status: VehicleStatus::Demo,
    ///         now_ms: 0,
    ///         blink_on: true,
    ///         boost_psi: false,
    ///         fps_mode: FpsMode::Off,
    ///         fps_instant: 0.0,
    ///         fps_average: 0.0,
    ///         backgrounds: [Rgb565::BLACK; 8],
    ///         overlay: None,
    ///     };
    ///
    ///     assert!(scene.gauge_reading(0).is_some(), "first configured cell");
    ///     assert!(scene.gauge_reading(8).is_none(), "missing cell");
    /// }
    /// ```
    #[inline]
    #[must_use = "use the qualified scale and markers"]
    pub fn gauge_reading(
        &self,
        cell: usize,
    ) -> Option<gauge::Reading> {
        let layout = self.layout.as_ref()?;
        let widget = layout.widget(cell)?;
        let channel = widget.channel.scalar()?;
        let (value, peak) = match self.readings {
            Some(readings) => {
                let reading = readings.widget(cell)?;
                (reading.value, reading.peak)
            }
            None => {
                (
                    self.measurements.value_at(SensorId::from_channel(channel), self.now_ms),
                    self.measurements
                        .peak_at(RuleIndex::new(layout.rule_index(cell)?)?, self.now_ms),
                )
            }
        };
        Some(gauge::Reading::presented(
            widget,
            self.measurements,
            value,
            peak,
            Unit::resolve(widget.advanced.readout, self.boost_psi),
            layout.configuration().stoich(),
        ))
    }

    /// Returns the canonical sensor index for visible slot `cell`, or `None` beyond
    /// the configured view/legacy eight cells or for a four-cylinder group.
    /// Configured order follows the validated widget table; groups never borrow a scalar identity.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// use dashboard_core::dashboard::DashboardScene;
    /// use dashboard_core::render::FpsMode;
    /// use dashboard_core::vehicle_status::VehicleStatus;
    /// use embedded_graphics::pixelcolor::Rgb565;
    /// use embedded_graphics::prelude::RgbColor as _;
    /// let snapshot = AcquisitionOwner::demo().snapshot();
    /// let scene = DashboardScene {
    ///     readings: None,
    ///     layout: None,
    ///     measurements: &snapshot,
    ///     status: VehicleStatus::Demo,
    ///     now_ms: 0,
    ///     blink_on: true,
    ///     boost_psi: false,
    ///     fps_mode: FpsMode::Off,
    ///     fps_instant: 0.0,
    ///     fps_average: 0.0,
    ///     backgrounds: [Rgb565::BLACK; 8],
    ///     overlay: None,
    /// };
    ///
    /// assert_eq!(scene.cell_sensor(2), Some(6), "battery index");
    /// assert_eq!(scene.cell_sensor(8), None, "no ninth slot");
    /// ```
    #[inline]
    #[must_use = "use the matched sensor index"]
    pub fn cell_sensor(
        &self,
        cell: usize,
    ) -> Option<usize> {
        let id = self.sensor_id(cell)?;
        SensorId::ALL.iter().position(|candidate| *candidate == id)
    }

    /// Return the scalar source at `cell` in configured order or legacy grid
    /// order. Invalid slots and cylinder groups have no scalar identity.
    ///
    /// Slot two selects battery and slot eight has no source. See
    /// [`legacy_sensor_order_and_invalid_indices`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/instrument_panel.rs).
    fn sensor_id(
        &self,
        cell: usize,
    ) -> Option<SensorId> {
        if let Some(layout) = self.layout.as_ref() {
            return layout.widget(cell)?.channel.scalar().map(SensorId::from_channel);
        }
        SensorId::ALL.get(*CELL_SENSORS.get(cell)?).copied()
    }

    /// Draws this scene's configured or legacy header into the software surface
    /// `display`. Caller uses the same native geometry as the frame's layout.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// use dashboard_core::dashboard::DashboardScene;
    /// use dashboard_core::display::{FrameBuffer, St7789Renderer};
    /// use dashboard_core::render::FpsMode;
    /// use dashboard_core::vehicle_status::VehicleStatus;
    /// use embedded_graphics::pixelcolor::Rgb565;
    /// use embedded_graphics::prelude::RgbColor as _;
    /// let snapshot = AcquisitionOwner::demo().snapshot();
    /// let scene = DashboardScene {
    ///     readings: None,
    ///     layout: None,
    ///     measurements: &snapshot,
    ///     status: VehicleStatus::Demo,
    ///     now_ms: 0,
    ///     blink_on: true,
    ///     boost_psi: false,
    ///     fps_mode: FpsMode::Off,
    ///     fps_instant: 0.0,
    ///     fps_average: 0.0,
    ///     backgrounds: [Rgb565::BLACK; 8],
    ///     overlay: None,
    /// };
    ///
    /// let mut frame = FrameBuffer::new();
    /// let mut target = St7789Renderer::new(&mut frame);
    /// scene.draw_header(&mut target);
    /// assert_eq!(
    ///     frame.as_slice().get(..2),
    ///     Some([0xF8_u8, 0].as_slice()),
    ///     "red header"
    /// );
    /// ```
    #[inline]
    pub fn draw_header<D>(
        &self,
        display: &mut D,
    ) where
        D: DrawTarget<Color = Rgb565, Error = Infallible>,
    {
        self.formatted_header(display, &format_fps(self.fps_mode, self.fps_instant, self.fps_average));
    }

    /// Paints the scene header into `display` using its already formatted `fps` label,
    /// including an empty label when the mode is off.
    fn formatted_header<D>(
        &self,
        display: &mut D,
        fps: &FpsText,
    ) where
        D: DrawTarget<Color = Rgb565, Error = Infallible>,
    {
        if let Some(layout) = self.layout.as_ref() {
            configured_scene::draw_header(display, self, layout, fps);
            return;
        }
        draw_formatted_status_header(display, self.measurements.mode(), self.status, fps);
    }

    /// Clears and draws visible slot `cell` into `display`, clipped to its own
    /// configured/legacy bounds; invalid slots are inert. Unqualified values show
    /// explicit unavailable text, not zero. Raster writes are infallible and no
    /// warning/history/smoothing state is mutated during drawing.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// use dashboard_core::dashboard::DashboardScene;
    /// use dashboard_core::display::{FrameBuffer, St7789Renderer};
    /// use dashboard_core::render::FpsMode;
    /// use dashboard_core::vehicle_status::VehicleStatus;
    /// use embedded_graphics::pixelcolor::Rgb565;
    /// use embedded_graphics::prelude::RgbColor as _;
    /// let snapshot = AcquisitionOwner::demo().snapshot();
    /// let scene = DashboardScene {
    ///     readings: None,
    ///     layout: None,
    ///     measurements: &snapshot,
    ///     status: VehicleStatus::Demo,
    ///     now_ms: 0,
    ///     blink_on: true,
    ///     boost_psi: false,
    ///     fps_mode: FpsMode::Off,
    ///     fps_instant: 0.0,
    ///     fps_average: 0.0,
    ///     backgrounds: [Rgb565::BLACK; 8],
    ///     overlay: None,
    /// };
    ///
    /// let mut frame = FrameBuffer::new();
    /// let mut target = St7789Renderer::new(&mut frame);
    /// scene.draw_cell(&mut target, 0);
    /// assert!(
    ///     frame.iter().any(|byte| *byte != 0),
    ///     "unavailable boost still draws a label"
    /// );
    /// ```
    #[inline]
    pub fn draw_cell<D>(
        &self,
        display: &mut D,
        cell: usize,
    ) where
        D: DrawTarget<Color = Rgb565, Error = Infallible>,
    {
        if let Some(layout) = self.layout.as_ref() {
            configured_scene::draw_widget(display, self, cell, layout, None);
            return;
        }
        let Some(sensor) = self.sensor_id(cell) else {
            return;
        };
        if configured_scene::target_geometry(display) == Geometry::Portrait {
            self.draw_portrait(display, cell, sensor);
        } else {
            self.draw_landscape(display, cell, sensor);
        }
    }

    /// Draw a known legacy `cell` and its `sensor` on portrait `display`.
    /// Each content lane and its history share one clipped two-column interior.
    ///
    /// Missing portrait values retain a visible unavailable marker. See
    /// [`portrait_fallback_missing_samples_keep_primary_marker_in_every_cell`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/orientation_render.rs).
    fn draw_portrait<D>(
        &self,
        display: &mut D,
        cell: usize,
        sensor: SensorId,
    ) where
        D: DrawTarget<Color = Rgb565, Error = Infallible>,
    {
        let Ok(slot) = u8::try_from(cell) else {
            return;
        };
        let row = slot.strict_div(2);
        let geometry = Geometry::Portrait;
        let (Some(first), Some(last)) = (geometry.row_edge(row), geometry.row_edge(row.strict_add(1))) else {
            return;
        };
        let top = i32::from(first);
        let bounds = Rectangle::new(
            Point::new(if slot.is_multiple_of(2) { 2 } else { 122 }, top.strict_add(2)),
            Size::new(116, u32::from(last).strict_sub(u32::from(first)).strict_sub(4)),
        );
        let mut target = display.clipped(&bounds);
        let Some(key) = self.cell_key(cell) else {
            return;
        };
        let Ok(()) = target.clear(key.background);
        let CellText(mut text) = key.text;
        if key.quality != Quality::Valid {
            text[0] = cell_text::label("--");
            text[5] = cell_text::label(key.quality.label());
        }
        let graph = cell != 0 && key.quality == Quality::Valid;
        let lanes = configured_scene::portrait_lanes(
            bounds,
            text.each_ref().map(heapless::String::as_str),
            0,
            graph,
            true,
            0,
            key.trend.is_some(),
        );
        let style = MonoTextStyle::new(&FONT_4X6, WHITE);
        let Ok(_) = Text::with_text_style(
            sensor.label(),
            Point::new(bounds.center().x, top.strict_add(7)),
            style,
            CENTERED,
        )
        .draw(&mut target);
        value_text::draw_fixed_value(&mut target, &text[0], lanes.text[0], 2, WHITE);
        for (label, lane) in text.iter().zip(lanes.text).skip(1) {
            configured_scene::compact_text(&mut target, label, lane, WHITE);
        }
        if let Some(rising) = key.trend {
            primitives::draw_trend_arrow(
                &mut target,
                bounds.top_left.x.strict_add(110),
                lanes.text[0].top_left.y.strict_add(4),
                rising,
                WHITE,
            );
        }
        if graph {
            let history = self.measurements.sensor(sensor).history();
            primitives::draw_history_graph(&mut target, lanes.graph, history, history.bounds(), |_| WHITE);
        }
    }

    /// Paint one legacy `cell` with its `sensor` on landscape `display`.
    /// The one-pixel divider inset clips even a large numeric label.
    ///
    /// Removing an overlay restores all eight cells. See
    /// [`scene_cell_order_and_overlay_removal_match_a_fresh_frame`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/dashboard_scene.rs).
    fn draw_landscape<D>(
        &self,
        display: &mut D,
        cell: usize,
        sensor: SensorId,
    ) where
        D: DrawTarget<Color = Rgb565, Error = Infallible>,
    {
        let state = self.measurements.sensor(sensor);
        let value = state.value().unwrap_or(0.0);
        let maximum = state.maximum().unwrap_or(0.0);
        let Ok(slot) = u32::try_from(cell) else {
            return;
        };
        let left = slot.strict_rem(4).strict_mul(COL_WIDTH);
        let top = HEADER_HEIGHT.strict_add(slot.strict_div(4).strict_mul(ROW_HEIGHT));
        // A retained cell must own all of its old glyph pixels and must never
        // overwrite a neighbor, even with a long signed or malformed value.
        let bounds = Rectangle::new(
            Point::new(left.cast_signed().strict_add(1), top.cast_signed().strict_add(1)),
            Size::new(COL_WIDTH.strict_sub(2), ROW_HEIGHT.strict_sub(2)),
        );
        let mut clipped = display.clipped(&bounds);
        let Ok(()) = clipped.clear(BLACK);
        let target = &mut clipped;
        let quality = self.quality(cell);
        if quality != Quality::Valid {
            draw_unavailable(target, left, top, sensor.label(), quality);
            return;
        }
        let demo = self.measurements.mode() == DataMode::Demo;
        let critical = self.measurements.alarm_active_at(sensor, self.now_ms);
        let data = display_data(state, self.now_ms);
        let background = if critical && self.blink_on {
            let Some(&background) = self.backgrounds.get(cell) else {
                return;
            };
            background
        } else {
            BLACK
        };
        let geometry = CellBounds {
            left,
            top,
            width: COL_WIDTH,
            height: ROW_HEIGHT,
        };
        let style = CellStyle { background, critical };
        match cell {
            0 => {
                draw_boost_cell(
                    target,
                    geometry,
                    value,
                    maximum,
                    BoostDisplay {
                        show_psi: self.boost_psi,
                        show_easter_egg: demo && value >= BOOST_EASTER_EGG_BAR,
                        blink_on: self.blink_on,
                        shake_offset: 0,
                    },
                );
            }
            1 => {
                draw_lambda_cell(target, geometry, value, &data, 0, Some(background));
            }
            2 => {
                draw_batt_cell(
                    target,
                    geometry,
                    value,
                    state.minimum().unwrap_or(0.0),
                    maximum,
                    &data,
                    style,
                );
            }
            _ => {
                draw_temp_cell(target, geometry, sensor.label(), value, maximum, &data, style);
            }
        }
    }

    /// Draws the effective captured overlay into `display` when present.
    /// Completion and acknowledgment remain the adapter's responsibility.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// use dashboard_core::dashboard::{DashboardScene, Overlay};
    /// use dashboard_core::display::{FrameBuffer, St7789Renderer};
    /// use dashboard_core::render::FpsMode;
    /// use dashboard_core::vehicle_status::VehicleStatus;
    /// use embedded_graphics::pixelcolor::Rgb565;
    /// use embedded_graphics::prelude::RgbColor as _;
    /// let snapshot = AcquisitionOwner::demo().snapshot();
    /// let scene = DashboardScene {
    ///     readings: None,
    ///     layout: None,
    ///     measurements: &snapshot,
    ///     status: VehicleStatus::Demo,
    ///     now_ms: 0,
    ///     blink_on: true,
    ///     boost_psi: false,
    ///     fps_mode: FpsMode::Off,
    ///     fps_instant: 0.0,
    ///     fps_average: 0.0,
    ///     backgrounds: [Rgb565::BLACK; 8],
    ///     overlay: Some(Overlay::Reset),
    /// };
    ///
    /// let mut frame = FrameBuffer::new();
    /// let mut target = St7789Renderer::new(&mut frame);
    /// scene.draw_overlay(&mut target);
    /// assert!(
    ///     frame.as_chunks::<2>().0.contains(&[0xF8_u8, 0]),
    ///     "red reset panel"
    /// );
    /// ```
    #[inline]
    pub fn draw_overlay<D>(
        &self,
        display: &mut D,
    ) where
        D: DrawTarget<Color = Rgb565, Error = Infallible>,
    {
        if let Some(overlay) = self.effective_overlay() {
            overlay.draw(display);
        }
    }

    /// Returns the caller's configured policy result unchanged, or legacy
    /// Dashboard feedback/warning priority evaluated at the scene's clock.
    ///
    /// When user feedback expires, the warning becomes visible again. See
    /// [`user_feedback_precedes_warning_and_clear_restores_both_retained_buffers`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/alarms.rs).
    fn effective_overlay(&self) -> Option<Overlay> {
        // Configured scenes receive the single policy result used for both
        // pixels and completion-gated LEDs. Never choose a second warning here.
        if self.layout.is_some() {
            return self.overlay;
        }
        Overlay::for_page(
            Page::Dashboard,
            self.overlay,
            self.measurements.alerts_at(self.now_ms),
            self.blink_on,
        )
    }

    /// Clears all `display` pixels and draws header, eight bounded slots, legacy
    /// dividers if applicable and overlay in that order. Raster writes are infallible;
    /// caller retains framebuffer ownership through physical transfer completion.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// use dashboard_core::dashboard::DashboardScene;
    /// use dashboard_core::display::{FrameBuffer, St7789Renderer};
    /// use dashboard_core::render::FpsMode;
    /// use dashboard_core::vehicle_status::VehicleStatus;
    /// use embedded_graphics::pixelcolor::Rgb565;
    /// use embedded_graphics::prelude::RgbColor as _;
    /// let snapshot = AcquisitionOwner::demo().snapshot();
    /// let scene = DashboardScene {
    ///     readings: None,
    ///     layout: None,
    ///     measurements: &snapshot,
    ///     status: VehicleStatus::Demo,
    ///     now_ms: 0,
    ///     blink_on: true,
    ///     boost_psi: false,
    ///     fps_mode: FpsMode::Off,
    ///     fps_instant: 0.0,
    ///     fps_average: 0.0,
    ///     backgrounds: [Rgb565::BLACK; 8],
    ///     overlay: None,
    /// };
    ///
    /// let mut frame = FrameBuffer::new();
    /// let mut target = St7789Renderer::new(&mut frame);
    /// scene.draw_full(&mut target);
    /// assert!(
    ///     frame.as_chunks::<2>().0.contains(&[0x42_u8, 0x08]),
    ///     "legacy dividers"
    /// );
    /// ```
    #[inline]
    pub fn draw_full<D>(
        &self,
        display: &mut D,
    ) where
        D: DrawTarget<Color = Rgb565, Error = Infallible>,
    {
        let Ok(()) = display.clear(BLACK);
        self.draw_header(display);
        for cell in 0..8 {
            self.draw_cell(display, cell);
        }
        if self.layout.is_none() {
            draw_dividers(display);
        }
        self.draw_overlay(display);
    }

    /// Returns effective quality for slot `cell`; unknown slots are Unknown and
    /// nominally valid metadata lacking a qualified value becomes `InvalidPayload`.
    ///
    /// Expired samples must stop drawing their previous values. See
    /// [`stale_fault_and_recovery_replay_both_buffers_without_old_numbers_or_graphs`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/quality_pixels.rs).
    pub(crate) fn quality(
        &self,
        cell: usize,
    ) -> Quality {
        if self
            .layout
            .as_ref()
            .and_then(|layout| layout.widget(cell))
            .is_some_and(|widget| widget.channel.scalar().is_none())
        {
            // Only controls shared warning blinking. Each visible cylinder is
            // independently qualified by the group formatter and warning owner.
            return if Cylinder::ALL.into_iter().any(|cylinder| {
                self.measurements
                    .ignition()
                    .value_at(cylinder, self.measurements.mode(), self.now_ms)
                    .is_some()
            }) {
                Quality::Valid
            } else {
                Quality::Unknown
            };
        }
        let Some(id) = self.sensor_id(cell) else {
            return Quality::Unknown;
        };

        let quality = self.measurements.quality(id, self.now_ms);
        if quality == Quality::Valid && self.measurements.value_at(id, self.now_ms).is_none() {
            Quality::InvalidPayload
        } else {
            quality
        }
    }

    /// Returns retained raster dependencies for slot `cell`, or `None` when absent
    /// or incompatible prepared data prevents a coherent key. Hidden statistics do
    /// not contribute; unavailable gauges still retain scale/badge dependencies.
    ///
    /// A change below display precision can leave both retained buffers clean. See
    /// [`each_buffer_retains_exact_visible_values_and_ignores_hidden_precision`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/retained_scene.rs).
    fn cell_key(
        &self,
        cell: usize,
    ) -> Option<CellKey> {
        if let Some(layout) = self.layout.as_ref()
            && let Some(widget) = layout.widget(cell)
            && widget.channel.scalar().is_none()
        {
            let quality = self.quality(cell);
            let warning = self.widget_warning(cell, quality)?;
            return Some(CellKey {
                widget: layout
                    .configuration()
                    .cache_identity()
                    .zip(layout.rule_index(cell).and_then(|index| u8::try_from(index).ok())),
                quality,
                source: Source::Unknown,
                text: self.configured_text(cell)?,
                background: configured_scene::panel_color(if warning.blink {
                    widget.colors.warning.background
                } else {
                    widget.colors.background
                }),
                flags: [false, warning.blink, warning.unavailable],
                warning_marker: warning.marker,
                trend: None,
                graph: None,
                gauge: None,
            });
        }
        let sensor = self.sensor_id(cell)?;
        let state = self.measurements.sensor(sensor);
        let mut key = CellKey {
            widget: self.layout.as_ref().and_then(|layout| {
                Some((
                    layout.configuration().cache_identity()?,
                    u8::try_from(layout.rule_index(cell)?).ok()?,
                ))
            }),
            quality: self.quality(cell),
            source: sensor.lane(self.measurements.metadata()).source,
            text: CellText::default(),
            background: *self.backgrounds.get(cell)?,
            flags: [false; 3],
            warning_marker: configured_scene::WarningMarker::None,
            trend: None,
            graph: None,
            gauge: None,
        };
        // Unavailable gauges still show their range endpoints. Statistics
        // reset and bar/PSI toggles must invalidate these retained pixels too.
        if let Some(widget) = self.layout.as_ref().and_then(|layout| layout.widget(cell))
            && !widget.gauge.kind.is_numeric()
        {
            key.gauge = self.gauge_reading(cell).map(gauge::Reading::raster_key);
        }
        if let Some(layout) = self.layout.as_ref() {
            let widget = layout.widget(cell)?;
            let warning = self.widget_warning(cell, key.quality)?;
            key.flags[1] = warning.blink;
            key.flags[2] = warning.unavailable;
            key.warning_marker = warning.marker;
            key.background = configured_scene::panel_color(if key.flags[1] {
                widget.colors.warning.background
            } else {
                widget.colors.background
            });
            if key.quality != Quality::Valid {
                return Some(key);
            }
            key.text = self.configured_text(cell)?;
            key.graph = widget.shows_graph().then(|| state.graph_cache_identity()).flatten();
            key.flags[0] = widget.shows_extrema() && state.is_new_peak_at(self.now_ms);
            key.trend = widget.shows_trend().then(|| state.get_trend_at(self.now_ms)).flatten();
            return Some(key);
        }
        if key.quality != Quality::Valid {
            key.background = BLACK;
            return Some(key);
        }
        self.legacy_key(cell, sensor, state, &mut key);
        Some(key)
    }

    /// Complete a valid legacy `key` for `cell` from `sensor` and its matching `state`.
    /// Hidden boost maxima do not invalidate an animated cell.
    ///
    /// Peak and trend indicators can expire without a new sample. See
    /// [`retained_peak_and_trend_expire_without_a_new_snapshot`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/retained_scene.rs).
    fn legacy_key(
        &self,
        cell: usize,
        sensor: SensorId,
        state: &SensorSnapshot,
        key: &mut CellKey,
    ) {
        let value = state.value().unwrap_or(0.0);
        let maximum = state.maximum().unwrap_or(0.0);
        key.graph = if cell == 0 { None } else { state.graph_cache_identity() };
        let demo = self.measurements.mode() == DataMode::Demo;
        let critical = self.measurements.alarm_active_at(sensor, self.now_ms);
        if !critical || !self.blink_on {
            key.background = BLACK;
        }
        match cell {
            0 => {
                let animated = demo && value >= BOOST_EASTER_EGG_BAR;
                key.text = cell_text::boost(value, maximum, self.boost_psi);
                if animated {
                    key.text.0[2].clear();
                }
                key.background = BLACK;
                key.flags = [self.boost_psi, animated, animated && self.blink_on];
            }
            1 => {
                key.text = cell_text::lambda(value);
            }
            2 => {
                key.text = cell_text::battery(value, state.minimum().unwrap_or(0.0), maximum);
                key.flags[0] = critical;
                key.flags[1] = state.is_new_peak_at(self.now_ms);
                key.trend = state.get_trend_at(self.now_ms);
            }
            _ => {
                key.text = cell_text::temperature(value, maximum, state.get_average());
                key.flags = [
                    critical,
                    temp_uses_medium_font(value),
                    state.is_new_peak_at(self.now_ms),
                ];
                key.trend = state.get_trend_at(self.now_ms);
            }
        }
    }
}

/// Draws sensor `label`, missing value and `quality` text into already clipped
/// `display` at bounded legacy-cell pixel `left`, `top`.
///
/// An expired sample loses both its old digits and its graph. See
/// [`stale_fault_and_recovery_replay_both_buffers_without_old_numbers_or_graphs`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/quality_pixels.rs).
fn draw_unavailable<D>(
    display: &mut D,
    left: u32,
    top: u32,
    label: &str,
    quality: Quality,
) where
    D: DrawTarget<Color = Rgb565, Error = Infallible>,
{
    let center = left.cast_signed().strict_add(COL_WIDTH.strict_div(2).cast_signed());
    let Ok(_) = Text::with_text_style(
        label,
        Point::new(center, top.cast_signed().strict_add(14)),
        LABEL_STYLE_WHITE,
        CENTERED,
    )
    .draw(display);
    let Ok(_) = Text::with_text_style(
        "--",
        Point::new(
            center,
            top.cast_signed().strict_add(ROW_HEIGHT.strict_div(2).cast_signed()),
        ),
        VALUE_STYLE_WHITE,
        CENTERED,
    )
    .draw(display);
    let Ok(_) = Text::with_text_style(
        quality.label(),
        Point::new(center, top.strict_add(ROW_HEIGHT).cast_signed().strict_sub(10)),
        LABEL_STYLE_WHITE,
        CENTERED,
    )
    .draw(display);
}

/// Returns borrowed raw history/average and time-qualified trend/recent-peak state
/// from `state` at `now_ms` milliseconds, without changing acquisition statistics.
///
/// A trend can expire on the display clock without acquisition. See
/// [`retained_peak_and_trend_expire_without_a_new_snapshot`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/retained_scene.rs).
fn display_data(
    state: &SensorSnapshot,
    now_ms: u64,
) -> SensorDisplayData<'_> {
    SensorDisplayData {
        trend: state.get_trend_at(now_ms),
        is_new_peak: state.is_new_peak_at(now_ms),
        history: state.history(),
        average: state.get_average(),
    }
}

#[derive(Clone, PartialEq)]
/// Visible cell dependencies only; raw history remains in the acquisition snapshot.
struct CellKey {
    /// Immutable configuration identity/global widget index, or legacy/untracked identity.
    widget: Option<(ConfigCacheIdentity, u8)>,
    /// Effective quality at the scene clock; missing valid payload becomes `InvalidPayload`.
    quality: Quality,
    /// Actual source provenance, preventing equal numeric values from hiding source replacement.
    source: Source,
    /// Exact bounded strings; ignition lanes 4 and 5 additionally retain four qualities
    /// and provenance without increasing this fixed cache record.
    text: CellText,
    /// Visible cell fill after warning phase/palette policy.
    background: Rgb565,
    /// Configured: peak/blink/stale-latch; legacy interpretation follows each cell's visible features.
    flags: [bool; 3],
    /// Configured warning badge text identity.
    warning_marker: configured_scene::WarningMarker,
    /// Visible trend arrow, omitting hidden/flat/unavailable trends.
    trend: Option<bool>,
    /// Producer-issued raw graph identity when graph pixels are visible and tracking is available.
    graph: Option<GraphCacheIdentity>,
    /// Numeric scale plus quantized nonnumeric indicator/held-peak dependencies.
    gauge: Option<gauge::RasterKey>,
}

#[derive(Clone, PartialEq, Eq)]
/// Header dependencies compared as visible strings/status, not unrounded input rates.
struct HeaderKey {
    /// Demo versus vehicle source mode label.
    mode: DataMode,
    /// Derived source/adapter status label.
    status: VehicleStatus,
    /// Already rounded/bounded FPS text.
    fps: FpsText,
    /// Validated configured view name, or absent for legacy layout.
    name: Option<heapless::String<14>>,
    /// Visible configuration fallback/fault marker.
    fault: bool,
}

/// Metadata for pixels in one physical buffer; does not prove a completed panel transfer.
struct CachedFrame {
    /// Last prepared header, absent until initialized/after invalidation.
    header: Option<HeaderKey>,
    /// Last prepared widget IDs and cell placements. Gaps retain their slot
    /// so a layout change cannot silently reuse the wrong cell's pixels.
    geometry: [Option<(u16, Placement)>; 8],
    /// Logical dimensions of this buffer's last prepared frame.
    panel: Geometry,
    /// Last prepared key for each visible slot.
    cells: [Option<CellKey>; 8],
    /// Last prepared opaque overlay; replacement/removal requires underlay restoration.
    overlay: Option<Overlay>,
    /// Each buffer may still hold glyphs from another preview option.
    outline: Option<ValueOutline>,
}
impl CachedFrame {
    /// Returns invalid/uninitialized metadata; default landscape does not imply valid pixels.
    ///
    /// An initial frame must reproduce a full repaint. See
    /// [`alternating_retained_frames_and_partial_panel_equal_full_redraw_after_every_change`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/retained_scene.rs).
    const fn new() -> Self {
        Self {
            header: None,
            geometry: [None; 8],
            panel: Geometry::Landscape,
            cells: [const { None }; 8],
            overlay: None,
            outline: None,
        }
    }
}

/// Independent retained raster metadata for exactly two buffers; no pixel storage or DMA ownership.
///
/// # Examples
///
/// ```
/// use dashboard_core::acquisition::AcquisitionOwner;
/// use dashboard_core::dashboard::{DashboardCache, DashboardScene};
/// use dashboard_core::display::{FrameBuffer, St7789Renderer};
/// use dashboard_core::render::FpsMode;
/// use dashboard_core::vehicle_status::VehicleStatus;
/// use embedded_graphics::pixelcolor::Rgb565;
/// use embedded_graphics::prelude::RgbColor as _;
/// let snapshot = AcquisitionOwner::demo().snapshot();
/// let scene = DashboardScene {
///     readings: None,
///     layout: None,
///     measurements: &snapshot,
///     status: VehicleStatus::Demo,
///     now_ms: 0,
///     blink_on: true,
///     boost_psi: false,
///     fps_mode: FpsMode::Off,
///     fps_instant: 0.0,
///     fps_average: 0.0,
///     backgrounds: [Rgb565::BLACK; 8],
///     overlay: None,
/// };
///
/// let mut cache = DashboardCache::new();
/// let mut frame = FrameBuffer::new();
/// let mut target = St7789Renderer::new(&mut frame);
/// let plan = cache.draw(&mut target, 0, &scene);
/// assert!(plan.clear && plan.header, "first use of buffer zero");
/// ```
pub struct DashboardCache {
    /// Per-buffer state indexed by physical slot 0 or 1.
    frames: [CachedFrame; 2],
}
impl fmt::Debug for DashboardCache {
    /// Report which buffers retain prepared metadata in `f` without copying cell text.
    ///
    /// # Errors
    ///
    /// Return a sink error without invalidating the cached frames.
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("DashboardCache")
            .field("prepared", &self.frames.each_ref().map(|frame| frame.header.is_some()))
            .finish_non_exhaustive()
    }
}
impl Default for DashboardCache {
    /// Returns two invalid cache entries requiring full initial paints.
    #[inline]
    fn default() -> Self { Self::new() }
}
impl DashboardCache {
    /// Returns empty metadata for both buffers; the first preparation requests a full clear/paint.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// use dashboard_core::dashboard::{DashboardCache, DashboardScene};
    /// use dashboard_core::render::FpsMode;
    /// use dashboard_core::vehicle_status::VehicleStatus;
    /// use embedded_graphics::pixelcolor::Rgb565;
    /// use embedded_graphics::prelude::RgbColor as _;
    /// let snapshot = AcquisitionOwner::demo().snapshot();
    /// let scene = DashboardScene {
    ///     readings: None,
    ///     layout: None,
    ///     measurements: &snapshot,
    ///     status: VehicleStatus::Demo,
    ///     now_ms: 0,
    ///     blink_on: true,
    ///     boost_psi: false,
    ///     fps_mode: FpsMode::Off,
    ///     fps_instant: 0.0,
    ///     fps_average: 0.0,
    ///     backgrounds: [Rgb565::BLACK; 8],
    ///     overlay: None,
    /// };
    ///
    /// let mut cache = DashboardCache::new();
    /// let plan = cache.prepare(0, &scene);
    /// assert!(plan.clear, "first draw starts from a clear");
    /// cache.invalidate(0);
    /// ```
    #[inline]
    #[must_use = "retain this cache for the paired buffers"]
    pub const fn new() -> Self {
        Self {
            frames: [const { CachedFrame::new() }; 2],
        }
    }

    /// Invalidates physical `buffer` 0 or 1 after external paint/clear or abandoned work.
    /// Invalid indices are inert; the other buffer's metadata is preserved.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// use dashboard_core::dashboard::{DashboardCache, DashboardScene};
    /// use dashboard_core::display::{FrameBuffer, St7789Renderer};
    /// use dashboard_core::render::FpsMode;
    /// use dashboard_core::vehicle_status::VehicleStatus;
    /// use embedded_graphics::pixelcolor::Rgb565;
    /// use embedded_graphics::prelude::RgbColor as _;
    /// let snapshot = AcquisitionOwner::demo().snapshot();
    /// let scene = DashboardScene {
    ///     readings: None,
    ///     layout: None,
    ///     measurements: &snapshot,
    ///     status: VehicleStatus::Demo,
    ///     now_ms: 0,
    ///     blink_on: true,
    ///     boost_psi: false,
    ///     fps_mode: FpsMode::Off,
    ///     fps_instant: 0.0,
    ///     fps_average: 0.0,
    ///     backgrounds: [Rgb565::BLACK; 8],
    ///     overlay: None,
    /// };
    ///
    /// let mut cache = DashboardCache::new();
    /// let mut frame = FrameBuffer::new();
    /// let mut target = St7789Renderer::new(&mut frame);
    /// let first = cache.draw(&mut target, 0, &scene);
    /// assert!(first.clear, "first draw");
    /// cache.invalidate(0);
    /// assert!(
    ///     cache.draw(&mut target, 0, &scene).clear,
    ///     "abandoned contents require a fresh frame"
    /// );
    /// ```
    #[inline]
    pub fn invalidate(
        &mut self,
        buffer: usize,
    ) {
        if let Some(frame) = self.frames.get_mut(buffer) {
            *frame = CachedFrame::new();
        }
    }

    /// Returns and immediately records a landscape redraw plan for `scene` in
    /// physical `buffer`. Caller must execute the entire plan or invalidate that
    /// buffer before reuse; no paint/transfer happens here. Invalid indices return full redraw.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// use dashboard_core::dashboard::{DashboardCache, DashboardScene};
    /// use dashboard_core::render::FpsMode;
    /// use dashboard_core::vehicle_status::VehicleStatus;
    /// use embedded_graphics::pixelcolor::Rgb565;
    /// use embedded_graphics::prelude::RgbColor as _;
    /// let snapshot = AcquisitionOwner::demo().snapshot();
    /// let scene = DashboardScene {
    ///     readings: None,
    ///     layout: None,
    ///     measurements: &snapshot,
    ///     status: VehicleStatus::Demo,
    ///     now_ms: 0,
    ///     blink_on: true,
    ///     boost_psi: false,
    ///     fps_mode: FpsMode::Off,
    ///     fps_instant: 0.0,
    ///     fps_average: 0.0,
    ///     backgrounds: [Rgb565::BLACK; 8],
    ///     overlay: None,
    /// };
    ///
    /// let mut cache = DashboardCache::new();
    /// let plan = cache.prepare(usize::MAX, &scene);
    /// assert!(
    ///     plan.clear && plan.header && plan.cells == u8::MAX,
    ///     "untracked buffer requires full draw"
    /// );
    /// ```
    #[inline]
    #[must_use = "execute the redraw or invalidate the buffer"]
    pub fn prepare(
        &mut self,
        buffer: usize,
        scene: &DashboardScene<'_>,
    ) -> Redraw {
        self.prepare_in(buffer, scene, Geometry::Landscape)
    }

    /// Geometry belongs to the frame being produced, not a mutable selected view.
    /// Returns a redraw plan for `scene`/`panel` in physical `buffer` 0 or 1 and updates
    /// its metadata immediately. Layout/geometry changes and opaque overlay
    /// removal/replacement force full clear; exhausted graph/config identities force
    /// conservative cell redraw. Invalid indices return full redraw without mutation.
    /// Caller must complete every planned paint or invalidate the buffer after cancellation.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::Geometry;
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// use dashboard_core::dashboard::{DashboardCache, DashboardScene};
    /// use dashboard_core::render::FpsMode;
    /// use dashboard_core::vehicle_status::VehicleStatus;
    /// use embedded_graphics::pixelcolor::Rgb565;
    /// use embedded_graphics::prelude::RgbColor as _;
    /// let snapshot = AcquisitionOwner::demo().snapshot();
    /// let scene = DashboardScene {
    ///     readings: None,
    ///     layout: None,
    ///     measurements: &snapshot,
    ///     status: VehicleStatus::Demo,
    ///     now_ms: 0,
    ///     blink_on: true,
    ///     boost_psi: false,
    ///     fps_mode: FpsMode::Off,
    ///     fps_instant: 0.0,
    ///     fps_average: 0.0,
    ///     backgrounds: [Rgb565::BLACK; 8],
    ///     overlay: None,
    /// };
    ///
    /// let mut cache = DashboardCache::new();
    /// let plan = cache.prepare_in(0, &scene, Geometry::Portrait);
    /// assert!(plan.clear, "no portrait base yet");
    /// cache.invalidate(0);
    /// ```
    #[inline]
    #[must_use = "execute the redraw or invalidate the buffer"]
    pub fn prepare_in(
        &mut self,
        buffer: usize,
        scene: &DashboardScene<'_>,
        panel: Geometry,
    ) -> Redraw {
        let Some(frame) = self.frames.get_mut(buffer) else {
            return Redraw::FULL;
        };
        let overlay = scene.effective_overlay();
        // Removing/replacing any opaque overlay restores its entire underlay,
        // including static dividers and pixels outside cell interiors.
        let geometry = from_fn(|slot| {
            scene
                .layout
                .as_ref()
                .and_then(|layout| layout.widget(slot))
                .map(|widget| (widget.id, widget.placement))
        });
        let outline = scene.layout.as_ref().map(Layout::outline);
        let clear = frame.panel != panel
            || frame.outline != outline
            || frame.header.is_none()
            || frame
                .header
                .as_ref()
                .is_some_and(|key| key.name.is_some() != scene.layout.is_some())
            || frame.geometry != geometry
            || (frame.overlay.is_some() && frame.overlay != overlay);
        frame.geometry = geometry;
        frame.outline = outline;
        frame.panel = panel;
        let name = if let Some(layout) = scene.layout.as_ref() {
            let Ok(name) = layout.name().try_into() else {
                *frame = CachedFrame::new();
                return Redraw::FULL;
            };
            Some(name)
        } else {
            None
        };
        let header = HeaderKey {
            mode: scene.measurements.mode(),
            status: scene.status,
            fps: format_fps(scene.fps_mode, scene.fps_instant, scene.fps_average),
            name,
            fault: scene.layout.as_ref().is_some_and(Layout::fault),
        };
        let header_dirty = clear || frame.header.as_ref() != Some(&header);
        frame.header = Some(header);
        let mut cells = 0;
        for (cell, cached) in frame.cells.iter_mut().enumerate() {
            let key = scene.cell_key(cell);
            let untracked = scene
                .sensor_id(cell)
                .is_some_and(|sensor| scene.measurements.sensor(sensor).graph_cache_identity().is_none())
                || scene
                    .layout
                    .as_ref()
                    .is_some_and(|layout| layout.configuration().cache_identity().is_none());
            if ((clear || untracked) && key.is_some()) || *cached != key {
                cells |= 1 << cell;
                // Retain the existing value when equal. In particular, a
                // stationary frame need not rewrite eight formatted-text keys in each physical buffer.
                *cached = key;
            }
        }
        let overlay_dirty = overlay.is_some() && (clear || cells != 0 || frame.overlay != overlay);
        frame.overlay = overlay;
        Redraw {
            clear,
            header: header_dirty,
            cells,
            overlay: overlay_dirty,
        }
    }

    /// Prepares physical `buffer` for the immutable `scene` at `display` geometry.
    /// Returns the full plan after applying its clear and header operations.
    ///
    /// An untracked frame uses the ordinary full-render formatter.
    fn begin_draw<D>(
        &mut self,
        display: &mut D,
        buffer: usize,
        scene: &DashboardScene<'_>,
    ) -> Redraw
    where
        D: DrawTarget<Color = Rgb565, Error = Infallible>,
    {
        let redraw = self.prepare_in(buffer, scene, configured_scene::target_geometry(display));
        let header = self.frames.get(buffer).and_then(|frame| frame.header.as_ref());
        redraw.begin_with_header(display, scene, header);
        redraw
    }

    /// Paints dirty `cell` into `display` for the `scene` just prepared in
    /// `frame`. Individual cell keys are borrowed only during this synchronous call.
    ///
    /// An absent key (including an untracked buffer) or fixed-grid scene keeps
    /// the ordinary non-retained draw path.
    fn draw_prepared_cell<D>(
        display: &mut D,
        frame: Option<&CachedFrame>,
        scene: &DashboardScene<'_>,
        cell: usize,
    ) where
        D: DrawTarget<Color = Rgb565, Error = Infallible>,
    {
        let Some(layout) = scene.layout.as_ref() else {
            scene.draw_cell(display, cell);
            return;
        };
        let prepared = frame
            .and_then(|current| current.cells.get(cell))
            .and_then(Option::as_ref)
            .map(|key| {
                configured_scene::WidgetContent {
                    text: &key.text,
                    quality: key.quality,
                    warning: configured_scene::WidgetWarning {
                        marker: key.warning_marker,
                        blink: key.flags[1],
                        unavailable: key.flags[2],
                    },
                }
            });
        configured_scene::draw_widget(display, scene, cell, layout, prepared);
    }

    /// Renders `scene` on the exclusive `display` for physical `buffer` 0 or 1
    /// in its native geometry. An invalid index forces an untracked full redraw.
    ///
    /// Awaits `checkpoint` after the header stage (even if unchanged) and each
    /// dirty cell. No formatted lane or clipped target is borrowed across a yield.
    /// Dropping an in-progress draw invalidates that buffer. Discard its incomplete
    /// pixels and retry before submission. Completion here covers only raster work.
    ///
    /// # Examples
    ///
    /// ```
    /// use core::future::Future as _;
    /// use core::pin::pin;
    /// use core::task::{Context, Poll, Waker};
    ///
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// use dashboard_core::dashboard::{DashboardCache, DashboardScene};
    /// use dashboard_core::display::{FrameBuffer, St7789Renderer};
    /// use dashboard_core::render::FpsMode;
    /// use dashboard_core::vehicle_status::VehicleStatus;
    /// use embedded_graphics::pixelcolor::{Rgb565, RgbColor as _};
    /// let snapshot = AcquisitionOwner::demo().snapshot();
    /// let scene = DashboardScene {
    ///     readings: None,
    ///     layout: None,
    ///     measurements: &snapshot,
    ///     status: VehicleStatus::Demo,
    ///     now_ms: 0,
    ///     blink_on: false,
    ///     boost_psi: false,
    ///     fps_mode: FpsMode::Off,
    ///     fps_instant: 0.0,
    ///     fps_average: 0.0,
    ///     backgrounds: [Rgb565::BLACK; 8],
    ///     overlay: None,
    /// };
    /// let mut cache = DashboardCache::new();
    /// let mut frame = FrameBuffer::new();
    /// let mut target = St7789Renderer::new(&mut frame);
    /// let pass = cache.draw_staged(&mut target, 0, &scene, async || {});
    /// let result = pin!(pass).poll(&mut Context::from_waker(Waker::noop()));
    /// assert_eq!(result, Poll::Ready(()), "no suspension in this fixture");
    /// ```
    #[inline]
    pub async fn draw_staged<D, F>(
        &mut self,
        display: &mut D,
        buffer: usize,
        scene: &DashboardScene<'_>,
        mut checkpoint: F,
    ) where
        D: DrawTarget<Color = Rgb565, Error = Infallible>,
        F: AsyncFnMut(),
    {
        let redraw = self.begin_draw(display, buffer, scene);
        let mut active = ActiveDraw {
            frame: self.frames.get_mut(buffer),
        };
        checkpoint().await;
        for cell in redraw.dirty_cells() {
            Self::draw_prepared_cell(display, active.frame.as_deref(), scene, cell);
            checkpoint().await;
        }
        redraw.finish(display, scene);
        active.frame = None;
    }

    /// Prepares and executes this `scene` on `display` for physical `buffer`, using
    /// target geometry. Returns the executed redraw metadata. This synchronous
    /// paint requires an infallible software surface. The adapter owns transfer
    /// and must invalidate the cache after an external failure.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// use dashboard_core::dashboard::{DashboardCache, DashboardScene};
    /// use dashboard_core::display::{FrameBuffer, St7789Renderer};
    /// use dashboard_core::render::FpsMode;
    /// use dashboard_core::vehicle_status::VehicleStatus;
    /// use embedded_graphics::pixelcolor::Rgb565;
    /// use embedded_graphics::prelude::RgbColor as _;
    /// let snapshot = AcquisitionOwner::demo().snapshot();
    /// let scene = DashboardScene {
    ///     readings: None,
    ///     layout: None,
    ///     measurements: &snapshot,
    ///     status: VehicleStatus::Demo,
    ///     now_ms: 0,
    ///     blink_on: true,
    ///     boost_psi: false,
    ///     fps_mode: FpsMode::Off,
    ///     fps_instant: 0.0,
    ///     fps_average: 0.0,
    ///     backgrounds: [Rgb565::BLACK; 8],
    ///     overlay: None,
    /// };
    ///
    /// let mut cache = DashboardCache::new();
    /// let mut frame = FrameBuffer::new();
    /// let mut target = St7789Renderer::new(&mut frame);
    /// let first = cache.draw(&mut target, 0, &scene);
    /// assert_eq!(first.cells, u8::MAX, "all eight cells painted");
    /// ```
    #[inline]
    pub fn draw<D>(
        &mut self,
        display: &mut D,
        buffer: usize,
        scene: &DashboardScene<'_>,
    ) -> Redraw
    where
        D: DrawTarget<Color = Rgb565, Error = Infallible>,
    {
        let redraw = self.begin_draw(display, buffer, scene);
        let frame = self.frames.get(buffer);
        for cell in redraw.dirty_cells() {
            Self::draw_prepared_cell(display, frame, scene, cell);
        }
        redraw.finish(display, scene);
        redraw
    }
}

/// Cache metadata is published before painting, so a dropped future must revoke it.
struct ActiveDraw<'cache> {
    /// Unfinished frame metadata, absent on untracked draws and after the final overlay.
    frame: Option<&'cache mut CachedFrame>,
}

impl Drop for ActiveDraw<'_> {
    /// Invalidates only the unfinished render lease, never the other buffer's base.
    fn drop(&mut self) {
        if let Some(frame) = self.frame.as_deref_mut() {
            *frame = CachedFrame::new();
        }
    }
}

#[derive(Clone, Copy, Debug)]
/// Ordered work required to make one buffer match a prepared immutable scene.
///
/// # Examples
///
/// ```
/// use dashboard_core::acquisition::AcquisitionOwner;
/// use dashboard_core::dashboard::{DashboardCache, DashboardScene, Redraw};
/// use dashboard_core::render::FpsMode;
/// use dashboard_core::vehicle_status::VehicleStatus;
/// use embedded_graphics::pixelcolor::Rgb565;
/// use embedded_graphics::prelude::RgbColor as _;
/// let snapshot = AcquisitionOwner::demo().snapshot();
/// let scene = DashboardScene {
///     readings: None,
///     layout: None,
///     measurements: &snapshot,
///     status: VehicleStatus::Demo,
///     now_ms: 0,
///     blink_on: true,
///     boost_psi: false,
///     fps_mode: FpsMode::Off,
///     fps_instant: 0.0,
///     fps_average: 0.0,
///     backgrounds: [Rgb565::BLACK; 8],
///     overlay: None,
/// };
///
/// let mut cache = DashboardCache::new();
/// let Redraw {
///     clear,
///     header,
///     cells,
///     overlay: _,
/// } = cache.prepare(0, &scene);
/// assert!(
///     clear && header && cells == u8::MAX,
///     "first paint includes header and every cell"
/// );
/// cache.invalidate(0);
/// ```
pub struct Redraw {
    /// Clear entire target before any header/cell drawing.
    pub clear: bool,
    /// Redraw header after optional clear.
    pub header: bool,
    /// Visible slot bitmask to draw between begin and finish, including removed-slot repair decisions.
    pub cells: u8,
    /// Redraw opaque overlay after cells/dividers, if the scene has one.
    pub overlay: bool,
}
impl Redraw {
    /// Conservative fallback for unknown buffers: clear/header/all slots/overlay.
    const FULL: Self = Self {
        clear: true,
        header: true,
        cells: u8::MAX,
        overlay: true,
    };

    /// Returns dirty slots in paint order. Keep the suspended index and its
    /// bounds byte-sized, matching the eight-bit damage mask.
    fn dirty_cells(self) -> impl Iterator<Item = usize> {
        (0_u8..8)
            .filter(move |&slot| self.cells & (1 << slot) != 0)
            .map(usize::from)
    }

    /// Applies requested clear/header work to `display` for the same immutable
    /// `scene` used during preparation. Caller draws masked cells next.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// use dashboard_core::dashboard::{DashboardCache, DashboardScene};
    /// use dashboard_core::display::{FrameBuffer, St7789Renderer};
    /// use dashboard_core::render::FpsMode;
    /// use dashboard_core::vehicle_status::VehicleStatus;
    /// use embedded_graphics::pixelcolor::Rgb565;
    /// use embedded_graphics::prelude::RgbColor as _;
    /// let snapshot = AcquisitionOwner::demo().snapshot();
    /// let scene = DashboardScene {
    ///     readings: None,
    ///     layout: None,
    ///     measurements: &snapshot,
    ///     status: VehicleStatus::Demo,
    ///     now_ms: 0,
    ///     blink_on: true,
    ///     boost_psi: false,
    ///     fps_mode: FpsMode::Off,
    ///     fps_instant: 0.0,
    ///     fps_average: 0.0,
    ///     backgrounds: [Rgb565::BLACK; 8],
    ///     overlay: None,
    /// };
    ///
    /// let mut cache = DashboardCache::new();
    /// let mut frame = FrameBuffer::new();
    /// let mut target = St7789Renderer::new(&mut frame);
    /// let plan = cache.prepare(0, &scene);
    /// plan.begin(&mut target, &scene);
    /// assert_eq!(
    ///     frame.as_slice().get(..2),
    ///     Some([0xF8_u8, 0].as_slice()),
    ///     "header before cells"
    /// );
    /// cache.invalidate(0);
    /// ```
    #[inline]
    pub fn begin<D>(
        &self,
        display: &mut D,
        scene: &DashboardScene<'_>,
    ) where
        D: DrawTarget<Color = Rgb565, Error = Infallible>,
    {
        self.begin_with_header(display, scene, None);
    }

    /// Applies clear/header work on `display` for `scene`, borrowing the current
    /// frame's matching `header` when available. External plans format on demand.
    fn begin_with_header<D>(
        self,
        display: &mut D,
        scene: &DashboardScene<'_>,
        header: Option<&HeaderKey>,
    ) where
        D: DrawTarget<Color = Rgb565, Error = Infallible>,
    {
        if self.clear {
            let Ok(()) = display.clear(BLACK);
        }
        if self.header {
            if let Some(key) = header {
                scene.formatted_header(display, &key.fps);
            } else {
                scene.draw_header(display);
            }
        }
    }

    /// Restores legacy dividers after a clear and draws requested overlay on
    /// `display` for prepared `scene`, after all masked cells. Raster writes are infallible;
    /// this finishes raster work only, without transfer/scanout acknowledgment.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// use dashboard_core::dashboard::{DashboardCache, DashboardScene};
    /// use dashboard_core::display::{FrameBuffer, St7789Renderer};
    /// use dashboard_core::render::FpsMode;
    /// use dashboard_core::vehicle_status::VehicleStatus;
    /// use embedded_graphics::pixelcolor::Rgb565;
    /// use embedded_graphics::prelude::RgbColor as _;
    /// let snapshot = AcquisitionOwner::demo().snapshot();
    /// let scene = DashboardScene {
    ///     readings: None,
    ///     layout: None,
    ///     measurements: &snapshot,
    ///     status: VehicleStatus::Demo,
    ///     now_ms: 0,
    ///     blink_on: true,
    ///     boost_psi: false,
    ///     fps_mode: FpsMode::Off,
    ///     fps_instant: 0.0,
    ///     fps_average: 0.0,
    ///     backgrounds: [Rgb565::BLACK; 8],
    ///     overlay: None,
    /// };
    ///
    /// let mut cache = DashboardCache::new();
    /// let mut frame = FrameBuffer::new();
    /// let mut target = St7789Renderer::new(&mut frame);
    /// let plan = cache.prepare(0, &scene);
    /// plan.begin(&mut target, &scene);
    /// for cell in 0..8 {
    ///     scene.draw_cell(&mut target, cell);
    /// }
    /// plan.finish(&mut target, &scene);
    /// assert!(
    ///     frame.as_chunks::<2>().0.contains(&[0x42_u8, 0x08]),
    ///     "dividers after cells"
    /// );
    /// ```
    #[inline]
    pub fn finish<D>(
        &self,
        display: &mut D,
        scene: &DashboardScene<'_>,
    ) where
        D: DrawTarget<Color = Rgb565, Error = Infallible>,
    {
        if self.clear && scene.layout.is_none() {
            draw_dividers(display);
        }
        if self.overlay {
            scene.draw_overlay(display);
        }
    }
}

#[cfg(test)]
/// Legacy source order and overlay identity at the retained-frame boundary.
mod tests {
    use dashboard_config::WarningColors;

    use super::{BLACK, DashboardScene, FpsMode, Overlay, VehicleStatus, WarningPage};
    use crate::acquisition::AcquisitionOwner;
    use crate::samples::SensorId;

    /// A feedback popup cannot carry rule bits from a previous warning.
    ///
    /// # Panics
    /// Panics if compaction loses the mask or attaches evidence to feedback.
    #[test]
    fn only_warning_overlays_retain_rules() {
        let mut sample = WarningPage::palette_sample(WarningColors::default(), false);
        sample.set_rules(0x8000_0000_0000_0001);
        assert_eq!(sample.rules(), 0x8000_0000_0000_0001, "both synthetic rule bits");
        assert_eq!(
            Overlay::warnings(sample).warning_rules(),
            Some(sample.rules()),
            "compact warning identity"
        );
        assert_eq!(
            Overlay::Warnings(sample).warning_rules(),
            Some(sample.rules()),
            "full warning identity"
        );
        assert_eq!(Overlay::Reset.warning_rules(), None, "reset has no rules");
    }

    /// The fixed legacy grid selects a sensor per slot and rejects other indices.
    ///
    /// # Panics
    /// Panics on changed source order, key creation for an invalid index or
    /// divergence between cache and renderer sensor identities.
    #[test]
    fn legacy_sensor_order_and_invalid_indices() {
        let snapshot = AcquisitionOwner::new().snapshot();
        let scene = DashboardScene {
            readings: None,
            layout: None,
            measurements: &snapshot,
            status: VehicleStatus::Demo,
            now_ms: 0,
            blink_on: true,
            boost_psi: false,
            fps_mode: FpsMode::Off,
            fps_instant: 0.0,
            fps_average: 0.0,
            backgrounds: [BLACK; 8],
            overlay: None,
        };
        for (index, expected) in [
            SensorId::Boost,
            SensorId::Lambda,
            SensorId::Battery,
            SensorId::Water,
            SensorId::Oil,
            SensorId::Dsg,
            SensorId::Iat,
            SensorId::Egt,
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(scene.sensor_id(index), Some(expected), "legacy slot {index}");
            assert_eq!(
                scene.cell_sensor(index).and_then(|lane| SensorId::ALL.get(lane)),
                Some(&expected),
                "sensor lane {index}"
            );
        }
        for index in [8, usize::MAX] {
            assert!(scene.cell_key(index).is_none(), "no cache key at {index}");
            assert_eq!(scene.cell_sensor(index), None, "no sensor at {index}");
        }
    }
}
