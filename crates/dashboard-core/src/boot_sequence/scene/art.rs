//! Arcade splash art in native panel pixels. Origins are centred in the illustration.
//!
//! Each scene leaves independent title and caption tracks in each orientation. Static geometry,
//! integer phases and small opaque fills keep rendering independent of earlier frames.
//! All local offsets are under 320 pixels. No scratch image or allocation is required.
use embedded_graphics::mono_font::MonoTextStyle;
use embedded_graphics::mono_font::ascii::{FONT_8X13_BOLD, FONT_10X20};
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
/// Flat apricot ink for the runner's muzzle and arms.
const PEACH: Rgb565 = Rgb565::new(31, 43, 17);
/// Amber shadow.
const AMBER: Rgb565 = Rgb565::new(31, 29, 0);
/// Flat gold face.
const LEMON: Rgb565 = Rgb565::new(31, 53, 5);

/// Near and far limbs use different tones to make crossing poses readable.
#[derive(Clone, Copy)]
struct Kit {
    /// Leg ink.
    leg: Rgb565,
    /// Bare arm fill.
    arm: Rgb565,
    /// Trainer upper.
    shoe: Rgb565,
    /// Cuff, sole, stripe and glove fill.
    cloth: Rgb565,
}
/// Saturated foreground colours.
const NEAR: Kit = Kit {
    leg: BLUE,
    arm: PEACH,
    shoe: RED,
    cloth: PAPER,
};
/// Muted depth colours keep the same silhouette on the opposite half-cycle.
const FAR: Kit = Kit {
    leg: Rgb565::new(1, 10, 20),
    arm: Rgb565::new(26, 31, 13),
    shoe: Rgb565::new(21, 3, 7),
    cloth: MIST,
};

/// One of eight 50 ms interval boundaries for the near leg and opposing arm motion.
/// Local pixel offsets use the same origin as the torso. The far side follows 200 ms later.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Stride {
    /// Knee relative to the illustration origin.
    knee: (i16, i16),
    /// Ankle at the trainer's heel.
    ankle: (i16, i16),
    /// Clockwise shoe rotation in 1/120 turns from horizontal.
    pitch: i16,
    /// Elbow bends opposite the knee.
    elbow: (i16, i16),
    /// Glove centre at the end of the forearm.
    hand: (i16, i16),
}

/// Return a linearly interpolated pose for nonnegative `ms` at either limb.
/// Time wraps at 400 ms. Positions are bounded by the neighbouring keys, even across the seam.
fn stride(ms: i16) -> Stride {
    /// Reach, contact, weight, release, kick, tuck, passing and drive in local pixels.
    const KEYS: [Stride; 8] = [
        Stride {
            knee: (25, 36),
            ankle: (52, 59),
            pitch: -5,
            elbow: (-40, 20),
            hand: (-81, -2),
        },
        Stride {
            knee: (22, 48),
            ankle: (28, 73),
            pitch: 0,
            elbow: (-43, 22),
            hand: (-79, 10),
        },
        Stride {
            knee: (10, 60),
            ankle: (-10, 73),
            pitch: 0,
            elbow: (-34, 33),
            hand: (-11, 35),
        },
        Stride {
            knee: (-28, 62),
            ankle: (-47, 62),
            pitch: 9,
            elbow: (30, 32),
            hand: (72, 32),
        },
        Stride {
            knee: (-41, 55),
            ankle: (-67, 33),
            pitch: 19,
            elbow: (39, 31),
            hand: (84, 5),
        },
        Stride {
            knee: (-26, 59),
            ankle: (-57, 40),
            pitch: 22,
            elbow: (36, 36),
            hand: (82, 15),
        },
        Stride {
            knee: (3, 55),
            ankle: (-48, 47),
            pitch: 15,
            elbow: (3, 44),
            hand: (42, 42),
        },
        Stride {
            knee: (25, 46),
            ankle: (3, 60),
            pitch: 4,
            elbow: (-42, 29),
            hand: (-72, 10),
        },
    ];
    let phase = ms.rem_euclid(400);
    let index = usize::from(phase.strict_div(50).cast_unsigned());
    // Modulo keeps both reads in range. The eight explicit keys include the wrap destination.
    let [first, second] =
        [index, index.strict_add(1).rem_euclid(KEYS.len())].map(|key| KEYS.get(key).copied().unwrap_or(KEYS[0]));
    let mix =
        |start: i16, end: i16| start.strict_add(end.strict_sub(start).strict_mul(phase.rem_euclid(50)).strict_div(50));
    let point = |from: (i16, i16), to: (i16, i16)| (mix(from.0, to.0), mix(from.1, to.1));
    Stride {
        knee: point(first.knee, second.knee),
        ankle: point(first.ankle, second.ankle),
        pitch: mix(first.pitch, second.pitch),
        elbow: point(first.elbow, second.elbow),
        hand: point(first.hand, second.hand),
    }
}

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
    /// Draw the shadow first then the face using the (face, shadow) pair in `inks`.
    fn word(
        &mut self,
        letters: &[u8],
        top: i16,
        scale: (i16, i16),
        inks: (Rgb565, Rgb565),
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
        for (dy, colour) in [(sy.strict_sub(1).min(3), inks.1), (0, inks.0)] {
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
        self.word(title, top, scale, (INK, shadow));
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

    /// Draw the project's deadpan runner at cycle time `ms` (0..2000).
    ///
    /// The limbs exchange poses halfway through each stride. The still and end frame
    /// both show flight. Separate paint passes let the near arm cross the chest.
    /// See [run cycle poses](https://www.animationmentor.com/blog/animating-dynamic-run-cycles/).
    fn runner(
        &mut self,
        ms: i16,
    ) {
        self.title(b"GOTTA GO FAST", 4, 3, BLUE);
        let rise = travel(ms, 200, 8);
        let hip = (-11, 41_i16.strict_add(rise));
        let shoulder = shift(hip, (9, -26));
        let near = stride(ms);
        let far = stride(ms.strict_add(200));
        self.road(ms);
        self.glove(shoulder, far, FAR);
        self.leg(hip, far, FAR);
        self.leg(hip, near, NEAR);
        self.disc(shift(hip, (1, -10)), 22, INK);
        self.disc(shift(hip, (1, -10)), 19, BLUE);
        self.disc(shift(hip, (8, -11)), 12, PEACH);
        self.glove(shoulder, near, NEAR);
        self.speedster(shift(hip, (30, -57)), (875..950).contains(&ms));
    }

    /// Leftward speed lines, shadow and moving road dashes within the paper margins at `ms`.
    fn road(
        &mut self,
        ms: i16,
    ) {
        let extent = if self.tall { 106_i16 } else { 135 };
        let track = extent.strict_mul(2);
        self.bar((extent.strict_neg(), 85), (track.cast_unsigned(), 3), INK);
        self.bar((-59, 82), (112, 3), MIST);
        // Clip each moving dash at the road boundaries instead of wrapping a full bar.
        let scroll = ms.rem_euclid(400).strict_mul(3).strict_div(5);
        for lane in 0_i16..=7 {
            let at = lane.strict_mul(80).strict_sub(scroll).strict_sub(173);
            let left = at.max(extent.strict_neg());
            let right = at.strict_add(27).min(extent);
            if right > left {
                self.bar((left, 91), (right.strict_sub(left).cast_unsigned(), 3), AMBER);
            }
        }
        // Portrait leaves only a narrow wake behind the heel. Keep moving lines clear
        // of the glove and taper the bottom pair instead of passing through the leg.
        for (row, offset) in [(-37, 0_i16), (-21, 240), (63, 320)] {
            let phase = ms.strict_add(offset).rem_euclid(400);
            let (x, length) = if self.tall {
                (
                    (-99_i16).strict_sub(phase.strict_div(36)),
                    if row == 63 { 10_u16 } else { 23 },
                )
            } else {
                (
                    (-114_i16).strict_sub(phase.strict_div(18)),
                    if row == 63 { 29_u16 } else { 37 },
                )
            };
            self.bar((x, row), (length, 2), ICE);
            self.bar((x.strict_add(8), row.strict_add(5)), (length.strict_sub(5), 1), BLUE);
        }
    }

    /// Draw the arm from `shoulder` through the elbow to the glove in `pose`, shaded by `kit`.
    fn glove(
        &mut self,
        shoulder: (i16, i16),
        pose: Stride,
        kit: Kit,
    ) {
        for (width, colour) in [(8, INK), (4, kit.arm)] {
            self.stroke(shoulder, pose.elbow, width, colour);
            self.disc(pose.elbow, if width == 8 { 3 } else { 1 }, colour);
            self.stroke(pose.elbow, pose.hand, width, colour);
        }
        let hand = pose.hand;
        let thumb = shift(hand, (-6, -5));
        self.disc(hand, 9, INK);
        self.disc(thumb, 6, INK);
        self.disc(hand, 7, kit.cloth);
        self.disc(thumb, 3, kit.cloth);
        self.stroke(shift(hand, (0, 1)), shift(hand, (6, 3)), 2, STEEL);
        self.stroke(shift(hand, (1, -3)), shift(hand, (7, -1)), 2, STEEL);
    }

    /// Join the `hip` to a moving ankle through `pose`, using the corresponding `kit`.
    fn leg(
        &mut self,
        hip: (i16, i16),
        pose: Stride,
        kit: Kit,
    ) {
        for (width, ink) in [(10, INK), (6, kit.leg)] {
            self.stroke(hip, pose.knee, width, ink);
            self.disc(pose.knee, if width == 10 { 4 } else { 2 }, ink);
            self.stroke(pose.knee, pose.ankle, width, ink);
        }
        self.shoe(pose, kit);
    }

    /// Rotate the trainer and strap in `kit` colours around the ankle of `pose`.
    /// The signed fixed-point direction is scaled by 64. Products fit in 16 bits.
    fn shoe(
        &mut self,
        pose: Stride,
        kit: Kit,
    ) {
        let (cos, sin) = rim((0, 0), 64, pose.pitch.strict_add(30));
        let local = |x: i16, y: i16| {
            shift(
                pose.ankle,
                (
                    cos.strict_mul(x).strict_sub(sin.strict_mul(y)).strict_div(64),
                    sin.strict_mul(x).strict_add(cos.strict_mul(y)).strict_div(64),
                ),
            )
        };
        let edge = [
            local(-9, -7),
            local(3, -9),
            local(20, -4),
            local(26, 3),
            local(26, 11),
            local(-10, 11),
            local(-9, -7),
        ];
        self.patch(local(6, 1), &edge, kit.shoe, 3);
        self.stroke(local(-7, 7), local(23, 7), 3, kit.cloth);
        self.stroke(local(11, -4), local(6, 5), 6, kit.cloth);
        self.stroke(local(-6, -9), local(4, -9), 6, INK);
        self.stroke(local(-5, -9), local(3, -9), 3, kit.cloth);
    }

    /// Fill a closed, star-shaped outline `path` around an interior `anchor` with `fill`.
    /// Vertices are supplied in perimeter order with the first repeated. Ink the perimeter
    /// only after the fan is complete so shared corners keep a consistent `width` in pixels.
    fn patch(
        &mut self,
        anchor: (i16, i16),
        path: &[(i16, i16)],
        fill: Rgb565,
        width: u32,
    ) {
        for &[start, end] in path.array_windows::<2>() {
            self.facet(anchor, start, end, fill);
        }
        for &[start, end] in path.array_windows::<2>() {
            self.stroke(start, end, width, INK);
        }
    }

    /// Carry forward the original runner's uneven silhouette and tiny, unfocused pupils.
    /// The face stays rigid about `head` apart from the single `blink` per cycle.
    fn speedster(
        &mut self,
        head: (i16, i16),
        blink: bool,
    ) {
        let local = |x, y| shift(head, (x, y));
        let outline = [
            local(39, 5),
            local(37, -16),
            local(31, -26),
            local(15, -34),
            local(4, -34),
            local(-6, -43),
            local(-11, -33),
            local(-30, -31),
            local(-69, -41),
            local(-49, -21),
            local(-84, -10),
            local(-47, -3),
            local(-74, 15),
            local(-33, 13),
            local(-46, 31),
            local(-11, 25),
            local(3, 34),
            local(20, 35),
            local(33, 28),
            local(39, 5),
        ];
        self.patch(head, &outline, BLUE, 4);
        self.facet(local(-8, -28), local(-5, -38), local(1, -30), PEACH);
        self.facet(local(-67, -10), local(-34, -14), local(-42, -9), ICE);
        self.facet(local(-48, 9), local(-27, 4), local(-18, 10), ICE);
        let muzzle = [
            local(-5, 17),
            local(6, 7),
            local(28, 4),
            local(42, 8),
            local(45, 18),
            local(35, 28),
            local(21, 32),
            local(4, 31),
            local(-4, 25),
            local(-5, 17),
        ];
        self.patch(local(17, 21), &muzzle, PEACH, 3);
        if blink {
            self.stroke(local(-12, -4), local(6, -2), 3, INK);
            self.stroke(local(12, -5), local(31, -9), 3, INK);
        } else {
            self.disc(local(-1, -5), 14, PAPER);
            self.disc(local(19, -10), 15, PAPER);
            self.disc(local(3, -2), 3, INK);
            self.disc(local(19, -15), 3, INK);
        }
        self.disc(local(40, 5), 7, INK);
        self.stroke(local(7, 23), local(29, 16), 3, INK);
        self.stroke(local(28, 15), local(31, 19), 2, INK);
    }

    /// Set the three-line question above a round vacuum/boost gauge.
    ///
    /// `ms` selects the illustrated throttle cycle only. No acquisition values enter this scene.
    /// [Boost dial reference](https://www.stackltd.com/instruments.html).
    fn boost(
        &mut self,
        ms: i16,
    ) {
        let (intro, main, kicker, centre) = if self.tall {
            (-135, -112, -61, 46)
        } else {
            (-110, -90, -53, 38)
        };
        self.word(b"HOW MUCH", intro, (3, 2), (INK, MIST));
        self.word(b"BOOST", main, if self.tall { (7, 6) } else { (7, 4) }, (INK, RED));
        self.word(b"BRO?", kicker, (4, 3), (RED, INK));
        let hub = (0, centre);
        let radius = if self.tall { 69_i16 } else { 56 };
        self.pressure_dial(hub, radius);
        let angle = sweep(ms);
        let tip = rim(hub, radius.strict_sub(29), angle);
        // Keep the tip inside the scale numerals, with the short tail clear of the unit.
        self.facet(
            rim(hub, 3, angle.strict_sub(30)),
            rim(hub, 3, angle.strict_add(30)),
            tip,
            RED,
        );
        self.stroke(rim(hub, -10, angle), tip, 2, RED);
        self.disc(hub, 5, INK);
        self.disc(hub, 3, STEEL);
        self.disc(shift(hub, (-1, -1)), 1, PAPER);
    }

    /// Draw a white dial at `hub` with pixel `radius` 56 or 69. The 270° scale spans
    /// −1 to +2 bar. Each tick is 0.1 bar, with blue on the vacuum side only.
    fn pressure_dial(
        &mut self,
        hub: (i16, i16),
        radius: i16,
    ) {
        let edge = if self.tall { 106_i16 } else { 124 };
        for sign in [-1_i16, 1] {
            let from = radius.strict_add(10).strict_mul(sign);
            self.stroke(
                shift(hub, (from, -5)),
                shift(hub, (from.strict_add(sign.strict_mul(13)), -5)),
                2,
                RED,
            );
            let to = edge.strict_mul(sign);
            self.stroke(shift(hub, (from, 0)), shift(hub, (to, 0)), 2, MIST);
        }
        let bezel = radius.cast_unsigned();
        self.disc(shift(hub, (1, 2)), bezel, MIST);
        for (inset, colour) in [(0_u16, INK), (3, STEEL), (5, INK), (7, PAPER)] {
            self.disc(hub, bezel.strict_sub(inset), colour);
        }
        // Break up the metal rim with two short specular arcs.
        for start in [-18_i16, 36] {
            for step in start..start.strict_add(13) {
                let arc = radius.strict_sub(4);
                self.stroke(rim(hub, arc, step), rim(hub, arc, step.strict_add(1)), 1, PAPER);
            }
        }
        let ring = radius.strict_sub(24);
        for step in -45_i16..=45 {
            let tint = if step < -15 { BLUE } else { INK };
            if step < 45 {
                self.stroke(rim(hub, ring, step), rim(hub, ring, step.strict_add(1)), 2, tint);
            }
            if step.rem_euclid(3) == 0 {
                let major = step.rem_euclid(15) == 0;
                let extent = if major { 6 } else { 3 };
                self.stroke(
                    rim(hub, ring, step),
                    rim(hub, ring.strict_sub(extent), step),
                    if major { 3 } else { 1 },
                    tint,
                );
            }
        }
        for (step, mark) in [(-45, "-1"), (-15, "0"), (15, "1"), (45, "2")] {
            let pos = rim(hub, radius.strict_sub(14), step);
            self.small_type(shift(pos, (0, 4)), mark, if step < -15 { BLUE } else { INK });
        }
        self.small_type(shift(hub, (0, ring)), "bar", INK);
    }

    /// Centre the static gauge `mark` at local `baseline` in `colour`, in the native 8×13 font.
    fn small_type(
        &mut self,
        baseline: (i16, i16),
        mark: &str,
        colour: Rgb565,
    ) {
        let Ok(_cursor) = Text::with_alignment(
            mark,
            self.point(baseline),
            MonoTextStyle::new(&FONT_8X13_BOLD, colour),
            Alignment::Center,
        )
        .draw(self.target);
    }

    /// Animate the uneven grin and a floating miniature turbo at cycle `ms`.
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
        b'?' => [30, 3, 3, 6, 12, 0, 12],
        b'A' => [14, 27, 27, 31, 27, 27, 27],
        b'B' => [30, 27, 27, 30, 27, 27, 30],
        b'C' => [15, 24, 24, 24, 24, 24, 15],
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
        b'W' => [27, 27, 27, 21, 21, 31, 10],
        b'Z' => [31, 3, 6, 12, 24, 24, 31],
        _ => [0; 7],
    }
}

/// Return the decorative pressure needle in 1/120 turns for a cycle time `ms` in 0..2000.
///
/// Lift into vacuum, cross zero, spool, then settle after a short overshoot.
/// The last and first poses coincide. Interpolation products stay below 32,768.
fn sweep(ms: i16) -> i16 {
    /// Time in ms and angular stops. The scale endpoints are −45 and +45.
    const STOPS: [(i16, i16); 10] = [
        (0, 26),
        (100, 22),
        (300, -33),
        (450, -36),
        (600, -15),
        (750, -6),
        (1000, 42),
        (1100, 22),
        (1200, 29),
        (1350, 26),
    ];
    for &[(start, from), (end, to)] in STOPS.array_windows::<2>() {
        if ms < end {
            return from.strict_add(
                ms.strict_sub(start)
                    .strict_mul(to.strict_sub(from))
                    .strict_div(end.strict_sub(start)),
            );
        }
    }
    26
}

#[cfg(test)]
mod tests {
    //! Motion and glyph contracts for the two full-height compositions.
    use super::{letter, stride, sweep};

    /// Require visible ink for every literal used by the wordmark renderer.
    ///
    /// # Panics
    /// Panics if a letter falls through to the space glyph or exceeds five bits.
    #[test]
    fn headings_have_complete_glyphs() {
        for &code in b"AEZAKMISUTUTUGOTTAGOFASTHOWMUCHBOOSTBRO?OOGABOOGA" {
            let rows = letter(code);
            assert!(rows.iter().any(|&row| row != 0), "blank glyph {code}");
            assert!(rows.iter().all(|&row| row < 32), "oversize glyph {code}");
        }
        assert_eq!(letter(b' '), [0; 7], "word break");
    }

    /// Check every pressure sweep position, including the seam and the low and high stops.
    ///
    /// # Panics
    /// Panics on discontinuity, scale overflow, missing vacuum or an incorrect zero crossing.
    #[test]
    fn pressure_curve_stays_on_the_dial() {
        let mut previous = sweep(1999);
        let mut lowest = previous;
        let mut highest = previous;
        for ms in 0..2000 {
            let angle = sweep(ms);
            assert!((-45..=45).contains(&angle), "outside the 270 degree scale at {ms} ms");
            assert!(previous.abs_diff(angle) <= 1, "needle jump at {ms} ms");
            previous = angle;
            lowest = lowest.min(angle);
            highest = highest.max(angle);
        }
        assert!(lowest < -30 && highest > 30, "must visit vacuum and boost");
        assert_eq!(sweep(600), -15, "zero is one third of the way along the scale");
        assert_eq!(sweep(0), sweep(1999), "seam");
    }

    /// Both held times must give a flight pose. Require continuous ankles, a flat planted
    /// shoe at contact and a different silhouette for each half of a stride.
    ///
    /// # Panics
    /// Panics if the limbs jump, the cycle fails to wrap or the feet collapse at a hold.
    #[test]
    fn stride_keys_cover_the_whole_cycle() {
        for ms in 0_i16..2000 {
            let near = stride(ms);
            let opposite = stride(ms.strict_add(200));
            let next = stride(ms.strict_add(1));
            assert_eq!(near, stride(ms.strict_add(400)), "repeat at {ms} ms");
            assert_ne!(near.ankle, opposite.ankle, "merged ankles at {ms} ms");
            assert!(
                near.ankle.0.abs_diff(next.ankle.0) <= 2 && near.ankle.1.abs_diff(next.ankle.1) <= 1,
                "ankle jump at {ms} ms"
            );
        }
        for ms in [0_i16, 1200, 1999] {
            let reach = stride(ms);
            let kick = stride(ms.strict_add(200));
            assert!(reach.ankle.0 > 45 && kick.ankle.0 < -55, "short stride at {ms} ms");
            assert!(reach.ankle.1 < 65 && kick.ankle.1 < 42, "grounded at {ms} ms");
        }
        for ms in 50..=100 {
            let shoe = stride(ms);
            assert_eq!((shoe.ankle.1, shoe.pitch), (73, 0), "contact at {ms} ms");
        }
    }
}
