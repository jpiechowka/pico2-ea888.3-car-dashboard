#![feature(
    marked_unchecked_type_aliases,
    multiple_supertrait_upcastable,
    must_not_suspend,
    non_exhaustive_omitted_patterns_lint,
    strict_provenance_lints,
    supertrait_item_shadowing,
    unqualified_local_imports
)]
#![cfg_attr(doc, feature(rustdoc_missing_doc_code_examples))]
#![cfg_attr(doc, deny(rustdoc::missing_doc_code_examples))]
#![doc(test(attr(deny(warnings))))]
#![deny(clippy::print_stderr, clippy::print_stdout, unsafe_code, unused_crate_dependencies)]
//! Host/browser-worker conversion to validated, native-orientation RGB565 startup assets.
//!
//! Source limits precede decoding; output is at most 512 KiB. Decoders, RGBA canvas,
//! temporary frames and output have separate allocations, so no one limit describes
//! peak process memory. Conversion is synchronous; the browser owner enforces its
//! deadline by terminating the worker. No partial asset is returned on failure.
//! PNG/GIF color samples are treated as sRGB-like bytes without ICC/gamma conversion.
//! See the [PNG specification](https://www.w3.org/TR/png-3/) and
//! [GIF89a specification](https://www.w3.org/Graphics/GIF/spec-gif89a.txt).
//!
//! # Examples
//!
//! A single black GIF pixel becomes one validated native frame. Missing delay
//! metadata gives the frame a 100 ms lifetime.
//!
//! ```
//! use dashboard_config::startup_asset::Asset;
//! use dashboard_startup_tools::{Options, SourceKind, convert};
//!
//! let pixel =
//!     b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff,\0\0\0\0\x01\0\x01\0\0\x02\x02D\x01\0;";
//! let options = Options {
//!     kind: SourceKind::Gif,
//!     ..Options::default()
//! };
//! let timing = convert(pixel, &options).map(|output| {
//!     Asset::parse(&output.asset).map(|asset| (asset.frame_count(), asset.cycle_ms()))
//! });
//! assert_eq!(
//!     timing,
//!     Ok(Ok((1, 100))),
//!     "coalesced image with default GIF delay"
//! );
//! ```
mod encode;
mod gif_source;
mod png_source;
mod preflight;
use core::error::Error;
use core::fmt::{self, Debug, Formatter};

use dashboard_config::Geometry;
use serde::{Deserialize, Serialize};
/// Maximum compressed input bytes, checked before source parsing or decoder creation.
pub const MAX_SOURCE_BYTES: usize = 8 * 1024 * 1024;
/// Maximum pixels in a PNG or GIF logical canvas and each GIF frame rectangle.
pub const MAX_PIXELS: usize = 0x0010_0000;
/// Maximum nonzero source dimension, in pixels; the area limit also applies.
pub const MAX_SIDE: u32 = 4096;
/// Maximum GIF images or sprite cells, including frames outside the selected clip.
pub const MAX_SOURCE_FRAMES: usize = 300;
/// Maximum sum of GIF frame-rectangle areas; excludes repeated canvas/output work.
pub const MAX_DECODED_PIXELS: usize = 32_000_000;
/// Maximum full source timeline in milliseconds, before trimming to at most 10 seconds.
pub const MAX_SOURCE_MS: u32 = 60_000;
/// Recipe provenance identifier; changing conversion semantics requires deliberate versioning.
pub const CONVERTER: &str = "dashboard-startup-tools/2";
/// Explicit parser/animation choice; the converter does not infer format from a filename.
///
/// # Examples
///
/// A sprite sheet requires a grid even before the PNG is opened.
///
/// ```
/// use dashboard_startup_tools::{ConvertError, Options, SourceKind};
///
/// let recipe = Options {
///     kind: SourceKind::SpriteSheet,
///     ..Options::default()
/// };
/// assert_eq!(
///     recipe.validate(),
///     Err(ConvertError::Options),
///     "missing sprite grid"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SourceKind {
    /// One static PNG treated as a 1000 ms source; APNG is rejected.
    Png,
    /// GIF87a/89a images composited with validated palettes and disposal methods.
    Gif,
    /// Static PNG partitioned into an exact, row-major rectangular grid.
    SpriteSheet,
}
/// Integer nearest-neighbor mapping into the selected native display geometry.
///
/// # Examples
///
/// A square black source leaves white side bands when contained on a landscape
/// screen. Stretching the same pixel covers the whole screen.
///
/// ```
/// use dashboard_startup_tools::{Fit, Options, SourceKind, convert};
///
/// let pixel =
///     b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff,\0\0\0\0\x01\0\x01\0\0\x02\x02D\x01\0;";
/// let contain = Options {
///     kind: SourceKind::Gif,
///     fit: Fit::Contain,
///     matte_rgb: [255; 3],
///     ..Options::default()
/// };
/// let stretch = Options {
///     fit: Fit::Stretch,
///     ..contain
/// };
/// let padded = convert(pixel, &contain);
/// let filled = convert(pixel, &stretch);
/// assert!(
///     matches!((padded, filled), (Ok(bars), Ok(full)) if bars.asset != full.asset),
///     "only Contain retains the side bands"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Fit {
    /// Preserve aspect ratio, center the image and fill uncovered pixels with the matte.
    Contain,
    /// Preserve aspect ratio and center-crop the scaled image to fill the frame.
    Cover,
    /// Scale both axes independently; aspect ratio may change.
    Stretch,
}
/// GIF initial-canvas and Background-disposal policy; transparency is flattened later.
///
/// # Examples
///
/// This transparent pixel leaves a red logical background intact. Choosing
/// transparency exposes the black matte instead.
///
/// ```
/// use dashboard_startup_tools::{GifBackground, Options, SourceKind, convert};
///
/// let pixel = b"GIF89a\x01\0\x01\0\x80\0\0\xff\0\0\0\0\0!\xf9\x04\x01\0\0\0\0\
///               ,\0\0\0\0\x01\0\x01\0\0\x02\x02D\x01\0;";
/// let logical = Options {
///     kind: SourceKind::Gif,
///     gif_background: GifBackground::Logical,
///     ..Options::default()
/// };
/// let transparent = Options {
///     gif_background: GifBackground::Transparent,
///     ..logical
/// };
/// let red = convert(pixel, &logical);
/// let black = convert(pixel, &transparent);
/// assert!(
///     matches!((red, black), (Ok(canvas), Ok(matte)) if canvas.asset != matte.asset),
///     "background policy changes the sampled color"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum GifBackground {
    /// Use the global palette's background color; without a global palette use transparent.
    Logical,
    /// Use transparent pixels regardless of the logical background palette entry.
    Transparent,
}
/// Sprite grid recipe; validation also requires exact division of the decoded PNG dimensions.
///
/// # Examples
///
/// ```
/// use dashboard_startup_tools::{Options, Sheet, SourceKind};
///
/// let grid = Sheet {
///     columns: 4,
///     rows: 2,
///     frame_ms: 100,
/// };
/// let recipe = Options {
///     kind: SourceKind::SpriteSheet,
///     sheet: Some(grid),
///     ..Options::default()
/// };
/// assert_eq!(
///     recipe.validate(),
///     Ok(()),
///     "the eight 100 ms cells form a valid recipe"
/// );
/// ```
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sheet {
    /// Nonzero horizontal cell count; columns times rows must not exceed 300.
    pub columns: u16,
    /// Nonzero vertical cell count; cells are visited left-to-right, then top-to-bottom.
    pub rows: u16,
    /// Nonzero duration of each source cell in milliseconds, before output resampling.
    pub frame_ms: u16,
}
/// Serializable conversion recipe, not an admission token; call [`Options::validate`] or [`convert`].
///
/// # Examples
///
/// ```
/// use dashboard_startup_tools::Options;
///
/// let clip = Options {
///     trim_start_ms: 50_000,
///     trim_end_ms: 60_000,
///     ..Options::default()
/// };
/// assert_eq!(
///     clip.validate(),
///     Ok(()),
///     "the final ten seconds are selectable"
/// );
/// ```
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Options {
    /// Output dimensions/stride; both geometries contain exactly 76,800 pixels.
    pub geometry: Geometry,
    /// Selected source decoder and optional sprite interpretation.
    pub kind: SourceKind,
    /// Resize/crop policy applied before RGB565 quantization.
    pub fit: Fit,
    /// Opaque red/green/blue matte channels, 0..=255; also fills contain letterboxes.
    pub matte_rgb: [u8; 3],
    /// Requested 1..=20 Hz sampling; actual integer step is floor(1000 / rate) ms.
    pub sample_fps: u8,
    /// Inclusive source-time start in milliseconds; must precede the clamped source end.
    pub trim_start_ms: u32,
    /// Exclusive requested end in milliseconds, at most 60,000 and 10,000 after start.
    /// Conversion clamps this to source duration; clips below 34 ms are extended in output.
    pub trim_end_ms: u32,
    /// Required nonzero grid for `SpriteSheet`; PNG and GIF conversion reject `Some`.
    pub sheet: Option<Sheet>,
    /// GIF-only canvas/disposal background; ignored for PNG and sprite sources.
    pub gif_background: GifBackground,
}
impl Options {
    /// Return `Ok(())` for source-independent rate/trim bounds and required nonzero sprite grid.
    ///
    /// Does not inspect image dimensions, grid divisibility, source duration, output size,
    /// or reject an extraneous grid on PNG/GIF; [`convert`] performs those checks.
    ///
    /// # Errors
    ///
    /// Returns [`ConvertError::Options`] without modifying the recipe if a rate,
    /// trim interval or required grid dimension is out of bounds.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_startup_tools::{ConvertError, Options};
    ///
    /// let recipe = Options::default();
    /// assert_eq!(recipe.validate(), Ok(()), "the default rate is valid");
    /// let stopped = Options {
    ///     sample_fps: 0,
    ///     ..recipe
    /// };
    /// assert_eq!(
    ///     stopped.validate(),
    ///     Err(ConvertError::Options),
    ///     "a zero rate cannot advance"
    /// );
    /// ```
    #[inline]
    pub fn validate(&self) -> Result<(), ConvertError> {
        if !(1..=20).contains(&self.sample_fps)
            || self
                .trim_end_ms
                .checked_sub(self.trim_start_ms)
                .is_none_or(|duration| !(1..=10_000).contains(&duration))
            || self.trim_end_ms > MAX_SOURCE_MS
        {
            return Err(ConvertError::Options);
        }
        if self.kind == SourceKind::SpriteSheet
            && self
                .sheet
                .is_none_or(|sheet| sheet.columns == 0 || sheet.rows == 0 || sheet.frame_ms == 0)
        {
            return Err(ConvertError::Options);
        }
        Ok(())
    }
}
impl Default for Options {
    /// Return landscape static-PNG contain/black settings at 20 Hz, requested clip 0..10,000 ms,
    /// no grid and logical GIF background. A still PNG clamps to its 1000 ms source duration.
    ///
    /// [`default_options_and_error_messages`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-startup-tools/tests/conversion.rs) checks the initial recipe.
    #[inline]
    fn default() -> Self {
        Self {
            geometry: Geometry::Landscape,
            kind: SourceKind::Png,
            fit: Fit::Contain,
            matte_rgb: [0; 3],
            sample_fps: 20,
            trim_start_ms: 0,
            trim_end_ms: 10_000,
            sheet: None,
            gif_background: GifBackground::Logical,
        }
    }
}
/// Conversion admission/decoding failure; no variant carries a partially usable asset.
///
/// # Examples
///
/// ```
/// use dashboard_startup_tools::{ConvertError, Options, convert};
///
/// assert!(
///     matches!(
///         convert(b"not a PNG", &Options::default()),
///         Err(ConvertError::Malformed)
///     ),
///     "invalid signatures fail before decompression"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConvertError {
    /// Compressed source exceeds 8 MiB.
    SourceLimit,
    /// Zero/oversized dimension, pixel-count overflow or oversized decoded output buffer.
    Dimensions,
    /// Frame count or cumulative GIF rectangle area exceeded, or decoder frame-count mismatch.
    Frames,
    /// Empty/out-of-source clip, excessive source duration, or no emitted frames.
    Timeline,
    /// Invalid rate/trim/grid or a grid supplied for a nonsprite source.
    Options,
    /// Invalid structure, CRC, reserved bits, truncation or bytes after the terminator.
    Malformed,
    /// APNG, GIF user-input/reserved disposal, or an unsupported GIF extension.
    Unsupported,
    /// Decoder failure or decoded shape/channel/bit-depth mismatch; lower-level detail is discarded.
    Decode,
    /// Missing/malformed GIF palette or an out-of-range color/transparency/background index.
    Palette,
    /// Serialized frame table plus payloads would exceed the native asset budget.
    AssetLimit,
    /// Generated output failed the shared native asset validator.
    Asset,
}
impl fmt::Display for ConvertError {
    /// Write a stable category explanation to `f`; return its formatting error if the sink fails.
    /// Messages omit source bytes and distinguish admission failure from successful conversion.
    ///
    /// # Errors
    ///
    /// Propagates an output failure. A truncated signature gives the stable diagnosis tested in
    /// [`default_options_and_error_messages`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-startup-tools/tests/conversion.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut Formatter<'_>,
    ) -> fmt::Result {
        f.write_str(match *self {
            Self::SourceLimit => "Source exceeds 8 MiB",
            Self::Dimensions => "Image exceeds 4096 per side or 1048576 pixels",
            Self::Frames => "Source exceeds 300 frames or 32 million decoded pixels",
            Self::Timeline => "Select a nonempty clip up to 10 seconds from a source up to 60 seconds",
            Self::Options => "Invalid conversion options or incomplete sprite grid",
            Self::Malformed => "Malformed, truncated or trailing image data",
            Self::Unsupported => "Unsupported image control block or animated PNG",
            Self::Decode => "Image decoding failed",
            Self::Palette => "Invalid GIF palette or color index",
            Self::AssetLimit => "Converted animation exceeds 512 KiB; shorten the clip or reduce frame rate",
            Self::Asset => "Converted asset failed validation",
        })
    }
}
impl Error for ConvertError {}
/// Validated output and bounded source facts; original bytes and options are retained by callers.
///
/// # Examples
///
/// A short clip keeps the original duration while exposing the clamped end separately.
/// The single source image has an implicit 100 ms delay, twice the default sample interval.
///
/// ```
/// use dashboard_startup_tools::{Converted, Options, SourceKind, convert};
///
/// let pixel =
///     b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff,\0\0\0\0\x01\0\x01\0\0\x02\x02D\x01\0;";
/// let clip = Options {
///     kind: SourceKind::Gif,
///     trim_end_ms: 40,
///     ..Options::default()
/// };
/// assert!(
///     matches!(
///         convert(pixel, &clip),
///         Ok(Converted {
///             asset,
///             source_width: 1,
///             source_height: 1,
///             source_frames: 1,
///             source_duration_ms: 100,
///             zero_delay_frames: 0,
///             timing_changed: true,
///             trim_end_ms: 40,
///         }) if !asset.is_empty()
///     ),
///     "full source and selected interval in ms"
/// );
/// ```
pub struct Converted {
    /// Complete current-version startup asset, including checksums and native pixel stride.
    pub asset: Vec<u8>,
    /// Original PNG width or GIF logical-canvas width in pixels, not sprite-cell width.
    pub source_width: u32,
    /// Original PNG height or GIF logical-canvas height in pixels, not sprite-cell height.
    pub source_height: u32,
    /// Total source frames/cells before trimming or duplicate-output coalescing, 1..=300.
    pub source_frames: u16,
    /// Full source duration in milliseconds after zero/missing GIF delay normalization.
    pub source_duration_ms: u32,
    /// Explicit GIF zero-delay controls replaced with 100 ms; absent controls are not counted.
    pub zero_delay_frames: u16,
    /// Whether an animated source delay differs from the integer sampling step.
    /// Not a complete comparison of source/output timestamps or final frame count.
    pub timing_changed: bool,
    /// Requested end clamped to source duration, in absolute source milliseconds.
    /// The output's relative duration can include minimum-frame padding.
    pub trim_end_ms: u32,
}
impl Debug for Converted {
    /// Write source metadata and encoded byte count to `f`. Omit the artwork payload.
    ///
    /// A two-frame conversion stays under 256 diagnostic bytes in [`debug_summary_omits_artwork_bytes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-startup-tools/tests/conversion.rs).
    ///
    /// # Errors
    ///
    /// Return a write error if the sink cannot accept the complete conversion summary.
    #[inline]
    fn fmt(
        &self,
        f: &mut Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("Converted")
            .field("asset_bytes", &self.asset.len())
            .field("source_width", &self.source_width)
            .field("source_height", &self.source_height)
            .field("source_frames", &self.source_frames)
            .field("source_duration_ms", &self.source_duration_ms)
            .field("zero_delay_frames", &self.zero_delay_frames)
            .field("timing_changed", &self.timing_changed)
            .field("trim_end_ms", &self.trim_end_ms)
            .finish()
    }
}
/// Convert compressed `source` under `options`; return a validated asset plus source metadata.
///
/// Allocation failure follows the allocator's failure policy.
/// This synchronous function has no cancellation/deadline hook and performs
/// no file, device or editor mutation; worker/process ownership belongs to the caller.
///
/// # Errors
///
/// Rejects oversized input before parsing. Malformed or unsupported sources, invalid
/// options and conversion limits return [`ConvertError`] without a partial asset.
///
/// # Examples
///
/// ```
/// use dashboard_startup_tools::{ConvertError, Options, SourceKind, convert};
///
/// let pixel =
///     b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff,\0\0\0\0\x01\0\x01\0\0\x02\x02D\x01\0;";
/// let gif = Options {
///     kind: SourceKind::Gif,
///     ..Options::default()
/// };
/// let count = convert(pixel, &gif).map(|image| image.source_frames);
/// assert_eq!(count, Ok(1), "one image descriptor");
/// assert!(
///     matches!(
///         convert(pixel, &Options::default()),
///         Err(ConvertError::Malformed)
///     ),
///     "the PNG decoder rejects a GIF signature"
/// );
/// ```
#[inline]
pub fn convert(
    source: &[u8],
    options: &Options,
) -> Result<Converted, ConvertError> {
    if source.len() > MAX_SOURCE_BYTES {
        return Err(ConvertError::SourceLimit);
    }
    options.validate()?;
    match options.kind {
        SourceKind::Gif if options.sheet.is_some() => Err(ConvertError::Options),
        SourceKind::Gif => GifInfo::try_from(source)?.convert_gif(source, options),
        SourceKind::Png | SourceKind::SpriteSheet => Dimensions::try_from(source)?.convert_png(source, options),
    }
}

/// Source extent and the pixel count used for allocation or cumulative GIF admission.
struct Dimensions {
    /// Nonzero image width in pixels, at most `MAX_SIDE`.
    width: u32,
    /// Nonzero image height in pixels, at most `MAX_SIDE`.
    height: u32,
    /// Checked product of both sides, at most `MAX_PIXELS`.
    pixels: usize,
}

/// Properties of a complete GIF stream. Each delay corresponds to one image block.
struct GifInfo {
    /// Validated logical screen size and allocation area.
    canvas: Dimensions,
    /// Image delays in milliseconds. Missing and zero delays normalize to 100 ms.
    durations: Vec<u32>,
    /// Checked sum of normalized delays, at most 60,000 ms.
    total: u32,
    /// Explicit zero-delay controls, excluding absent controls.
    zero: u16,
}

/// Append-only converted animation builder; discard it after any `emit` error.
struct Output {
    /// Immutable native output shape/stride, captured from admitted options.
    geometry: Geometry,
    /// Relative exclusive end milliseconds, encoding tag (0 raw/1 RLE), owned payload per frame.
    frames: Vec<(u32, u8, Vec<u8>)>,
    /// Last emitted full RGB565 frame for adjacent identical-frame coalescing; initially empty.
    previous: Vec<u8>,
    /// Header, table and payload byte budget; may have advanced before an `emit` error.
    bytes: usize,
    /// Absolute source time in milliseconds of the next sample, monotonically advancing to end.
    next: u32,
    /// Exclusive absolute source end, clamped to source duration.
    end: u32,
    /// Absolute source clip start; serialized frame deadlines subtract this value.
    start: u32,
    /// Integer sample step floor(1000 / admitted fps), 50..=1000 ms.
    step: u32,
}
