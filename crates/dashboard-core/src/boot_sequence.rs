//! Startup presentation, independent of acquisition and transfer ownership.
//!
//! # Examples
//!
//! ```
//! use dashboard_core::startup::{Exit, Phase, Startup, StartupProfile};
//! let profile = StartupProfile::DEFAULT;
//! let mut startup = Startup::new(profile, 0);
//! startup.advance(profile, 1100, false, true);
//! assert_eq!(
//!     startup.phase(),
//!     Phase::Splash,
//!     "fallback after status timeout"
//! );
//! startup.advance(profile, 1101, true, true);
//! assert_eq!(startup.exit(), Some(Exit::Fault), "fault interrupts splash");
//! ```

/// Procedural artwork and startup status facts, rendered directly into the owned framebuffer.
mod scene;
/// Completion identities, dwell deadlines and startup input suppression.
mod state;
pub use dashboard_config::startup::*;
use dashboard_config::startup_asset::{Asset, AssetError};
use dashboard_config::{Config, Geometry, Orientation};

pub use self::scene::{StartupFacts, StartupFrame, draw};
pub use self::state::{Exit, Phase, Startup};
use crate::display::FrameBuffer;
use crate::pages::Page;

/// Decode directly into the existing caller-owned framebuffer; no scratch image.
///
/// Selects a frame from `asset` at `elapsed` milliseconds using `looping`; `reduced`
/// holds its reduced-motion frame. Returns decode success/error while mutating
/// `frame` in the asset's geometry; an error can leave earlier rows replaced.
///
/// # Errors
///
/// Propagates row decoding errors, including a premature end (`Pixels`).
/// Safe callers cannot construct such a frame with the current format.
/// [`Asset::parse`] checks every frame checksum, raw length and encoded row
/// before lending immutable bytes. This function always uses the asset's own
/// dimensions, so each output row has the admitted width and the framebuffer
/// holds exactly the admitted row count. The error return preserves the
/// decoder's checks. For an independently selected geometry, see [`draw_custom_in`].
///
/// # Examples
///
/// ```
/// use dashboard_config::startup_asset::{Asset, AssetError};
/// use dashboard_core::display::FrameBuffer;
/// use dashboard_core::startup::draw_custom;
/// let bytes = include_bytes!(concat!(
///     env!("CARGO_MANIFEST_DIR"),
///     "/../dashboard-config/tests/fixtures/red-landscape-v1.easa"
/// ));
/// let mut frame = FrameBuffer::new();
/// let result =
///     Asset::parse(bytes).and_then(|asset| draw_custom(asset, 0, true, false, &mut frame));
/// assert_eq!(result, Ok(()), "decode all rows");
/// assert_eq!(frame.first(), Some(&0xF8), "red high byte");
/// // The parser rejects empty artwork before the renderer can touch the frame.
/// let rejected =
///     Asset::parse(&[]).and_then(|asset| draw_custom(asset, 0, true, false, &mut frame));
/// assert_eq!(
///     rejected,
///     Err(AssetError::Limit),
///     "reject empty source at admission"
/// );
/// assert_eq!(frame.first(), Some(&0xF8), "previous artwork retained");
/// ```
#[inline]
pub fn draw_custom(
    asset: Asset<'_>,
    elapsed: u64,
    looping: bool,
    reduced: bool,
    frame: &mut FrameBuffer,
) -> Result<(), AssetError> {
    draw_custom_in(asset, elapsed, looping, reduced, asset.geometry(), frame)
}

/// Reject equal-byte-count artwork of the wrong logical shape before decoding.
///
/// Requires `asset` geometry to equal `geometry`; mismatch returns Pixels before
/// touching `frame`. Otherwise decodes the frame selected by `elapsed` milliseconds,
/// `looping` and `reduced` directly into `frame`. Returns success or a decoder error;
/// row failures may leave a partially replaced framebuffer which must not be published as complete.
///
/// # Errors
///
/// Returns `Pixels` for mismatched dimensions or a missing row. Propagates row decoding errors.
///
/// # Examples
///
/// ```
/// use dashboard_config::Geometry;
/// use dashboard_config::startup_asset::{Asset, AssetError};
/// use dashboard_core::display::FrameBuffer;
/// use dashboard_core::startup::draw_custom_in;
/// let bytes = include_bytes!(concat!(
///     env!("CARGO_MANIFEST_DIR"),
///     "/../dashboard-config/tests/fixtures/red-landscape-v1.easa"
/// ));
/// let mut frame = FrameBuffer::new();
/// let result = Asset::parse(bytes)
///     .and_then(|asset| draw_custom_in(asset, 0, true, false, Geometry::Portrait, &mut frame));
/// assert_eq!(result, Err(AssetError::Pixels), "reject wrong stride");
/// assert_eq!(frame.first(), Some(&0), "frame unchanged");
/// ```
#[inline]
pub fn draw_custom_in(
    asset: Asset<'_>,
    elapsed: u64,
    looping: bool,
    reduced: bool,
    geometry: Geometry,
    frame: &mut FrameBuffer,
) -> Result<(), AssetError> {
    if asset.geometry() != geometry {
        return Err(AssetError::Pixels);
    }
    let mut rows = asset.frame_at(elapsed, looping, reduced).rows();
    for row in frame.chunks_exact_mut(usize::from(geometry.width()).strict_mul(2)) {
        if !rows.next(row)? {
            return Err(AssetError::Pixels);
        }
    }
    Ok(())
}

/// Resolve exactly once for the screen whose pixels will be submitted.
///
/// Returns orientation from `config` and `profile` for startup `phase`, normal
/// `page` and stable `view_id`. Missing Dashboard views and Debug/Logs inherit
/// the device default; Status and Splash use their respective profile overrides.
///
/// # Examples
///
/// ```
/// use dashboard_config::{Orientation, default_config};
/// use dashboard_core::pages::Page;
/// use dashboard_core::startup::{Phase, StartupProfile, screen_orientation};
/// let config = default_config();
/// let profile = StartupProfile {
///     splash_orientation: Some(Orientation::Portrait),
///     ..StartupProfile::DEFAULT
/// };
/// assert_eq!(
///     screen_orientation(&config, profile, Phase::Splash, Page::Dashboard, 0),
///     Orientation::Portrait,
///     "splash override"
/// );
/// assert_eq!(
///     screen_orientation(&config, profile, Phase::Dashboard, Page::Debug, 0),
///     config.orientation,
///     "Debug inherits mounting"
/// );
/// ```
#[inline]
#[must_use = "Use this mounting for both rendering and submission"]
pub fn screen_orientation(
    config: &Config,
    profile: StartupProfile,
    phase: Phase,
    page: Page,
    view_id: u8,
) -> Orientation {
    match phase {
        Phase::Status => profile.effective_status_orientation(config.orientation),
        Phase::Splash => profile.effective_splash_orientation(config.orientation),
        Phase::Dashboard => {
            match page {
                Page::Dashboard => config.view_orientation(view_id).unwrap_or(config.orientation),
                Page::Debug | Page::Logs => config.orientation,
            }
        }
    }
}
