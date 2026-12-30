//! Arcade splash art in native panel pixels. Origins are centred in the illustration.
//!
//! Each scene leaves independent title and caption tracks in each orientation. Static geometry,
//! integer phases and small opaque fills keep rendering independent of earlier frames.
//! All local offsets are under 320 pixels. No scratch image or allocation is required.
use embedded_graphics::mono_font::MonoTextStyle;
use embedded_graphics::mono_font::ascii::FONT_10X20;
use embedded_graphics::pixelcolor::Rgb565;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{Circle, Line, PrimitiveStyle, Rectangle, Triangle};
use embedded_graphics::text::{Alignment, Text};

use super::{INK, St7789Renderer, StartupTheme, portrait};

/// Paper highlights match the splash clear colour.
const PAPER: Rgb565 = Rgb565::WHITE;
/// Cool cast shadow.
const MIST: Rgb565 = Rgb565::new(26, 55, 29);
/// Brushed alloy midtone.
const STEEL: Rgb565 = Rgb565::new(15, 34, 20);
/// Recesses in cast metal.
const SLATE: Rgb565 = Rgb565::new(6, 16, 11);
/// Deep racing blue.
const BLUE: Rgb565 = Rgb565::new(1, 18, 30);
/// Intake glints and droplets.
const ICE: Rgb565 = Rgb565::new(3, 54, 31);
/// Warm danger markings on the illustrated dial, independent of dashboard alerts.
const RED: Rgb565 = Rgb565::new(30, 5, 6);
/// Amber shadow.
const AMBER: Rgb565 = Rgb565::new(31, 29, 0);
/// Flat gold face.
const LEMON: Rgb565 = Rgb565::new(31, 53, 5);

/// A borrowed drawing surface. Orientation determines the origin, lettering and spacing.
struct Poster<'draw, 'frame> {
    /// Exclusive caller-owned RGB565 framebuffer renderer.
    target: &'draw mut St7789Renderer<'frame>,
    /// Native centre of the illustration, independent of the recovery footer.
    origin: (i16, i16),
    /// Portrait uses a narrower title but more vertical separation.
    tall: bool,
}

/// Draw `theme` into cleared `target` at cycle `ms` in 0..2000.
///
/// Retired selections borrow the default scene without rewriting the profile.
/// The caller handles Custom artwork and paints the common footer separately.
pub(super) fn paint(
    target: &mut St7789Renderer<'_>,
    theme: StartupTheme,
    ms: i16,
) {
    let tall = portrait(target);
    let mut art = Poster {
        target,
        origin: if tall { (120, 149) } else { (160, 117) },
        tall,
    };
    match theme {
        StartupTheme::Aezakmi
        | StartupTheme::Retired4
        | StartupTheme::Retired6
        | StartupTheme::Retired7
        | StartupTheme::Retired8
        | StartupTheme::Retired9 => art.wanted(ms),
        StartupTheme::Turbo => art.spool(ms),
        StartupTheme::Sanic => art.runner(ms),
        StartupTheme::BoostBro => art.boost(ms),
        StartupTheme::TurboBrainlet => art.brainlet(ms),
        StartupTheme::Custom => {}
    }
}

/// Return local `point` translated by signed pixel `delta`.
const fn shift(
    point: (i16, i16),
    delta: (i16, i16),
) -> (i16, i16) {
    (point.0.strict_add(delta.0), point.1.strict_add(delta.1))
}

/// Return the folded offset at `ms` for a positive even `period` (200 or 1,000 ms).
/// Multiply the folded phase by `span` (at most 30 pixels) before division.
const fn travel(
    ms: i16,
    period: i16,
    span: i16,
) -> i16 {
    let phase = ms.rem_euclid(period);
    let folded = if phase < period.strict_div(2) {
        phase
    } else {
        period.strict_sub(phase)
    };
    folded.strict_mul(span).strict_div(period.strict_div(2))
}

/// Return a point on the circumference about `hub` at `radius` (-15..=96 px).
/// `angle` is measured clockwise from twelve o'clock in 1/120 turns.
/// Mirroring a quarter sine table limits both products to 96 × 256.
fn rim(
    hub: (i16, i16),
    radius: i16,
    angle: i16,
) -> (i16, i16) {
    /// Return the signed sine of `step` in 1/120 turns, scaled by 256.
    fn sine(step: i16) -> i16 {
        /// Rounded quarter turn, including both endpoints.
        const LUT: [i16; 31] = [
            0, 13, 27, 40, 53, 66, 79, 92, 104, 116, 128, 139, 150, 161, 171, 181, 190, 199, 207, 215, 222, 228, 234,
            239, 243, 247, 250, 253, 255, 256, 256,
        ];
        let phase = step.rem_euclid(120);
        let half = phase.rem_euclid(60);
        let index = half.min(60_i16.strict_sub(half));
        let value = LUT.get(usize::from(index.cast_unsigned())).copied().unwrap_or_default();
        if phase < 60 { value } else { value.strict_neg() }
    }
    let project = |step| radius.strict_mul(sine(step)).strict_div(256);
    shift(hub, (project(angle), project(angle.strict_sub(30))))
}

impl Poster<'_, '_> {
    /// Return the unclamped native pixel coordinate for signed local `position`.
    const fn point(
        &self,
        position: (i16, i16),
    ) -> Point {
        let (x, y) = shift(self.origin, position);
        Point::new(i32::from(x), i32::from(y))
    }

    /// Fill a rectangle from local `top` with pixel `size` and opaque `ink`.
    fn bar(
        &mut self,
        top: (i16, i16),
        size: (u16, u16),
        ink: Rgb565,
    ) {
        let area = Rectangle::new(self.point(top), Size::new(u32::from(size.0), u32::from(size.1)));
        let Ok(()) = self.target.fill_solid(&area, ink);
    }

    /// Draw a stroke from `first` through `second` in `ink`, centred on a `width`-pixel path.
    fn stroke(
        &mut self,
        first: (i16, i16),
        second: (i16, i16),
        width: u32,
        ink: Rgb565,
    ) {
        let Ok(()) = Line::new(self.point(first), self.point(second))
            .into_styled(PrimitiveStyle::with_stroke(ink, width))
            .draw(self.target);
    }

    /// Fill the triangle joining `first`, `second` and `third` with `ink`.
    fn facet(
        &mut self,
        first: (i16, i16),
        second: (i16, i16),
        third: (i16, i16),
        ink: Rgb565,
    ) {
        let Ok(()) = Triangle::new(self.point(first), self.point(second), self.point(third))
            .into_styled(PrimitiveStyle::with_fill(ink))
            .draw(self.target);
    }

    /// Fill an odd-diameter disc with centre `hub`, `radius` in pixels and solid `ink`.
    fn disc(
        &mut self,
        hub: (i16, i16),
        radius: u16,
        ink: Rgb565,
    ) {
        let Ok(()) = Circle::with_center(self.point(hub), u32::from(radius).strict_mul(2).strict_add(1))
            .into_styled(PrimitiveStyle::with_fill(ink))
            .draw(self.target);
    }

    /// Draw the bottom `line` of up to 19 ASCII characters, using small `accent` end marks.
    fn caption(
        &mut self,
        line: &str,
        accent: Rgb565,
    ) {
        let y = if self.tall { 101 } else { 91 };
        let Ok(_cursor) = Text::with_alignment(
            line,
            self.point((0, y)),
            MonoTextStyle::new(&FONT_10X20, INK),
            Alignment::Center,
        )
        .draw(self.target);
        let edge = if self.tall { 109_i16 } else { 131 };
        for x in [edge.strict_neg(), edge] {
            self.stroke(
                (x.strict_sub(2), y.strict_sub(2)),
                (x.strict_add(2), y.strict_sub(10)),
                4,
                accent,
            );
        }
    }

    /// Draw a slanted motorsport wordmark from uppercase `letters` at `top` in native pixels.
    /// The horizontal/vertical pitch `scale` controls tracking and cap height independently.
    /// The second pass leaves a coloured `shadow` under the ink, including inside counters.
    fn word(
        &mut self,
        letters: &[u8],
        top: i16,
        scale: (i16, i16),
        shadow: Rgb565,
    ) {
        let (sx, sy) = scale;
        let advance = |glyph| {
            if glyph == b' ' {
                sx.strict_mul(4)
            } else {
                sx.strict_mul(6)
            }
        };
        let total = letters
            .iter()
            .fold(0_i16, |sum, &glyph| sum.strict_add(advance(glyph)))
            .strict_sub(sx);
        let height = sy.strict_mul(7);
        let start = total.strict_add(height.strict_div(4)).strict_neg().strict_div(2);
        for (dy, colour) in [(3, shadow), (0, INK)] {
            let mut x = start;
            for &glyph in letters {
                let mut row = 0_i16;
                for bits in letter(glyph) {
                    // Coalesce identical slanted rows and contiguous lit columns.
                    // Each fill stays inside this glyph's five-column cell.
                    let end = row.strict_add(sy);
                    while row < end {
                        let depth = height.strict_sub(row);
                        let left = x.strict_add(depth.strict_div(4));
                        let rows = depth.rem_euclid(4).strict_add(1).min(end.strict_sub(row));
                        let mut mask = bits;
                        while mask != 0 {
                            let blank = mask.leading_zeros().strict_sub(3);
                            let run = mask.strict_shl(blank.strict_add(3)).leading_ones();
                            let column = i16::try_from(blank).unwrap_or_default();
                            let count = u16::try_from(run).unwrap_or_default();
                            self.bar(
                                (
                                    left.strict_add(column.strict_mul(sx)),
                                    top.strict_add(row).strict_add(dy),
                                ),
                                (sx.cast_unsigned().strict_mul(count), rows.cast_unsigned()),
                                colour,
                            );
                            mask &= 31_u8 >> blank.strict_add(run);
                        }
                        row = row.strict_add(rows);
                    }
                }
                x = x.strict_add(advance(glyph));
            }
        }
    }

    /// Place the scene `title` above the illustration with `shadow` and layout-specific horizontal pitch
    /// `wide` or `narrow` (3..=7 pixels per glyph column).
    fn title(
        &mut self,
        title: &[u8],
        wide: i16,
        narrow: i16,
        shadow: Rgb565,
    ) {
        let (top, scale) = if self.tall {
            (-126, (narrow, 6))
        } else {
            (-107, (wide, 5))
        };
        self.word(title, top, scale, shadow);
    }

    /// Clear five warrants from right to left by 1,100 ms. At cycle time `ms`, the cruiser
    /// lights alternate until the last star clears. Both held poses show the payoff.
    fn wanted(
        &mut self,
        ms: i16,
    ) {
        self.title(b"AEZAKMI", 7, 5, RED);
        let y = if self.tall { -45 } else { -41 };
        let spacing: i16 = if self.tall { 43 } else { 51 };
        let cleared = ms.strict_div(220).min(5);
        for slot in -2_i16..=2 {
            let at = (spacing.strict_mul(slot), y);
            let active = slot <= 2_i16.strict_sub(cleared);
            self.star(at, active);
        }
        let hub = (0, if self.tall { 31 } else { 26 });
        let flash = (cleared < 5).then_some(ms.rem_euclid(320) < 160);
        self.hatch(hub, flash);
        self.caption(
            if cleared == 5 {
                "WANTED LEVEL ZERO"
            } else {
                "ENTERING CHEAT..."
            },
            RED,
        );
    }

    /// Build a five-point badge at `at` with shaded gold facets while `active`.
    fn star(
        &mut self,
        at: (i16, i16),
        active: bool,
    ) {
        for (radius, fill) in [(20, INK), (14, if active { LEMON } else { PAPER })] {
            for axis in (0_i16..120).step_by(24) {
                let peak = rim(at, radius, axis);
                let notch = radius.strict_mul(7).strict_div(15);
                self.facet(at, peak, rim(at, notch, axis.strict_sub(12)), fill);
                let shade = if active && radius == 14 { AMBER } else { fill };
                self.facet(at, peak, rim(at, notch, axis.strict_add(12)), shade);
            }
        }
    }

    /// Draw the rear of a lowered hatch around `at`. The two sides mirror
    /// about the centreline. `flash` selects the hot beacon side or extinguishes both.
    fn hatch(
        &mut self,
        at: (i16, i16),
        flash: Option<bool>,
    ) {
        let local = |x, y| shift(at, (x, y));
        self.bar(local(-89, 31), (178, 3), MIST);
        self.bar(local(-58, -31), (117, 6), INK);
        self.bar(local(-43, -30), (87, 2), RED);
        if let Some(side) = flash {
            self.bar(local(-39, -28), (38, 2), if side { ICE } else { PAPER });
            self.bar(local(2, -28), (37, 2), if side { PAPER } else { RED });
        }
        self.bar(local(-48, -24), (97, 33), INK);
        self.bar(local(-67, -5), (135, 25), INK);
        self.bar(local(-62, 20), (125, 6), INK);
        self.bar(local(-58, 12), (117, 3), STEEL);
        self.bar(local(-34, 3), (69, 1), STEEL);
        self.bar(local(-19, 6), (39, 15), PAPER);
        self.bar(local(-16, 9), (33, 9), LEMON);
        self.disc(local(0, -2), 5, PAPER);
        self.disc(local(0, -2), 3, INK);
        for side in [-1_i16, 1] {
            let mirror = |x: i16, y| local(side.strict_mul(x), y);
            let glow = if side < 0 { BLUE } else { RED };
            self.stroke(mirror(51, 17), mirror(51, 28), 17, INK);
            self.stroke(mirror(48, -23), mirror(63, 0), 10, INK);
            self.stroke(mirror(44, -24), mirror(56, -6), 3, PAPER);
            self.stroke(mirror(58, -7), mirror(73, -10), 5, INK);
            self.stroke(mirror(66, -12), mirror(76, -12), 5, INK);
            self.stroke(mirror(0, -21), mirror(41, -21), 2, MIST);
            self.facet(mirror(27, -19), mirror(42, -19), mirror(49, -7), SLATE);
            self.stroke(mirror(64, -3), mirror(36, -3), 4, RED);
            self.stroke(mirror(63, 0), mirror(59, 5), 4, RED);
            self.stroke(mirror(57, 5), mirror(46, 5), 3, RED);
            self.stroke(mirror(53, -3), mirror(61, -3), 1, PAPER);
            self.stroke(mirror(37, -1), mirror(41, 4), 3, RED);
            self.stroke(mirror(66, 8), mirror(34, 8), 1, MIST);
            self.stroke(mirror(56, 15), mirror(45, 15), 2, RED);
            self.disc(mirror(37, 23), 6, INK);
            self.disc(mirror(37, 23), 4, MIST);
            self.disc(mirror(37, 23), 2, INK);
            for row in [0_i16, 1, 2] {
                let tail = 84_i16.strict_add(row.strict_mul(8));
                let y = row.strict_mul(9).strict_sub(16);
                let ink = if flash == Some(side > 0) { glow } else { MIST };
                self.stroke(mirror(79, y), mirror(tail.strict_add(10), y), 3, ink);
            }
        }
        for x in [-9_i16, 0, 9] {
            self.bar(local(x.strict_sub(3), 10), (7, 7), INK);
            if x == 0 {
                self.bar(local(-1, 11), (3, 5), LEMON);
            } else {
                self.bar(local(x.strict_sub(1), 10), (2, 3), LEMON);
                self.bar(local(x.strict_sub(3), 15), (4, 2), LEMON);
            }
        }
    }

    /// Draw a sectioned compressor, flange and pulse trails for cycle time `ms`.
    fn spool(
        &mut self,
        ms: i16,
    ) {
        self.title(b"SUTUTU", 7, 6, ICE);
        let hub = (-10, if self.tall { 10 } else { 6 });
        // Use a tangential pipe on the left of the offset scroll.
        self.bar(shift(hub, (-61, 0)), (39, 51), INK);
        self.bar(shift(hub, (-57, 0)), (31, 50), STEEL);
        self.bar(shift(hub, (-51, 0)), (6, 50), PAPER);
        for y in [37_i16, 49] {
            self.bar(shift(hub, (-64, y)), (45, 10), INK);
            self.bar(shift(hub, (-61, y.strict_add(3))), (39, 4), ICE);
            self.bar(shift(hub, (-54, y.strict_add(3))), (9, 4), PAPER);
        }
        // Actuator, rod and polished hose ferrule.
        self.stroke(shift(hub, (24, 37)), shift(hub, (86, 18)), 5, INK);
        self.stroke(shift(hub, (85, 19)), shift(hub, (85, 0)), 5, INK);
        self.disc(shift(hub, (85, 19)), 5, INK);
        self.disc(shift(hub, (85, 19)), 2, STEEL);
        self.bar(shift(hub, (31, -31)), (58, 33), INK);
        self.bar(shift(hub, (35, -27)), (51, 24), STEEL);
        self.bar(shift(hub, (35, -24)), (51, 5), PAPER);
        self.bar(shift(hub, (35, -11)), (51, 8), SLATE);
        self.bar(shift(hub, (80, -36)), (16, 43), INK);
        self.bar(shift(hub, (84, -32)), (8, 35), MIST);
        self.bar(shift(hub, (84, -10)), (8, 9), STEEL);
        self.bar(shift(hub, (84, -26)), (8, 6), PAPER);
        for (centre, radius, colour) in [
            ((-5, -6), 58, INK),
            ((-6, -7), 53, STEEL),
            ((-9, -10), 48, PAPER),
            ((-3, -5), 48, MIST),
            ((0, 0), 44, SLATE),
            ((0, 0), 41, INK),
            ((0, 0), 38, PAPER),
            ((0, 2), 36, STEEL),
            ((0, 0), 33, INK),
        ] {
            self.disc(shift(hub, centre), radius, colour);
        }
        for angle in [-36, -16, 5, 24] {
            let bolt = rim(hub, 50, angle);
            self.disc(bolt, 5, INK);
            self.disc(bolt, 3, PAPER);
            self.disc(bolt, 1, SLATE);
        }
        // Carry the rising pipe lip across the lower casting so the outlet reads as one scroll.
        self.bar(shift(hub, (-55, -3)), (9, 39), MIST);
        self.bar(shift(hub, (-54, 4)), (4, 32), PAPER);
        self.stroke(shift(hub, (-46, 9)), shift(hub, (-38, 32)), 3, SLATE);
        self.stroke(shift(hub, (-38, 32)), shift(hub, (-38, 36)), 3, SLATE);
        self.bar(shift(hub, (-60, 37)), (34, 3), INK);
        for x in [57, 64, 71] {
            self.bar(shift(hub, (x, -30)), (3, 30), SLATE);
            self.bar(shift(hub, (x, -24)), (3, 6), MIST);
        }
        self.wheel(hub, 31, ms);
        // Air streaks converge on the broad side of the inlet.
        self.rush((-95, -14), ms);
        self.caption("RODS LEFT THE CHAT", ICE);
    }

    /// Draw six swept compressor vanes at `hub` of 16 or 31 pixel `radius`, with one
    /// glint for tracking full turns at `ms`. A revolution takes 1000 ms, without a gap tooth.
    fn wheel(
        &mut self,
        hub: (i16, i16),
        radius: i16,
        ms: i16,
    ) {
        let rotation = ms.rem_euclid(1000).strict_mul(3).strict_div(25);
        let mid = radius.strict_mul(2).strict_div(3);
        for sector in (0_i16..120).step_by(20) {
            let first = rotation.strict_add(sector);
            let tip = rim(hub, radius, first);
            let edge = rim(hub, radius, first.strict_add(5));
            let heel = rim(hub, mid, first.strict_add(13));
            let inner = rim(hub, mid, first.strict_add(3));
            let face = if sector == 0 { LEMON } else { MIST };
            self.facet(hub, tip, heel, STEEL);
            self.facet(hub, inner, heel, face);
            self.facet(tip, edge, heel, face);
            self.stroke(tip, inner, 2, PAPER);
        }
        let cap = radius.cast_unsigned().strict_div(4);
        self.disc(hub, cap.strict_add(2), INK);
        self.disc(hub, cap, ICE);
        self.disc(hub, cap.strict_sub(2), PAPER);
        self.disc(hub, cap.strict_div(3), INK);
    }

    /// Sweep three staggered airflow ticks inward from `at`, once per 500 ms at cycle `ms`.
    fn rush(
        &mut self,
        at: (i16, i16),
        ms: i16,
    ) {
        for i in -1_i16..=1 {
            let phase = ms.strict_add(i.strict_mul(100)).rem_euclid(500);
            let x = if at.0 < 0 {
                phase.strict_div(26).strict_sub(12)
            } else {
                12_i16.strict_sub(phase.strict_div(26))
            };
            let y = i.strict_mul(9);
            self.stroke(
                shift(at, (x, y)),
                shift(at, (x.strict_add(6), y.strict_sub(3))),
                3,
                if phase < 300 { BLUE } else { ICE },
            );
        }
    }

    /// Animate the project's blue speedster at cycle `ms`. Arms oppose the planted foot,
    /// both shoes lift during flight and the road meets the soles at contact.
    fn runner(
        &mut self,
        ms: i16,
    ) {
        self.title(b"GOTTA GO FAST", 4, 3, BLUE);
        let y = i16::from(self.tall);
        let bounce = travel(ms.strict_add(100), 200, 4);
        let body = (7, y.strict_add(3).strict_sub(bounce));
        let stride = rim((0, 0), 34, ms.strict_mul(3).strict_div(10).strict_add(30));
        let step = stride.0;
        let swing = step.strict_div(2);
        // Parallel wakes travel to the left behind the silhouette and never cross the title.
        for (i, base) in [-35_i16, -17, 0, 20, 39].into_iter().enumerate() {
            let Ok(n) = i16::try_from(i) else { return };
            let phase = ms.strict_add(n.strict_mul(144)).rem_euclid(400);
            let x = -44_i16;
            let left = x.strict_sub(phase.strict_div(6));
            self.stroke(
                (left, base),
                (left.strict_add(30), base),
                3,
                if n == 1 { BLUE } else { ICE },
            );
            self.stroke(
                (left, base.strict_add(5)),
                (left.strict_add(14), base.strict_add(5)),
                1,
                STEEL,
            );
        }
        self.bar((-87, 69), (176, 3), INK);
        self.bar((-55, 72), (111, 2), MIST);
        self.bar((-102, 69), (9, 3), INK);
        self.bar((94, 69), (9, 3), INK);
        for side in [-1_i16, 1] {
            let knee = (side.strict_mul(swing).strict_add(9), 44_i16.strict_sub(bounce));
            let lift = side.strict_mul(stride.1).max(0).strict_div(2).strict_add(bounce);
            let shoe = (side.strict_mul(step).strict_sub(7), 59_i16.strict_sub(lift));
            for (width, colour) in [(12, INK), (6, BLUE)] {
                self.stroke(shift(body, (-8, 28)), knee, width, colour);
                self.stroke(knee, shoe, width, colour);
            }
            self.shoe(shoe);
        }
        for side in [-1_i16, 1] {
            let hand = (
                side.strict_mul(46).strict_sub(swing.strict_div(2)),
                22_i16.strict_add(side.strict_mul(swing).strict_div(3)),
            );
            self.stroke(shift(body, (-6, 19)), hand, 8, INK);
            self.disc(hand, 11, INK);
            self.disc(hand, 8, PAPER);
            self.disc(shift(hand, (0, 3)), 5, MIST);
            self.stroke(shift(hand, (-4, -2)), shift(hand, (1, 0)), 2, INK);
        }
        self.disc(shift(body, (-7, 21)), 20, INK);
        self.disc(shift(body, (-7, 21)), 16, BLUE);
        self.disc(shift(body, (-4, 22)), 10, AMBER);
        self.disc(shift(body, (-2, 20)), 8, LEMON);
        self.speedster(shift(body, (3, -18)));
        self.caption("CLUTCH WELL DONE", RED);
    }

    /// Layer the original runner's jagged profile, highlights and crooked stare around `head`.
    fn speedster(
        &mut self,
        head: (i16, i16),
    ) {
        let local = |x, y| shift(head, (x, y));
        for (x, y) in [(-63_i16, -32_i16), (-74, -9), (-63, 20)] {
            self.facet(
                local(x, y),
                local(-13, y.strict_sub(6)),
                local(-8, y.strict_add(21)),
                INK,
            );
            self.facet(
                local(x.strict_add(12), y.strict_add(2)),
                local(-15, y),
                local(-14, y.strict_add(16)),
                BLUE,
            );
        }
        self.disc(head, 35, INK);
        self.disc(head, 31, BLUE);
        self.disc(local(0, -5), 25, ICE);
        self.disc(local(-3, 0), 27, BLUE);
        self.facet(local(-26, -22), local(-16, -42), local(-2, -24), INK);
        self.facet(local(-20, -24), local(-15, -35), local(-8, -24), LEMON);
        for (x, y, radius) in [(-4_i16, -6_i16, 14_u16), (16, -10, 15)] {
            self.disc(local(x, y), radius, INK);
            self.disc(local(x, y), radius.strict_sub(2), PAPER);
            // The nearer white overlaps the rear eye. Keep its pupil clear of that edge.
            let pupil = x.strict_add(if x < 0 { 1 } else { 5 });
            self.disc(local(pupil, y.strict_sub(1)), 5, INK);
            self.disc(local(pupil.strict_add(1), y.strict_sub(3)), 1, PAPER);
        }
        self.disc(local(12, 18), 19, INK);
        self.disc(local(12, 18), 16, AMBER);
        self.disc(local(13, 15), 14, LEMON);
        self.disc(local(32, 7), 7, INK);
        self.disc(local(34, 5), 2, PAPER);
        self.stroke(local(4, 21), local(20, 16), 3, INK);
        self.stroke(local(19, 15), local(23, 18), 2, INK);
    }

    /// Place a red racing shoe, stripe, sole and cuff at ankle `at` in native pixels.
    fn shoe(
        &mut self,
        at: (i16, i16),
    ) {
        self.disc(at, 10, INK);
        self.disc(shift(at, (18, 1)), 9, INK);
        self.bar(shift(at, (0, -8)), (20, 19), INK);
        self.disc(at, 7, RED);
        self.disc(shift(at, (18, 1)), 6, RED);
        self.bar(shift(at, (0, -5)), (19, 11), RED);
        self.stroke(shift(at, (10, -5)), shift(at, (5, 5)), 5, PAPER);
        self.bar(shift(at, (-5, 5)), (28, 2), PAPER);
    }

    /// Paint only the visible upper arcs around `hub`, one span per half-ring and row.
    /// Skip rows outside each radius before taking the square root of at most 9,216.
    fn bezel(
        &mut self,
        hub: (i16, i16),
    ) {
        for y in -96_i16..=24 {
            let mut inside = 0_i16;
            for (radius, colour) in [
                (75_i16, INK),
                (79, SLATE),
                (85, INK),
                (88, PAPER),
                (92, STEEL),
                (96, INK),
            ] {
                if y < radius.strict_neg() {
                    continue;
                }
                let half = radius.strict_mul(radius).strict_sub(y.strict_mul(y)).isqrt();
                let next = half.strict_add(1);
                if inside == 0 {
                    self.bar(
                        shift(hub, (half.strict_neg(), y)),
                        (next.strict_add(half).cast_unsigned(), 1),
                        colour,
                    );
                } else {
                    let span = next.strict_sub(inside).cast_unsigned();
                    self.bar(shift(hub, (half.strict_neg(), y)), (span, 1), colour);
                    self.bar(shift(hub, (inside, y)), (span, 1), colour);
                }
                inside = next;
            }
        }
    }

    /// Draw an unnumbered boost dial at cycle `ms`. The overshooting pointer and
    /// red wedge are decoration only. No acquisition state enters the splash.
    fn boost(
        &mut self,
        ms: i16,
    ) {
        self.title(b"BOOST BRO", 5, 4, RED);
        let hub = (0, if self.tall { 36 } else { 40 });
        let local = |x, y| shift(hub, (x, y));
        // Retain a flat bezel below the hub. Its cut line stays above the caption.
        self.bezel(hub);
        for step in (16_i16..30).step_by(2) {
            self.facet(hub, rim(hub, 84, step), rim(hub, 84, step.strict_add(2)), RED);
        }
        self.disc(hub, 59, INK);
        self.bar(local(-98, 24), (197, 74), PAPER);
        self.bar(local(-95, 21), (191, 4), INK);
        for step in -30_i16..=30 {
            let major = step.rem_euclid(5) == 0;
            let inside = if major { 62 } else { 73 };
            let colour = if !major && step >= 16 { INK } else { PAPER };
            self.stroke(
                rim(hub, inside, step),
                rim(hub, 78, step),
                if major { 3 } else { 2 },
                colour,
            );
        }
        for (label, x) in [("HOW", -52), ("MUCH?", 51)] {
            let Ok(_cursor) = Text::with_alignment(
                label,
                self.point(local(x, 16)),
                MonoTextStyle::new(&FONT_10X20, PAPER),
                Alignment::Center,
            )
            .draw(self.target);
        }
        let angle = sweep(ms);
        let tip = rim(hub, 73, angle);
        self.stroke(hub, tip, 8, INK);
        self.stroke(rim(hub, -15, angle), tip, 5, RED);
        self.stroke(hub, tip, 1, LEMON);
        self.disc(hub, 14, STEEL);
        self.disc(hub, 11, PAPER);
        self.disc(hub, 8, INK);
        self.disc(hub, 4, RED);
        self.caption(
            if angle < 16 {
                "FACTORY SETTINGS"
            } else {
                "WARRANTY.EXE DIED"
            },
            RED,
        );
    }

    /// Animate an uneven grin and a floating miniature turbo at cycle `ms`.
    /// Drool grows, separates and falls once per second, independent of render cadence.
    fn brainlet(
        &mut self,
        ms: i16,
    ) {
        self.title(b"OOGA BOOGA", 5, 4, AMBER);
        let y = if self.tall { 5_i16 } else { 1 };
        let rise = travel(ms, 1000, 18);
        let turbo = (77, y.strict_add(2).strict_sub(rise));
        let local = |x, dy: i16| (x, y.strict_add(dy));
        // Tapered neck, hollow crown and jutting jaw follow the supplied sketch.
        let contour = [
            local(-105, 57),
            local(-91, 48),
            local(-82, 24),
            local(-79, -24),
            local(-72, -55),
            local(-61, -52),
            local(-42, -33),
            local(-25, -26),
            local(-6, -28),
            local(10, -36),
            local(27, -54),
            local(35, -56),
            local(39, -47),
            local(37, -16),
            local(29, 8),
            local(21, 29),
            local(8, 41),
            local(-7, 44),
            local(-7, 52),
            local(22, 57),
        ];
        for &[first, second] in contour.array_windows::<2>() {
            self.stroke(shift(first, (3, 3)), shift(second, (3, 3)), 7, AMBER);
        }
        for &[first, second] in contour.array_windows::<2>() {
            self.stroke(first, second, 5, INK);
            self.disc(second, 2, INK);
        }
        self.facet(local(-81, 23), local(-65, 8), local(-20, 47), MIST);
        self.facet(local(-72, -40), local(-59, 14), local(-77, 32), MIST);
        self.facet(local(-58, 12), local(-29, 38), local(-6, 42), STEEL);
        for path in [
            &[
                local(-72, -51),
                local(-69, -16),
                local(-60, 9),
                local(-46, 24),
                local(-30, 36),
                local(-7, 44),
            ][..],
            &[local(-59, 10), local(-32, 26), local(-19, 31), local(-2, 35)][..],
            &[local(-69, 13), local(-73, 35), local(-82, 45)][..],
            &[local(-46, 41), local(-39, 51), local(-29, 55)][..],
            &[local(-14, -10), local(-19, -8), local(-18, -2)][..],
        ] {
            for &[first, second] in path.array_windows::<2>() {
                self.stroke(first, second, 3, INK);
            }
        }
        let blink = (1450..1540).contains(&ms);
        self.eye(local(-49, -7), rise, blink);
        self.eye(local(16, -18), rise, blink);
        self.stroke(local(-29, 8), local(-13, 10), 6, INK);
        self.stroke(local(-14, 10), local(3, 6), 6, INK);
        self.stroke(local(2, 6), local(17, -4), 6, INK);
        self.stroke(local(15, -7), local(19, -1), 3, INK);
        let drip = ms.rem_euclid(1000).strict_div(20);
        let bottom = 13_i16.strict_add(if drip < 34 { drip.strict_div(2) } else { 4 });
        self.stroke(local(-29, 12), local(-29, bottom), 5, ICE);
        self.stroke(local(-24, 12), local(-24, 19), 2, ICE);
        let droplet_y = if drip < 34 {
            bottom
        } else {
            30_i16.strict_add(drip.strict_sub(34).strict_mul(2))
        };
        self.disc(local(-29, droplet_y), 4, ICE);
        self.bar(local(-76, 56), (64, 3), INK);
        self.disc(local(-28, droplet_y.strict_sub(1)), 1, PAPER);
        let shadow = 29_i16.strict_sub(rise.strict_div(2));
        self.bar(
            local(76_i16.strict_sub(shadow), 44),
            (shadow.cast_unsigned().strict_mul(2), 4),
            MIST,
        );
        self.bar(shift(turbo, (0, -22)), (30, 14), INK);
        self.bar(shift(turbo, (7, -19)), (21, 8), AMBER);
        self.bar(shift(turbo, (26, -24)), (6, 18), INK);
        self.disc(shift(turbo, (-2, -2)), 26, INK);
        self.disc(shift(turbo, (-2, -2)), 23, AMBER);
        self.disc(shift(turbo, (-3, -3)), 21, LEMON);
        self.disc(turbo, 19, INK);
        self.wheel(turbo, 16, ms);
        self.rush(shift(turbo, (19, 14)), ms);
        self.caption("SMOL SNAIL GO WOOSH", AMBER);
    }

    /// Place a lopsided eye at `at` looking right. `rise` is the turbo lift (0..=18 px),
    /// `blink` closes the lid for the blink interval without hiding either eyebrow.
    fn eye(
        &mut self,
        at: (i16, i16),
        rise: i16,
        blink: bool,
    ) {
        let local = |x, y| shift(at, (x, y));
        let tilt = if at.0 < 0 { 4_i16 } else { -4 };
        self.stroke(local(-13, -12), local(10, tilt.strict_sub(11)), 3, INK);
        if blink {
            self.stroke(local(-11, 0), local(11, tilt), 4, INK);
            return;
        }
        self.disc(local(-4, 0), 10, INK);
        self.disc(local(6, 0), 10, INK);
        self.bar(local(-5, -10), (11, 21), INK);
        self.disc(local(-4, 0), 7, PAPER);
        self.disc(local(6, 0), 7, PAPER);
        self.bar(local(-5, -7), (11, 15), PAPER);
        let pupil = local(7, 2_i16.strict_sub(rise.strict_div(4)));
        self.disc(pupil, 6, INK);
        self.disc(shift(pupil, (2, -2)), 2, PAPER);
    }
}

/// Return seven five-bit scan rows for the closed uppercase artwork alphabet `code`.
/// The space advances separately. Unused glyphs produce no ink.
const fn letter(code: u8) -> [u8; 7] {
    match code {
        b'A' => [14, 27, 27, 31, 27, 27, 27],
        b'B' => [30, 27, 27, 30, 27, 27, 30],
        b'D' => [30, 27, 27, 27, 27, 27, 30],
        b'E' => [31, 24, 24, 30, 24, 24, 31],
        b'F' => [31, 24, 24, 30, 24, 24, 24],
        b'G' => [15, 24, 24, 27, 27, 27, 15],
        b'H' => [27, 27, 27, 31, 27, 27, 27],
        b'I' => [31, 6, 6, 6, 6, 6, 31],
        b'K' => [27, 27, 30, 28, 30, 27, 27],
        b'M' => [17, 27, 31, 31, 27, 27, 27],
        b'O' => [14, 27, 27, 27, 27, 27, 14],
        b'R' => [30, 27, 27, 30, 30, 27, 27],
        b'S' => [15, 24, 24, 14, 3, 3, 30],
        b'T' => [31, 6, 6, 6, 6, 6, 6],
        b'U' => [27, 27, 27, 27, 27, 27, 14],
        b'Z' => [31, 3, 6, 12, 24, 24, 31],
        _ => [0; 7],
    }
}

/// Return the synthetic pointer angle in 1/120 turns at cycle `ms` (0..2000).
/// Piecewise-linear ramps hit the stop, spring back and overshoot once before settling.
const fn sweep(ms: i16) -> i16 {
    match ms {
        0..=799 => ms.strict_mul(7).strict_div(100).strict_sub(28),
        800..=949 => 28_i16.strict_sub(ms.strict_sub(800).strict_div(15)),
        950..=1099 => 18_i16.strict_add(ms.strict_sub(950).strict_div(25)),
        1100..=1249 => 24_i16.strict_sub(ms.strict_sub(1100).strict_div(50)),
        _ => 21,
    }
}
