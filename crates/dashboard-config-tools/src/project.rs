//! Bounded complete Studio projects. Container integrity is not a signature.
//!
//! # Examples
//!
//! ```
//! use dashboard_config_tools::project::{ExportMode, Project, ProjectError};
//! let bytes = include_bytes!(concat!(
//!     env!("CARGO_MANIFEST_DIR"),
//!     "/tests/fixtures/v1-landscape.eavp"
//! ));
//! let migrated = Project::decode(bytes)?;
//! let current = migrated.encode(ExportMode::Complete)?;
//! assert_ne!(
//!     current.as_slice(),
//!     bytes,
//!     "migration changes the wire schema"
//! );
//! assert_eq!(
//!     Project::decode(&current)?.encode(ExportMode::Complete)?,
//!     current,
//!     "current encoding is stable"
//! );
//! # Ok::<(),ProjectError>(())
//! ```
use alloc::sync::Arc;

use dashboard_config::startup::{StartupProfile, StartupTheme};
use dashboard_config::startup_asset::{Asset, MAX_ASSET_BYTES, OwnedAsset};
use dashboard_config::{Geometry, ValidatedConfig};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2_const_stable::Sha256;

pub use self::rejection::*;

/// Complete container size ceiling, including original artwork and descriptors, bytes.
pub const MAX_PROJECT_BYTES: usize = 9 * 1024 * 1024;
/// Container ceiling when no original bytes are embedded, bytes.
pub const MAX_REDUCED_BYTES: usize = 576 * 1024;
/// Maximum original PNG/GIF/sheet source bytes; zero-length originals are invalid.
pub const MAX_ORIGINAL_BYTES: usize = 8 * 1024 * 1024;
/// Maximum canonical JSON recipe bytes within the container.
pub const MAX_RECIPE_BYTES: usize = 4096;
/// Current converter identity, paired with version-2 converted assets.
pub const CONVERTER: &str = "dashboard-startup-tools/2";
/// Frozen version-1 converter identity, admitted only with landscape geometry.
const LEGACY_CONVERTER: &str = "dashboard-startup-tools/1";
/// Emitted project container version; decoding also admits version 1.
pub const PROJECT_VERSION: u16 = 2;
/// Current recipe shape, which explicitly records target geometry.
pub const RECIPE_VERSION: u16 = 2;
mod rejection {
    //! Failure codes shared across nested file and artwork validation.
    /// Rejection category; APIs construct replacements without mutating an existing project.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config_tools::project::{Project, ProjectError};
    /// assert!(
    ///     matches!(Project::decode(&[]), Err(ProjectError::Length)),
    ///     "truncated header"
    /// );
    /// ```
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum ProjectError {
        /// Container/section sizes, offset arithmetic or trailing bytes violate limits.
        Length,
        /// Container magic or version is unsupported.
        Version,
        /// Descriptor order, reserved fields, section presence or offsets are invalid.
        Structure,
        /// CRC or SHA-256 disagrees with its referenced bytes; not an authenticity verdict.
        Integrity,
        /// Dashboard encoding, validation, migration or canonical form is invalid.
        Dashboard,
        /// Startup profile is invalid or Custom/artwork presence disagrees.
        Profile,
        /// Converted startup asset fails bounded format validation.
        Asset,
        /// Recipe shape, canonical JSON, conversion parameters or asset version mismatch.
        Recipe,
        /// Original identity/length/signature or reference disagrees with its recipe.
        Source,
        /// Complete export needs original bytes that currently exist only in external backing.
        SourceUnavailable,
        /// Converted artwork does not match the effective Splash geometry.
        Orientation,
    }
}
/// Explicit project export policy; source omission is never an implicit size fallback.
///
/// # Examples
///
/// ```
/// use dashboard_config_tools::project::{Project,ProjectError};
/// # let data=include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"),"/tests/fixtures/v2-schema6-artwork.eavp"));
/// let project=Project::decode(data)?;
/// use dashboard_config_tools::project::ExportMode;
/// assert!(project.encode(ExportMode::ConvertedOnly)?.len()<project.encode(ExportMode::Complete)?.len(),"source omitted");
/// # Ok::<(), ProjectError>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportMode {
    /// Include resident originals; external references must first be materialized.
    Complete,
    /// Omit originals deliberately, retaining converted pixels and their recipe.
    ConvertedOnly,
}
/// Original artwork encoding recorded by the conversion recipe.
///
/// # Examples
///
/// ```
/// use dashboard_config_tools::project::{Project,ProjectError};
/// # let data=include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"),"/tests/fixtures/v2-schema6-artwork.eavp"));
/// let project=Project::decode(data)?;
/// let art = project.artwork().ok_or(ProjectError::Asset)?;
/// use dashboard_config_tools::project::SourceKind;
/// assert_eq!(art.recipe().source_kind,SourceKind::Png,"recorded source");
/// # Ok::<(), ProjectError>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    /// Single PNG image.
    Png,
    /// GIF animation; conversion handles its disposal/background rules.
    Gif,
    /// PNG grid interpreted as ordered equal-size frames using [`Sheet`].
    SpriteSheet,
}
/// Spatial mapping from source pixels into the selected startup geometry.
///
/// # Examples
///
/// ```
/// use dashboard_config_tools::project::{Project,ProjectError};
/// # let data=include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"),"/tests/fixtures/v2-schema6-artwork.eavp"));
/// let project=Project::decode(data)?;
/// let art = project.artwork().ok_or(ProjectError::Asset)?;
/// use dashboard_config_tools::project::Fit;
/// assert_eq!(art.recipe().fit,Fit::Contain,"preserve the full image");
/// # Ok::<(), ProjectError>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fit {
    /// Preserve aspect ratio and letterbox with the matte color.
    Contain,
    /// Preserve aspect ratio and crop to cover the target frame.
    Cover,
    /// Scale axes independently to fill the target frame.
    Stretch,
}
/// GIF compositing background policy retained for reproducible reconversion.
///
/// # Examples
///
/// ```
/// use dashboard_config_tools::project::{Project,ProjectError};
/// # let data=include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"),"/tests/fixtures/v2-schema6-artwork.eavp"));
/// let project=Project::decode(data)?;
/// let art = project.artwork().ok_or(ProjectError::Asset)?;
/// use dashboard_config_tools::project::GifBackground;
/// assert_eq!(art.recipe().gif_background,GifBackground::Logical,"stored compositing policy");
/// # Ok::<(), ProjectError>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GifBackground {
    /// Use the GIF logical-screen background policy.
    Logical,
    /// Treat cleared background as transparent before compositing on the matte.
    Transparent,
}
/// Sprite-grid parameters; recipe validation bounds count and total duration.
///
/// # Examples
///
/// ```
/// use dashboard_config_tools::project::{Project,ProjectError};
/// # let data=include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"),"/tests/fixtures/v2-schema6-artwork.eavp"));
/// let project=Project::decode(data)?;
/// let art = project.artwork().ok_or(ProjectError::Asset)?;
/// use dashboard_config_tools::project::{Sheet, SourceKind, Artwork};
/// let mut recipe=art.recipe().clone();
/// recipe.source_kind=SourceKind::SpriteSheet;
/// recipe.sheet=Some(Sheet { columns:2,rows:1,frame_ms:0 });
/// assert!(matches!(Artwork::new(art.converted_arc(),recipe,art.original().cloned()),Err(ProjectError::Recipe)),"zero frame duration");
/// # Ok::<(), ProjectError>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sheet {
    /// Positive column count; columns times rows must not exceed 300.
    pub columns: u16,
    /// Positive row count; frames are interpreted by the converter in grid order.
    pub rows: u16,
    /// Uniform source-frame duration, 1–60000 ms; total duration must be at most 60000 ms.
    pub frame_ms: u16,
}
/// Canonical conversion provenance and parameters, validated when admitting [`Artwork`].
///
/// Hashes bind recorded bytes; they do not prove those pixels were produced from the
/// source by the claimed converter. Byte-identical compact JSON is required on import.
///
/// # Examples
///
/// ```
/// use dashboard_config_tools::project::{Project,ProjectError};
/// # let data=include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"),"/tests/fixtures/v2-schema6-artwork.eavp"));
/// let project=Project::decode(data)?;
/// let art = project.artwork().ok_or(ProjectError::Asset)?;
/// assert_eq!(art.recipe().sample_fps,20,"recorded sampling rate");
/// # Ok::<(), ProjectError>(())
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    /// Current recipe schema, [`RECIPE_VERSION`].
    pub version: u16,
    /// Admitted producer identity; legacy producer remains unchanged after migration.
    pub converter: String,
    /// Display label, at most 128 UTF-8 bytes; controls and path separators are rejected.
    pub label: String,
    /// Declared original encoding; embedded originals must match its file signature.
    pub source_kind: SourceKind,
    /// SHA-256 of the original source, even when its bytes are omitted.
    pub source_sha256: [u8; 32],
    /// Original length in bytes, 1 through [`MAX_ORIGINAL_BYTES`].
    pub source_length: u32,
    /// Original is owned/resolvable in memory; encoding rewrites this to actual embedded presence.
    pub original_included: bool,
    /// SHA-256 of the complete converted asset container.
    pub asset_sha256: [u8; 32],
    /// Spatial fitting rule used by the converter.
    pub fit: Fit,
    /// Matte color as 8-bit red, green, blue channels.
    pub matte_rgb: [u8; 3],
    /// Requested conversion sampling frequency, 1–20 frames per second.
    pub sample_fps: u8,
    /// Inclusive selected timeline start in ms; must precede `trim_end_ms`.
    pub trim_start_ms: u32,
    /// Exclusive selected end in ms, at most 60000; selected duration at most 10000 ms.
    pub trim_end_ms: u32,
    /// Required only for sprite sheets; PNG/GIF require `None`.
    pub sheet: Option<Sheet>,
    /// GIF background/disposal compositing choice retained even for non-GIF sources.
    pub gif_background: GifBackground,
    /// Converted pixel geometry; must match the effective startup Splash orientation.
    pub geometry: Geometry,
}
/// Frozen v1 JSON shape. Canonical bytes are checked before migration.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacyRecipeV1 {
    /// Frozen schema value 1.
    version: u16,
    /// Frozen version-1 producer identity.
    converter: String,
    /// Original display label, validated after migration.
    label: String,
    /// Original source encoding.
    source_kind: SourceKind,
    /// Original source SHA-256.
    source_sha256: [u8; 32],
    /// Original source byte length.
    source_length: u32,
    /// Whether the legacy container embeds original source bytes.
    original_included: bool,
    /// Converted version-1 asset SHA-256.
    asset_sha256: [u8; 32],
    /// Original spatial fitting choice.
    fit: Fit,
    /// Original matte RGB channels.
    matte_rgb: [u8; 3],
    /// Requested sampling rate in frames per second.
    sample_fps: u8,
    /// Selected source start in ms.
    trim_start_ms: u32,
    /// Selected source end in ms.
    trim_end_ms: u32,
    /// Optional sprite grid retained unchanged through migration.
    sheet: Option<Sheet>,
    /// Original GIF background policy.
    gif_background: GifBackground,
}
impl LegacyRecipeV1 {
    /// Return the geometry-aware recipe with implicit legacy landscape made explicit.
    /// Reject unknown v1 producer/version; no pixels are reconverted or relabeled as v2.
    ///
    /// # Errors
    ///
    /// Reject an unrecognized original version or producer.
    fn upgrade(self) -> Result<Recipe, ProjectError> {
        if self.version != 1 || self.converter != LEGACY_CONVERTER {
            return Err(ProjectError::Recipe);
        }
        Ok(Recipe {
            version: RECIPE_VERSION,
            // Pixels were not reconverted; retain their actual producer.
            converter: self.converter,
            label: self.label,
            source_kind: self.source_kind,
            source_sha256: self.source_sha256,
            source_length: self.source_length,
            original_included: self.original_included,
            asset_sha256: self.asset_sha256,
            fit: self.fit,
            matte_rgb: self.matte_rgb,
            sample_fps: self.sample_fps,
            trim_start_ms: self.trim_start_ms,
            trim_end_ms: self.trim_end_ms,
            sheet: self.sheet,
            gif_background: self.gif_background,
            geometry: Geometry::Landscape,
        })
    }
}
/// Immutable backing identity. The browser tracks the registered `Arc` allocation.
/// Copying this digest and length does not create a pin or retain source bytes.
///
/// # Examples
///
/// ```
/// use dashboard_config_tools::project::{OriginalReference, ProjectError};
/// let reference = OriginalReference::new([0xAB; 32], 12)?;
/// assert_eq!(reference.len(), 12, "original bytes");
/// # Ok::<(), ProjectError>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OriginalReference {
    /// Original byte identity; lookup key is its lowercase hex encoding.
    sha256: [u8; 32],
    /// Nonzero original byte length, bounded at construction.
    length: usize,
}
impl OriginalReference {
    /// Return a bounded reference for `sha256` and byte `length`; reject zero/oversized length.
    /// Hash possession does not prove backing bytes exist; the caller owns that guarantee.
    ///
    /// # Errors
    ///
    /// Reject zero or a length above the original-source byte limit.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config_tools::project::{OriginalReference, ProjectError};
    /// let reference = OriginalReference::new([0xAB; 32], 12)?;
    /// assert_eq!(reference.sha256(), [0xAB; 32], "preserve digest");
    /// assert!(OriginalReference::new([0; 32], 0).is_err(), "empty source");
    /// # Ok::<(), ProjectError>(())
    /// ```
    #[inline]
    pub const fn new(
        sha256: [u8; 32],
        length: usize,
    ) -> Result<Self, ProjectError> {
        if length == 0 || length > MAX_ORIGINAL_BYTES {
            return Err(ProjectError::Source);
        }
        Ok(Self { sha256, length })
    }

    /// Return the recorded 32-byte source digest without reading external backing.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config_tools::project::{OriginalReference, ProjectError};
    /// let reference = OriginalReference::new([0xAB; 32], 12)?;
    /// assert_eq!(reference.sha256(), [0xAB; 32], "source digest");
    /// # Ok::<(), ProjectError>(())
    /// ```
    #[inline]
    #[must_use = "verify the digest before restoring backed artwork"]
    pub const fn sha256(&self) -> [u8; 32] { self.sha256 }

    /// Return the admitted nonzero source length in bytes.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config_tools::project::{OriginalReference, ProjectError};
    /// let reference = OriginalReference::new([0xAB; 32], 12)?;
    /// assert_eq!(reference.len(), 12, "byte length");
    /// # Ok::<(), ProjectError>(())
    /// ```
    #[inline]
    #[must_use = "bound the original source read"]
    pub const fn len(&self) -> usize { self.length }

    /// Return false; construction excludes empty original sources.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config_tools::project::{OriginalReference, ProjectError};
    /// let reference = OriginalReference::new([0xAB; 32], 12)?;
    /// assert!(!reference.is_empty(), "length is positive");
    /// # Ok::<(), ProjectError>(())
    /// ```
    #[inline]
    #[must_use = "original references always identify a nonempty source"]
    pub const fn is_empty(&self) -> bool { false }

    /// Return the 64-character lowercase content key used to locate immutable backing.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config_tools::project::{OriginalReference, ProjectError};
    /// let reference = OriginalReference::new([0xAB; 32], 12)?;
    /// assert_eq!(reference.key(), "ab".repeat(32), "lowercase backing key");
    /// # Ok::<(), ProjectError>(())
    /// ```
    #[inline]
    #[must_use = "use the content key for backing lookups"]
    pub fn key(&self) -> String { crate::hex_bytes(&self.sha256) }
}
/// Admitted converted pixels and recipe with resident or externally pinned originals.
///
/// Clones share large immutable byte buffers; they do not repeat pixel validation.
///
/// # Examples
///
/// ```
/// use dashboard_config_tools::project::{Project,ProjectError};
/// # let data=include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"),"/tests/fixtures/v2-schema6-artwork.eavp"));
/// let project=Project::decode(data)?;
/// let art = project.artwork().ok_or(ProjectError::Asset)?;
/// assert!(art.has_original(),"complete project");
/// # Ok::<(), ProjectError>(())
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Artwork {
    /// Bounded validated asset; owns shared encoded pixels and parsed metadata.
    converted: OwnedAsset,
    /// Digest of the admitted canonical recipe JSON, including original availability.
    identity: [u8; 32],
    /// Admitted conversion parameters and source/asset identities.
    recipe: Recipe,
    /// Resident original bytes, if materialized; mutually exclusive with `reference`.
    original: Option<Arc<[u8]>>,
    /// Immutable external-backing identity/pin; complete export requires materialization.
    reference: Option<Arc<OriginalReference>>,
}
/// Admitted complete project snapshot; cloning shares dashboard/artwork bytes.
///
/// # Examples
///
/// ```
/// use dashboard_config_tools::project::{Project,ProjectError};
/// # let data=include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"),"/tests/fixtures/v2-schema6-artwork.eavp"));
/// let project=Project::decode(data)?;
/// assert!(project.dashboard_bytes().starts_with(b"EAV1"),"canonical dashboard");
/// # Ok::<(), ProjectError>(())
/// ```
#[derive(Clone, Debug)]
pub struct Project {
    /// Canonical current-schema dashboard binary, not original imported legacy bytes.
    dashboard: Arc<[u8]>,
    /// Validated startup controls and effective orientation override.
    profile: StartupProfile,
    /// Present exactly when the startup profile selects Custom artwork.
    artwork: Option<Arc<Artwork>>,
    /// Effective splash pixel shape used to admit replacement artwork.
    splash_geometry: Geometry,
}

/// Return raw SHA-256 bytes for `bytes`; integrity identity is not an authentication signature.
///
/// # Examples
///
/// ```
/// use dashboard_config_tools::project::digest;
/// assert!(
///     digest(b"abc").starts_with(&[0xBA, 0x78, 0x16, 0xBF]),
///     "SHA-256 vector"
/// );
/// ```
#[inline]
#[must_use = "compare the digest with the recorded identity"]
pub const fn digest(bytes: &[u8]) -> [u8; 32] { Sha256::new().update(bytes).finalize() }
/// Reflected CRC-32 lookup table using polynomial `0xEDB8_8320`.
const CRC_TABLE: [u32; 256] = {
    let mut table = [0; 256];
    let mut entries = table.as_mut_slice();
    let mut index = 0_u32;
    while let Some((head, tail)) = entries.split_first_mut() {
        let mut word = index;
        let mut bit = 0_u32;
        while bit < u8::BITS {
            word = if word & 1 != 0 {
                (word >> 1_u32) ^ 0xEDB8_8320
            } else {
                word >> 1_u32
            };
            bit = bit.saturating_add(1);
        }
        *head = word;
        entries = tail;
        index = index.saturating_add(1);
    }
    table
};

/// Return reflected CRC-32 of `bytes`, with all-one initialization and final inversion.
///
/// # Errors
///
/// An incomplete table would reject the container as an integrity failure.
/// One entry per possible low byte is required by the table type.
fn crc(bytes: &[u8]) -> Result<u32, ProjectError> {
    let mut value = u32::MAX;
    for byte in bytes {
        let [low, ..] = value.to_le_bytes();
        let entry = CRC_TABLE.get(usize::from(low ^ byte)).ok_or(ProjectError::Integrity)?;
        value = (value >> 8_u32) ^ entry;
    }
    Ok(!value)
}
impl Recipe {
    /// Return a SHA-256 digest of this recipe's exact compact JSON representation.
    ///
    /// # Errors
    ///
    /// Reject serialization failure before admitting an immutable artwork snapshot.
    fn identity(&self) -> Result<[u8; 32], ProjectError> {
        Ok(digest(
            &serde_json::to_vec(self).map_err(|_encoding| ProjectError::Recipe)?,
        ))
    }

    /// Return success only for bounded current/legacy producer, label, timing and sheet fields.
    /// Does not validate source/asset bytes or hashes; [`Artwork::new`] completes admission.
    ///
    /// # Errors
    ///
    /// Reject invalid producer, label, size, timing or sheet metadata.
    fn validate(&self) -> Result<(), ProjectError> {
        if self.version != RECIPE_VERSION
            || !(self.converter == CONVERTER
                || (self.converter == LEGACY_CONVERTER && self.geometry == Geometry::Landscape))
            || self.label.len() > 128
            || self
                .label
                .chars()
                .any(|character| character.is_control() || matches!(character, '/' | '\\'))
            || self.source_length == 0
            || !usize::try_from(self.source_length).is_ok_and(|size| size <= MAX_ORIGINAL_BYTES)
            || !(1..=20).contains(&self.sample_fps)
            || self.trim_end_ms <= self.trim_start_ms
            || self.trim_end_ms > 60000
            || self.trim_end_ms.saturating_sub(self.trim_start_ms) > 10000
        {
            return Err(ProjectError::Recipe);
        }
        match (self.sheet, self.source_kind) {
            (Some(sheet), SourceKind::SpriteSheet)
                if sheet.columns > 0
                    && sheet.rows > 0
                    && u32::from(sheet.columns).saturating_mul(u32::from(sheet.rows)) <= 300
                    && (1..=60000).contains(&sheet.frame_ms)
                    && u32::from(sheet.columns)
                        .saturating_mul(u32::from(sheet.rows))
                        .saturating_mul(u32::from(sheet.frame_ms))
                        <= 60000 => {}
            (None, SourceKind::Png | SourceKind::Gif) => (),
            _ => return Err(ProjectError::Recipe),
        }
        Ok(())
    }
}
impl Artwork {
    /// Admit `converted`, `recipe` and optional resident `original`; return immutable artwork.
    ///
    /// Check bounded asset decoding, geometry/version, asset digest, original presence,
    /// length/digest and PNG/GIF signature. Full original decoding/reconversion is not
    /// performed here. Any mismatch returns its category without a partial object.
    ///
    /// # Errors
    ///
    /// Reject invalid artwork, mismatched source or geometry and recipe serialization failure.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config_tools::project::{Project,ProjectError};
    /// # let data=include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"),"/tests/fixtures/v2-schema6-artwork.eavp"));
    /// let project=Project::decode(data)?;
    /// let art = project.artwork().ok_or(ProjectError::Asset)?;
    /// use dashboard_config_tools::project::Artwork;
    /// let copy=Artwork::new(art.converted_arc(),art.recipe().clone(),art.original().cloned())?;
    /// assert_eq!(copy.converted(),art.converted(),"same encoded pixels");
    /// assert!(Artwork::new(art.converted_arc(),art.recipe().clone(),None).is_err(),"missing original");
    /// # Ok::<(), ProjectError>(())
    /// ```
    #[inline]
    pub fn new(
        converted: Arc<[u8]>,
        recipe: Recipe,
        original: Option<Arc<[u8]>>,
    ) -> Result<Self, ProjectError> {
        recipe.validate()?;
        let admitted = OwnedAsset::new(converted).map_err(|_format| ProjectError::Asset)?;
        let asset = admitted.as_asset();
        if asset.geometry() != recipe.geometry
            || u16le(admitted.bytes(), 8)? != if recipe.converter == LEGACY_CONVERTER { 1 } else { 2 }
        {
            return Err(ProjectError::Recipe);
        }
        if digest(admitted.bytes()) != recipe.asset_sha256 {
            return Err(ProjectError::Integrity);
        }
        if recipe.original_included != original.is_some() {
            return Err(ProjectError::Source);
        }
        if let Some(source) = original.as_ref() {
            if source.is_empty()
                || source.len() > MAX_ORIGINAL_BYTES
                || u32::try_from(source.len()) != Ok(recipe.source_length)
                || digest(source) != recipe.source_sha256
            {
                return Err(ProjectError::Source);
            }
            let valid = match recipe.source_kind {
                SourceKind::Png | SourceKind::SpriteSheet => source.starts_with(b"\x89PNG\r\n\x1a\n"),
                SourceKind::Gif => source.starts_with(b"GIF87a") || source.starts_with(b"GIF89a"),
            };
            if !valid {
                return Err(ProjectError::Source);
            }
        }
        Ok(Self {
            converted: admitted,
            identity: recipe.identity()?,
            recipe,
            original,
            reference: None,
        })
    }

    /// Return a clone using `reference` instead of resident original bytes.
    ///
    /// This stages a candidate. Publish the replacement only after committing
    /// the exact original bytes to immutable backing. Only digest and length
    /// are checked here. A mismatch returns `Source`.
    /// Converted pixels stay shared and complete export waits for materialization.
    ///
    /// # Errors
    ///
    /// Reject a different source identity or recipe serialization failure.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config_tools::project::{Project,ProjectError};
    /// # let data=include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"),"/tests/fixtures/v2-schema6-artwork.eavp"));
    /// let project=Project::decode(data)?;
    /// let art = project.artwork().ok_or(ProjectError::Asset)?;
    /// let original=art.original().ok_or(ProjectError::Source)?;
    /// use dashboard_config_tools::project::OriginalReference;
    /// use std::sync::Arc;
    /// let reference=OriginalReference::new(art.recipe().source_sha256,original.len())?;
    /// let backed=art.externalized(Arc::new(reference))?;
    /// assert!(backed.original().is_none(),"external owner");
    /// assert!(art.externalized(Arc::new(OriginalReference::new([0;32],1)?)).is_err(),"wrong identity");
    /// # Ok::<(), ProjectError>(())
    /// ```
    #[inline]
    pub fn externalized(
        &self,
        reference: Arc<OriginalReference>,
    ) -> Result<Self, ProjectError> {
        if reference.sha256() != self.recipe.source_sha256
            || u32::try_from(reference.len()) != Ok(self.recipe.source_length)
        {
            return Err(ProjectError::Source);
        }
        let mut recipe = self.recipe.clone();
        recipe.original_included = true;
        Ok(Self {
            converted: self.converted.clone(),
            identity: recipe.identity()?,
            recipe,
            original: None,
            reference: Some(reference),
        })
    }

    /// Return artwork with resident `source`, rechecking its signature, size and digest.
    /// Errors preserve this instance; success drops external-reference ownership in the new one.
    ///
    /// # Errors
    ///
    /// Reject the same mismatches as [`Self::new`], including source signature and digest.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config_tools::project::{Project,ProjectError};
    /// # let data=include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"),"/tests/fixtures/v2-schema6-artwork.eavp"));
    /// let project=Project::decode(data)?;
    /// let art = project.artwork().ok_or(ProjectError::Asset)?;
    /// let original=art.original().ok_or(ProjectError::Source)?;
    /// use dashboard_config_tools::project::OriginalReference;
    /// use std::sync::Arc;
    /// let reference=OriginalReference::new(art.recipe().source_sha256,original.len())?;
    /// let backed=art.externalized(Arc::new(reference))?;
    /// assert_eq!(backed.materialized(Arc::clone(original))?.original(),Some(original),"resident again");
    /// assert!(backed.materialized(Arc::from([])).is_err(),"wrong length");
    /// # Ok::<(), ProjectError>(())
    /// ```
    #[inline]
    pub fn materialized(
        &self,
        source: Arc<[u8]>,
    ) -> Result<Self, ProjectError> {
        let mut recipe = self.recipe.clone();
        recipe.original_included = true;
        Self::new(self.converted_arc(), recipe, Some(source))
    }

    /// Return the external backing pin, or `None` for resident/omitted originals.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config_tools::project::{Project,ProjectError};
    /// # let data=include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"),"/tests/fixtures/v2-schema6-artwork.eavp"));
    /// let project=Project::decode(data)?;
    /// let art = project.artwork().ok_or(ProjectError::Asset)?;
    /// let original=art.original().ok_or(ProjectError::Source)?;
    /// use dashboard_config_tools::project::OriginalReference;
    /// use std::sync::Arc;
    /// let reference=OriginalReference::new(art.recipe().source_sha256,original.len())?;
    /// let backed=art.externalized(Arc::new(reference))?;
    /// assert!(backed.original_reference().is_some(),"retain a pin");
    /// # Ok::<(), ProjectError>(())
    /// ```
    #[inline]
    #[must_use = "keep this pin live while the source is required"]
    pub const fn original_reference(&self) -> Option<&Arc<OriginalReference>> { self.reference.as_ref() }

    /// Return whether an original is resident or externally referenced; not a backing-read check.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config_tools::project::{Project,ProjectError};
    /// # let data=include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"),"/tests/fixtures/v2-schema6-artwork.eavp"));
    /// let project=Project::decode(data)?;
    /// let art = project.artwork().ok_or(ProjectError::Asset)?;
    /// assert!(art.has_original(),"embedded PNG");
    /// # Ok::<(), ProjectError>(())
    /// ```
    #[inline]
    #[must_use = "check availability before requesting export"]
    pub const fn has_original(&self) -> bool { self.original.is_some() || self.reference.is_some() }

    /// Return SHA-256 of canonical recipe JSON, including parameters and original-presence state.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config_tools::project::{Project,ProjectError};
    /// # let data=include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"),"/tests/fixtures/v2-schema6-artwork.eavp"));
    /// let project=Project::decode(data)?;
    /// let art = project.artwork().ok_or(ProjectError::Asset)?;
    /// use dashboard_config_tools::project::digest;
    /// let bytes=serde_json::to_vec(art.recipe()).map_err(|_encoding|ProjectError::Recipe)?;
    /// assert_eq!(art.identity(),digest(&bytes),"canonical recipe identity");
    /// # Ok::<(), ProjectError>(())
    /// ```
    #[inline]
    #[must_use = "compare the canonical conversion identity"]
    pub const fn identity(&self) -> [u8; 32] { self.identity }

    /// Return admitted encoded asset bytes without reparsing or retaining original backing.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config_tools::project::{Project,ProjectError};
    /// # let data=include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"),"/tests/fixtures/v2-schema6-artwork.eavp"));
    /// let project=Project::decode(data)?;
    /// let art = project.artwork().ok_or(ProjectError::Asset)?;
    /// assert!(art.converted().starts_with(b"EASSET\0\0"),"asset header");
    /// # Ok::<(), ProjectError>(())
    /// ```
    #[inline]
    #[must_use = "use the admitted pixels"]
    pub fn converted(&self) -> &[u8] { self.converted.bytes() }

    /// Return shared firmware pixels without retaining an original-source pin.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config_tools::project::{Project,ProjectError};
    /// # let data=include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"),"/tests/fixtures/v2-schema6-artwork.eavp"));
    /// let project=Project::decode(data)?;
    /// let art = project.artwork().ok_or(ProjectError::Asset)?;
    /// use std::sync::Arc;
    /// assert!(Arc::ptr_eq(&art.converted_arc(),&art.converted_arc()),"shared pixels");
    /// # Ok::<(), ProjectError>(())
    /// ```
    #[inline]
    #[must_use = "retain this handle for shared pixel access"]
    pub fn converted_arc(&self) -> Arc<[u8]> { self.converted.bytes_arc() }

    /// Return the borrowed admitted view without parsing or cloning its pixels.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config_tools::project::{Project,ProjectError};
    /// # let data=include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"),"/tests/fixtures/v2-schema6-artwork.eavp"));
    /// let project=Project::decode(data)?;
    /// let art = project.artwork().ok_or(ProjectError::Asset)?;
    /// assert_eq!(art.asset().geometry(),art.geometry(),"admitted shape");
    /// # Ok::<(), ProjectError>(())
    /// ```
    #[inline]
    #[must_use = "inspect the admitted asset"]
    pub fn asset(&self) -> Asset<'_> { self.converted.as_asset() }

    /// Return shared validated pixels without retaining original-source pins.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config_tools::project::{Project,ProjectError};
    /// # let data=include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"),"/tests/fixtures/v2-schema6-artwork.eavp"));
    /// let project=Project::decode(data)?;
    /// let art = project.artwork().ok_or(ProjectError::Asset)?;
    /// assert_eq!(art.owned_asset().bytes(),art.converted(),"same pixels");
    /// # Ok::<(), ProjectError>(())
    /// ```
    #[inline]
    #[must_use = "keep the returned shared pixel owner"]
    pub fn owned_asset(&self) -> OwnedAsset { self.converted.clone() }

    /// Return the admitted immutable conversion recipe.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config_tools::project::{Project,ProjectError};
    /// # let data=include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"),"/tests/fixtures/v2-schema6-artwork.eavp"));
    /// let project=Project::decode(data)?;
    /// let art = project.artwork().ok_or(ProjectError::Asset)?;
    /// assert_eq!(art.recipe().label,"Example","retained original label");
    /// # Ok::<(), ProjectError>(())
    /// ```
    #[inline]
    #[must_use = "inspect conversion provenance"]
    pub const fn recipe(&self) -> &Recipe { &self.recipe }

    /// Return the asset/recipe's common pixel geometry.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config_tools::project::{Project,ProjectError};
    /// # let data=include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"),"/tests/fixtures/v2-schema6-artwork.eavp"));
    /// let project=Project::decode(data)?;
    /// let art = project.artwork().ok_or(ProjectError::Asset)?;
    /// assert_eq!(art.geometry(),dashboard_config::Geometry::Landscape,"landscape pixels");
    /// # Ok::<(), ProjectError>(())
    /// ```
    #[inline]
    #[must_use = "check splash compatibility"]
    pub const fn geometry(&self) -> Geometry { self.recipe.geometry }

    /// Return resident originals only; externally referenced originals return `None`.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config_tools::project::{Project,ProjectError};
    /// # let data=include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"),"/tests/fixtures/v2-schema6-artwork.eavp"));
    /// let project=Project::decode(data)?;
    /// let art = project.artwork().ok_or(ProjectError::Asset)?;
    /// assert!(art.original().is_some_and(|source|source.starts_with(b"\x89PNG")),"source PNG");
    /// # Ok::<(), ProjectError>(())
    /// ```
    #[inline]
    #[must_use = "read resident source bytes when available"]
    pub const fn original(&self) -> Option<&Arc<[u8]>> { self.original.as_ref() }
}
/// Container header length, bytes; includes CRC over its first 28 bytes.
const HEADER: usize = 32;
/// Section descriptor length, bytes; includes CRC-32 and SHA-256.
const DESCRIPTOR: usize = 48;
/// Fixed header plus five section descriptors, bytes.
const PREFIX: usize = HEADER + 5 * DESCRIPTOR;
impl Project {
    /// Return a project from validated `config`, startup `profile` and optional `artwork`.
    /// Reject profile/artwork/geometry disagreement or dashboard encoding failure;
    /// serialize the dashboard once and share immutable artwork without reconversion.
    ///
    /// # Errors
    ///
    /// Reject invalid startup geometry, missing or surplus artwork, or a failed dashboard encoding.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config_tools::project::{Project,ProjectError};
    /// # let data=include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"),"/tests/fixtures/v2-schema6-artwork.eavp"));
    /// let project=Project::decode(data)?;
    /// let art = project.artwork().ok_or(ProjectError::Asset)?;
    /// let config=dashboard_config::decode(project.dashboard_bytes()).map_err(|_format|ProjectError::Dashboard)?;
    /// let restored=Project::new(&config,project.profile(),Some(std::sync::Arc::clone(art)))?;
    /// assert_eq!(restored.profile(),project.profile(),"retain startup");
    /// assert!(Project::new(&config,project.profile(),None).is_err(),"custom requires artwork");
    /// # Ok::<(), ProjectError>(())
    /// ```
    #[inline]
    pub fn new(
        config: &ValidatedConfig,
        profile: StartupProfile,
        artwork: Option<Arc<Artwork>>,
    ) -> Result<Self, ProjectError> {
        let splash_geometry = check_project(config, profile, artwork.as_deref())?;
        let dashboard = crate::compile(config)
            .map_err(|_configuration| ProjectError::Dashboard)?
            .into();
        Ok(Self {
            dashboard,
            profile,
            artwork,
            splash_geometry,
        })
    }

    /// Return a replacement snapshot sharing `artwork` and the existing dashboard.
    /// Require Custom theme and matching splash geometry; errors retain the original snapshot.
    ///
    /// # Errors
    ///
    /// Reject a non-Custom theme or a different effective splash shape.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config_tools::project::{Project,ProjectError};
    /// # let data=include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"),"/tests/fixtures/v2-schema6-artwork.eavp"));
    /// let project=Project::decode(data)?;
    /// let art = project.artwork().ok_or(ProjectError::Asset)?;
    /// use std::sync::Arc;
    /// let replacement=project.with_artwork(Arc::clone(art))?;
    /// assert_eq!(replacement.dashboard_bytes(),project.dashboard_bytes(),"dashboard retained");
    /// # Ok::<(), ProjectError>(())
    /// ```
    #[inline]
    pub fn with_artwork(
        &self,
        artwork: Arc<Artwork>,
    ) -> Result<Self, ProjectError> {
        if self.profile.theme != StartupTheme::Custom {
            return Err(ProjectError::Profile);
        }
        if artwork.geometry() != self.splash_geometry {
            return Err(ProjectError::Orientation);
        }
        Ok(Self {
            dashboard: Arc::clone(&self.dashboard),
            profile: self.profile,
            artwork: Some(artwork),
            splash_geometry: self.splash_geometry,
        })
    }

    /// Return the admitted startup profile by value.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config_tools::project::{Project,ProjectError};
    /// # let data=include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"),"/tests/fixtures/v2-schema6-artwork.eavp"));
    /// let project=Project::decode(data)?;
    /// assert_eq!(project.profile().duration_ms,7134,"startup duration in ms");
    /// # Ok::<(), ProjectError>(())
    /// ```
    #[inline]
    #[must_use = "apply the admitted startup policy"]
    pub const fn profile(&self) -> StartupProfile { self.profile }

    /// Return shared artwork, or `None` for procedural startup themes.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config_tools::project::{Project,ProjectError};
    /// # let data=include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"),"/tests/fixtures/v2-schema6-artwork.eavp"));
    /// let project=Project::decode(data)?;
    /// assert!(project.artwork().is_some(),"custom splash");
    /// # Ok::<(), ProjectError>(())
    /// ```
    #[inline]
    #[must_use = "inspect the optional custom artwork"]
    pub const fn artwork(&self) -> Option<&Arc<Artwork>> { self.artwork.as_ref() }

    /// Consume this project and return its existing artwork handle.
    ///
    /// Procedural themes return `None`. Read the profile and dashboard before
    /// consuming the project. Original and converted images remain shared.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::sync::Arc;
    ///
    /// use dashboard_config_tools::project::{Project, ProjectError};
    /// # let data = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/v2-schema6-artwork.eavp"));
    /// let project = Project::decode(data)?;
    /// let observed = project.artwork().cloned();
    /// let retained = project.into_artwork();
    /// assert!(
    ///     matches!((observed, retained), (Some(before), Some(after)) if Arc::ptr_eq(&before, &after)),
    ///     "custom artwork keeps its allocation"
    /// );
    /// # Ok::<(), ProjectError>(())
    /// ```
    #[inline]
    #[must_use = "retain the admitted artwork for the editor"]
    pub fn into_artwork(self) -> Option<Arc<Artwork>> { self.artwork }

    /// Return canonical dashboard binary bytes without decoding or copying.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config_tools::project::{Project,ProjectError};
    /// # let data=include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"),"/tests/fixtures/v2-schema6-artwork.eavp"));
    /// let project=Project::decode(data)?;
    /// assert!(project.dashboard_bytes().starts_with(b"EAV1"),"dashboard header");
    /// # Ok::<(), ProjectError>(())
    /// ```
    #[inline]
    #[must_use = "decode these current-schema bytes"]
    pub fn dashboard_bytes(&self) -> &[u8] { &self.dashboard }

    /// Encode using explicit `mode`; return a bounded version-2 project container.
    ///
    /// Complete export refuses external-only originals with `SourceUnavailable`;
    /// `ConvertedOnly` deliberately removes them and updates recipe presence. Sections
    /// are contiguous with length/CRC/SHA metadata. No existing snapshot is modified,
    /// and oversized content is rejected rather than dropping settings or artwork.
    ///
    /// # Errors
    ///
    /// Reject unavailable originals, failed recipe or profile encoding, and oversized output.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config_tools::project::{Project,ProjectError};
    /// # let data=include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"),"/tests/fixtures/v2-schema6-artwork.eavp"));
    /// let project=Project::decode(data)?;
    /// let art = project.artwork().ok_or(ProjectError::Asset)?;
    /// let original=art.original().ok_or(ProjectError::Source)?;
    /// use dashboard_config_tools::project::OriginalReference;
    /// use std::sync::Arc;
    /// let reference=OriginalReference::new(art.recipe().source_sha256,original.len())?;
    /// let backed=art.externalized(Arc::new(reference))?;
    /// use dashboard_config_tools::project::ExportMode;
    /// let pinned=project.with_artwork(Arc::new(backed))?;
    /// assert_eq!(pinned.encode(ExportMode::Complete),Err(ProjectError::SourceUnavailable),"source not resident");
    /// assert!(pinned.encode(ExportMode::ConvertedOnly)?.starts_with(b"EAVPROJ\0"),"portable export");
    /// # Ok::<(), ProjectError>(())
    /// ```
    #[inline]
    pub fn encode(
        &self,
        mode: ExportMode,
    ) -> Result<Vec<u8>, ProjectError> {
        let profile = self.profile.encode().ok_or(ProjectError::Profile)?;
        let mut recipe_bytes = Vec::new();
        let (converted, original) = if let Some(art) = self.artwork.as_ref() {
            if mode == ExportMode::Complete && art.reference.is_some() {
                return Err(ProjectError::SourceUnavailable);
            }
            let source = if mode == ExportMode::Complete {
                art.original.as_deref().unwrap_or(&[])
            } else {
                &[]
            };
            let mut recipe = art.recipe.clone();
            recipe.original_included = !source.is_empty();
            recipe_bytes = serde_json::to_vec(&recipe).map_err(|_encoding| ProjectError::Recipe)?;
            if recipe_bytes.len() > MAX_RECIPE_BYTES {
                return Err(ProjectError::Recipe);
            }
            (art.converted(), source)
        } else {
            ([].as_slice(), [].as_slice())
        };
        let sections = [
            self.dashboard.as_ref(),
            &profile,
            converted,
            recipe_bytes.as_slice(),
            original,
        ];
        let size = sections
            .iter()
            .try_fold(PREFIX, |total, part| total.checked_add(part.len()))
            .ok_or(ProjectError::Length)?;
        if size > MAX_PROJECT_BYTES || (original.is_empty() && size > MAX_REDUCED_BYTES) {
            return Err(ProjectError::Length);
        }
        let mut out = Vec::with_capacity(size);
        out.extend_from_slice(b"EAVPROJ\0");
        out.extend_from_slice(&PROJECT_VERSION.to_le_bytes());
        out.extend_from_slice(&5_u16.to_le_bytes());
        out.extend_from_slice(&wire_size(size)?);
        out.extend_from_slice(&wire_size(HEADER)?);
        out.extend_from_slice(&[0; 8]);
        let header_crc = crc(&out)?;
        out.extend_from_slice(&header_crc.to_le_bytes());
        let mut cursor = PREFIX;
        for (tag, part) in (1_u16..=5).zip(sections) {
            out.extend_from_slice(&tag.to_le_bytes());
            out.extend_from_slice(&[0; 2]);
            if part.is_empty() {
                out.extend_from_slice(&[0; 44]);
            } else {
                out.extend_from_slice(&wire_size(cursor)?);
                out.extend_from_slice(&wire_size(part.len())?);
                out.extend_from_slice(&crc(part)?.to_le_bytes());
                out.extend_from_slice(&digest(part));
                cursor = cursor.checked_add(part.len()).ok_or(ProjectError::Length)?;
            }
        }
        for part in sections {
            out.extend_from_slice(part);
        }
        Ok(out)
    }

    /// Decode bounded `bytes`; return an admitted project or a precise rejection category.
    ///
    /// Validate header/reserved fields, five ordered contiguous descriptors, per-section
    /// lengths and hashes, canonical recipe JSON, dashboard/profile versions and splash
    /// geometry before publication. Version 1 migrates its v4 dashboard and v1 startup profile;
    /// version 2 accepts v5/v6/current dashboards. Trailing bytes and implicit omissions fail.
    ///
    /// # Errors
    ///
    /// Reject malformed, corrupt, noncanonical or inconsistent sections before publishing a project.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config_tools::project::{Project,ProjectError};
    /// # let data=include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"),"/tests/fixtures/v2-schema6-artwork.eavp"));
    /// let project=Project::decode(data)?;
    /// assert!(project.artwork().is_some(),"admitted artwork");
    /// assert!(Project::decode(&[]).is_err(),"truncated header");
    /// # Ok::<(), ProjectError>(())
    /// ```
    #[inline]
    pub fn decode(bytes: &[u8]) -> Result<Self, ProjectError> {
        if bytes.len() < PREFIX || bytes.len() > MAX_PROJECT_BYTES {
            return Err(ProjectError::Length);
        }
        let version = u16le(bytes, 8)?;
        if !bytes.starts_with(b"EAVPROJ\0") || !matches!(version, 1 | PROJECT_VERSION) {
            return Err(ProjectError::Version);
        }
        if u16le(bytes, 10)? != 5
            || address(bytes, 12)? != bytes.len()
            || address(bytes, 16)? != HEADER
            || field::<8>(bytes, 20)? != [0; 8]
        {
            return Err(ProjectError::Structure);
        }
        if crc(&field::<28>(bytes, 0)?)? != u32le(bytes, 28)? {
            return Err(ProjectError::Integrity);
        }
        let [binary, startup, converted, recipe_bytes, original] = sections(bytes)?;
        let dashboard = dashboard_config::decode(binary).map_err(|_configuration| ProjectError::Dashboard)?;
        let canonical = crate::compile(&dashboard).map_err(|_configuration| ProjectError::Dashboard)?;
        // The old project writer emitted canonical EAVv4 and EASPv1 only.
        // decode() already checks the frozen EAV payload before upgrading it.
        let schema = u16le(binary, 4)?;
        let allowed_schema = if version == 1 {
            schema == 4
        } else {
            matches!(schema, 5 | 6) || schema == dashboard_config::VERSION
        };
        if !allowed_schema || (schema == dashboard_config::VERSION && canonical != binary) {
            return Err(ProjectError::Dashboard);
        }
        let profile = StartupProfile::decode(startup).ok_or(ProjectError::Profile)?;
        if startup.get(4).copied() != Some(if version == 1 { 1 } else { 2 }) {
            return Err(ProjectError::Profile);
        }
        let artwork = if converted.is_empty() {
            if !recipe_bytes.is_empty() || !original.is_empty() {
                return Err(ProjectError::Structure);
            }
            None
        } else {
            let recipe = if version == 1 {
                parse_canonical::<LegacyRecipeV1>(recipe_bytes)?.upgrade()?
            } else {
                parse_canonical::<Recipe>(recipe_bytes)?
            };
            Some(Arc::new(Artwork::new(
                Arc::from(converted),
                recipe,
                (!original.is_empty()).then(|| Arc::from(original)),
            )?))
        };
        let splash_geometry = check_project(&dashboard, profile, artwork.as_deref())?;
        Ok(Self {
            dashboard: canonical.into(),
            profile,
            artwork,
            splash_geometry,
        })
    }
}
/// Return effective splash geometry for `config`, `profile` and admitted `artwork`.
/// Delegate presence/orientation checks to the same path used by direct build inputs.
///
/// # Errors
///
/// Reject mismatched artwork presence or geometry.
fn check_project(
    config: &ValidatedConfig,
    profile: StartupProfile,
    artwork: Option<&Artwork>,
) -> Result<Geometry, ProjectError> {
    validate_startup_geometry(config.config().orientation, profile, artwork.map(Artwork::geometry))
}

/// Return splash geometry from device `default`, startup `profile` and optional `artwork` shape.
///
/// Shared by project import and direct Cargo admission. Invalid profiles or Custom
/// presence mismatch return `Profile`; incompatible asset geometry returns `Orientation`.
///
/// # Errors
///
/// Reject invalid profiles, mismatched artwork presence or incompatible artwork geometry.
///
/// # Examples
///
/// ```
/// use dashboard_config::startup::StartupProfile;
/// use dashboard_config::{Geometry, Orientation};
/// use dashboard_config_tools::project::{ProjectError, validate_startup_geometry};
/// let profile = StartupProfile::DEFAULT;
/// assert_eq!(
///     validate_startup_geometry(Orientation::Portrait, profile, None)?,
///     Geometry::Portrait,
///     "inherited shape"
/// );
/// assert!(
///     validate_startup_geometry(Orientation::Portrait, profile, Some(Geometry::Portrait))
///         .is_err(),
///     "procedural theme"
/// );
/// # Ok::<(), ProjectError>(())
/// ```
#[inline]
pub fn validate_startup_geometry(
    default: dashboard_config::Orientation,
    profile: StartupProfile,
    artwork: Option<Geometry>,
) -> Result<Geometry, ProjectError> {
    if !profile.valid() || (profile.theme == StartupTheme::Custom) != artwork.is_some() {
        return Err(ProjectError::Profile);
    }
    let geometry = profile.effective_splash_orientation(default).geometry();
    if artwork.is_some_and(|shape| shape != geometry) {
        return Err(ProjectError::Orientation);
    }
    Ok(geometry)
}
/// Return `T` decoded from `bytes` only when reserialization reproduces every input byte.
///
/// Whitespace, alternate field order/spellings and invalid JSON return `Recipe`;
/// callers enforce outer byte limits and semantic validation separately.
///
/// # Errors
///
/// Reject invalid JSON or a different byte-for-byte representation after serialization.
fn parse_canonical<T>(bytes: &[u8]) -> Result<T, ProjectError>
where
    T: DeserializeOwned + Serialize,
{
    let value = serde_json::from_slice(bytes).map_err(|_encoding| ProjectError::Recipe)?;
    if serde_json::to_vec(&value).map_err(|_encoding| ProjectError::Recipe)? != bytes {
        return Err(ProjectError::Recipe);
    }
    Ok(value)
}
/// Return the five contiguous and verified payloads of a header-checked `bytes` container.
///
/// # Errors
///
/// Reject unknown tags, oversized, missing or overlapping sections, changed
/// checksums and data trailing the last admitted payload.
fn sections(bytes: &[u8]) -> Result<[&[u8]; 5], ProjectError> {
    let limits = [
        dashboard_config::MAX_FILE_BYTES,
        16,
        MAX_ASSET_BYTES,
        MAX_RECIPE_BYTES,
        MAX_ORIGINAL_BYTES,
    ];
    let descriptors = bytes
        .get(HEADER..PREFIX)
        .ok_or(ProjectError::Length)?
        .as_chunks::<DESCRIPTOR>()
        .0;
    let mut cursor = PREFIX;
    let mut parts = [[].as_slice(); 5];
    for (((tag, limit), descriptor), target) in (1_u16..=5).zip(limits).zip(descriptors).zip(parts.iter_mut()) {
        let offset = address(descriptor, 4)?;
        let length = address(descriptor, 8)?;
        if u16le(descriptor, 0)? != tag || u16le(descriptor, 2)? != 0 || length > limit {
            return Err(ProjectError::Structure);
        }
        if length == 0 {
            if tag <= 2 || field::<44>(descriptor, 4)? != [0; 44] {
                return Err(ProjectError::Structure);
            }
            continue;
        }
        if offset != cursor {
            return Err(ProjectError::Structure);
        }
        let end = offset.checked_add(length).ok_or(ProjectError::Length)?;
        let part = bytes.get(offset..end).ok_or(ProjectError::Length)?;
        if crc(part)? != u32le(descriptor, 12)? || digest(part) != field::<32>(descriptor, 16)? {
            return Err(ProjectError::Integrity);
        }
        *target = part;
        cursor = end;
    }
    let [_, _, _, _, original] = parts;
    if cursor != bytes.len() || (original.is_empty() && bytes.len() > MAX_REDUCED_BYTES) {
        return Err(ProjectError::Length);
    }
    Ok(parts)
}

/// Return `size` as a four-byte little-endian descriptor value.
///
/// # Errors
///
/// Reject sizes exceeding the container's unsigned 32-bit wire width.
fn wire_size(size: usize) -> Result<[u8; 4], ProjectError> {
    u32::try_from(size)
        .map(u32::to_le_bytes)
        .map_err(|_capacity| ProjectError::Length)
}

/// Return a complete fixed-width copy from `bytes` at byte `offset`.
///
/// # Errors
///
/// Reject an out-of-range start or truncated field.
fn field<const WIDTH: usize>(
    bytes: &[u8],
    offset: usize,
) -> Result<[u8; WIDTH], ProjectError> {
    bytes
        .get(offset..)
        .and_then(<[u8]>::first_chunk)
        .copied()
        .ok_or(ProjectError::Length)
}

/// Return the little-endian u16 in `bytes` at byte `offset`.
///
/// # Errors
///
/// Reject a missing or incomplete two-byte field.
fn u16le(
    bytes: &[u8],
    offset: usize,
) -> Result<u16, ProjectError> {
    field(bytes, offset).map(u16::from_le_bytes)
}

/// Return the little-endian u32 in `bytes` at byte `offset`.
///
/// # Errors
///
/// Reject a missing or incomplete four-byte field.
fn u32le(
    bytes: &[u8],
    offset: usize,
) -> Result<u32, ProjectError> {
    field(bytes, offset).map(u32::from_le_bytes)
}

/// Return the native size recorded as four little-endian `bytes` at byte `offset`.
///
/// # Errors
///
/// Reject a missing, truncated or unrepresentable size.
fn address(
    bytes: &[u8],
    offset: usize,
) -> Result<usize, ProjectError> {
    usize::try_from(u32le(bytes, offset)?).map_err(|_width| ProjectError::Length)
}
