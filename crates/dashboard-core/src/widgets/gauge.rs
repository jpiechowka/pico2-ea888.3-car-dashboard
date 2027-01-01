//! Bounded integer gauge geometry. No heap, per-frame trig or FPS-dependent state.
//!
//! # Examples
//!
//! ```
//! use dashboard_core::widgets::gauge::Reading;
//! let reading = Reading {
//!     min: 0.0,
//!     max: 100.0,
//!     value: Some(50.0),
//!     peak: None,
//! };
//! assert_eq!(reading.level(), Some(512), "midpoint level");
//! assert_eq!(
//!     reading.marker_level(110.0),
//!     None,
//!     "off-scale reference hidden"
//! );
//! ```
use core::convert::Infallible;

use dashboard_config::{AdvancedDisplay, Band, GaugeKind, ReferenceMode, Widget};
use embedded_graphics::mono_font::MonoTextStyle;
use embedded_graphics::mono_font::ascii::FONT_4X6;
use embedded_graphics::pixelcolor::Rgb565;
use embedded_graphics::pixelcolor::raw::RawU16;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{Line, PrimitiveStyle, Rectangle};
use embedded_graphics::text::Text;
use num_traits::ToPrimitive as _;

use crate::acquisition::DashboardSnapshot;
use crate::readouts::Unit;
use crate::samples::SensorId;
use crate::thresholds::BAR_TO_PSI;
use crate::ui::{LEFT_ALIGNED, RIGHT_ALIGNED};
use crate::widgets::cell_text;
use crate::widgets::primitives::{ValueOutline, translated};
use crate::widgets::value_text::ValueRun;

#[derive(Clone, Copy, Debug, PartialEq)]
/// Current indicator, scale and optional held peak, all expressed in the same display units.
///
/// # Examples
///
/// ```
/// use dashboard_core::widgets::gauge::Reading;
/// let reading = Reading {
///     min: 0.0,
///     max: 100.0,
///     value: Some(50.0),
///     peak: None,
/// };
/// assert_eq!(reading.level(), Some(512), "half-scale indicator");
/// assert_eq!(reading.peak, None, "no peak supplied");
/// ```
pub struct Reading {
    /// Lower scale bound, including configured or automatically expanded raw extrema.
    pub min: f32,
    /// Upper scale bound; indicator admission requires a finite positive span.
    pub max: f32,
    /// Current display value; absent/nonfinite hides the indicator without fabricating zero.
    pub value: Option<f32>,
    /// Converted producer-owned held peak; no renderer history.
    pub peak: Option<f32>,
}

/// Exact dynamic raster dependencies. Bounds stay unquantized: they also
/// determine endpoint text and the immutable configuration's bands/reference.
///
/// Current text, quality, palette and warning state belong to the cell key.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RasterKey {
    /// Unquantized lower bound, retained for endpoint text and decorations.
    min: f32,
    /// Unquantized upper bound, retained for endpoint text and decorations.
    max: f32,
    /// Current indicator quantized to `0..=1024`, or unavailable.
    level: Option<u16>,
    /// In-range peak marker quantized to `0..=1024`, or absent/out of range.
    peak: Option<u16>,
}
impl Reading {
    /// Returns the exact dynamic scale plus quantized indicator/peak dependencies for retained drawing.
    ///
    /// Motion inside one indicator bin can leave both retained buffers clean. See
    /// [`prepared_subpixel_gauge_motion_keeps_both_buffers_clean`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/gauge_rendering.rs).
    pub(crate) fn raster_key(self) -> RasterKey {
        RasterKey {
            min: self.min,
            max: self.max,
            level: self.level(),
            peak: self.peak.and_then(|value| self.marker_level(value)),
        }
    }

    /// Returns canonical-unit reading for `widget` from coherent `snapshot` at
    /// freshness clock `now` milliseconds. Scale uses raw extrema and configured
    /// range policy; unavailable current data stays `None`, and no peak is supplied.
    /// A cylinder group has no scalar indicator and returns configured bounds only.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{Channel, Placement, Span, default_widget};
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// use dashboard_core::widgets::gauge::Reading;
    /// let snapshot = AcquisitionOwner::new().snapshot();
    ///
    /// let widget = default_widget(
    ///     Channel::Oil,
    ///     1,
    ///     1,
    ///     Placement {
    ///         column: 0,
    ///         row: 0,
    ///         span: Span::OneByOne,
    ///     },
    /// );
    /// let reading = Reading::new(&widget, &snapshot, 0);
    /// assert!(reading.value.is_none(), "unmeasured oil temperature");
    /// assert!(
    ///     reading.level().is_none(),
    ///     "missing reading hides the indicator"
    /// );
    /// ```
    #[inline]
    #[must_use = "use the constructed reading"]
    pub fn new(
        widget: &Widget,
        snapshot: &DashboardSnapshot,
        now: u64,
    ) -> Self {
        let Some(channel) = widget.channel.scalar() else {
            return Self {
                min: widget.gauge.min,
                max: widget.gauge.max,
                value: None,
                peak: None,
            };
        };
        let id = SensorId::from_channel(channel);
        let state = snapshot.sensor(id);
        let (min, max) = widget.gauge.limits(state.minimum(), state.maximum());
        Self {
            min,
            max,
            value: snapshot.value_at(id, now),
            peak: None,
        }
    }

    /// Transform current and bounds together; raw extrema still set the scale.
    /// Returns display-unit reading for `widget` using `snapshot` extrema, supplied
    /// canonical `value`/`peak`, conversion `unit` and AFR stoichiometric assumption
    /// `stoich`. No freshness check is repeated for supplied values; caller owns qualification.
    /// Group selectors discard supplied scalar values/peaks and return inert configured bounds.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{Channel, Placement, Span, default_widget};
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// use dashboard_core::presentation::Unit;
    /// use dashboard_core::widgets::gauge::Reading;
    /// let snapshot = AcquisitionOwner::new().snapshot();
    ///
    /// let widget = default_widget(
    ///     Channel::Oil,
    ///     1,
    ///     1,
    ///     Placement {
    ///         column: 0,
    ///         row: 0,
    ///         span: Span::OneByOne,
    ///     },
    /// );
    /// let reading = Reading::presented(&widget, &snapshot, Some(0.0), None, Unit::Fahrenheit, 14.7);
    /// assert_eq!(
    ///     reading.value.map(f32::to_bits),
    ///     Some(32.0_f32.to_bits()),
    ///     "freezing point in Fahrenheit"
    /// );
    /// assert!(reading.peak.is_none(), "missing peak stays absent");
    /// ```
    #[inline]
    #[must_use = "use the converted reading"]
    pub fn presented(
        widget: &Widget,
        snapshot: &DashboardSnapshot,
        value: Option<f32>,
        peak: Option<f32>,
        unit: Unit,
        stoich: f32,
    ) -> Self {
        let Some(channel) = widget.channel.scalar() else {
            return Self {
                min: widget.gauge.min,
                max: widget.gauge.max,
                value: None,
                peak: None,
            };
        };
        let state = snapshot.sensor(SensorId::from_channel(channel));
        let (min, max) = widget.gauge.limits(state.minimum(), state.maximum());
        Self {
            min: unit.value(min, stoich),
            max: unit.value(max, stoich),
            value: value.map(|sample| unit.value(sample, stoich)),
            peak: peak.map(|sample| unit.value(sample, stoich)),
        }
    }

    /// Markers outside the visible scale are omitted, never saturated.
    /// Returns the `0..=1024` quantized position of `value` in this reading's units,
    /// or `None` for out-of-range/nonfinite values or invalid scale.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::widgets::gauge::Reading;
    /// let reading = Reading {
    ///     min: 0.0,
    ///     max: 100.0,
    ///     value: Some(50.0),
    ///     peak: None,
    /// };
    /// assert_eq!(reading.marker_level(100.0), Some(1024), "upper endpoint");
    /// assert_eq!(reading.marker_level(-1.0), None, "negative marker hidden");
    /// ```
    #[inline]
    #[must_use = "use the computed position"]
    pub fn marker_level(
        self,
        value: f32,
    ) -> Option<u16> {
        if !value.is_finite() || value < self.min || value > self.max {
            return None;
        }
        Self {
            value: Some(value),
            ..self
        }
        .level()
    }

    /// Returns current value quantized/rounded to `0..=1024`, clamping outside
    /// the scale. Missing/nonfinite values or a nonfinite/nonpositive span return `None`.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::widgets::gauge::Reading;
    /// let reading = Reading {
    ///     min: 0.0,
    ///     max: 100.0,
    ///     value: Some(50.0),
    ///     peak: None,
    /// };
    /// assert_eq!(reading.level(), Some(512), "half-scale position");
    /// assert_eq!(
    ///     Reading {
    ///         value: None,
    ///         ..reading
    ///     }
    ///     .level(),
    ///     None,
    ///     "missing level"
    /// );
    /// ```
    #[inline]
    #[must_use = "use the computed position"]
    pub fn level(self) -> Option<u16> {
        let value = self.value.filter(|sample| sample.is_finite())?;
        let span = self.max - self.min;
        if !self.min.is_finite() || !self.max.is_finite() || !span.is_finite() || span <= 0.0 {
            return None;
        }
        micromath::F32Ext::round(((value - self.min) / span).clamp(0.0, 1.0) * 1024.0).to_u16()
    }
}

/// Shared endpoint of the first and last angular segment, at zero degrees.
const EAST: (i32, i32) = (1024, 0);
/// The 63 interior samples between zero and one turn in clockwise screen order.
const CIRCLE: [(i32, i32); 63] = [
    (1019, 100),
    (1004, 200),
    (980, 297),
    (946, 392),
    (903, 483),
    (851, 569),
    (792, 650),
    (724, 724),
    (650, 792),
    (569, 851),
    (483, 903),
    (392, 946),
    (297, 980),
    (200, 1004),
    (100, 1019),
    (0, 1024),
    (-100, 1019),
    (-200, 1004),
    (-297, 980),
    (-392, 946),
    (-483, 903),
    (-569, 851),
    (-650, 792),
    (-724, 724),
    (-792, 650),
    (-851, 569),
    (-903, 483),
    (-946, 392),
    (-980, 297),
    (-1004, 200),
    (-1019, 100),
    (-1024, 0),
    (-1019, -100),
    (-1004, -200),
    (-980, -297),
    (-946, -392),
    (-903, -483),
    (-851, -569),
    (-792, -650),
    (-724, -724),
    (-650, -792),
    (-569, -851),
    (-483, -903),
    (-392, -946),
    (-297, -980),
    (-200, -1004),
    (-100, -1019),
    (0, -1024),
    (100, -1019),
    (200, -1004),
    (297, -980),
    (392, -946),
    (483, -903),
    (569, -851),
    (650, -792),
    (724, -724),
    (792, -650),
    (851, -569),
    (903, -483),
    (946, -392),
    (980, -297),
    (1004, -200),
    (1019, -100),
];
/// Return a pixel at `radius` from `center` for a clockwise `phase` (65536 units per turn).
///
/// Ten low bits interpolate between adjacent 1024-scaled samples. The first
/// segment starts at east and the last ends there. Signed division truncates
/// toward zero on both sides of each axis. Gauge radii are at most 120 pixels.
///
/// At radius 100 the final phase rounds toward the eastern axis. See
/// [`clockwise_seam`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/widgets/gauge.rs).
fn polar(
    center: Point,
    radius: i32,
    phase: u16,
) -> Point {
    let sector = usize::from(phase >> 10_u32);
    let fraction = i32::from(phase & 1023);
    let first = sector
        .checked_sub(1)
        .and_then(|index| CIRCLE.get(index))
        .copied()
        .unwrap_or(EAST);
    let last = CIRCLE.get(sector).copied().unwrap_or(EAST);
    let offset = |low: i32, high: i32| {
        let interpolated = low.strict_add(high.strict_sub(low).strict_mul(fraction).strict_div(1024));
        interpolated.strict_mul(radius).strict_div(1024)
    };
    translated(center, offset(first.0, last.0), offset(first.1, last.1))
}
/// Draw the inclusive stroke from `start` to `end` in `color` at `width` pixels on `display`.
///
/// A half-bar peak must align with its 50 kPa equivalent. See
/// [`reference_peak_and_adjacent_bands_share_affine_geometry_and_omit_outside_values`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/gauge_rendering.rs).
fn line<D>(
    display: &mut D,
    start: Point,
    end: Point,
    color: Rgb565,
    width: u32,
) where
    D: DrawTarget<Color = Rgb565, Error = Infallible>,
{
    let Ok(()) = Line::new(start, end)
        .into_styled(PrimitiveStyle::with_stroke(color, width))
        .draw(display);
}
/// Fills nonempty `rect` on `display` in `color`; zero dimensions are inert and pixel writes infallible.
///
/// Adjacent spans keep their positions after conversion to Fahrenheit. See
/// [`reference_peak_and_adjacent_bands_share_affine_geometry_and_omit_outside_values`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/gauge_rendering.rs).
fn fill<D>(
    display: &mut D,
    rect: Rectangle,
    color: Rgb565,
) where
    D: DrawTarget<Color = Rgb565, Error = Infallible>,
{
    if rect.size.width > 0 && rect.size.height > 0 {
        let Ok(()) = display.fill_solid(&rect, color);
    }
}

/// Geometry is capped before iterator construction, independently of clipping.
///
/// Numeric text has its own reserved lane and never shares pixels with the scale.
///
/// Draws `kind` into clipped `bounds` on `display` using `reading`, primary `text`
/// and `colors` ordered value/accent/track/ticks. `psi` converts endpoint labels
/// from bar only; it does not convert the reading's indicator scale. No decorations
/// are supplied. See [`draw_decorated`] for admission and fallback behavior.
///
/// # Examples
///
/// ```
/// use dashboard_config::GaugeKind;
/// use dashboard_core::display::{FrameBuffer, St7789Renderer};
/// use dashboard_core::widgets::gauge::{Reading, draw};
/// use embedded_graphics::geometry::{Point, Size};
/// use embedded_graphics::pixelcolor::Rgb565;
/// use embedded_graphics::prelude::RgbColor as _;
/// use embedded_graphics::primitives::Rectangle;
/// let reading = Reading {
///     min: 0.0,
///     max: 100.0,
///     value: Some(50.0),
///     peak: None,
/// };
/// let colors = (Rgb565::WHITE, Rgb565::RED, Rgb565::BLUE, Rgb565::GREEN);
/// let panel = Rectangle::new(Point::zero(), Size::new(156, 198));
/// let mut frame = FrameBuffer::new();
/// draw(
///     &mut St7789Renderer::new(&mut frame),
///     GaugeKind::Horizontal,
///     panel,
///     reading,
///     "50",
///     false,
///     colors,
/// );
/// assert!(
///     frame.as_chunks::<2>().0.contains(&[0xF8_u8, 0]),
///     "red current bar"
/// );
/// ```
#[inline]
pub fn draw<D>(
    display: &mut D,
    kind: GaugeKind,
    bounds: Rectangle,
    reading: Reading,
    text: &str,
    psi: bool,
    colors: (Rgb565, Rgb565, Rgb565, Rgb565),
) where
    D: DrawTarget<Color = Rgb565, Error = Infallible>,
{
    draw_decorated(
        display,
        kind,
        bounds,
        reading,
        text,
        psi,
        Paint {
            colors,
            decorations: None,
        },
    );
}

/// Immutable settings are borrowed for this synchronous draw, never retained.
///
/// # Examples
///
/// ```
/// use dashboard_config::{Channel, Placement, Span, default_widget};
/// use dashboard_core::presentation::Unit;
/// use dashboard_core::widgets::gauge::Decorations;
/// use embedded_graphics::pixelcolor::Rgb565;
/// use embedded_graphics::prelude::RgbColor as _;
/// let widget = default_widget(
///     Channel::Oil,
///     1,
///     1,
///     Placement {
///         column: 0,
///         row: 0,
///         span: Span::OneByOne,
///     },
/// );
/// let decorations = Decorations {
///     settings: &widget.advanced,
///     unit: Unit::Fahrenheit,
///     stoich: 14.7,
///     peak_color: Rgb565::YELLOW,
/// };
/// assert_eq!(
///     decorations.unit.value(0.0, decorations.stoich).to_bits(),
///     32.0_f32.to_bits(),
///     "freezing point marker in Fahrenheit"
/// );
/// ```
#[derive(Clone, Copy, Debug)]
pub struct Decorations<'settings> {
    /// Immutable canonical bands/reference settings; borrowed only during drawing.
    pub settings: &'settings AdvancedDisplay,
    /// Conversion from canonical bands/reference to the reading's display units.
    pub unit: Unit,
    /// AFR conversion assumption; not a measured fuel composition or ECU target.
    pub stoich: f32,
    /// Held-peak marker color, drawn after reference so coincident peaks remain visible.
    pub peak_color: Rgb565,
}

/// Transient palette and borrowed decorations for one synchronous draw.
///
/// # Examples
///
/// ```
/// use dashboard_core::widgets::gauge::Paint;
/// use embedded_graphics::pixelcolor::Rgb565;
/// use embedded_graphics::prelude::RgbColor as _;
/// let colors = (Rgb565::WHITE, Rgb565::RED, Rgb565::BLUE, Rgb565::GREEN);
/// let paint = Paint {
///     colors,
///     decorations: None,
/// };
/// assert_eq!(paint.colors.1, Rgb565::RED, "accent color");
/// assert!(paint.decorations.is_none(), "plain palette");
/// ```
#[derive(Debug)]
pub struct Paint<'settings> {
    /// Value, current accent, background track and tick/endpoint RGB565 colors.
    pub colors: (Rgb565, Rgb565, Rgb565, Rgb565),
    /// Optional canonical bands/reference and peak palette; numeric gauges ignore this decoration set.
    pub decorations: Option<Decorations<'settings>>,
}

/// Draws `kind` into bounded/clipped `bounds` on `display`, using `reading`,
/// primary `text`, legacy endpoint-only bar-to-PSI flag `psi` and transient `paint`.
///
/// Invalid coordinates/small bounds draw nothing; dimensions cap at 156x198
/// except exact width 236 for portrait-wide cells. Unfittable primary text becomes
/// `FIT!`; unavailable values hide indicators. Out-of-range markers are omitted,
/// bands intersect the scale, and the pixel target is infallible without propagation.
///
/// # Examples
///
/// ```
/// use dashboard_config::{Channel, GaugeKind, Placement, Span, default_widget};
/// use dashboard_core::display::{FrameBuffer, St7789Renderer};
/// use dashboard_core::presentation::Unit;
/// use dashboard_core::widgets::gauge::{Decorations, Paint, Reading, draw_decorated};
/// use embedded_graphics::geometry::{Point, Size};
/// use embedded_graphics::pixelcolor::Rgb565;
/// use embedded_graphics::prelude::RgbColor as _;
/// use embedded_graphics::primitives::Rectangle;
/// let reading = Reading {
///     min: 0.0,
///     max: 100.0,
///     value: Some(50.0),
///     peak: None,
/// };
/// let colors = (Rgb565::WHITE, Rgb565::RED, Rgb565::BLUE, Rgb565::GREEN);
/// let panel = Rectangle::new(Point::zero(), Size::new(156, 198));
///
/// let widget = default_widget(
///     Channel::Oil,
///     1,
///     1,
///     Placement {
///         column: 0,
///         row: 0,
///         span: Span::OneByOne,
///     },
/// );
/// let decorations = Decorations {
///     settings: &widget.advanced,
///     unit: Unit::Fahrenheit,
///     stoich: 14.7,
///     peak_color: Rgb565::YELLOW,
/// };
///
/// let paint = Paint {
///     colors,
///     decorations: Some(decorations),
/// };
/// let mut frame = FrameBuffer::new();
/// draw_decorated(
///     &mut St7789Renderer::new(&mut frame),
///     GaugeKind::Horizontal,
///     panel,
///     Reading {
///         peak: Some(80.0),
///         ..reading
///     },
///     "50",
///     false,
///     paint,
/// );
/// assert!(
///     frame.as_chunks::<2>().0.contains(&[0xFF_u8, 0xE0]),
///     "yellow peak marker"
/// );
/// ```
#[inline]
pub fn draw_decorated<D>(
    display: &mut D,
    kind: GaugeKind,
    bounds: Rectangle,
    reading: Reading,
    text: &str,
    psi: bool,
    paint: Paint<'_>,
) where
    D: DrawTarget<Color = Rgb565, Error = Infallible>,
{
    draw_with_value(
        display,
        kind,
        bounds,
        reading,
        ValueRun::new(text, ValueOutline::default()),
        psi,
        paint,
    );
}

/// Draws `kind` with `reading` and outlined `primary` in the admitted `bounds` of `display`.
///
/// `paint` supplies the palette and optional decorations. `psi` converts legacy endpoints only.
/// Invalid bounds are inert. A failed number fit attempts a complete FIT! in the same lane.
pub(crate) fn draw_with_value<D>(
    display: &mut D,
    kind: GaugeKind,
    bounds: Rectangle,
    reading: Reading,
    primary: ValueRun<'_>,
    psi: bool,
    paint: Paint<'_>,
) where
    D: DrawTarget<Color = Rgb565, Error = Infallible>,
{
    let Some((panel, graphic, value, scale)) = regions(bounds) else {
        return;
    };
    let (value_color, _, _, ticks) = paint.colors;
    let mut clipped = display.clipped(&panel);
    primary.draw_or_error(&mut clipped, value, scale, value_color);
    let face = Face {
        graphic,
        reading,
        paint,
    };
    match kind {
        GaugeKind::Numeric => {}
        GaugeKind::Circular | GaugeKind::Dial => face.round(&mut clipped, kind == GaugeKind::Dial),
        GaugeKind::Horizontal | GaugeKind::Segmented => face.horizontal(&mut clipped, kind == GaugeKind::Segmented),
        GaugeKind::Vertical => face.vertical(&mut clipped),
    }
    let factor = if psi { BAR_TO_PSI } else { 1.0 };
    let width = panel.size.width;
    let bottom = panel
        .top_left
        .y
        .strict_add(panel.size.height.cast_signed())
        .strict_sub(2);
    let last = panel.top_left.x.strict_add(width.cast_signed()).strict_sub(1);
    for (number, position, style) in [
        (reading.min, panel.top_left.x, LEFT_ALIGNED),
        (reading.max, last, RIGHT_ALIGNED),
    ] {
        let label = endpoint(number * factor, width.strict_div(2).strict_sub(2));
        let Ok(_) = Text::with_text_style(
            &label,
            Point::new(position, bottom),
            MonoTextStyle::new(&FONT_4X6, ticks),
            style,
        )
        .draw(&mut clipped);
    }
}

/// One bounded gauge graphic, independent of the reserved number and endpoint lanes.
struct Face<'settings> {
    /// Graphic lane in panel coordinates, at most 236 by 198 pixels.
    graphic: Rectangle,
    /// Values and scale in the selected display units.
    reading: Reading,
    /// The caller's transient palette and optional canonical decorations.
    paint: Paint<'settings>,
}

impl Face<'_> {
    /// Return the reference followed by the held peak, omitting markers outside the scale.
    /// Each tuple contains the 0..=1024 position, peak flag and marker color.
    ///
    /// A 0.5 bar peak occupies the same pixel as 50 kPa. See
    /// [`reference_peak_and_adjacent_bands_share_affine_geometry_and_omit_outside_values`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/gauge_rendering.rs).
    fn markers(&self) -> impl Iterator<Item = (u16, bool, Rgb565)> {
        let ticks = self.paint.colors.3;
        let reference = self.paint.decorations.and_then(|settings| {
            let canonical = match settings.settings.reference_mode {
                ReferenceMode::Off => return None,
                ReferenceMode::Zero => 0.0,
                ReferenceMode::Manual => settings.settings.reference,
            };
            self.reading
                .marker_level(settings.unit.value(canonical, settings.stoich))
        });
        let peak = self.reading.peak.and_then(|sample| self.reading.marker_level(sample));
        let peak_color = self.paint.decorations.map_or(ticks, |decoration| decoration.peak_color);
        [(reference, false, ticks), (peak, true, peak_color)]
            .into_iter()
            .filter_map(|(position, held, color)| position.map(|level| (level, held, color)))
    }

    /// Return visible band endpoints on the 0..=1024 scale in configured paint order.
    ///
    /// Adjacent canonical ranges retain the shared endpoint after conversion. See
    /// [`reference_peak_and_adjacent_bands_share_affine_geometry_and_omit_outside_values`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/gauge_rendering.rs).
    fn bands(&self) -> impl Iterator<Item = (u16, u16, Rgb565)> {
        // The optional palette selects a single borrowed slice. Flattening
        // nested iterators retains another state machine in the ARM image.
        let decorations = self.paint.decorations;
        let bands = decorations.map_or(&[][..], |settings| settings.settings.bands());
        bands.iter().filter_map(move |band| {
            let (low, high) = band_levels(self.reading, decorations?, band)?;
            Some((low, high, band_color(band)))
        })
    }

    /// Draw an upper semicircle when `dial` is true or a 270-degree arc otherwise on `display`.
    /// The scale uses 32 or 48 sectors. Only the final angular addition wraps at one turn.
    ///
    /// A 0.5 bar peak and a 50 kPa peak share an angle. See
    /// [`reference_peak_and_adjacent_bands_share_affine_geometry_and_omit_outside_values`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/gauge_rendering.rs).
    fn round<D>(
        &self,
        display: &mut D,
        dial: bool,
    ) where
        D: DrawTarget<Color = Rgb565, Error = Infallible>,
    {
        let width = self.graphic.size.width.cast_signed();
        let height = self.graphic.size.height.cast_signed();
        let radius = if dial {
            width.strict_div(2).strict_sub(4).min(height.strict_sub(4))
        } else {
            width.min(height).strict_div(2).strict_sub(3)
        };
        if radius < 4_i32 {
            return;
        }
        let midpoint = self.graphic.center();
        let center = if dial {
            Point::new(midpoint.x, self.graphic.top_left.y.strict_add(height).strict_sub(3))
        } else {
            midpoint
        };
        let start = if dial { 0x8000_u16 } else { 24_576_u16 };
        let segments = if dial { 32_u16 } else { 48_u16 };
        let stroke = if radius >= 35_i32 { 3 } else { 2 };
        let point = |distance, offset| polar(center, distance, start.wrapping_add(offset));
        let (value_color, accent, track, ticks) = self.paint.colors;
        let level = self.reading.level();
        let inner = radius.strict_sub(5);
        if inner >= 2_i32 {
            for (low, high, color) in self.bands() {
                let mut step = low.strict_mul(segments);
                let end = high.strict_mul(segments);
                while step < end {
                    let next = step.strict_div(1024).strict_add(1).strict_mul(1024).min(end);
                    line(display, point(inner, step), point(inner, next), color, 2);
                    step = next;
                }
            }
        }
        // A complete accent follows the exact same integer stroke as its track.
        // Keep both only at the split, in the original order at segment joins.
        let filled = if dial {
            0
        } else {
            level.unwrap_or(0).strict_mul(segments)
        };
        let mut segment_start = point(radius, 0);
        for index in 0..segments {
            let offset = index.strict_mul(1024);
            let next = offset.strict_add(1024);
            let last = point(radius, next);
            line(
                display,
                segment_start,
                last,
                if filled >= next { accent } else { track },
                stroke,
            );
            if offset < filled && filled < next {
                line(display, segment_start, point(radius, filled), accent, stroke);
            }
            segment_start = last;
        }
        for tick in 0_u16..=4 {
            let offset = tick.strict_mul(segments).strict_mul(256);
            line(
                display,
                point(radius.strict_sub(3), offset),
                point(radius, offset),
                ticks,
                1,
            );
        }
        if dial && let Some(current) = level {
            line(
                display,
                center,
                point(radius.strict_sub(4), current.strict_mul(segments)),
                accent,
                2,
            );
            fill(
                display,
                Rectangle::new(translated(center, -1, -1), Size::new(3, 3)),
                value_color,
            );
        }
        for (marker, held, color) in self.markers() {
            let step = marker.strict_mul(segments);
            let first = point(radius.strict_sub(8), step);
            line(
                display,
                first,
                point(radius.strict_add(2), step),
                color,
                if held { 2 } else { 1 },
            );
            if !held {
                fill(
                    display,
                    Rectangle::new(translated(first, -1, -1), Size::new(3, 3)),
                    color,
                );
            }
        }
    }

    /// Paint a continuous or `segmented` horizontal bar and markers on `display`.
    ///
    /// A 0.5 bar peak and a 50 kPa peak share a column. See
    /// [`reference_peak_and_adjacent_bands_share_affine_geometry_and_omit_outside_values`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/gauge_rendering.rs).
    fn horizontal<D>(
        &self,
        display: &mut D,
        segmented: bool,
    ) where
        D: DrawTarget<Color = Rgb565, Error = Infallible>,
    {
        let (_, accent, track, ticks) = self.paint.colors;
        let top = self.graphic.center().y.strict_sub(5);
        let width = self.graphic.size.width.strict_sub(4);
        let origin = Point::new(self.graphic.top_left.x.strict_add(2), top);
        let pixels = |position: u16| u32::from(position).strict_mul(width).strict_div(1024);
        for (low, high, color) in self.bands() {
            let left = pixels(low);
            let right = pixels(high);
            fill(
                display,
                Rectangle::new(
                    translated(origin, left.cast_signed(), -4),
                    Size::new(right.strict_sub(left), 3),
                ),
                color,
            );
        }
        let level = self.reading.level();
        if segmented {
            for segment in 0_u32..12 {
                let left = segment.strict_mul(width).strict_div(12);
                let right = segment.strict_add(1).strict_mul(width).strict_div(12);
                let color = if level.is_some_and(|current| u32::from(current).strict_mul(12) > segment.strict_mul(1024))
                {
                    accent
                } else {
                    track
                };
                fill(
                    display,
                    Rectangle::new(
                        translated(origin, left.cast_signed(), 0),
                        Size::new(right.strict_sub(left).saturating_sub(1), 10),
                    ),
                    color,
                );
            }
        } else {
            let filled = level.map_or(0, pixels);
            fill(
                display,
                Rectangle::new(
                    translated(origin, filled.cast_signed(), 0),
                    Size::new(width.strict_sub(filled), 10),
                ),
                track,
            );
            fill(display, Rectangle::new(origin, Size::new(filled, 10)), accent);
        }
        let last = width.strict_sub(1);
        for tick in 0_u32..=4 {
            let column = origin.x.strict_add(tick.strict_mul(last).strict_div(4).cast_signed());
            line(
                display,
                Point::new(column, top.strict_add(11)),
                Point::new(column, top.strict_add(13)),
                ticks,
                1,
            );
        }
        for (position, held, color) in self.markers() {
            let column = origin
                .x
                .strict_add(u32::from(position).strict_mul(last).strict_div(1024).cast_signed());
            let upper = top.strict_sub(5);
            line(
                display,
                Point::new(column, upper),
                Point::new(column, top.strict_add(10)),
                color,
                if held { 2 } else { 1 },
            );
            if !held {
                line(
                    display,
                    Point::new(column.strict_sub(2), upper),
                    Point::new(column.strict_add(2), upper),
                    color,
                    1,
                );
            }
        }
    }

    /// Paint a vertical bar from the lower endpoint up, including visible markers on `display`.
    ///
    /// A 0.5 bar peak and a 50 kPa peak share a row. See
    /// [`reference_peak_and_adjacent_bands_share_affine_geometry_and_omit_outside_values`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/gauge_rendering.rs).
    fn vertical<D>(
        &self,
        display: &mut D,
    ) where
        D: DrawTarget<Color = Rgb565, Error = Infallible>,
    {
        let (_, accent, track, ticks) = self.paint.colors;
        let center = self.graphic.center();
        let height = self.graphic.size.height.saturating_sub(4);
        let origin = Point::new(center.x.strict_sub(6), self.graphic.top_left.y.strict_add(2));
        let offset = |position: u16, extent: u32| {
            1024_u32
                .strict_sub(u32::from(position))
                .strict_mul(extent)
                .strict_div(1024)
        };
        for (low, high, color) in self.bands() {
            let top = offset(high, height);
            let bottom = offset(low, height);
            fill(
                display,
                Rectangle::new(
                    translated(origin, -4, top.cast_signed()),
                    Size::new(3, bottom.strict_sub(top)),
                ),
                color,
            );
        }
        // Round the filled extent down first. Rounding the complementary
        // fraction instead can shift a partial bar up by one pixel.
        let filled = height
            .strict_mul(u32::from(self.reading.level().unwrap_or(0)))
            .strict_div(1024);
        let remaining = height.strict_sub(filled);
        fill(display, Rectangle::new(origin, Size::new(12, remaining)), track);
        fill(
            display,
            Rectangle::new(translated(origin, 0, remaining.cast_signed()), Size::new(12, filled)),
            accent,
        );
        let last = height.saturating_sub(1);
        for tick in 0_u32..=4 {
            let row = origin.y.strict_add(tick.strict_mul(last).strict_div(4).cast_signed());
            line(
                display,
                Point::new(center.x.strict_add(8), row),
                Point::new(center.x.strict_add(11), row),
                ticks,
                1,
            );
        }
        for (position, held, color) in self.markers() {
            let row = origin.y.strict_add(offset(position, last).cast_signed());
            let left = origin.x.strict_sub(5);
            line(
                display,
                Point::new(left, row),
                Point::new(origin.x.strict_add(12), row),
                color,
                if held { 2 } else { 1 },
            );
            if !held {
                line(
                    display,
                    Point::new(left, row.strict_sub(2)),
                    Point::new(left, row.strict_add(2)),
                    color,
                    1,
                );
            }
        }
    }
}

/// Return the RGB565 color of `band` without channel conversion.
///
/// Band colors survive a change from Celsius to Fahrenheit. See
/// [`reference_peak_and_adjacent_bands_share_affine_geometry_and_omit_outside_values`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/gauge_rendering.rs).
fn band_color(band: &Band) -> Rgb565 { Rgb565::from(RawU16::new(band.color.0)) }

/// Converts canonical `band` using decorations `decoration`, intersects it with `reading`,
/// and returns quantized low/high positions; empty or invalid intersections return `None`.
///
/// Zero Celsius and 32 Fahrenheit have the same normalized position. See
/// [`reference_peak_and_adjacent_bands_share_affine_geometry_and_omit_outside_values`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/gauge_rendering.rs).
fn band_levels(
    reading: Reading,
    decoration: Decorations<'_>,
    band: &Band,
) -> Option<(u16, u16)> {
    let lo = decoration.unit.value(band.min, decoration.stoich).max(reading.min);
    let hi = decoration.unit.value(band.max, decoration.stoich).min(reading.max);
    if lo >= hi {
        return None;
    }
    Some((reading.marker_level(lo)?, reading.marker_level(hi)?))
}

/// Returns finite `value` formatted to the greatest precision up to three decimals
/// fitting `width` pixels in `FONT_4X6`, removing trailing zeros and normalizing -0.
///
/// Returns `--` when invalid/unfittable; that fallback itself needs eight pixels.
///
/// At 36 pixels, 1.234 keeps all three decimal places. See
/// [`compact_endpoint_labels_distinguish_narrow_scales_and_fit_extremes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/widgets/gauge.rs).
fn endpoint(
    value: f32,
    width: u32,
) -> heapless::String<16> {
    use core::fmt::Write as _;
    for decimals in (0..=3).rev() {
        let mut text = heapless::String::new();
        if value.is_finite() && write!(text, "{value:.decimals$}").is_ok() {
            if text.contains('.') {
                while text.ends_with('0') {
                    text.truncate(text.len().saturating_sub(1));
                }
                if text.ends_with('.') {
                    text.truncate(text.len().saturating_sub(1));
                }
            }
            if text == "-0" {
                text = cell_text::label("0");
            }
            if u32::try_from(text.len()).is_ok_and(|bytes| bytes.strict_mul(4) <= width) {
                return text;
            }
        }
    }
    cell_text::label("--")
}

/// Exact complete-value lane used by gauge rendering and fit diagnostics.
///
/// Returns the bounded primary-value rectangle for `bounds`, or `None` when
/// coordinates/dimensions fail the same admission as gauge drawing.
///
/// # Examples
///
/// ```
/// use dashboard_core::widgets::gauge::value_lane;
/// use embedded_graphics::geometry::{Point, Size};
/// use embedded_graphics::primitives::Rectangle;
/// assert!(
///     value_lane(Rectangle::new(Point::zero(), Size::new(19, 80))).is_none(),
///     "undersized gauge"
/// );
/// assert!(
///     value_lane(Rectangle::new(Point::zero(), Size::new(76, 103))).is_some(),
///     "native cell fits"
/// );
/// ```
#[inline]
#[must_use = "use the admitted value lane"]
pub fn value_lane(bounds: Rectangle) -> Option<Rectangle> { regions(bounds).map(|(_, _, value, _)| value) }

/// Returns capped bounds, graphic lane, complete-value lane and max integer scale
/// for `bounds`.
///
/// Coordinates outside `-320..=320`, width<20 or height<28 return
/// `None`; ordinary width caps at 156, exactly 236 is retained, and height caps at 198.
///
/// An undersized region emits no pixels. See
/// [`public_gauge_draw_caps_geometry_before_iteration_and_handles_tiny_regions`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/gauge_rendering.rs).
fn regions(bounds: Rectangle) -> Option<(Rectangle, Rectangle, Rectangle, u32)> {
    if !(-320_i32..=320_i32).contains(&bounds.top_left.x) || !(-320_i32..=320_i32).contains(&bounds.top_left.y) {
        return None;
    }
    // The extra wide lane is the native portrait two-column widget. Arbitrary
    // oversized public inputs retain the historical bounded workload.
    let width = if bounds.size.width == 236 {
        236
    } else {
        bounds.size.width.min(156)
    };
    let height = bounds.size.height.min(198);
    if width < 20 || height < 28 {
        return None;
    }
    let panel = Rectangle::new(bounds.top_left, Size::new(width, height));
    // Wide, short cells spend their extra width on the primary reading rather
    // than squeezing a larger font into the compact graphic's vertical lane.
    let wide = (width >= 120 || (width == 116 && height < 60)) && height < 100;
    let number_height = if height >= 100 || wide {
        36.min(height.strict_sub(10))
    } else {
        22
    };
    let graphic_height = if wide {
        height.strict_sub(10)
    } else {
        height.saturating_sub(number_height.strict_add(10))
    };
    let graphic_width = if wide { width.strict_div(2).strict_sub(4) } else { width };
    let graphic = Rectangle::new(bounds.top_left, Size::new(graphic_width, graphic_height));
    let value = if wide {
        Rectangle::new(
            translated(
                bounds.top_left,
                width.strict_div(2).cast_signed(),
                graphic_height.strict_sub(number_height).strict_div(2).cast_signed(),
            ),
            Size::new(width.strict_sub(width.strict_div(2)), number_height),
        )
    } else {
        Rectangle::new(
            translated(bounds.top_left, 0, graphic_height.cast_signed()),
            Size::new(width, number_height),
        )
    };
    Some((panel, graphic, value, if height >= 100 || wide { 2 } else { 1 }))
}

#[cfg(test)]
/// Endpoint precision, sign normalization and bounded-width regressions.
mod tests {
    extern crate alloc;
    use core::iter;

    use embedded_graphics::prelude::{DrawTarget as _, DrawTargetExt as _, RgbColor as _};

    use self::alloc::format;
    use self::alloc::string::String as Message;
    use super::{Face, Paint, Point, Reading, Rectangle, Rgb565, Size, endpoint, line, polar, translated};
    use crate::ble::session::fixture_checks::{check, check_eq};
    use crate::display::{FrameBuffer, St7789Renderer};

    /// Returns an undecorated test face at `level` out of 1024, or unavailable,
    /// with `size` in pixels. All four roles have distinct non-background colours.
    fn fixture(
        size: Size,
        level: Option<u16>,
    ) -> Face<'static> {
        Face {
            graphic: Rectangle::new(Point::new(23, 31), size),
            reading: Reading {
                min: 0.0,
                max: 1024.0,
                value: level.map(f32::from),
                peak: None,
            },
            paint: Paint {
                colors: (Rgb565::WHITE, Rgb565::RED, Rgb565::BLUE, Rgb565::GREEN),
                decorations: None,
            },
        }
    }

    /// Paints the original track, per-segment accent and tick order into `frame` for `face`.
    ///
    /// The graphic is square with a diameter of 14 to 152 pixels. `level` out of 1024
    /// controls the accent independently of production quantization. No peak or bands.
    fn layered_arc(
        frame: &mut FrameBuffer,
        face: &Face<'_>,
        level: Option<u16>,
    ) {
        let mut target = St7789Renderer::new(frame);
        let mut display = target.clipped(&face.graphic);
        let center = face.graphic.center();
        let radius = face.graphic.size.height.strict_div(2).cast_signed().strict_sub(3);
        let width = if radius < 35_i32 { 2 } else { 3 };
        let point = |distance, phase| polar(center, distance, 24_576_u16.wrapping_add(phase));
        for index in 0_u16..48 {
            let start = index.strict_mul(1024);
            let end = start.strict_add(1024);
            let first = point(radius, start);
            line(&mut display, first, point(radius, end), Rgb565::BLUE, width);
            if let Some(value) = level
                && start.strict_div(48) < value
            {
                let last = point(radius, value.strict_mul(48).clamp(start, end));
                line(&mut display, first, last, Rgb565::RED, width);
            }
        }
        for phase in [0_u16, 12_288, 24_576, 36_864, 49_152] {
            line(
                &mut display,
                point(radius.strict_sub(3), phase),
                point(radius, phase),
                Rgb565::GREEN,
                1,
            );
        }
    }

    /// Every integer indicator, seam, partial join and tick must match the earlier
    /// layered raster even when adjacent points coincide at the smallest radius.
    ///
    /// # Errors
    /// Returns the first changed diameter and quantized level.
    #[test]
    fn circular_strokes_match_layered_pixels_at_every_level() -> Result<(), Message> {
        let mut reference = FrameBuffer::new();
        let mut candidate = FrameBuffer::new();
        for diameter in [14, 75, 76, 152] {
            for level in iter::once(None).chain((0..=1024).map(Some)) {
                let face = fixture(Size::new(diameter, diameter), level);
                let mut target = St7789Renderer::new(&mut candidate);
                target.clear_buffer(Rgb565::MAGENTA);
                St7789Renderer::new(&mut reference).clear_buffer(Rgb565::MAGENTA);
                layered_arc(&mut reference, &face, level);
                face.round(&mut target.clipped(&face.graphic), false);
                check!(candidate == reference, "diameter {diameter}, level {level:?}");
            }
        }
        Ok(())
    }

    /// Solid indicators match an unavailable track with an independent, bottom-
    /// or left-anchored accent. The fixture has no markers over the filled area.
    ///
    /// # Errors
    /// Returns the first changed size, direction and level, including both endpoints.
    #[test]
    fn solid_bars_match_full_track_overpaint_at_every_level() -> Result<(), Message> {
        let mut reference = FrameBuffer::new();
        let mut candidate = FrameBuffer::new();
        for size in [Size::new(21, 17), Size::new(76, 40), Size::new(236, 151)] {
            let empty = fixture(size, None);
            let center = empty.graphic.center();
            for vertical in [false, true] {
                for level in iter::once(None).chain((0..=1024).map(Some)) {
                    let face = fixture(size, level);
                    let mut target = St7789Renderer::new(&mut candidate);
                    let mut expected = St7789Renderer::new(&mut reference);
                    target.clear_buffer(Rgb565::MAGENTA);
                    expected.clear_buffer(Rgb565::MAGENTA);
                    let extent = if vertical { size.height } else { size.width }.strict_sub(4);
                    let filled = extent.strict_mul(u32::from(level.unwrap_or(0))).strict_div(1024);
                    let accent = if vertical {
                        empty.vertical(&mut expected);
                        face.vertical(&mut target);
                        Rectangle::new(
                            translated(Point::new(center.x, 33), -6, extent.strict_sub(filled).cast_signed()),
                            Size::new(12, filled),
                        )
                    } else {
                        empty.horizontal(&mut expected, false);
                        face.horizontal(&mut target, false);
                        Rectangle::new(Point::new(25, center.y.strict_sub(5)), Size::new(filled, 10))
                    };
                    let Ok(()) = expected.fill_solid(&accent, Rgb565::RED);
                    check!(
                        candidate == reference,
                        "size {size:?}, vertical {vertical}, level {level:?}"
                    );
                }
            }
        }
        Ok(())
    }

    /// # Errors
    /// Returns an error when interpolation across the east seam misses the last
    /// pixel in either quadrant or reverses the clockwise direction.
    #[test]
    fn clockwise_seam() -> Result<(), Message> {
        let origin = Point::new(0, 0);
        check_eq!(polar(origin, 100, 0), Point::new(100, 0));
        check_eq!(polar(origin, 100, 1024), Point::new(99, 9));
        check_eq!(polar(origin, 100, 64512), Point::new(99, -9));
        check_eq!(polar(origin, 100, u16::MAX), Point::new(99, 0));
        Ok(())
    }

    #[test]
    /// # Errors
    /// Returns an error for an incorrect string or width.
    /// Confirms narrow-scale precision is retained while extreme finite labels still fit their lanes.
    fn compact_endpoint_labels_distinguish_narrow_scales_and_fit_extremes() -> Result<(), Message> {
        check_eq!(endpoint(1.230, 36), "1.23");
        check_eq!(endpoint(1.234, 36), "1.234");
        check_eq!(endpoint(1200., 36), "1200");
        check_eq!(endpoint(-0., 36), "0");
        check_eq!(endpoint(0.0001, 36), "0");
        for value in [-1_000_000.0, -2000.0, 0.0, 2000.0, 1_000_000.0] {
            check!(endpoint(value, 36).len().strict_mul(4) <= 36);
        }
        Ok(())
    }
}
