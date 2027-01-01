//! Four-cylinder signed corrections; no scalar statistics, decoder or transport.
//!
//! # Examples
//!
//! ```
//! use dashboard_config::{Placement, Span, default_ignition_widget};
//! use dashboard_core::acquisition::AcquisitionOwner;
//! use dashboard_core::widgets::ignition::text;
//! let snapshot = AcquisitionOwner::new().snapshot();
//! let widget = default_ignition_widget(
//!     1,
//!     1,
//!     Placement {
//!         column: 0,
//!         row: 0,
//!         span: Span::OneByOne,
//!     },
//! );
//! let lanes = text(&widget, &snapshot, 0);
//! assert!(
//!     lanes.iter().take(4).all(|lane| lane == "N/A"),
//!     "vehicle corrections remain unsupported"
//! );
//! ```
use core::fmt::{Error, Write as _};

use dashboard_config::{Readout, Widget, WidgetColors};
use embedded_graphics::mono_font::{MonoFont, MonoTextStyle, iso_8859_1};
use embedded_graphics::pixelcolor::Rgb565;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{Line, PrimitiveStyle, Rectangle};
use embedded_graphics::text::Text;

use crate::acquisition::DashboardSnapshot;
use crate::configured_scene::{WarningMarker, WidgetWarning, panel_color};
use crate::cylinders::{Cylinder, IgnitionSource};
use crate::samples::{DataMode, Quality};
use crate::widgets::cell_text::CellText;
use crate::widgets::primitives::translated;

/// Returns four complete visible cylinder strings plus two key-only metadata
/// lanes for `widget` and coherent `snapshot` at monotonic `now_ms`. Each lane
/// is at most 16 UTF-8 bytes.
///
/// Numeric precision is capped at 3. raw-negative values
/// are RET even when rounded to zero. Signed zero is OK and prints unsigned zero.
/// Unqualified values show their quality, never a number or OK. Formatting failure
/// replaces the entire lane with `INVALID`; no truncated prefix is published.
///
/// # Examples
///
/// ```
/// use dashboard_config::{Placement, Span, default_ignition_widget};
/// use dashboard_core::acquisition::AcquisitionOwner;
/// use dashboard_core::widgets::ignition::text;
/// let snapshot = AcquisitionOwner::new().snapshot();
/// let widget = default_ignition_widget(
///     1,
///     1,
///     Placement {
///         column: 0,
///         row: 0,
///         span: Span::OneByOne,
///     },
/// );
/// let lanes = text(&widget, &snapshot, 0);
/// let [one, _, _, _, quality, _] = lanes.0;
/// assert_eq!(one.as_str(), "N/A", "first cylinder unavailable");
/// assert_eq!(quality.as_str(), "NNNN", "four unsupported quality tags");
/// ```
#[inline]
#[must_use = "retain the text together with its quality and source keys"]
pub fn text(
    widget: &Widget,
    snapshot: &DashboardSnapshot,
    now_ms: u64,
) -> CellText {
    let mut result = CellText::default();
    let &mut [
        ref mut one,
        ref mut two,
        ref mut three,
        ref mut four,
        ref mut qualities,
        ref mut sources,
    ] = &mut result.0;
    let decimals = usize::from(widget.display.decimals.min(3));
    for (cylinder, out) in Cylinder::ALL.into_iter().zip([one, two, three, four]) {
        let sample = snapshot.ignition().value_at(cylinder, snapshot.mode(), now_ms);
        let quality = effective_quality(snapshot, cylinder, now_ms);

        if let Some(value) = sample {
            let status = if value < 0.0 { "RET" } else { "OK" };
            let sign = if value < 0.0 { "\u{2212}" } else { "" };
            let magnitude = value.abs();
            let formatted = match widget.advanced.readout {
                Readout::IgnitionNumeric => write!(out, "{sign}{magnitude:.decimals$}\u{b0}"),
                Readout::IgnitionStatus => out.write_str(status),
                Readout::IgnitionStatusAndNumber => write!(out, "{status} {sign}{magnitude:.decimals$}\u{b0}"),
                Readout::Celsius
                | Readout::Fahrenheit
                | Readout::FollowBoost
                | Readout::Bar
                | Readout::Psi
                | Readout::Kpa
                | Readout::Volts
                | Readout::Lambda
                | Readout::Afr
                | Readout::LambdaAndAfr => Err(Error),
            };
            if formatted.is_err() {
                *out = super::cell_text::label("INVALID");
            }
        } else {
            *out = super::cell_text::label(quality.label());
        }
        // Distinct unavailable states/provenance still invalidate a retained
        // frame even when a future formatting policy gives them the same text.
        append_key(
            qualities,
            match quality {
                Quality::Unknown => 'U',
                Quality::Valid => 'V',
                Quality::Stale => 'S',
                Quality::Unsupported => 'N',
                Quality::TransportError => 'T',
                Quality::InvalidPayload => 'I',
            },
        );
        append_key(
            sources,
            match snapshot.ignition().source(cylinder) {
                IgnitionSource::Unknown => 'U',
                IgnitionSource::Demo => 'D',
            },
        );
    }
    append_key(
        sources,
        match snapshot.mode() {
            DataMode::Demo => 'D',
            DataMode::Vehicle => 'V',
        },
    );
    result
}

/// Append one ASCII `tag` to the retained comparison `key`. Current source and
/// quality tags occupy at most five bytes. An oversized future key is invalid.
///
/// Changing a single cylinder must keep retained and full rendering equal. See
/// [`retained_group_matches_full_renderer_on_each_cylinder_transition`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/ignition_render.rs).
fn append_key(
    key: &mut heapless::String<16>,
    tag: char,
) {
    if key.push(tag).is_err() {
        *key = super::cell_text::label("INVALID");
    }
}

/// Returns effective `cylinder` quality at monotonic `now_ms` in `snapshot`.
///
/// Vehicle is explicitly unsupported; an inconsistent Valid-without-value is
/// `InvalidPayload`. This does not modify or refresh the frozen observation.
///
/// A missing cylinder must not show OK. See
/// [`modes_keep_signed_values_and_never_turn_missing_into_ok`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/ignition_render.rs).
fn effective_quality(
    snapshot: &DashboardSnapshot,
    cylinder: Cylinder,
    now_ms: u64,
) -> Quality {
    if snapshot.mode() != DataMode::Demo {
        return Quality::Unsupported;
    }
    let quality = snapshot.ignition().quality_at(cylinder, now_ms);
    if quality == Quality::Valid
        && snapshot
            .ignition()
            .value_at(cylinder, snapshot.mode(), now_ms)
            .is_none()
    {
        Quality::InvalidPayload
    } else {
        quality
    }
}

/// Draws to `display` all four `lanes` in cylinder-number order inside pixel `bounds`, using
/// `label`, `palette` and qualified `warning`. Lanes 4/5 are key metadata only.
///
/// The caller owns background/border/blink policy; persistent warning badges use
/// fixed lanes above the cross. Heading/value pairs are vertically centered using
/// actual font heights, with 1px inset in short cells (2px otherwise) and a 2px/4px gap.
/// All text is measured before drawing and clipped to its own lane. Rejected outer
/// bounds draw nothing; an undersized pair may leave the title/cross already drawn.
/// Fitting failure displays `FIT!` when it fits, never a truncated number.
///
/// # Errors
/// Returns the first target error; earlier pixels may already have been written.
///
/// A 76 by 51 area cannot fit both badges and stays empty. See
/// [`native_bounds_error_propagation_and_invalid_geometry`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/widgets/ignition.rs).
pub(crate) fn draw<D>(
    display: &mut D,
    bounds: Rectangle,
    label: &str,
    palette: WidgetColors,
    lanes: &CellText,
    warning: &WidgetWarning,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Rgb565>,
{
    let badge = warning.marker != WarningMarker::None;
    let title_height = match (badge, warning.unavailable) {
        (true, true) => 26_u32,
        (true, false) => 18,
        (false, _) => 10,
    };
    if bounds.size.width < 20
        || bounds.size.height < title_height.strict_add(26)
        || !super::primitives::panel_bounds(bounds)
    {
        return Ok(());
    }
    let mut clipped = display.clipped(&bounds);
    let title = Rectangle::new(bounds.top_left, Size::new(bounds.size.width, 10));
    draw_line(&mut clipped, title, label, panel_color(palette.label))?;
    if badge {
        let area = Rectangle::new(
            translated(bounds.top_left, 0, 10),
            Size::new(bounds.size.width, title_height.strict_sub(10)),
        );
        clipped.fill_solid(&area, panel_color(palette.warning.background))?;
        draw_line(
            &mut clipped,
            Rectangle::new(area.top_left, Size::new(area.size.width, 8)),
            warning.marker.label(),
            panel_color(palette.warning.foreground),
        )?;
        if warning.unavailable {
            draw_line(
                &mut clipped,
                Rectangle::new(translated(area.top_left, 0, 8), Size::new(area.size.width, 8)),
                "DATA UNAVAILABLE",
                panel_color(palette.warning.foreground),
            )?;
        }
    }
    let grid = Rectangle::new(
        translated(bounds.top_left, 0, title_height.cast_signed()),
        Size::new(bounds.size.width, bounds.size.height.strict_sub(title_height)),
    );
    draw_grid(&mut clipped, grid, palette, lanes)
}

/// Draw the cross and four ordered `lanes` inside the admitted `grid` on
/// `display`. The border and text use `palette`. The heading includes the
/// raw sign status only when the lane also has a numeric reading.
///
/// # Errors
/// Return the first target error, leaving earlier cells drawn.
///
/// Even the 116 by 69 grid keeps text clear of both dividers. See
/// [`cylinder_ink_forms_compact_centered_pairs_in_every_native_size`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/widgets/ignition.rs).
fn draw_grid<D>(
    display: &mut D,
    grid: Rectangle,
    palette: WidgetColors,
    lanes: &CellText,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Rgb565>,
{
    let middle = translated(
        grid.top_left,
        grid.size.width.strict_div(2).cast_signed(),
        grid.size.height.strict_div(2).cast_signed(),
    );
    let right = grid.top_left.x.strict_add(grid.size.width.cast_signed());
    let bottom = grid.top_left.y.strict_add(grid.size.height.cast_signed());
    let style = PrimitiveStyle::with_stroke(panel_color(palette.border), 1);
    Line::new(
        Point::new(middle.x, grid.top_left.y),
        Point::new(middle.x, bottom.strict_sub(1)),
    )
    .into_styled(style)
    .draw(display)?;
    Line::new(
        Point::new(grid.top_left.x, middle.y),
        Point::new(right.strict_sub(1), middle.y),
    )
    .into_styled(style)
    .draw(display)?;
    let headings = [
        ["C1", "C1 RET", "C1 OK"],
        ["C2", "C2 RET", "C2 OK"],
        ["C3", "C3 RET", "C3 OK"],
        ["C4", "C4 RET", "C4 OK"],
    ];
    for (index, (text, [plain, retard, normal])) in lanes.iter().zip(headings).enumerate() {
        let (left, end_x) = if index.is_multiple_of(2) {
            (grid.top_left.x, middle.x)
        } else {
            (middle.x.strict_add(1), right)
        };
        let (top, end_y) = if index < 2 {
            (grid.top_left.y, middle.y)
        } else {
            (middle.y.strict_add(1), bottom)
        };
        let cell = Rectangle::new(
            Point::new(left, top),
            Size::new(
                end_x.strict_sub(left).cast_unsigned(),
                end_y.strict_sub(top).cast_unsigned(),
            ),
        );
        let (heading, number) = text
            .strip_prefix("RET ")
            .map(|degrees| (retard, degrees))
            .or_else(|| text.strip_prefix("OK ").map(|degrees| (normal, degrees)))
            .unwrap_or((plain, text.as_str()));
        draw_pair(display, cell, heading, number, palette)?;
    }
    Ok(())
}

/// Centers complete `heading` and `value` in validated pixel `cell` on `display`,
/// using `palette` label/value colors.
///
/// Uses actual font heights to keep the two
/// lines together;1px padding per edge when height<28, otherwise 2px. The gap is
/// 2px (4px when height>=40). Short badged portrait cells retain 6x10 value fonts.
/// If either line cannot fit, draws neither; native bounded cylinder strings admit both.
///
/// # Errors
/// Returns the first target error, which may follow partially drawn heading ink.
/// Coordinates must fit i32, as checked by `draw` before quadrant construction.
///
/// When the number fails the heading is already visible. See
/// [`pair_tiny_geometry_and_partial_target_failure`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/widgets/ignition.rs).
fn draw_pair<D>(
    display: &mut D,
    cell: Rectangle,
    heading: &str,
    value: &str,
    palette: WidgetColors,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Rgb565>,
{
    let heading_limit = if cell.size.height >= 40 {
        13
    } else if cell.size.height >= 28 {
        10
    } else {
        7
    };
    let gap = if cell.size.height >= 40 { 4 } else { 2 };
    let Some(fitted_heading) = fitted_line(heading, Size::new(cell.size.width, heading_limit)) else {
        return Ok(());
    };
    let heading_height = fitted_heading.1.character_size.height;
    let padding: u32 = if cell.size.height < 28 { 2 } else { 4 };
    let value_room = cell
        .size
        .height
        .saturating_sub(padding.strict_add(gap).strict_add(heading_height));
    let Some(fitted_value) = fitted_line(value, Size::new(cell.size.width, value_room)) else {
        return Ok(());
    };
    let value_height = fitted_value.1.character_size.height;
    let pair_height = heading_height.strict_add(gap).strict_add(value_height);
    let top = translated(
        cell.top_left,
        0,
        cell.size.height.strict_sub(pair_height).strict_div(2).cast_signed(),
    );
    // The pair is narrower only in height, and each row retains its measured
    // font height. Neither line needs a second font or fallback search.
    paint_line(
        display,
        Rectangle::new(top, Size::new(cell.size.width, heading_height)),
        fitted_heading,
        panel_color(palette.label),
    )?;
    paint_line(
        display,
        Rectangle::new(
            translated(top, 0, heading_height.strict_add(gap).cast_signed()),
            Size::new(cell.size.width, value_height),
        ),
        fitted_value,
        panel_color(palette.value),
    )
}

/// Returns the largest Latin-1 font whose complete `text` fits pixel `bounds`.
///
/// Unicode minus consumes one glyph and is mapped to the ASCII minus at draw
/// time; degree uses the Latin-1 glyph. No byte-count width or ellipsis is used.
/// Selected fonts have zero character spacing; sizing follows
/// [MonoFont metrics](https://docs.rs/embedded-graphics/0.8.2/embedded_graphics/mono_font/struct.MonoFont.html).
///
/// A 35-pixel lane is too narrow for the signed extreme. See
/// [`smallest_quadrants_fit_extremes_and_all_quality_labels`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/widgets/ignition.rs).
fn font(
    text: &str,
    bounds: Size,
) -> Option<&'static MonoFont<'static>> {
    let glyphs = u32::try_from(text.chars().count()).ok()?;
    [
        &iso_8859_1::FONT_10X20,
        &iso_8859_1::FONT_8X13,
        &iso_8859_1::FONT_6X10,
        &iso_8859_1::FONT_4X6,
    ]
    .into_iter()
    .find(|font| {
        glyphs
            .checked_mul(font.character_size.width)
            .is_some_and(|width| width <= bounds.width)
            && font.character_size.height <= bounds.height
    })
}

/// Returns complete `text` and its largest fitting font for pixel `bounds`, or
/// the same pair for `FIT!` when the original cannot fit. None means even that
/// fallback is too large.
///
/// Shared by measurement and drawing to avoid drift.
///
/// LINK ERR fits 57 by 21 cells without dropping characters. See
/// [`compact_pairs_preserve_full_glyph_masks`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/widgets/ignition.rs).
fn fitted_line(
    text: &str,
    bounds: Size,
) -> Option<(&str, &'static MonoFont<'static>)> {
    font(text, bounds)
        .map(|font| (text, font))
        .or_else(|| font("FIT!", bounds).map(|font| ("FIT!", font)))
}

/// Draws to `display` centered complete `text` in pixel `bounds` with `color`; never draws
/// outside its lane.
///
/// Unsupported codepoints use the font's replacement glyph;
/// producers here emit ASCII, degree or minus only.
///
/// # Errors
/// Returns first draw error,
/// allowing partial prior glyphs. Width overflow falls back to a bounded FIT!.
///
/// The negative extreme uses the ASCII minus mask. See
/// [`compact_pairs_preserve_full_glyph_masks`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/widgets/ignition.rs).
fn draw_line<D>(
    display: &mut D,
    bounds: Rectangle,
    text: &str,
    color: Rgb565,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Rgb565>,
{
    let Some(fitted) = fitted_line(text, bounds.size) else {
        return Ok(());
    };
    paint_line(display, bounds, fitted, color)
}

/// Paints a `fitted` text and font pair centered in pixel `bounds` on `display`
/// with foreground `color`. The lane must preserve the measured width and font height.
///
/// # Errors
/// Returns the first target error after any previous glyphs have been painted.
fn paint_line<D>(
    display: &mut D,
    bounds: Rectangle,
    fitted: (&str, &'static MonoFont<'static>),
    color: Rgb565,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = Rgb565>,
{
    let (visible, face) = fitted;
    let Ok(count) = u32::try_from(visible.chars().count()) else {
        return Ok(());
    };
    let width = count.strict_mul(face.character_size.width);
    let mut position = translated(
        bounds.top_left,
        bounds.size.width.strict_sub(width).strict_div(2).cast_signed(),
        bounds
            .size
            .height
            .strict_sub(face.character_size.height)
            .strict_div(2)
            .strict_add(face.baseline)
            .cast_signed(),
    );
    let mut clipped = display.clipped(&bounds);
    let style = MonoTextStyle::new(face, color);
    for glyph in visible.chars() {
        let mut bytes = [0; 4];
        let character = if glyph == '\u{2212}' { '-' } else { glyph };
        position = Text::new(character.encode_utf8(&mut bytes), position, style).draw(&mut clipped)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    //! Pixel boundary/error sentinels and complete smallest-lane glyph admission.
    use dashboard_config::{Placement, Span, default_ignition_widget};

    extern crate alloc;
    use embedded_graphics::prelude::{Drawable as _, PointsIter as _};

    use self::alloc::format;
    use self::alloc::string::String as Message;
    use super::{
        CellText,
        Dimensions,
        DrawTarget,
        MonoTextStyle,
        Pixel,
        Point,
        Rectangle,
        Rgb565,
        RgbColor as _,
        Size,
        Text,
        WarningMarker,
        WidgetColors,
        WidgetWarning,
        draw,
        draw_pair,
        font,
        iso_8859_1,
        translated,
    };
    use crate::ble::session::fixture_checks::{Checked as _, check, check_eq};
    use crate::widgets::cell_text::label;

    /// Rejects any pixel outside `allowed`; optional injected failure is sticky.
    struct Guarded {
        /// Exact writable rectangle, independent of the font's dimensions.
        allowed: Rectangle,
        /// Number of pixels actually delivered to the underlying target.
        pixels: usize,
        /// Fail the first draw request, preserving zero delivered pixels.
        fail: bool,
        /// Optional pixel color that injects a later failure before that pixel.
        fail_color: Option<Rgb565>,
    }
    impl Dimensions for Guarded {
        /// Returns the target's admitted rectangle without changing counters.
        fn bounding_box(&self) -> Rectangle { self.allowed }
    }
    impl DrawTarget for Guarded {
        /// Native panel color for every emitted test pixel.
        type Color = Rgb565;
        /// Injected failure or escaped pixel.
        type Error = &'static str;

        /// Counts in-bounds `pixels`, or fails immediately when `fail` is on or
        /// before the first matching `fail_color` pixel after any earlier writes.
        /// Returns success after counting.
        ///
        /// # Errors
        /// Report a forced failure or an escaped pixel.
        /// No clipping occurs here.
        fn draw_iter<I>(
            &mut self,
            pixels: I,
        ) -> Result<(), Self::Error>
        where
            I: IntoIterator<Item = Pixel<Self::Color>>,
        {
            if self.fail {
                return Err("target failure");
            }
            for Pixel(point, color) in pixels {
                if self.fail_color == Some(color) {
                    return Err("target failure");
                }
                if !self.allowed.contains(point) {
                    return Err("pixel escaped");
                }
                self.pixels = self.pixels.strict_add(1);
            }
            Ok(())
        }
    }

    /// Returns the admitted default group palette, with no external resources.
    fn palette() -> WidgetColors {
        default_ignition_widget(
            1,
            1,
            Placement {
                column: 0,
                row: 0,
                span: Span::OneByOne,
            },
        )
        .colors
    }

    /// Returns worst-width values/quality labels plus empty metadata lanes.
    ///
    /// # Errors
    /// Return a fixture mismatch if any lane was truncated.
    fn lanes() -> Result<CellText, Message> {
        let values = [
            "RET \u{2212}327.680\u{b0}",
            "OK 327.670\u{b0}",
            "LINK ERR",
            "INVALID",
            "",
            "",
        ];
        let text = CellText(values.map(label));
        check_eq!(text.each_ref().map(heapless::String::as_str), values);
        Ok(text)
    }

    /// Records visible heading/value row extents in each quadrant; rejects escapes.
    struct InkRows {
        /// Complete writable widget interior in pixels.
        bounds: Rectangle,
        /// Cross origin after title/badges, in target pixels.
        grid_top: i32,
        /// Per-cylinder heading/value inclusive row ranges, absent before drawing.
        rows: [[Option<(i32, i32)>; 2]; 4],
    }

    impl Dimensions for InkRows {
        /// Returns this test target's admitted widget bounds.
        fn bounding_box(&self) -> Rectangle { self.bounds }
    }

    impl DrawTarget for InkRows {
        /// Distinct heading/value colors identify text without font assumptions.
        type Color = Rgb565;
        /// An escaped pixel or invalid text lane.
        type Error = &'static str;

        /// Records `pixels` by quadrant/color; returns success after all pixels.
        /// # Errors
        /// Report any output outside the rectangle, on the cross or outside the lanes.
        fn draw_iter<I>(
            &mut self,
            pixels: I,
        ) -> Result<(), Self::Error>
        where
            I: IntoIterator<Item = Pixel<Self::Color>>,
        {
            let mid_x = self
                .bounds
                .top_left
                .x
                .strict_add(self.bounds.size.width.strict_div(2).cast_signed());
            let bottom = self.bounds.top_left.y.strict_add(self.bounds.size.height.cast_signed());
            let mid_y = self.grid_top.strict_add(bottom.strict_sub(self.grid_top).strict_div(2));
            for Pixel(point, color) in pixels {
                if !self.bounds.contains(point) {
                    return Err("escaped glyph");
                }
                if point.y < self.grid_top {
                    continue;
                }
                let lane = if color == Rgb565::WHITE {
                    0
                } else if color == Rgb565::YELLOW {
                    1
                } else {
                    continue;
                };
                if point.x == mid_x {
                    return Err("text reached vertical cross");
                }
                if point.y == mid_y {
                    return Err("text reached horizontal cross");
                }
                let cylinder =
                    usize::from(point.x > mid_x).strict_add(2_usize.strict_mul(usize::from(point.y > mid_y)));
                let Some(row) = self.rows.get_mut(cylinder).and_then(|pair| pair.get_mut(lane)) else {
                    return Err("invalid quadrant or text lane");
                };
                *row = Some(row.map_or((point.y, point.y), |(first, last)| {
                    (first.min(point.y), last.max(point.y))
                }));
            }
            Ok(())
        }
    }

    /// All sizes keep complete, inset heading/value pairs close together and centered.
    ///
    /// # Errors
    /// Return the first failed drawing or fixture check with its location.
    #[test]
    fn cylinder_ink_forms_compact_centered_pairs_in_every_native_size() -> Result<(), Message> {
        let mut colors = palette();
        colors.label = dashboard_config::Color(0xFFFF);
        colors.value = dashboard_config::Color(0xFFE0);
        colors.border = dashboard_config::Color(0x001F);
        for size in [
            Size::new(76, 103),
            Size::new(156, 103),
            Size::new(156, 210),
            Size::new(116, 69),
            Size::new(116, 70),
            Size::new(236, 69),
            Size::new(236, 70),
            Size::new(236, 143),
        ] {
            for title_height in [10_i32, 18_i32, 26_i32] {
                let bounds = Rectangle::new(Point::new(19, 31), size);
                let grid_top = bounds.top_left.y.strict_add(title_height);
                let bottom = bounds.top_left.y.strict_add(size.height.cast_signed());
                let middle = grid_top.strict_add(bottom.strict_sub(grid_top).strict_div(2));
                let mut target = InkRows {
                    bounds,
                    grid_top,
                    rows: [[None; 2]; 4],
                };
                let warning = WidgetWarning {
                    marker: if title_height > 10_i32 {
                        WarningMarker::Latched
                    } else {
                        WarningMarker::None
                    },
                    unavailable: title_height == 26_i32,
                    blink: false,
                };
                draw(&mut target, bounds, "IGN RETARD", colors, &lanes()?, &warning).checked()?;
                for (index, rows) in target.rows.iter().enumerate() {
                    let (label_first, label_last) = rows[0].checked()?;
                    let (value_first, value_last) = rows[1].checked()?;
                    let top = if index < 2 { grid_top } else { middle.strict_add(1) };
                    let end = if index < 2 { middle } else { bottom };
                    let gap = value_first.strict_sub(label_last).strict_sub(1);
                    let above = label_first.strict_sub(top);
                    let below = end.strict_sub(value_last).strict_sub(1);
                    // Visible-ink separation includes blank rows inside font cells.
                    check!(
                        (2_i32..=10_i32).contains(&gap),
                        "pair separated: {size:?} C{} gap={gap}",
                        index.strict_add(1)
                    );
                    let inset = if end.strict_sub(top) < 28_i32 { 1_i32 } else { 2_i32 };
                    check!(
                        above >= inset && below >= inset,
                        "missing inset: {size:?} {above}/{below}"
                    );
                    check!(above.abs_diff(below) <= 6, "pair off center: {size:?} {above}/{below}");
                }
            }
        }
        Ok(())
    }

    /// Both smallest native widgets retain all characters, even with two badge rows.
    ///
    /// # Errors
    /// Return the first failed drawing or fixture check with its location.
    #[test]
    fn smallest_quadrants_fit_extremes_and_all_quality_labels() -> Result<(), Message> {
        for size in [Size::new(37, 26), Size::new(57, 9)] {
            for text in [
                "\u{2212}327.680\u{b0}",
                "327.670\u{b0}",
                "NO DATA",
                "LINK ERR",
                "INVALID",
                "STALE",
                "N/A",
                "RET",
                "OK",
            ] {
                check!(font(text, size).is_some(), "{text:?} must fit {size:?} completely");
            }
        }
        check!(font("\u{2212}327.680\u{b0}", Size::new(35, 6)).is_none());
        check!(font("RET", Size::new(20, 5)).is_none());
        Ok(())
    }

    /// Compact portrait cells retain readable 6x10 values even below two warning rows.
    ///
    /// # Errors
    /// Return the first failed drawing or fixture check with its location.
    #[test]
    fn smallest_badged_portrait_preserves_value_font_height() -> Result<(), Message> {
        let bounds = Rectangle::new(Point::zero(), Size::new(116, 69));
        let mut target = InkRows {
            bounds,
            grid_top: 26,
            rows: [[None; 2]; 4],
        };
        let mut colors = palette();
        colors.label = dashboard_config::Color(0xFFFF);
        colors.value = dashboard_config::Color(0xFFE0);
        let warning = WidgetWarning {
            marker: WarningMarker::Latched,
            unavailable: true,
            blink: false,
        };
        let values = ["LINK ERR", "LINK ERR", "LINK ERR", "LINK ERR", "", ""];
        let lanes = CellText(values.map(label));
        check_eq!(lanes.each_ref().map(heapless::String::as_str), values);
        draw(&mut target, bounds, "IGN RETARD", colors, &lanes, &warning).checked()?;
        for rows in target.rows {
            let (first, last) = rows[1].checked()?;
            check!(
                last.strict_sub(first).strict_add(1) >= 7,
                "quality label was shrunk below6x10 ink"
            );
        }
        Ok(())
    }

    /// Complete independent glyph masks survive narrow, short and badged pairs.
    ///
    /// # Errors
    /// Return the first failed drawing or fixture check with its location.
    #[test]
    fn compact_pairs_preserve_full_glyph_masks() -> Result<(), Message> {
        use embedded_graphics::mock_display::MockDisplay;
        use embedded_graphics::pixelcolor::BinaryColor;
        use embedded_graphics::text::Baseline;
        let mut colors = palette();
        colors.label = dashboard_config::Color(0xFFFF);
        colors.value = dashboard_config::Color(0xFFE0);
        for (size, value, expected_font) in [
            (Size::new(37, 46), "\u{2212}327.680\u{b0}", &iso_8859_1::FONT_4X6),
            (Size::new(57, 21), "LINK ERR", &iso_8859_1::FONT_6X10),
            (Size::new(57, 25), "327.670\u{b0}", &iso_8859_1::FONT_6X10),
            (Size::new(57, 29), "\u{2212}327.680\u{b0}", &iso_8859_1::FONT_6X10),
            (Size::new(37, 46), "RET", &iso_8859_1::FONT_10X20),
        ] {
            let mut target = MockDisplay::<Rgb565>::new();
            draw_pair(
                &mut target,
                Rectangle::new(Point::zero(), size),
                "C1 RET",
                value,
                colors,
            )
            .checked()?;
            let mut expected = MockDisplay::<BinaryColor>::new();
            let normalized: heapless::String<16> = value
                .chars()
                .map(|glyph| if glyph == '\u{2212}' { '-' } else { glyph })
                .collect();
            let advance = Text::with_baseline(
                &normalized,
                Point::zero(),
                MonoTextStyle::new(expected_font, BinaryColor::On),
                Baseline::Top,
            )
            .draw(&mut expected)
            .checked()?;
            let width = u32::try_from(normalized.chars().count())
                .checked()?
                .strict_mul(expected_font.character_size.width);
            check_eq!(
                u32::try_from(advance.x),
                Ok(width),
                "fixed-font advance must match measured width"
            );
            let height = expected_font.character_size.height;
            check!(
                (0..=size.height.strict_sub(height)).any(|y| {
                    (0..=size.width.strict_sub(width)).any(|x| {
                        Rectangle::new(Point::zero(), size).points().all(|point| {
                            let local = translated(point, x.cast_signed().strict_neg(), y.cast_signed().strict_neg());
                            let wanted = local.x >= 0_i32
                                && local.y >= 0_i32
                                && local.x < width.cast_signed()
                                && local.y < height.cast_signed()
                                && expected.get_pixel(local) == Some(BinaryColor::On);
                            (target.get_pixel(point) == Some(Rgb565::YELLOW)) == wanted
                        })
                    })
                }),
                "complete {value:?} glyph mask missing at {size:?}"
            );
        }
        Ok(())
    }

    /// Unsupported tiny pairs are inert; failure on value ink preserves prior heading pixels.
    ///
    /// # Errors
    /// Return the first failed drawing or fixture check with its location.
    #[test]
    fn pair_tiny_geometry_and_partial_target_failure() -> Result<(), Message> {
        let bounds = Rectangle::new(Point::zero(), Size::new(38, 46));
        let mut target = Guarded {
            allowed: bounds,
            pixels: 0,
            fail: false,
            fail_color: Some(Rgb565::YELLOW),
        };
        let mut colors = palette();
        colors.label = dashboard_config::Color(0xFFFF);
        colors.value = dashboard_config::Color(0xFFE0);
        check_eq!(
            draw_pair(&mut target, bounds, "C1 RET", "\u{2212}2.5\u{b0}", colors),
            Err("target failure")
        );
        check!(target.pixels > 0, "heading must precede the failing value draw");
        target.pixels = 0;
        target.fail = true;
        for size in [Size::zero(), Size::new(38, 13), Size::new(15, 46)] {
            check_eq!(
                draw_pair(
                    &mut target,
                    Rectangle::new(Point::zero(), size),
                    "C1 RET",
                    "\u{2212}2.5\u{b0}",
                    colors
                ),
                Ok(())
            );
            check_eq!(target.pixels, 0);
        }
        Ok(())
    }

    /// Drawing stays in shifted lanes; failures propagate and impossible rectangles are inert.
    ///
    /// # Errors
    /// Return the first failed drawing or fixture check with its location.
    #[test]
    fn native_bounds_error_propagation_and_invalid_geometry() -> Result<(), Message> {
        let warning = WidgetWarning {
            marker: WarningMarker::Latched,
            unavailable: true,
            blink: false,
        };
        for size in [
            Size::new(76, 103),
            Size::new(116, 69),
            Size::new(156, 210),
            Size::new(236, 143),
        ] {
            let area = Rectangle::new(Point::new(19, 31), size);
            let mut target = Guarded {
                allowed: area,
                pixels: 0,
                fail: false,
                fail_color: None,
            };
            draw(&mut target, area, "IGN RETARD", palette(), &lanes()?, &warning).checked()?;
            check!(target.pixels > 100);
            target.fail = true;
            target.pixels = 0;
            check_eq!(
                draw(&mut target, area, "IGN RETARD", palette(), &lanes()?, &warning),
                Err("target failure")
            );
            check_eq!(target.pixels, 0);
        }
        for area in [
            Rectangle::new(Point::zero(), Size::new(0, 0)),
            Rectangle::new(Point::zero(), Size::new(76, 51)),
            Rectangle::new(Point::new(i32::MAX - 10, 0), Size::new(76, 103)),
            Rectangle::new(Point::new(0, i32::MAX - 10), Size::new(76, 103)),
            Rectangle::new(Point::zero(), Size::new(u32::MAX, 103)),
        ] {
            let mut target = Guarded {
                allowed: area,
                pixels: 0,
                fail: true,
                fail_color: None,
            };
            check_eq!(
                draw(&mut target, area, "IGN RETARD", palette(), &lanes()?, &warning),
                Ok(())
            );
            check_eq!(target.pixels, 0);
        }
        Ok(())
    }
}
