//! Shared widget capabilities, canonical gauge limits and quantized RGB565 appearance contracts.
//! Visibility and validation are separate: hidden options/colors remain stored and admissible.
/// Shared selector/style/span truth. Readout compatibility is independently validated.
///
/// # Examples
///
/// ```
/// use dashboard_config::{Channel, Placement, Span, WidgetCapabilities, default_widget};
/// let tile: dashboard_config::Widget = default_widget(
///     Channel::Oil,
///     1,
///     1,
///     Placement {
///         column: 0,
///         row: 0,
///         span: Span::OneByOne,
///     },
/// );
/// let capabilities: WidgetCapabilities = tile.capabilities();
/// assert!(capabilities.history, "numeric history");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WidgetCapabilities {
    /// Layout can display secondary units/readout decoration.
    pub secondary: bool,
    /// Layout supports a history trace; currently numeric widgets only.
    pub history: bool,
    /// Combined marker, band and legend support for this gauge.
    pub gauge: GaugeDecoration,
    /// Layout supports accumulated average/extrema presentation.
    pub statistics: bool,
}
/// Gauge decorations available at the selected size.
///
/// # Examples
///
/// ```
/// use dashboard_config::{Channel, GaugeDecoration, GaugeKind, Placement, Span, default_widget};
/// let mut tile: dashboard_config::Widget = default_widget(
///     Channel::Oil,
///     1,
///     1,
///     Placement {
///         column: 0,
///         row: 0,
///         span: Span::OneByOne,
///     },
/// );
/// tile.gauge.kind = GaugeKind::Dial;
/// assert_eq!(
///     tile.capabilities().gauge,
///     GaugeDecoration::Compact,
///     "compact gauge"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GaugeDecoration {
    /// Group and numeric widgets draw no gauge markers or bands.
    None,
    /// Gauge supports markers and bands without a legend.
    Compact,
    /// A large gauge has room for band labels as well.
    Labeled,
}

impl WidgetCapabilities {
    /// Returns whether peak and reference markers fit this gauge.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{Channel, GaugeKind, Placement, Span, default_widget};
    /// let mut tile: dashboard_config::Widget = default_widget(
    ///     Channel::Oil,
    ///     1,
    ///     1,
    ///     Placement {
    ///         column: 0,
    ///         row: 0,
    ///         span: Span::OneByOne,
    ///     },
    /// );
    /// tile.gauge.kind = GaugeKind::Dial;
    /// assert!(
    ///     dashboard_config::WidgetCapabilities::markers(tile.capabilities()),
    ///     "dial accepts a reference marker"
    /// );
    /// ```
    #[inline]
    #[must_use = "check marker support before drawing"]
    pub const fn markers(self) -> bool { !matches!(self.gauge, GaugeDecoration::None) }

    /// Returns whether a colored gauge band can be shown at this size.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{Channel, Placement, Span, default_widget};
    /// let tile: dashboard_config::Widget = default_widget(
    ///     Channel::Oil,
    ///     1,
    ///     1,
    ///     Placement {
    ///         column: 0,
    ///         row: 0,
    ///         span: Span::OneByOne,
    ///     },
    /// );
    /// assert!(
    ///     !dashboard_config::WidgetCapabilities::bands(tile.capabilities()),
    ///     "numeric tiles do not draw bands"
    /// );
    /// ```
    #[inline]
    #[must_use = "check band support before drawing"]
    pub const fn bands(self) -> bool { !matches!(self.gauge, GaugeDecoration::None) }

    /// Returns whether this gauge supports the band legend.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{Channel, GaugeKind, Placement, Span, default_widget};
    /// let mut tile: dashboard_config::Widget = default_widget(
    ///     Channel::Oil,
    ///     1,
    ///     1,
    ///     Placement {
    ///         column: 0,
    ///         row: 0,
    ///         span: Span::OneByOne,
    ///     },
    /// );
    /// tile.gauge.kind = GaugeKind::Circular;
    /// assert!(
    ///     !dashboard_config::WidgetCapabilities::band_labels(tile.capabilities()),
    ///     "compact gauge omits its legend"
    /// );
    /// tile.placement.span = Span::TwoByTwo;
    /// assert!(
    ///     dashboard_config::WidgetCapabilities::band_labels(tile.capabilities()),
    ///     "large gauge shows the legend"
    /// );
    /// ```
    #[inline]
    #[must_use = "reserve legend rows only when labels fit"]
    pub const fn band_labels(self) -> bool { matches!(self.gauge, GaugeDecoration::Labeled) }
}
use core::iter::once;
use core::ops::ControlFlow;

use serde::de::Error as _;
use serde::{Deserialize, Serialize};

use crate::Channel;

/// Renderer presentation family; numerical values and raw warnings keep their original semantics.
///
/// # Examples
///
/// ```
/// use dashboard_config::GaugeKind;
/// assert_eq!(
///     GaugeKind::default(),
///     GaugeKind::Numeric,
///     "numeric display by default"
/// );
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum GaugeKind {
    #[default]
    /// Numeric value with optional history and statistics.
    Numeric,
    /// Circular arc indicator.
    Circular,
    /// Needle dial indicator.
    Dial,
    /// Continuous horizontal bar.
    Horizontal,
    /// Continuous vertical bar.
    Vertical,
    /// Discrete horizontal segment indicator.
    Segmented,
}
impl GaugeKind {
    /// Stable complete style picker order.
    pub const ALL: [Self; 6] = [
        Self::Numeric,
        Self::Circular,
        Self::Dial,
        Self::Horizontal,
        Self::Vertical,
        Self::Segmented,
    ];

    /// Return the fixed human-readable style label.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::GaugeKind;
    /// assert_eq!(GaugeKind::Dial.label(), "Needle dial", "gauge picker");
    /// ```
    #[inline]
    #[must_use = "use the display label in the style picker"]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Numeric => "Numeric & history",
            Self::Circular => "Circular arc",
            Self::Dial => "Needle dial",
            Self::Horizontal => "Horizontal bar",
            Self::Vertical => "Vertical bar",
            Self::Segmented => "Segmented bar",
        }
    }

    /// Return whether the style is the numeric/history renderer rather than a gauge.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::GaugeKind;
    /// assert!(!GaugeKind::Segmented.is_numeric(), "segmented is a gauge");
    /// ```
    #[inline]
    #[must_use = "numeric and gauge layouts support different options"]
    pub const fn is_numeric(self) -> bool { matches!(self, Self::Numeric) }
}

/// Candidate gauge bounds in canonical units; display spans are not operating-limit advice.
///
/// # Examples
///
/// ```
/// use dashboard_config::{Channel, Gauge};
/// let gauge = Gauge::for_channel(Channel::Boost);
/// assert_eq!(gauge.min.to_bits(), (-1.0_f32).to_bits(), "relative bar");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Gauge {
    /// Presentation family, independent of channel selection.
    pub kind: GaugeKind,
    /// Initial lower finite channel-domain limit.
    pub min: f32,
    /// Initial upper finite channel-domain limit, at least 0.001 above `min`.
    pub max: f32,
    /// Expand from initial limits using producer extrema; statistics reset restores the baseline.
    pub expand: bool,
}
impl Gauge {
    /// Return numeric, nonexpanding display defaults for `channel`; no warning threshold is implied.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{Channel, Gauge};
    /// let gauge = Gauge::for_channel(Channel::Water);
    /// assert_eq!(
    ///     gauge.max.to_bits(),
    ///     130.0_f32.to_bits(),
    ///     "coolant range in Celsius"
    /// );
    /// ```
    #[inline]
    #[must_use = "apply the channel-specific gauge limits"]
    pub const fn for_channel(channel: Channel) -> Self {
        let (min, max) = match channel {
            Channel::Boost => (-1.0, 3.0),
            Channel::Oil => (0.0, 150.0),
            Channel::Water => (40.0, 130.0),
            Channel::Dsg => (0.0, 140.0),
            Channel::Iat => (-20.0, 80.0),
            Channel::Egt => (0.0, 1200.0),
            Channel::Battery => (8.0, 16.0),
            Channel::Lambda => (0.7, 1.3),
        };
        Self {
            kind: GaugeKind::Numeric,
            min,
            max,
            expand: false,
        }
    }

    /// Return whether endpoints are finite, within `channel`'s domain and separated by at least 0.001.
    /// Shape selection and automatic expansion do not weaken initial endpoint admission.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{Channel, Gauge};
    /// let mut gauge = Gauge::for_channel(Channel::Oil);
    /// assert!(gauge.valid(Channel::Oil), "initial domain");
    /// gauge.max = f32::NAN;
    /// assert!(!gauge.valid(Channel::Oil), "nonfinite endpoint");
    /// ```
    #[inline]
    #[must_use = "reject a range outside the channel domain"]
    pub fn valid(
        self,
        channel: Channel,
    ) -> bool {
        self.valid_domain(channel.domain())
    }

    /// Return whether endpoints fit the finite inclusive `domain` and are at least 0.001 apart.
    /// Used for dormant group bounds without introducing a scalar identity.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{Channel, Gauge};
    /// let gauge = Gauge::for_channel(Channel::Battery);
    /// assert!(gauge.valid_domain((0.0, 20.0)), "encloses both limits");
    /// assert!(!gauge.valid_domain((9.0, 20.0)), "excludes the lower limit");
    /// ```
    #[inline]
    #[must_use = "check both endpoints and the minimum span"]
    pub fn valid_domain(
        self,
        domain: (f32, f32),
    ) -> bool {
        let (low, high) = domain;
        self.min.is_finite()
            && self.max.is_finite()
            && self.min >= low
            && self.max <= high
            && self.max - self.min >= 0.001
    }

    /// Return configured bounds, expanded by `minimum`/`maximum` only when enabled.
    /// Missing, nonfinite or absolute values above 1,000,000 are ignored. This method
    /// assumes initial bounds were admitted and retains no history; producer statistics
    /// define expansion/reset lifetime. A reversed extrema pair cannot shrink the baseline.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{Channel, Gauge};
    /// let mut gauge = Gauge::for_channel(Channel::Oil);
    /// gauge.expand = true;
    /// let bounds = Gauge::limits(gauge, Some(f32::NAN), Some(160.0));
    /// assert_eq!(
    ///     bounds.0.to_bits(),
    ///     0.0_f32.to_bits(),
    ///     "nonfinite input ignored"
    /// );
    /// assert_eq!(bounds.1.to_bits(), 160.0_f32.to_bits(), "new maximum");
    /// ```
    #[inline]
    #[must_use = "use the resulting limits to position the indicator"]
    pub fn limits(
        self,
        minimum: Option<f32>,
        maximum: Option<f32>,
    ) -> (f32, f32) {
        let mut bounds = (self.min, self.max);
        if self.expand {
            if let Some(min) = minimum.filter(|value| value.is_finite() && value.abs() <= 1_000_000.0) {
                bounds.0 = bounds.0.min(min);
            }
            if let Some(max) = maximum.filter(|value| value.is_finite() && value.abs() <= 1_000_000.0) {
                bounds.1 = bounds.1.max(max);
            }
        }
        bounds
    }
}

/// Native panel colour, two bytes in RAM.
///
/// Human-readable files use `#RRGGBB`. Export expands the quantized RGB565 value.
///
/// # Examples
///
/// ```
/// use dashboard_config::Color;
///
/// assert_eq!(
///     Color(0x07E0).rgb888(),
///     [0, 255, 0],
///     "six green bits are set"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color(
    /// Packed red:5/green:6/blue:5 bits; byte transmission order belongs to the display driver.
    pub u16,
);
impl Color {
    /// Return whether this color and `other` pass the conservative product contrast floor.
    /// Product visibility guard, not a WCAG conformance claim. sRGB luminance
    /// of the actual quantized RGB565 colour, with a conservative 3:1 boundary.
    /// Q16 tables use the W3C/IEC sRGB transfer function, rounded to nearest.
    /// No powf, allocation or frame-time conversion is required on the Pico.
    /// Transfer definition: <https://www.w3.org/TR/css-color-4/#color-conversion-code>.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::Color;
    /// assert!(Color(0).contrasts(Color(0xFFFF)), "black versus white");
    /// assert!(!Color(0).contrasts(Color(0)), "identical colors");
    /// ```
    #[inline]
    #[must_use = "check the quantized contrast before accepting this pair"]
    pub fn contrasts(
        self,
        other: Self,
    ) -> bool {
        let (Some(left), Some(right)) = (self.luminance(), other.luminance()) else {
            return false;
        };
        // One Q16 unit on each side bounds table and arithmetic rounding.
        let brighter = left.max(right).checked_add(3276);
        let threshold = left.min(right).checked_add(3278).and_then(|value| value.checked_mul(3));
        brighter
            .zip(threshold)
            .is_some_and(|(level, required)| level >= required)
    }

    /// Returns Q16 luminance in 0..=65535. A missing table entry or overflow
    /// rejects the pair. All weighted sums fit `u32` for every RGB565 color.
    ///
    /// The quantized contrast floor is checked against an independent transfer function in
    /// [`quantized_contrast_matches_independent_srgb_reference_conservatively`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/colours.rs).
    fn luminance(self) -> Option<u32> {
        let red = u32::from(*LINEAR_5.get(usize::from(self.0 >> 11_u8))?);
        let green = u32::from(*LINEAR_6.get(usize::from((self.0 >> 5_u8) & 63))?);
        let blue = u32::from(*LINEAR_5.get(usize::from(self.0 & 31))?);
        red.checked_mul(2126)?
            .checked_add(green.checked_mul(7152)?)?
            .checked_add(blue.checked_mul(722)?)?
            .checked_div(10_000)
    }

    /// Return RGB565 by truncating the low bits of eight-bit `red`, `green` and `blue`.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::Color;
    ///
    /// assert_eq!(
    ///     Color::rgb(255, 3, 7).0,
    ///     0xF800,
    ///     "low green and blue bits are discarded"
    /// );
    /// ```
    #[inline]
    #[must_use = "Use the quantized panel colour."]
    pub const fn rgb(
        red: u8,
        green: u8,
        blue: u8,
    ) -> Self {
        let high = (red & 0xF8) | (green >> 5_u8);
        let low = ((green & 0x1C) << 3_u8) | (blue >> 3_u8);
        Self(u16::from_be_bytes([high, low]))
    }

    /// Return represented `[red, green, blue]` bytes using high-bit replication.
    /// Original RGB888 input low bits cannot be recovered after quantization.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::Color;
    ///
    /// assert_eq!(
    ///     Color(0xFFFF).rgb888(),
    ///     [255; 3],
    ///     "full-scale white stays white"
    /// );
    /// ```
    #[inline]
    #[must_use = "Use the expanded channels for display or export."]
    pub const fn rgb888(self) -> [u8; 3] {
        let [high, low] = self.0.to_be_bytes();
        let green = ((high & 7) << 3_u8) | (low >> 5_u8);
        let blue = low & 31;
        [
            (high & 0xF8) | (high >> 5_u8),
            (green << 2_u8) | (green >> 4_u8),
            (blue << 3_u8) | (blue >> 2_u8),
        ]
    }

    /// Parse exact `#RRGGBB` from `text`, case-insensitive hex, and return quantized color.
    /// Missing prefix, wrong length or nonhex characters return `None`; no whitespace is trimmed.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::Color;
    ///
    /// assert_eq!(Color::parse("#0000ff"), Some(Color(31)), "lowercase blue");
    /// assert_eq!(Color::parse("#+12345"), None, "a sign is not a hex digit");
    /// ```
    #[inline]
    #[must_use = "Check that the colour is a valid six-digit hex value."]
    pub fn parse(text: &str) -> Option<Self> {
        let digits = text.strip_prefix('#')?;
        if digits.len() != 6 || !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        let Ok(raw) = u32::from_str_radix(digits, 16) else {
            return None;
        };
        let [0, red, green, blue] = raw.to_be_bytes() else {
            return None;
        };
        Some(Self::rgb(red, green, blue))
    }

    /// Return uppercase `#RRGGBB` for the represented color, not the pre-quantization input.
    ///
    /// Exactly seven ASCII characters fit the seven-byte string. Each input byte
    /// contributes two hexadecimal digits, including leading zeroes.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::Color;
    ///
    /// assert_eq!(
    ///     Color(0xF81F).hex().as_str(),
    ///     "#FF00FF",
    ///     "red and blue yield magenta"
    /// );
    /// ```
    #[inline]
    #[must_use = "Use the colour string in human-readable settings."]
    pub fn hex(self) -> heapless::String<7> {
        let digits = self.rgb888().into_iter().flat_map(|byte| [byte >> 4_u8, byte & 15]);
        once('#')
            .chain(digits.map(|nibble| {
                // Both inputs to this mapping are masked to 0..=15.
                char::from(if nibble < 10 {
                    b'0'.wrapping_add(nibble)
                } else {
                    (b'A' - 10).wrapping_add(nibble)
                })
            }))
            .collect()
    }
}
impl Serialize for Color {
    /// Write represented hex text or packed binary `u16` to `serializer` according to its mode.
    /// Returns serializer output/error; byte endianness is delegated to the binary format.
    ///
    /// A changed palette survives binary and optional JSON import in
    /// [`palette_changes_preserve_binary_and_json_roundtrips`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/colours.rs).
    #[inline]
    fn serialize<S>(
        &self,
        serializer: S,
    ) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        if serializer.is_human_readable() {
            serializer.serialize_str(&self.hex())
        } else {
            serializer.serialize_u16(self.0)
        }
    }
}
impl<'de> Deserialize<'de> for Color {
    /// Read color from `deserializer`; returns bounded hex parsing errors in human mode.
    /// Binary mode accepts every `u16` bit pattern as RGB565.
    ///
    /// A changed palette survives binary and optional JSON import in
    /// [`palette_changes_preserve_binary_and_json_roundtrips`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/colours.rs).
    #[inline]
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        if deserializer.is_human_readable() {
            let text = heapless::String::<7>::deserialize(deserializer)?;
            Self::parse(&text).ok_or_else(|| D::Error::custom("expected #RRGGBB"))
        } else {
            u16::deserialize(deserializer).map(Self)
        }
    }
}

/// Popup text/fill colors; admission requires foreground contrast against background.
///
/// # Examples
///
/// ```
/// use dashboard_config::{Color, WarningColors};
/// assert_eq!(
///     WarningColors::default().background,
///     Color(0xF800),
///     "red warning background"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WarningColors {
    /// Popup text color.
    pub foreground: Color,
    /// Popup fill color.
    pub background: Color,
}
impl Default for WarningColors {
    /// Return white text on RGB565 red.
    ///
    /// A changed palette survives binary and optional JSON import in
    /// [`palette_changes_preserve_binary_and_json_roundtrips`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/colours.rs).
    #[inline]
    fn default() -> Self {
        Self {
            foreground: Color(0xFFFF),
            background: Color(0xF800),
        }
    }
}

/// Complete retained per-widget palette, including currently hidden decorations.
///
/// # Examples
///
/// ```
/// use dashboard_config::WidgetColors;
/// assert_eq!(
///     WidgetColors::default().invalid_role(),
///     None,
///     "default palette is legible"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WidgetColors {
    /// Widget fill against which stored foreground roles are checked.
    pub background: Color,
    /// Decorative border; no foreground contrast floor is required.
    pub border: Color,
    /// Channel/custom label text.
    pub label: Color,
    /// Primary numeric value.
    pub value: Color,
    /// Secondary units/AFR decoration.
    pub secondary: Color,
    /// Historical trace.
    pub graph: Color,
    /// Gauge indicator, checked against both background and track.
    pub gauge: Color,
    /// Gauge track, permitted to be subtle against background.
    pub track: Color,
    /// Scale labels and ticks.
    pub ticks: Color,
    /// Average statistic/marker.
    pub average: Color,
    /// Minimum statistic/marker.
    pub minimum: Color,
    /// Maximum statistic/marker.
    pub maximum: Color,
    /// Trend arrow.
    pub trend: Color,
    /// Peak indicator.
    pub peak: Color,
    /// Per-widget warning text/fill pair.
    pub warning: WarningColors,
}
impl Default for WidgetColors {
    /// Return the fixed dark palette with white text, red gauge, orange average and yellow peak.
    ///
    /// A changed palette survives binary and optional JSON import in
    /// [`palette_changes_preserve_binary_and_json_roundtrips`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/colours.rs).
    #[inline]
    fn default() -> Self {
        Self {
            background: Color(0),
            border: Color(0x4208),
            label: Color(0xFFFF),
            value: Color(0xFFFF),
            secondary: Color(0xFFFF),
            graph: Color(0xFFFF),
            gauge: Color::rgb(255, 48, 72),
            track: Color::rgb(44, 48, 56),
            ticks: Color::rgb(156, 168, 184),
            average: Color::rgb(255, 165, 0),
            minimum: Color(0xFFFF),
            maximum: Color(0xFFFF),
            trend: Color(0xFFFF),
            peak: Color(0xFFE0),
            warning: WarningColors::default(),
        }
    }
}

/// Independent editable colour roles. Stored even when a display option is hidden.
///
/// # Examples
///
/// ```
/// use dashboard_config::{ColorRole, WidgetColors};
/// let colors = WidgetColors::default();
/// assert_eq!(
///     ColorRole::WarningBackground.get(&colors),
///     colors.warning.background,
///     "nested warning role"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorRole {
    /// Widget fill.
    Background,
    /// Decorative outline.
    Border,
    /// Widget label text.
    Label,
    /// Primary number.
    Value,
    /// Secondary units/AFR text.
    Secondary,
    /// Historical trace.
    Graph,
    /// Gauge indicator.
    Gauge,
    /// Gauge track.
    Track,
    /// Gauge scale labels/ticks.
    Ticks,
    /// Average statistic/marker.
    Average,
    /// Minimum statistic/marker.
    Minimum,
    /// Maximum statistic/marker.
    Maximum,
    /// Trend arrow.
    Trend,
    /// Peak indication.
    Peak,
    /// Per-widget warning text.
    WarningForeground,
    /// Per-widget warning fill.
    WarningBackground,
}
impl ColorRole {
    /// Stable full palette-editor enumeration, including hidden roles.
    pub const ALL: [Self; 16] = [
        Self::Background,
        Self::Border,
        Self::Label,
        Self::Value,
        Self::Secondary,
        Self::Graph,
        Self::Gauge,
        Self::Track,
        Self::Ticks,
        Self::Average,
        Self::Minimum,
        Self::Maximum,
        Self::Trend,
        Self::Peak,
        Self::WarningForeground,
        Self::WarningBackground,
    ];

    /// Return the fixed human-readable palette field label.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::ColorRole;
    /// assert_eq!(ColorRole::Peak.label(), "New peak", "palette editor label");
    /// ```
    #[inline]
    #[must_use = "use the role name in the palette editor"]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Background => "Background",
            Self::Border => "Border",
            Self::Label => "Label",
            Self::Value => "Primary value",
            Self::Secondary => "Units / AFR",
            Self::Graph => "History line",
            Self::Gauge => "Gauge indicator",
            Self::Track => "Gauge track",
            Self::Ticks => "Scale labels / ticks",
            Self::Average => "Average",
            Self::Minimum => "Minimum",
            Self::Maximum => "Maximum",
            Self::Trend => "Trend arrow",
            Self::Peak => "New peak",
            Self::WarningForeground => "Warning text",
            Self::WarningBackground => "Warning background",
        }
    }

    /// Return this role's retained color from `colors`, independent of current visibility.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{Color, ColorRole, WidgetColors};
    /// assert_eq!(
    ///     ColorRole::Value.get(&WidgetColors::default()),
    ///     Color(0xFFFF),
    ///     "white value text"
    /// );
    /// ```
    #[inline]
    #[must_use = "the role lookup does not mutate the palette"]
    pub const fn get(
        self,
        colors: &WidgetColors,
    ) -> Color {
        match self {
            Self::Background => colors.background,
            Self::Border => colors.border,
            Self::Label => colors.label,
            Self::Value => colors.value,
            Self::Secondary => colors.secondary,
            Self::Graph => colors.graph,
            Self::Gauge => colors.gauge,
            Self::Track => colors.track,
            Self::Ticks => colors.ticks,
            Self::Average => colors.average,
            Self::Minimum => colors.minimum,
            Self::Maximum => colors.maximum,
            Self::Trend => colors.trend,
            Self::Peak => colors.peak,
            Self::WarningForeground => colors.warning.foreground,
            Self::WarningBackground => colors.warning.background,
        }
    }

    /// Set this role in `colors` to `color`; does not validate contrast or alter other roles.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{Color, ColorRole, WidgetColors};
    /// let mut colors = WidgetColors::default();
    /// ColorRole::Peak.set(&mut colors, Color(0xFFFF));
    /// assert_eq!(
    ///     ColorRole::Peak.get(&colors),
    ///     Color(0xFFFF),
    ///     "edit the peak foreground"
    /// );
    /// ```
    #[inline]
    pub const fn set(
        self,
        colors: &mut WidgetColors,
        color: Color,
    ) {
        match self {
            Self::Background => colors.background = color,
            Self::Border => colors.border = color,
            Self::Label => colors.label = color,
            Self::Value => colors.value = color,
            Self::Secondary => colors.secondary = color,
            Self::Graph => colors.graph = color,
            Self::Gauge => colors.gauge = color,
            Self::Track => colors.track = color,
            Self::Ticks => colors.ticks = color,
            Self::Average => colors.average = color,
            Self::Minimum => colors.minimum = color,
            Self::Maximum => colors.maximum = color,
            Self::Trend => colors.trend = color,
            Self::Peak => colors.peak = color,
            Self::WarningForeground => colors.warning.foreground = color,
            Self::WarningBackground => colors.warning.background = color,
        }
    }
}

impl WidgetColors {
    /// Return the first role failing contrast, or `None` if all required pairs pass.
    /// All stored foregrounds remain legible so switching styles/options cannot
    /// turn a valid document into an unrepairable typed edit. Decorative border
    /// and track may be subtle; the indicator must contrast with track and fill.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{ColorRole, WidgetColors};
    /// let mut colors = WidgetColors::default();
    /// assert_eq!(colors.invalid_role(), None, "default palette");
    /// colors.label = colors.background;
    /// assert_eq!(
    ///     colors.invalid_role(),
    ///     Some(ColorRole::Label),
    ///     "hidden label fails contrast"
    /// );
    /// ```
    #[inline]
    #[must_use = "repair any reported contrast failure"]
    pub fn invalid_role(self) -> Option<ColorRole> { self.visit_invalid_roles(ControlFlow::Break).break_value() }

    /// Call `emit` for every failing stored foreground pair, stopping on visitor break.
    /// Returns `Continue(())` after traversal. Gauge may be reported twice when it fails
    /// both background and track comparisons; decorative border/track have no own floor.
    ///
    /// A hidden low-contrast role is still reported in
    /// [`invisible_palette_is_rejected_even_when_role_is_currently_hidden`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/colours.rs).
    pub(crate) fn visit_invalid_roles<Stop, Emit>(
        self,
        mut emit: Emit,
    ) -> ControlFlow<Stop>
    where
        Emit: FnMut(ColorRole) -> ControlFlow<Stop>,
    {
        use ColorRole::{
            Average,
            Gauge,
            Graph,
            Label,
            Maximum,
            Minimum,
            Peak,
            Secondary,
            Ticks,
            Trend,
            Value,
            WarningForeground,
        };
        for role in [
            Label, Value, Secondary, Graph, Gauge, Ticks, Average, Minimum, Maximum, Trend, Peak,
        ] {
            if !role.get(&self).contrasts(self.background) {
                emit(role)?;
            }
        }
        if !self.gauge.contrasts(self.track) {
            emit(Gauge)?;
        }
        if !self.warning.foreground.contrasts(self.warning.background) {
            emit(WarningForeground)?;
        }
        ControlFlow::Continue(())
    }
}

/// Rounded Q16 linear-light values for each replicated five-bit sRGB red/blue level.
const LINEAR_5: [u16; 32] = [
    0, 159, 340, 599, 997, 1453, 2013, 2681, 3570, 4488, 5530, 6700, 8177, 9635, 11235, 12980, 15122, 17187, 19407,
    21787, 24658, 27386, 30282, 33350, 37008, 40449, 44069, 47871, 52369, 56567, 60955, 0xFFFF,
];

/// Rounded Q16 linear-light values for each replicated six-bit sRGB green level.
const LINEAR_6: [u16; 64] = [
    0, 80, 159, 241, 340, 458, 599, 761, 947, 1156, 1391, 1651, 1937, 2250, 2592, 2961, 3464, 3900, 4366, 4864, 5392,
    5953, 6547, 7174, 7834, 8528, 9258, 10022, 10822, 11658, 12530, 13440, 14629, 15623, 16656, 17727, 18837, 19987,
    21177, 22407, 23678, 24990, 26344, 27739, 29176, 30656, 32179, 33745, 35764, 37429, 39138, 40891, 42690, 44534,
    46423, 48359, 50341, 52369, 54445, 56567, 58737, 60955, 63221, 0xFFFF,
];
