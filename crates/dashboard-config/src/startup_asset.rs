//! Borrowed, bounded EASA assets. v1 is landscape; v2 also supports portrait.
//!
//! # Examples
//!
//! ```
//! use dashboard_config::startup_asset::{Asset, AssetError};
//! assert_eq!(
//!     Asset::parse(b"bad").err(),
//!     Some(AssetError::Limit),
//!     "truncated header"
//! );
//! ```
#[cfg(feature = "json")]
use alloc::sync::Arc;
use core::fmt::{self, Debug, Formatter};

use crate::Geometry;

/// Current EASA container version; version one remains accepted for landscape only.
pub const VERSION: u16 = 2;
/// Complete serialized asset ceiling, including header/table/payloads, in bytes.
pub const MAX_ASSET_BYTES: usize = 0x0008_0000;
/// Frame-table entry ceiling; cumulative timing can impose a smaller practical count.
pub const MAX_FRAMES: usize = 300;
/// Landscape pixel width; portrait swaps this with HEIGHT.
pub const WIDTH: usize = 320;
/// Landscape pixel height; portrait swaps this with WIDTH.
pub const HEIGHT: usize = 240;
/// Exact RGB565 decoded bytes for either supported geometry, without an extra framebuffer allocation.
pub const FRAME_BYTES: usize = WIDTH * HEIGHT * 2;
/// Minimum positive interval between successive cumulative frame ends, in milliseconds.
pub const MIN_FRAME_MS: u32 = 34;
/// Eight-byte container signature, including two zero bytes.
pub const MAGIC: &[u8; 8] = b"EASSET\0\0";
/// Fixed header length; its final four bytes hold the global CRC.
pub const HEADER_BYTES: usize = 32;
/// Fixed frame-table record size: end time, offset, length, CRC, encoding and three reserved bytes.
pub const ENTRY_BYTES: usize = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Admission/decode rejection class; no error permits publishing partially decoded pixels.
///
/// # Examples
///
/// ```
/// use dashboard_config::startup_asset::{Asset, AssetError};
/// assert_eq!(
///     Asset::parse(&[]).err(),
///     Some(AssetError::Limit),
///     "missing header"
/// );
/// ```
pub enum AssetError {
    /// Unsupported signature/version/dimensions, inconsistent total size or nonzero header reservation.
    Header,
    /// Asset/frame count/cycle duration bound or frame-table capacity violation.
    Limit,
    /// Invalid cumulative timing, payload layout, encoding tag or entry reservation.
    Table,
    /// Global or encoded-frame checksum mismatch; CRC is corruption detection, not authentication.
    Crc,
    /// Encoding failure reserved for format producers; current parser rejects unknown tags as Table.
    Encoding,
    /// Invalid decoded row shape, packet boundary, payload consumption or unfinished admission.
    Pixels,
}
#[derive(Clone, Copy, Debug)]
/// Borrowed asset admitted by full structural, checksum and row validation.
/// Private `header` creates an internal provisional value; callers receive one only after full admission.
///
/// # Examples
///
/// ```
/// use dashboard_config::startup_asset::{Asset, AssetError};
/// let bytes = include_bytes!(concat!(
///     env!("CARGO_MANIFEST_DIR"),
///     "/tests/fixtures/red-landscape-v1.easa"
/// ));
/// let asset = Asset::parse(bytes)?;
/// assert_eq!(asset.frame_count(), 1, "one red frame");
/// # Ok::<(), AssetError>(())
/// ```
pub struct Asset<'asset> {
    /// Immutable complete serialized container, bounded by `MAX_ASSET_BYTES`.
    bytes: &'asset [u8],
    /// Shape proven by the header; pixel byte count is identical for both orientations.
    geometry: Geometry,
}
/// Host-owned immutable bytes admitted once by the same bounded firmware parser.
///
/// Clones share pixels; borrowed views cannot outlive this owner. No serialized
/// metadata or caller-provided geometry can bypass admission.
///
/// # Examples
///
/// ```
/// use dashboard_config::startup_asset::{AssetError, OwnedAsset};
/// let bytes = include_bytes!(concat!(
///     env!("CARGO_MANIFEST_DIR"),
///     "/tests/fixtures/red-landscape-v1.easa"
/// ));
/// let owner = OwnedAsset::new(std::sync::Arc::from(bytes.as_slice()))?;
/// assert_eq!(owner.as_asset().frame_count(), 1, "verified once");
/// # Ok::<(), AssetError>(())
/// ```
#[cfg(feature = "json")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnedAsset {
    /// Shared immutable admitted bytes; cloning does not duplicate frame payloads.
    bytes: Arc<[u8]>,
    /// Shape derived by the parser, never trusted from caller metadata.
    geometry: Geometry,
}
#[cfg(feature = "json")]
impl OwnedAsset {
    /// Fully admit `bytes` and return shared ownership; any parser error rejects the whole asset.
    ///
    /// # Errors
    /// Rejects malformed containers, invalid rows and checksum failures before taking ownership.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::startup_asset::{AssetError, OwnedAsset};
    /// let short = std::sync::Arc::from([0_u8; 8]);
    /// assert!(
    ///     matches!(OwnedAsset::new(short), Err(AssetError::Limit)),
    ///     "short input rejected"
    /// );
    /// ```
    #[inline]
    pub fn new(bytes: Arc<[u8]>) -> Result<Self, AssetError> {
        let geometry = Asset::parse(&bytes)?.geometry();
        Ok(Self { bytes, geometry })
    }

    /// Return an admitted borrowed view without reparsing; its lifetime is tied to this owner.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::startup_asset::{AssetError, OwnedAsset};
    /// let bytes = include_bytes!(concat!(
    ///     env!("CARGO_MANIFEST_DIR"),
    ///     "/tests/fixtures/red-landscape-v1.easa"
    /// ));
    /// let owner = OwnedAsset::new(std::sync::Arc::from(bytes.as_slice()))?;
    /// assert_eq!(owner.as_asset().bytes(), bytes, "borrow the original bytes");
    /// # Ok::<(), AssetError>(())
    /// ```
    #[inline]
    #[must_use = "use the borrowed view to decode admitted artwork"]
    pub fn as_asset(&self) -> Asset<'_> {
        Asset {
            bytes: &self.bytes,
            geometry: self.geometry,
        }
    }

    /// Return immutable serialized bytes, including the header and checksums.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::startup_asset::{AssetError, OwnedAsset};
    /// let bytes = include_bytes!(concat!(
    ///     env!("CARGO_MANIFEST_DIR"),
    ///     "/tests/fixtures/red-landscape-v1.easa"
    /// ));
    /// let owner = OwnedAsset::new(std::sync::Arc::from(bytes.as_slice()))?;
    /// assert_eq!(owner.bytes().len(), 1012, "complete file length");
    /// # Ok::<(), AssetError>(())
    /// ```
    #[inline]
    #[must_use = "the returned bytes borrow the shared artwork"]
    pub fn bytes(&self) -> &[u8] { &self.bytes }

    /// Return another reference-counted owner of the same immutable bytes, without a pixel copy.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::startup_asset::{AssetError, OwnedAsset};
    /// let bytes = include_bytes!(concat!(
    ///     env!("CARGO_MANIFEST_DIR"),
    ///     "/tests/fixtures/red-landscape-v1.easa"
    /// ));
    /// let owner = OwnedAsset::new(std::sync::Arc::from(bytes.as_slice()))?;
    /// let shared = owner.bytes_arc();
    /// assert!(
    ///     std::sync::Arc::ptr_eq(&shared, &owner.bytes_arc()),
    ///     "shared allocation"
    /// );
    /// # Ok::<(), AssetError>(())
    /// ```
    #[inline]
    #[must_use = "retain this owner to share the immutable artwork"]
    pub fn bytes_arc(&self) -> Arc<[u8]> { Arc::clone(&self.bytes) }
}
#[derive(Clone, Copy, Debug)]
/// One admitted encoded frame; row decoding writes into caller-owned storage.
///
/// # Examples
///
/// ```
/// use dashboard_config::startup_asset::{Asset, AssetError, Frame};
/// let bytes = include_bytes!(concat!(
///     env!("CARGO_MANIFEST_DIR"),
///     "/tests/fixtures/red-landscape-v1.easa"
/// ));
/// let asset = Asset::parse(bytes)?;
/// let frame: Frame<'_> = asset.frame_at(99, false, false);
/// assert_eq!(frame.encoding(), 1, "row packets");
/// # Ok::<(), AssetError>(())
/// ```
pub struct Frame<'asset> {
    /// Exactly this frame's encoded bytes, excluding its table record.
    payload: &'asset [u8],
    /// Zero for raw RGB565 bytes, one for row-bounded literal/repeat packets.
    encoding: u8,
    /// Expected CRC of encoded payload bytes, not decoded pixels.
    crc: u32,
    /// Decoded row width/height inherited from the admitted asset.
    geometry: Geometry,
}
/// Returns `N` bytes starting at `offset` in the size-checked header or record `bytes`.
///
/// # Panics
/// Panics if the caller supplies fewer than N bytes starting at the field offset.
///
/// The one-frame landscape fixture yields 240 complete rows in
/// [`raw_rle_and_incremental_admission_agree`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/startup_asset.rs).
fn field<const N: usize>(
    bytes: &[u8],
    offset: usize,
) -> [u8; N] {
    let (_, suffix) = bytes.split_at(offset);
    let (source, _) = suffix.split_at(N);
    let mut value = [0; N];
    value.copy_from_slice(source);
    value
}

/// Returns the little-endian word at `offset` in the complete header or packet `bytes`.
///
/// # Panics
/// The caller must establish that two bytes remain at the requested offset.
///
/// The one-frame landscape fixture yields 240 complete rows in
/// [`raw_rle_and_incremental_admission_agree`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/startup_asset.rs).
fn u16_at(
    bytes: &[u8],
    offset: usize,
) -> u16 {
    u16::from_le_bytes(field(bytes, offset))
}

/// Returns the little-endian double word at `offset` in size-checked record `bytes`.
///
/// # Panics
/// The caller must establish that four bytes remain at the requested offset.
///
/// The one-frame landscape fixture yields 240 complete rows in
/// [`raw_rle_and_incremental_admission_agree`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/startup_asset.rs).
fn u32_at(
    bytes: &[u8],
    offset: usize,
) -> u32 {
    u32::from_le_bytes(field(bytes, offset))
}

/// Returns the four-byte little-endian field in `bytes` at `offset`, zero-extended to native address width.
///
/// # Panics
/// Requires a complete four-byte field and a 32- or 64-bit target.
///
/// The one-frame landscape fixture yields 240 complete rows in
/// [`raw_rle_and_incremental_admission_agree`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/startup_asset.rs).
fn address_at(
    bytes: &[u8],
    offset: usize,
) -> usize {
    let mut value = [0; size_of::<usize>()];
    value.split_at_mut(4).0.copy_from_slice(&field::<4>(bytes, offset));
    usize::from_le_bytes(value)
}

/// Return reflected CRC-32/ISO-HDLC of `bytes` (polynomial 0xEDB88320, initial/final XOR all ones).
/// Empty input yields zero; this is not an authenticity check.
///
/// # Examples
///
/// ```
/// use dashboard_config::startup_asset::crc32;
/// assert_eq!(crc32(b"123456789"), 0xCBF4_3926, "ISO-HDLC check value");
/// assert_eq!(crc32(&[]), 0, "empty input");
/// ```
#[inline]
#[must_use = "compare this checksum with the stored value"]
pub fn crc32(bytes: &[u8]) -> u32 { crate::crc32(bytes) }

/// Return the four-bit contribution of low `nibble` (0..=15) for the reflected ISO-HDLC polynomial.
///
/// Every contribution is exercised by the full byte sweep in
/// [`crc_matches_bitwise_oracle_at_all_page_splits_for_four_seeds`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/settings_journal.rs).
const fn crc_nibble(nibble: u8) -> u32 {
    let mut remainder = u32::from_le_bytes([nibble, 0, 0, 0]);
    let mut bits = 4_u8;
    while bits != 0 {
        remainder = (remainder >> 1_u32) ^ (0xEDB8_8320 & 0_u32.wrapping_sub(remainder & 1));
        bits = bits.strict_sub(1);
    }
    remainder
}

/// Four reflected bit steps per entry. Generate the 64-byte table once at compile time.
const CRC_NIBBLES: [u32; 16] = {
    let mut table = [0; 16];
    let mut entries: &mut [u32] = &mut table;
    let mut nibble = 0_u8;
    while let Some((entry, tail)) = entries.split_first_mut() {
        *entry = crc_nibble(nibble);
        entries = tail;
        nibble = nibble.strict_add(1);
    }
    table
};

/// Extend an unfinalized reflected CRC-32/ISO-HDLC `crc` with `bytes` and return
/// the new state. Start with all ones, complement only after the final segment.
/// Empty input leaves the state unchanged.
///
/// # Examples
///
/// ```
/// use dashboard_config::crc_update;
/// let prefix = crc_update(u32::MAX, b"1234");
/// assert_eq!(
///     !crc_update(prefix, b"56789"),
///     0xCBF4_3926,
///     "segmented check vector"
/// );
/// ```
// Keep one stack-accounted CRC boundary shared by codec, artwork and journals.
#[inline(never)]
#[must_use = "retain unfinalized state across segments and complement once at the end"]
pub fn crc_update(
    mut crc: u32,
    bytes: &[u8],
) -> u32 {
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..2_u8 {
            let nibble = crc.to_le_bytes()[0] & 15;
            let contribution = CRC_NIBBLES
                .get(usize::from(nibble))
                .copied()
                .unwrap_or_else(|| crc_nibble(nibble));
            crc = (crc >> 4_u32) ^ contribution;
        }
    }
    crc
}

/// Excludes the global CRC field at 28..32, not any frame CRC fields.
/// Returns a checksum for `bytes` of at least `HEADER_BYTES`, otherwise None; does not admit the format.
///
/// # Examples
///
/// ```
/// use dashboard_config::startup_asset::asset_crc32;
/// let bytes = include_bytes!(concat!(
///     env!("CARGO_MANIFEST_DIR"),
///     "/tests/fixtures/red-landscape-v1.easa"
/// ));
/// assert_eq!(
///     asset_crc32(bytes),
///     Some(0xEE93_4EF3),
///     "independent checksum"
/// );
/// assert_eq!(asset_crc32(&[]), None, "no header");
/// ```
#[inline]
#[must_use = "short headers have no global checksum"]
pub fn asset_crc32(bytes: &[u8]) -> Option<u32> {
    Some(!crc_update(
        crc_update(!0, bytes.get(..28)?),
        bytes.get(HEADER_BYTES..)?,
    ))
}
impl<'asset> Asset<'asset> {
    /// Synchronously validate all `bytes` and return a borrowed asset; no pixel buffer is allocated.
    /// Work is bounded by format limits but occupies the caller until complete; use Validator to yield.
    ///
    /// # Errors
    /// Returns the first header, bound, table, row or checksum violation.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::startup_asset::{Asset, AssetError};
    /// let bytes = include_bytes!(concat!(
    ///     env!("CARGO_MANIFEST_DIR"),
    ///     "/tests/fixtures/red-landscape-v1.easa"
    /// ));
    /// let asset = Asset::parse(bytes)?;
    /// assert_eq!(asset.cycle_ms(), 100, "one tenth of a second");
    /// assert!(
    ///     matches!(Asset::parse(b"bad"), Err(AssetError::Limit)),
    ///     "truncated header"
    /// );
    /// # Ok::<(), AssetError>(())
    /// ```
    #[inline]
    pub fn parse(bytes: &'asset [u8]) -> Result<Self, AssetError> {
        let mut validator = Validator::new(bytes)?;
        while !validator.step()? {}
        validator.finish()
    }

    /// Check `bytes` header and contiguous table layout, returning an internal provisional asset.
    /// Does not check CRC/pixels; the result must not escape before Validator completes.
    ///
    /// # Errors
    /// Rejects unsupported headers, invalid geometry, bounds, timing or noncontiguous payloads.
    ///
    /// A structurally invalid table fails despite a repaired checksum in
    /// [`checksummed_structural_errors_are_rejected_before_pixels`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/startup_asset.rs).
    fn header(bytes: &'asset [u8]) -> Result<Self, AssetError> {
        if bytes.len() < HEADER_BYTES || bytes.len() > MAX_ASSET_BYTES {
            return Err(AssetError::Limit);
        }
        if !bytes.starts_with(MAGIC)
            || !matches!(u16_at(bytes, 8), 1 | VERSION)
            || u16_at(bytes, 10) != 32
            || address_at(bytes, 12) != bytes.len()
            || u16_at(bytes, 22) != 0
        {
            return Err(AssetError::Header);
        }
        let geometry = match (u16_at(bytes, 16), u16_at(bytes, 18)) {
            (320, 240) => Geometry::Landscape,
            (240, 320) if u16_at(bytes, 8) == VERSION => Geometry::Portrait,
            _ => return Err(AssetError::Header),
        };
        let count = usize::from(u16_at(bytes, 20));
        let cycle = u32_at(bytes, 24);
        if count == 0 || count > MAX_FRAMES || !(MIN_FRAME_MS..=10000).contains(&cycle) {
            return Err(AssetError::Limit);
        }
        let mut offset = count
            .checked_mul(ENTRY_BYTES)
            .and_then(|length| HEADER_BYTES.checked_add(length))
            .ok_or(AssetError::Limit)?;
        let table = bytes.get(HEADER_BYTES..offset).ok_or(AssetError::Limit)?;
        let mut end = 0;
        for entry in table.as_chunks::<ENTRY_BYTES>().0 {
            let next = u32_at(entry, 0);
            let length = address_at(entry, 8);
            if next.checked_sub(end).is_none_or(|duration| duration < MIN_FRAME_MS)
                || next > cycle
                || address_at(entry, 4) != offset
                || length == 0
                || entry[16] > 1
                || entry[17..].iter().any(|byte| *byte != 0)
            {
                return Err(AssetError::Table);
            }
            offset = offset
                .checked_add(length)
                .filter(|limit| *limit <= bytes.len())
                .ok_or(AssetError::Table)?;
            end = next;
        }
        if offset != bytes.len() || end != cycle {
            return Err(AssetError::Table);
        }
        Ok(Self { bytes, geometry })
    }

    /// Return the admitted immutable serialized container with its original lifetime.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::startup_asset::{Asset, AssetError};
    /// let bytes = include_bytes!(concat!(
    ///     env!("CARGO_MANIFEST_DIR"),
    ///     "/tests/fixtures/red-landscape-v1.easa"
    /// ));
    /// let asset = Asset::parse(bytes)?;
    /// assert_eq!(
    ///     asset.bytes().as_ptr(),
    ///     bytes.as_ptr(),
    ///     "borrowing preserves the allocation"
    /// );
    /// # Ok::<(), AssetError>(())
    /// ```
    #[inline]
    #[must_use = "the returned file borrows its original storage"]
    pub const fn bytes(self) -> &'asset [u8] { self.bytes }

    /// Return validated decoded shape; inversion is presentation metadata outside this container.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::startup_asset::{Asset, AssetError};
    /// let bytes = include_bytes!(concat!(
    ///     env!("CARGO_MANIFEST_DIR"),
    ///     "/tests/fixtures/red-landscape-v1.easa"
    /// ));
    /// let asset = Asset::parse(bytes)?;
    /// assert_eq!(asset.geometry().width(), 320, "landscape width");
    /// # Ok::<(), AssetError>(())
    /// ```
    #[inline]
    #[must_use = "use the admitted dimensions to decode rows"]
    pub const fn geometry(self) -> Geometry { self.geometry }

    /// Return the nonzero admitted frame count, at most `MAX_FRAMES`.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::startup_asset::{Asset, AssetError};
    /// let bytes = include_bytes!(concat!(
    ///     env!("CARGO_MANIFEST_DIR"),
    ///     "/tests/fixtures/red-landscape-v1.easa"
    /// ));
    /// let asset = Asset::parse(bytes)?;
    /// assert_eq!(asset.frame_count(), 1, "one table record");
    /// # Ok::<(), AssetError>(())
    /// ```
    #[inline]
    #[must_use = "bound frame selection by the admitted count"]
    pub fn frame_count(self) -> usize { usize::from(u16_at(self.bytes, 20)) }

    /// Return the final cumulative frame end, 34 through 10000 milliseconds.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::startup_asset::{Asset, AssetError};
    /// let bytes = include_bytes!(concat!(
    ///     env!("CARGO_MANIFEST_DIR"),
    ///     "/tests/fixtures/red-landscape-v1.easa"
    /// ));
    /// let asset = Asset::parse(bytes)?;
    /// assert_eq!(asset.cycle_ms(), 100, "total milliseconds");
    /// # Ok::<(), AssetError>(())
    /// ```
    #[inline]
    #[must_use = "use the cycle duration in milliseconds"]
    pub fn cycle_ms(self) -> u32 { u32_at(self.bytes, 24) }

    /// Return encoded frame `index` in table order; out-of-range indices return None without slicing.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::startup_asset::{Asset, AssetError};
    /// let bytes = include_bytes!(concat!(
    ///     env!("CARGO_MANIFEST_DIR"),
    ///     "/tests/fixtures/red-landscape-v1.easa"
    /// ));
    /// let asset = Asset::parse(bytes)?;
    /// assert_eq!(
    ///     asset.frame(0).map(|item| item.encoding()),
    ///     Some(1),
    ///     "first row-coded frame"
    /// );
    /// assert!(asset.frame(1).is_none(), "no second frame");
    /// # Ok::<(), AssetError>(())
    /// ```
    #[inline]
    #[must_use = "out-of-range indices do not produce a frame"]
    pub fn frame(
        self,
        index: usize,
    ) -> Option<Frame<'asset>> {
        self.entries().get(index).map(|entry| self.frame_from(entry))
    }

    /// Returns only the prevalidated fixed-size frame table, excluding the payload.
    ///
    /// # Panics
    /// Requires the header and table lengths established during admission.
    ///
    /// The one-frame landscape fixture yields 240 complete rows in
    /// [`raw_rle_and_incremental_admission_agree`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/startup_asset.rs).
    fn entries(self) -> &'asset [[u8; ENTRY_BYTES]] {
        let records = self.bytes.split_at(HEADER_BYTES).1.as_chunks::<ENTRY_BYTES>().0;
        records.split_at(self.frame_count()).0
    }

    /// Returns the borrowed frame described by the prevalidated table record `entry`.
    ///
    /// # Panics
    /// Requires an entry from this asset with an admitted payload offset and length.
    ///
    /// The one-frame landscape fixture yields 240 complete rows in
    /// [`raw_rle_and_incremental_admission_agree`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/startup_asset.rs).
    fn frame_from(
        self,
        entry: &[u8],
    ) -> Frame<'asset> {
        let payload = self
            .bytes
            .split_at(address_at(entry, 4))
            .1
            .split_at(address_at(entry, 8))
            .0;
        let [encoding] = field(entry, 16);
        Frame {
            payload,
            encoding,
            crc: u32_at(entry, 12),
            geometry: self.geometry,
        }
    }

    /// Return the frame at `elapsed` milliseconds: `looping` wraps, otherwise the final frame holds.
    /// `reduced` takes precedence and selects the cycle midpoint, independent of elapsed time.
    /// Cumulative end times are exclusive; admitted positive timing keeps modulo/search defined.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::startup_asset::{Asset, AssetError};
    /// let bytes = include_bytes!(concat!(
    ///     env!("CARGO_MANIFEST_DIR"),
    ///     "/tests/fixtures/red-landscape-v1.easa"
    /// ));
    /// let asset = Asset::parse(bytes)?;
    /// assert_eq!(
    ///     asset.frame_at(u64::MAX, true, false).payload(),
    ///     asset.frame_at(0, false, true).payload(),
    ///     "one frame survives looping and reduced motion"
    /// );
    /// # Ok::<(), AssetError>(())
    /// ```
    #[inline]
    #[must_use = "render the selected frame at this presentation time"]
    pub fn frame_at(
        self,
        elapsed: u64,
        looping: bool,
        reduced: bool,
    ) -> Frame<'asset> {
        let cycle = u64::from(self.cycle_ms());
        let instant = if reduced {
            cycle >> 1_u8
        } else if looping {
            // Admission requires a nonzero cycle, even for one-frame assets.
            elapsed.checked_rem(cycle).unwrap_or(elapsed)
        } else {
            elapsed.min(cycle.saturating_sub(1))
        };
        let entries = self.entries();
        let index = entries.partition_point(|entry| u64::from(u32_at(entry, 0)) <= instant);
        // The last exclusive end is the cycle itself. The selected suffix is
        // therefore nonempty and starts with the requested frame's record.
        self.frame_from(entries.split_at(index).1.as_flattened())
    }
}
impl<'asset> Frame<'asset> {
    /// Return encoded payload bytes; raw pixels are RGB565 in display byte order.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::startup_asset::{Asset, AssetError};
    /// let bytes = include_bytes!(concat!(
    ///     env!("CARGO_MANIFEST_DIR"),
    ///     "/tests/fixtures/red-landscape-v1.easa"
    /// ));
    /// let asset = Asset::parse(bytes)?;
    /// let frame: dashboard_config::startup_asset::Frame<'_> = asset.frame_at(0, false, false);
    /// assert_eq!(frame.payload().len(), 960, "240 four-byte packets");
    /// # Ok::<(), AssetError>(())
    /// ```
    #[inline]
    #[must_use = "the encoded payload still requires row decoding"]
    pub const fn payload(self) -> &'asset [u8] { self.payload }

    /// Return zero for raw bytes or one for row-local RLE/literal packets.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::startup_asset::{Asset, AssetError};
    /// let bytes = include_bytes!(concat!(
    ///     env!("CARGO_MANIFEST_DIR"),
    ///     "/tests/fixtures/red-landscape-v1.easa"
    /// ));
    /// let asset = Asset::parse(bytes)?;
    /// let frame: dashboard_config::startup_asset::Frame<'_> = asset.frame_at(0, false, false);
    /// assert_eq!(frame.encoding(), 1, "repeat/literal encoding");
    /// # Ok::<(), AssetError>(())
    /// ```
    #[inline]
    #[must_use = "the encoding distinguishes raw bytes from row packets"]
    pub const fn encoding(self) -> u8 { self.encoding }

    /// Return the admitted shape used for row stride and count.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::startup_asset::{Asset, AssetError};
    /// let bytes = include_bytes!(concat!(
    ///     env!("CARGO_MANIFEST_DIR"),
    ///     "/tests/fixtures/red-landscape-v1.easa"
    /// ));
    /// let asset = Asset::parse(bytes)?;
    /// let frame: dashboard_config::startup_asset::Frame<'_> = asset.frame_at(0, false, false);
    /// assert_eq!(frame.geometry().height(), 240, "landscape rows");
    /// # Ok::<(), AssetError>(())
    /// ```
    #[inline]
    #[must_use = "use the frame dimensions for row decoding"]
    pub const fn geometry(self) -> Geometry { self.geometry }

    /// Return a fresh row cursor at row zero; no scratch framebuffer is allocated.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::startup_asset::{Asset, AssetError};
    /// let bytes = include_bytes!(concat!(
    ///     env!("CARGO_MANIFEST_DIR"),
    ///     "/tests/fixtures/red-landscape-v1.easa"
    /// ));
    /// let asset = Asset::parse(bytes)?;
    /// let frame: dashboard_config::startup_asset::Frame<'_> = asset.frame_at(0, false, false);
    /// assert_eq!(frame.rows().row(), 0, "decoding starts at the top");
    /// # Ok::<(), AssetError>(())
    /// ```
    #[inline]
    #[must_use = "advance the row cursor to decode the frame"]
    pub const fn rows(self) -> Rows<'asset> {
        Rows {
            frame: self,
            offset: 0,
            row: 0,
            crc: !0,
        }
    }
}
/// One row per call. Raw and RLE write directly to the caller's existing row.
///
/// # Examples
///
/// ```
/// use dashboard_config::startup_asset::{Asset, AssetError, Rows};
/// let bytes = include_bytes!(concat!(
///     env!("CARGO_MANIFEST_DIR"),
///     "/tests/fixtures/red-landscape-v1.easa"
/// ));
/// let asset = Asset::parse(bytes)?;
/// let frame: dashboard_config::startup_asset::Frame<'_> = asset.frame_at(0, false, false);
/// let mut rows: Rows<'_> = frame.rows();
/// assert_eq!(rows.next(&mut [0; 640]), Ok(true), "first row available");
/// # Ok::<(), AssetError>(())
/// ```
pub struct Rows<'asset> {
    /// Admitted immutable frame being decoded.
    frame: Frame<'asset>,
    /// Next unread encoded byte offset.
    offset: usize,
    /// Number of rows already decoded; equals height when exhausted.
    row: u16,
    /// Uncomplemented CRC of encoded bytes consumed so far.
    crc: u32,
}
impl Debug for Rows<'_> {
    /// Write row and byte offsets to `f`, omitting pixel bytes.
    ///
    /// # Errors
    ///
    /// Return the first formatting error without advancing the row decoder.
    ///
    /// The board label, fuel spelling and unpublished progress summaries are checked in
    /// [`diagnostic_identifiers_and_decoder_progress_remain_visible`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/src/lib.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("Rows")
            .field("row", &self.row)
            .field("offset", &self.offset)
            .finish_non_exhaustive()
    }
}
/// Returns `length` bytes from `payload` at `offset`, advancing the offset only on success.
///
/// # Errors
/// A truncated payload or overflowing byte count returns a pixel error.
///
/// Mixed repeat and literal packets reproduce the expected row in
/// [`mixed_literal_and_repeat_packets_preserve_every_pixel`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/startup_asset.rs).
fn take<'asset>(
    payload: &'asset [u8],
    offset: &mut usize,
    length: usize,
) -> Result<&'asset [u8], AssetError> {
    let end = offset.checked_add(length).ok_or(AssetError::Pixels)?;
    let bytes = payload.get(*offset..end).ok_or(AssetError::Pixels)?;
    *offset = end;
    Ok(bytes)
}

/// Returns success after consuming one row of `width` pixels from `payload` at byte `offset`.
/// Updates the offset and writes RGB565 pixels into `output` when supplied by the renderer.
///
/// # Errors
/// Returns a pixel error on a truncated packet, row crossing or invalid output length.
/// Earlier packets can have advanced the offset and written a partial output prefix.
///
/// Mixed repeat and literal packets reproduce the expected row in
/// [`mixed_literal_and_repeat_packets_preserve_every_pixel`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/startup_asset.rs).
fn packet_row(
    payload: &[u8],
    offset: &mut usize,
    width: usize,
    mut output: Option<&mut [u8]>,
) -> Result<(), AssetError> {
    let mut remaining = width;
    while remaining != 0 {
        let packet = u16_at(take(payload, offset, 2)?, 0);
        let count = usize::from(packet & 0x7FFF).checked_add(1).ok_or(AssetError::Pixels)?;
        remaining = remaining.checked_sub(count).ok_or(AssetError::Pixels)?;
        let bytes = count.checked_mul(2).ok_or(AssetError::Pixels)?;
        let repeat = packet & 0x8000 != 0;
        let source = take(payload, offset, if repeat { 2 } else { bytes })?;
        if let Some(buffer) = output {
            let (target, tail) = buffer.split_at_mut_checked(bytes).ok_or(AssetError::Pixels)?;
            if repeat {
                for pixel in target.as_chunks_mut::<2>().0 {
                    pixel.copy_from_slice(source);
                }
            } else {
                target.copy_from_slice(source);
            }
            output = Some(tail);
        }
    }
    Ok(())
}

impl Rows<'_> {
    /// Return rows already consumed, from zero through the frame height.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::startup_asset::{Asset, AssetError};
    /// let bytes = include_bytes!(concat!(
    ///     env!("CARGO_MANIFEST_DIR"),
    ///     "/tests/fixtures/red-landscape-v1.easa"
    /// ));
    /// let asset = Asset::parse(bytes)?;
    /// let frame: dashboard_config::startup_asset::Frame<'_> = asset.frame_at(0, false, false);
    /// let mut rows: dashboard_config::startup_asset::Rows<'_> = frame.rows();
    /// assert_eq!(rows.row(), 0, "initial position");
    /// assert_eq!(rows.next(&mut [0; 640]), Ok(true), "first row");
    /// assert_eq!(rows.row(), 1, "one consumed row");
    /// # Ok::<(), AssetError>(())
    /// ```
    #[inline]
    #[must_use = "the cursor reports rows already consumed"]
    pub fn row(&self) -> usize { usize::from(self.row) }

    /// Decode one row into exact-width `output` (two bytes per pixel), returning true if produced.
    /// Returns false after the last row without touching output, even if its size differs.
    /// Wrong output size fails before cursor/output mutation; later decode errors may leave partial
    /// effects and are not latched by this cursor. Valid admitted immutable input excludes those errors.
    ///
    /// # Errors
    /// Wrong output length leaves the cursor unchanged. Malformed packets and checksum errors may leave partial output.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::startup_asset::{Asset, AssetError};
    /// let bytes = include_bytes!(concat!(
    ///     env!("CARGO_MANIFEST_DIR"),
    ///     "/tests/fixtures/red-landscape-v1.easa"
    /// ));
    /// let asset = Asset::parse(bytes)?;
    /// let frame: dashboard_config::startup_asset::Frame<'_> = asset.frame_at(0, false, false);
    /// let mut rows: dashboard_config::startup_asset::Rows<'_> = frame.rows();
    /// assert_eq!(
    ///     rows.next(&mut [0; 2]),
    ///     Err(AssetError::Pixels),
    ///     "short destination"
    /// );
    /// let mut pixels = [0; 640];
    /// assert_eq!(rows.next(&mut pixels), Ok(true), "retry exact size");
    /// assert!(pixels.starts_with(&[0xF8, 0]), "red in panel order");
    /// # Ok::<(), AssetError>(())
    /// ```
    #[inline]
    pub fn next(
        &mut self,
        output: &mut [u8],
    ) -> Result<bool, AssetError> {
        let width = usize::from(self.frame.geometry.width());
        let height = self.frame.geometry.height();
        if self.row == height {
            return Ok(false);
        }
        if Some(output.len()) != width.checked_mul(2) {
            return Err(AssetError::Pixels);
        }
        let start = self.offset;
        if self.frame.encoding == 0 {
            let bytes = take(self.frame.payload, &mut self.offset, output.len())?;
            output.copy_from_slice(bytes);
        } else {
            packet_row(self.frame.payload, &mut self.offset, width, Some(output))?;
        }
        let encoded = self.frame.payload.get(start..self.offset).ok_or(AssetError::Pixels)?;
        self.crc = crc_update(self.crc, encoded);
        self.row = self.row.checked_add(1).ok_or(AssetError::Pixels)?;
        if self.row == height && self.offset != self.frame.payload.len() {
            return Err(AssetError::Pixels);
        }
        if self.row == height && !self.crc != self.frame.crc {
            return Err(AssetError::Crc);
        }
        Ok(true)
    }
}

/// Incremental full admission: <=2048 CRC bytes or <=4 RLE rows per step.
/// The caller retains its normal event loop and can enforce its own deadline.
///
/// # Examples
///
/// ```
/// use dashboard_config::startup_asset::{AssetError, Validator};
/// let bytes = include_bytes!(concat!(
///     env!("CARGO_MANIFEST_DIR"),
///     "/tests/fixtures/red-landscape-v1.easa"
/// ));
/// let mut validator = Validator::new(bytes)?;
/// while !validator.step()? {}
/// assert_eq!(validator.finish()?.frame_count(), 1, "admitted frame");
/// # Ok::<(), AssetError>(())
/// ```
pub struct Validator<'asset> {
    /// Provisional structurally checked container, never externally published before completion.
    asset: Asset<'asset>,
    /// Next byte for whole-container CRC, skipping the header's CRC field.
    global_offset: usize,
    /// Uncomplemented whole-container CRC state.
    global_crc: u32,
    /// Frame currently being checked, or frame count after completion.
    frame: u16,
    /// Encoded offset within the current frame.
    offset: usize,
    /// RLE rows checked within the current frame; raw frames use only offset.
    row: u16,
    /// Uncomplemented checksum for the current encoded frame.
    frame_crc: u32,
    /// Every frame fully checked and accepted.
    done: bool,
    /// First step failure, retained permanently so retries cannot bypass rejection.
    failure: Option<AssetError>,
}
impl Debug for Validator<'_> {
    /// Report admission progress and the first fault to `f`. Never format artwork bytes.
    ///
    /// # Errors
    ///
    /// Return the first sink error. The validator retains its frame and row.
    ///
    /// The board label, fuel spelling and unpublished progress summaries are checked in
    /// [`diagnostic_identifiers_and_decoder_progress_remain_visible`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/src/lib.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("Validator")
            .field("frame", &self.frame)
            .field("row", &self.row)
            .field("done", &self.done)
            .field("failure", &self.failure)
            .finish_non_exhaustive()
    }
}
impl<'asset> Validator<'asset> {
    /// Check `bytes` header/table synchronously and return an incomplete incremental validator.
    /// No data escapes admission yet; dropping the validator has no external side effects.
    ///
    /// # Errors
    /// Rejects invalid headers and table layouts before any row is decoded.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::startup_asset::{AssetError, Validator};
    /// assert!(
    ///     matches!(Validator::new(&[]), Err(AssetError::Limit)),
    ///     "truncated header"
    /// );
    /// ```
    #[inline]
    pub fn new(bytes: &'asset [u8]) -> Result<Self, AssetError> {
        Ok(Self {
            asset: Asset::header(bytes)?,
            global_offset: 32,
            global_crc: crc_update(!0, bytes.get(..28).ok_or(AssetError::Limit)?),
            frame: 0,
            offset: 0,
            row: 0,
            frame_crc: !0,
            done: false,
            failure: None,
        })
    }

    /// Advance bounded validation; returns false while pending and true after full admission.
    /// First failure is latched across future calls and finish; completed calls remain true.
    ///
    /// # Errors
    /// A structural, pixel or checksum failure permanently rejects this validator.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::startup_asset::{AssetError, Validator};
    /// let bytes = include_bytes!(concat!(
    ///     env!("CARGO_MANIFEST_DIR"),
    ///     "/tests/fixtures/red-landscape-v1.easa"
    /// ));
    /// let mut validator = Validator::new(bytes)?;
    /// assert_eq!(
    ///     validator.step(),
    ///     Ok(false),
    ///     "checksum work precedes row checks"
    /// );
    /// while !validator.step()? {}
    /// assert_eq!(validator.step(), Ok(true), "completion stays terminal");
    /// // Corrupt the expected CRC, leaving header fields and the row table intact.
    /// let mut damaged = *bytes;
    /// damaged[28] ^= 1;
    /// let mut rejected = Validator::new(&damaged)?;
    /// assert_eq!(rejected.step(), Err(AssetError::Crc), "checksum mismatch");
    /// assert_eq!(
    ///     rejected.step(),
    ///     Err(AssetError::Crc),
    ///     "failure is permanent"
    /// );
    /// # Ok::<(), AssetError>(())
    /// ```
    #[inline]
    pub fn step(&mut self) -> Result<bool, AssetError> {
        if let Some(error) = self.failure {
            return Err(error);
        }
        let result = self.step_inner();
        if let Err(error) = result {
            self.failure = Some(error);
        }
        result
    }

    /// Advance at most 2048 CRC bytes or four RLE rows and return completion/error.
    /// Partial state on error is quarantined by the public step wrapper's permanent failure latch.
    ///
    /// # Errors
    /// Returns a row, table or checksum error. The caller must latch it and stop.
    ///
    /// A bad frame checksum permanently latches failure in
    /// [`checksum_failure_cannot_be_resumed_into_success`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/startup_asset.rs).
    fn step_inner(&mut self) -> Result<bool, AssetError> {
        if self.done {
            return Ok(true);
        }
        if self.global_offset < self.asset.bytes.len() {
            let end = self
                .global_offset
                .checked_add(2048)
                .ok_or(AssetError::Limit)?
                .min(self.asset.bytes.len());
            self.global_crc = crc_update(
                self.global_crc,
                self.asset.bytes.get(self.global_offset..end).ok_or(AssetError::Limit)?,
            );
            self.global_offset = end;
            if end == self.asset.bytes.len() && !self.global_crc != u32_at(self.asset.bytes, 28) {
                return Err(AssetError::Crc);
            }
            return Ok(false);
        }
        let frame = self.asset.frame(usize::from(self.frame)).ok_or(AssetError::Table)?;
        let width = usize::from(self.asset.geometry.width());
        let height = self.asset.geometry.height();
        if frame.encoding == 0 {
            if frame.payload.len() != FRAME_BYTES {
                return Err(AssetError::Pixels);
            }
            let end = self
                .offset
                .checked_add(2048)
                .ok_or(AssetError::Pixels)?
                .min(frame.payload.len());
            self.frame_crc = crc_update(
                self.frame_crc,
                frame.payload.get(self.offset..end).ok_or(AssetError::Pixels)?,
            );
            self.offset = end;
            if end < frame.payload.len() {
                return Ok(false);
            }
        } else {
            for _ in 0..4_u8 {
                if self.row == height {
                    break;
                }
                let start = self.offset;
                packet_row(frame.payload, &mut self.offset, width, None)?;
                let encoded = frame.payload.get(start..self.offset).ok_or(AssetError::Pixels)?;
                self.frame_crc = crc_update(self.frame_crc, encoded);
                self.row = self.row.checked_add(1).ok_or(AssetError::Pixels)?;
            }
            if self.row < height {
                return Ok(false);
            }
            if self.offset != frame.payload.len() {
                return Err(AssetError::Pixels);
            }
        }
        if !self.frame_crc != frame.crc {
            return Err(AssetError::Crc);
        }
        self.frame = self.frame.checked_add(1).ok_or(AssetError::Table)?;
        self.offset = 0;
        self.row = 0;
        self.frame_crc = !0;
        self.done = usize::from(self.frame) == self.asset.frame_count();
        Ok(self.done)
    }

    /// Return the admitted borrowed asset only after all steps succeed; does not perform more work.
    /// An unfinished validator returns Pixels; a failed validator returns its original failure.
    ///
    /// # Errors
    /// Returns the latched failure or a pixel error until all validation steps have completed.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::startup_asset::{AssetError, Validator};
    /// let bytes = include_bytes!(concat!(
    ///     env!("CARGO_MANIFEST_DIR"),
    ///     "/tests/fixtures/red-landscape-v1.easa"
    /// ));
    /// let mut validator = Validator::new(bytes)?;
    /// assert!(
    ///     matches!(validator.finish(), Err(AssetError::Pixels)),
    ///     "pending is not admission"
    /// );
    /// while !validator.step()? {}
    /// assert_eq!(validator.finish()?.cycle_ms(), 100, "verified end time");
    /// # Ok::<(), AssetError>(())
    /// ```
    #[inline]
    pub const fn finish(&self) -> Result<Asset<'asset>, AssetError> {
        if let Some(error) = self.failure {
            return Err(error);
        }
        if self.done {
            Ok(self.asset)
        } else {
            Err(AssetError::Pixels)
        }
    }
}
