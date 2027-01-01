//! Native procedural splash artwork and the legacy status layout. Each frame depends only on elapsed time.
mod art;

use core::fmt::Write as _;

use embedded_graphics::mono_font::MonoTextStyle;
use embedded_graphics::mono_font::ascii::{FONT_6X10, FONT_10X20};
use embedded_graphics::pixelcolor::Rgb565;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{PrimitiveStyle, Rectangle};
use embedded_graphics::text::{Alignment, Text};

use super::{Phase, StartupProfile, StartupStatus, StartupTheme};
use crate::display::St7789Renderer;
use crate::vehicle_status::VehicleStatus;

/// Dark blue-black RGB565 outline/background ink.
const INK: Rgb565 = Rgb565::new(1, 3, 5);
/// Warm off-white RGB565 status text.
const WHITE: Rgb565 = Rgb565::new(29, 60, 28);
/// Gold RGB565 highlights and decorative indicators.
const GOLD: Rgb565 = Rgb565::new(31, 43, 5);
/// Cyan RGB565 status accent and illustrated droplets.
const CYAN: Rgb565 = Rgb565::new(3, 53, 28);
#[derive(Clone, Copy)]
/// Caller-owned initialization facts displayed without initiating acquisition or I/O.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::startup::StartupFacts;
/// use dashboard_core::vehicle_status::VehicleStatus;
///
/// let facts = StartupFacts {
///     vehicle: VehicleStatus::Demo,
///     config_ok: true,
///     settings_loaded: false,
///     configured_sources: 8,
/// };
/// assert_eq!(facts.configured_sources, 8, "selected sources");
/// assert_eq!(facts.vehicle, VehicleStatus::Demo, "synthetic input");
/// ```
#[derive(Debug, PartialEq, Eq)]
pub struct StartupFacts {
    /// Already classified acquisition/adapter state; demo is explicitly labeled synthetic.
    pub vehicle: VehicleStatus,
    /// Configuration admission succeeded rather than requiring fallback.
    pub config_ok: bool,
    /// Persistent preferences were loaded instead of defaults.
    pub settings_loaded: bool,
    /// Configured source count; displayed as selection evidence, never ECU qualification.
    pub configured_sources: u8,
}

/// Exact identity of a fully drawn built-in frame. Keep one per exclusive
/// framebuffer, invalidating it on rotation, other writes or discarded work.
///
/// A match skips raster work only. It never advances completion or dwell.
///
/// # Examples
///
/// ```
/// use dashboard_config::Geometry;
/// use dashboard_core::startup::{Phase, StartupFacts, StartupFrame, StartupProfile};
/// use dashboard_core::vehicle_status::VehicleStatus;
/// let facts = StartupFacts {
///     vehicle: VehicleStatus::Demo,
///     config_ok: true,
///     settings_loaded: false,
///     configured_sources: 8,
/// };
/// let key = |ms| {
///     StartupFrame::key(
///         Geometry::Landscape,
///         Phase::Splash,
///         StartupProfile::DEFAULT,
///         ms,
///         true,
///         facts,
///     )
/// };
/// assert_eq!(key(0), key(1), "reduced motion is static");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StartupFrame {
    /// Logical pixel dimensions. Same-size mounting flips invalidate the owning lease separately.
    geometry: dashboard_config::Geometry,
    /// Every variable input to the selected built-in page.
    content: Artwork,
}

/// Only built-in raster content is reusable. Asset rows follow independent validation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Artwork {
    /// Status policy and all facts, including the live vehicle label.
    Status(
        /// Select brief or detailed status text.
        StartupStatus,
        /// Inputs for this exact status frame.
        StartupFacts,
    ),
    /// Procedural theme and bounded cycle offset in milliseconds.
    Splash(
        /// Built-in drawing routine.
        StartupTheme,
        /// Time in the 2000 ms loop.
        u16,
    ),
}

/// Return the cycle offset in 0..=1999 ms for phase-relative `elapsed` ms.
/// `reduced_motion` freezes artwork, otherwise `loop_animation` selects wrap versus hold.
fn artwork_time(
    elapsed: u64,
    loop_animation: bool,
    reduced_motion: bool,
) -> Option<u16> {
    let selected = if reduced_motion {
        1200
    } else if loop_animation {
        elapsed.rem_euclid(2000)
    } else {
        elapsed.min(1999)
    };
    u16::try_from(selected).ok()
}

impl StartupFrame {
    /// Return the identity for `phase` in `geometry` under `profile`, status `facts`,
    /// phase-relative `elapsed` ms and `reduced_motion`. No identity for custom or normal pages.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::Geometry;
    /// use dashboard_core::startup::{Phase, StartupFacts, StartupFrame, StartupProfile};
    /// use dashboard_core::vehicle_status::VehicleStatus;
    /// let facts = StartupFacts {
    ///     vehicle: VehicleStatus::Disabled,
    ///     config_ok: false,
    ///     settings_loaded: false,
    ///     configured_sources: 0,
    /// };
    /// assert!(
    ///     StartupFrame::key(
    ///         Geometry::Portrait,
    ///         Phase::Dashboard,
    ///         StartupProfile::DEFAULT,
    ///         0,
    ///         false,
    ///         facts
    ///     )
    ///     .is_none(),
    ///     "page ownership changed"
    /// );
    /// ```
    #[inline]
    #[must_use = "compare with the same unmodified framebuffer only"]
    pub fn key(
        geometry: dashboard_config::Geometry,
        phase: Phase,
        profile: StartupProfile,
        elapsed: u64,
        reduced_motion: bool,
        facts: StartupFacts,
    ) -> Option<Self> {
        let content = match phase {
            Phase::Status => Artwork::Status(profile.status, facts),
            Phase::Splash if profile.theme != StartupTheme::Custom => {
                Artwork::Splash(
                    profile.theme,
                    artwork_time(elapsed, profile.loop_animation, reduced_motion)?,
                )
            }
            Phase::Splash | Phase::Dashboard => return None,
        };
        Some(Self { geometry, content })
    }
}
/// Fills `target` with color `color` at landscape-reference (`x`, `y`) and size (`width`, `height`) pixels.
///
/// Portrait scales dimensions/coordinates by 3/4 and adds a 60-pixel vertical offset;
/// height has a one-pixel minimum there. Inputs are bounded scene literals; target clips edges.
///
/// The status divider at (36, 64) spans 248 by 2 landscape pixels.
/// See [`native_scene_fingerprints`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/boot_sequence/scene.rs).
fn rect(
    target: &mut St7789Renderer<'_>,
    x: i16,
    y: i16,
    width: u32,
    height: u32,
    color: Rgb565,
) {
    let Ok(()) = Rectangle::new(
        Point::new(px(target, x), py(target, y)),
        Size::new(
            if portrait(target) {
                width.strict_mul(3).strict_div(4)
            } else {
                width
            },
            if portrait(target) {
                (height.strict_mul(3).strict_div(4)).max(1)
            } else {
                height
            },
        ),
    )
    .into_styled(PrimitiveStyle::with_fill(color))
    .draw(target);
}
/// Centers `value` at reference baseline `y` in `color` on `target`; `big` selects
/// 10x20 rather than 6x10 glyphs.
///
/// Portrait maps the baseline and splits the exact
/// skip/recovery hint onto two fixed rows. Fonts are not geometrically scaled.
///
/// Portrait status places the two halves of the recovery hint at baselines 284 and 298.
/// See [`native_scene_fingerprints`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/boot_sequence/scene.rs).
fn text(
    target: &mut St7789Renderer<'_>,
    value: &str,
    y: i16,
    color: Rgb565,
    big: bool,
) {
    if portrait(target) && value == "TAP TO SKIP  /  HOLD Y TO RECOVER" {
        for (label, baseline) in [("TAP TO SKIP", 284_u16), ("HOLD Y TO RECOVER", 298)] {
            let Ok(_cursor) = Text::with_alignment(
                label,
                Point::new(120, i32::from(baseline)),
                MonoTextStyle::new(&FONT_6X10, color),
                Alignment::Center,
            )
            .draw(target);
        }
        return;
    }
    let font = if big { &FONT_10X20 } else { &FONT_6X10 };
    let Ok(_cursor) = Text::with_alignment(
        value,
        Point::new(i32::from(target.geometry().width()).strict_div(2), py(target, y)),
        MonoTextStyle::new(font, color),
        Alignment::Center,
    )
    .draw(target);
}
/// Clears and draws startup `phase` directly into `target` using `profile` and supplied
/// status `facts`.
///
/// `elapsed` is phase-relative milliseconds; splash loops every
/// 2000 ms or freezes at 1999 ms, while `reduced_motion` fixes its artwork at 1200 ms.
/// Dashboard only clears the buffer. Custom theme draws an unavailable label here;
/// callers use the asset decoder separately. Retired tags render AEZAKMI and keep their stored identity. No transfer,
/// waiting or acquisition occurs.
///
/// # Examples
///
/// A detailed status page includes the selected source count and demo label.
/// No display transfer is required to inspect the rendered RGB565 bytes.
///
/// ```rust
/// use dashboard_config::crc32;
/// use dashboard_core::display::{FrameBuffer, St7789Renderer};
/// use dashboard_core::startup::{Phase, StartupFacts, StartupProfile, StartupStatus, draw};
/// use dashboard_core::vehicle_status::VehicleStatus;
///
/// let mut frame = FrameBuffer::new();
/// let profile = StartupProfile {
///     status: StartupStatus::Detailed,
///     ..StartupProfile::DEFAULT
/// };
/// let facts = StartupFacts {
///     vehicle: VehicleStatus::Demo,
///     config_ok: true,
///     settings_loaded: false,
///     configured_sources: 255,
/// };
/// let checksum = {
///     draw(
///         &mut St7789Renderer::new(&mut frame),
///         Phase::Status,
///         profile,
///         0,
///         false,
///         facts,
///     );
///     crc32(frame.as_slice())
/// };
/// assert_eq!(checksum, 0x9BF5_F86A, "detailed landscape status");
/// ```
#[inline]
pub fn draw(
    target: &mut St7789Renderer<'_>,
    phase: Phase,
    profile: StartupProfile,
    elapsed: u64,
    reduced_motion: bool,
    facts: StartupFacts,
) {
    target.clear_buffer(if phase == Phase::Splash { Rgb565::WHITE } else { INK });
    if phase == Phase::Status {
        text(target, "SYSTEM CHECK", 46, GOLD, true);
        rect(target, 36, 64, 248, 2, GOLD);
        text(
            target,
            if facts.config_ok {
                "CONFIGURATION LOADED"
            } else {
                "CONFIGURATION FALLBACK"
            },
            93,
            WHITE,
            false,
        );
        text(
            target,
            if facts.vehicle == VehicleStatus::Demo {
                "OBD: DEMO / SYNTHETIC"
            } else {
                facts.vehicle.label()
            },
            124,
            CYAN,
            true,
        );
        if profile.status == StartupStatus::Detailed {
            text(
                target,
                if facts.settings_loaded {
                    "SAVED PREFERENCES LOADED"
                } else {
                    "DEFAULT PREFERENCES"
                },
                154,
                WHITE,
                false,
            );
            let mut label = heapless::String::<32>::new();
            let sources = if write!(label, "{} SOURCES CONFIGURED", facts.configured_sources).is_ok() {
                label.as_str()
            } else {
                "SOURCE COUNT UNAVAILABLE"
            };
            text(target, sources, 177, WHITE, false);
            text(target, "SOURCE SELECTION IS NOT ECU PROOF", 199, CYAN, false);
        }
        text(target, "TAP TO SKIP  /  HOLD Y TO RECOVER", 225, WHITE, false);
        return;
    }
    if phase != Phase::Splash {
        return;
    }
    let Some(time_ms) = artwork_time(elapsed, profile.loop_animation, reduced_motion) else {
        return;
    };
    if profile.theme == StartupTheme::Custom {
        text(target, "CUSTOM ARTWORK UNAVAILABLE", 120, INK, false);
    } else {
        art::paint(target, profile.theme, time_ms.cast_signed());
    }
    text(target, "TAP TO SKIP  /  HOLD Y TO RECOVER", 231, INK, false);
}

/// Returns whether `target` uses the 240x320 logical portrait framebuffer geometry.
///
/// The 240 by 320 status view selects a two-line hint, unlike the landscape view.
/// See [`native_scene_fingerprints`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/boot_sequence/scene.rs).
fn portrait(target: &St7789Renderer<'_>) -> bool { target.geometry() == dashboard_config::Geometry::Portrait }
/// Returns bounded reference coordinate `x` mapped into `target`: portrait uses integer `3*x/4`.
///
/// The status divider starts at reference x = 36, or column 27 in portrait.
/// See [`native_scene_fingerprints`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/boot_sequence/scene.rs).
fn px(
    target: &St7789Renderer<'_>,
    x: i16,
) -> i32 {
    if portrait(target) {
        i32::from(x).strict_mul(3).strict_div(4)
    } else {
        i32::from(x)
    }
}
/// Returns bounded reference coordinate `y` mapped into `target`: portrait uses integer `3*y/4 + 60`.
///
/// The status divider starts at reference y = 64, or row 108 in portrait.
/// See [`native_scene_fingerprints`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/boot_sequence/scene.rs).
fn py(
    target: &St7789Renderer<'_>,
    y: i16,
) -> i32 {
    if portrait(target) {
        i32::from(y).strict_mul(3).strict_div(4).strict_add(60)
    } else {
        i32::from(y)
    }
}

#[cfg(test)]
mod tests {
    //! Reviewed splash artwork and unchanged status and custom fallback fingerprints in both geometries.
    use dashboard_config::{Geometry, crc32};

    use super::{
        Phase,
        St7789Renderer,
        StartupFacts,
        StartupFrame,
        StartupProfile,
        StartupStatus,
        StartupTheme,
        VehicleStatus,
        draw,
    };
    use crate::display::FrameBuffer;

    /// Exercise status facts, geometry, animation timing, held frames and disabled reuse.
    ///
    /// # Panics
    /// Fails if distinct status, geometry, theme or phase inputs share an identity.
    #[test]
    fn static_frame_identity_covers_status_and_cycle_boundaries() {
        let facts = StartupFacts {
            vehicle: VehicleStatus::Demo,
            config_ok: true,
            settings_loaded: false,
            configured_sources: 8,
        };
        let profile = StartupProfile::DEFAULT;
        for geometry in Geometry::ALL {
            let status = |input| StartupFrame::key(geometry, Phase::Status, profile, 0, false, input);
            assert!(status(facts).is_some(), "static status has a key");
            for other in [
                StartupFacts {
                    vehicle: VehicleStatus::Retrying,
                    ..facts
                },
                StartupFacts {
                    settings_loaded: true,
                    ..facts
                },
                StartupFacts {
                    config_ok: false,
                    ..facts
                },
                StartupFacts {
                    configured_sources: 0,
                    ..facts
                },
            ] {
                assert_ne!(status(facts), status(other), "status inputs differ");
            }
            let detailed = StartupProfile {
                status: StartupStatus::Detailed,
                ..profile
            };
            assert_ne!(
                status(facts),
                StartupFrame::key(geometry, Phase::Status, detailed, 0, false, facts),
                "detail level differs"
            );
            for theme in StartupTheme::ALL {
                let splash = |at, looping, reduced| {
                    StartupFrame::key(
                        geometry,
                        Phase::Splash,
                        StartupProfile {
                            theme,
                            loop_animation: looping,
                            ..profile
                        },
                        at,
                        reduced,
                        facts,
                    )
                };
                assert_ne!(status(facts), splash(0, true, false), "phase boundary");
                assert_eq!(splash(0, true, false), splash(2000, true, false), "loop wraps exactly");
                assert_eq!(
                    splash(1200, true, false),
                    splash(u64::MAX, false, true),
                    "reduced motion is static"
                );
                assert_eq!(
                    splash(1999, false, false),
                    splash(u64::MAX, false, false),
                    "held final frame"
                );
                assert_ne!(
                    splash(1998, false, false),
                    splash(1999, false, false),
                    "different animation times"
                );
                for other in StartupTheme::ALL {
                    let alt = StartupProfile {
                        theme: other,
                        ..profile
                    };
                    assert_eq!(
                        splash(0, true, false) == StartupFrame::key(geometry, Phase::Splash, alt, 0, false, facts),
                        other == theme,
                        "theme identity"
                    );
                }
            }
            let custom = StartupProfile {
                theme: StartupTheme::Custom,
                ..profile
            };
            assert!(
                StartupFrame::key(geometry, Phase::Splash, custom, 0, true, facts).is_none(),
                "custom rows always decode"
            );
            assert!(
                StartupFrame::key(geometry, Phase::Dashboard, profile, 0, false, facts).is_none(),
                "normal pages are excluded"
            );
        }
        let keys = Geometry::ALL.map(|geometry| StartupFrame::key(geometry, Phase::Status, profile, 0, false, facts));
        assert_ne!(keys.first(), keys.last(), "geometry identity");
    }

    /// Check all procedural themes, status and the unavailable custom fallback at animation boundaries.
    ///
    /// # Panics
    ///
    /// Panics if row order, motion, glyphs or shape rounding change any sampled frame.
    #[test]
    fn native_scene_fingerprints() {
        let mut frame = FrameBuffer::new();
        let facts = StartupFacts {
            vehicle: VehicleStatus::Demo,
            config_ok: true,
            settings_loaded: false,
            configured_sources: 255,
        };
        let actual = Geometry::ALL.map(|geometry| {
            let profile = StartupProfile {
                status: StartupStatus::Detailed,
                ..StartupProfile::DEFAULT
            };
            draw(
                &mut St7789Renderer::with_geometry(&mut frame, geometry),
                Phase::Status,
                profile,
                0,
                false,
                facts,
            );
            let status = crc32(frame.as_slice());
            let splash = StartupTheme::ALL.map(|theme| {
                let mut fingerprint = 0_u32;
                for elapsed in [0_u64, 54, 55, 85, 349, 350, 1200, 1999, u64::MAX] {
                    draw(
                        &mut St7789Renderer::with_geometry(&mut frame, geometry),
                        Phase::Splash,
                        StartupProfile { theme, ..profile },
                        elapsed,
                        false,
                        facts,
                    );
                    fingerprint = fingerprint.rotate_left(5) ^ crc32(frame.as_slice());
                }
                fingerprint
            });
            draw(
                &mut St7789Renderer::with_geometry(&mut frame, geometry),
                Phase::Splash,
                StartupProfile {
                    theme: StartupTheme::Custom,
                    ..profile
                },
                0,
                false,
                facts,
            );
            (status, splash, crc32(frame.as_slice()))
        });
        assert_eq!(
            actual,
            [
                (
                    0x9BF5_F86A,
                    [0x8383_614A, 0x4C37_70F1, 0xEF36_92A8, 0x9EFB_7D7C, 0x62C5_5808],
                    0xE111_EBD1
                ),
                (
                    0x86AC_43C4,
                    [0xE64D_2338, 0x5A05_9B9C, 0x9458_2A51, 0x5241_5A10, 0x9190_F5A4],
                    0xFFAE_9A5C
                )
            ],
            "rendered frame checksums"
        );
    }
}
