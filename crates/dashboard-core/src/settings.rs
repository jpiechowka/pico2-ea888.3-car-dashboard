//! Versioned settings journal shared by host fault injection and the flash owner.
//!
//! Two sectors, eight records each, separate data/commit program pages. CRC is
//! corruption detection, not authentication or a guarantee against any brownout.
//!
//! # Examples
//!
//! ```rust
//! use dashboard_core::render::FpsMode;
//! use dashboard_core::settings::Settings;
//! let old = Settings::new(0, 40, true, FpsMode::Average);
//! assert_eq!(
//!     old.map(|settings| settings.for_boot().brightness()),
//!     Some(100),
//!     "boot at full brightness"
//! );
//! ```
use core::fmt;

use self::region::Range;
use crate::redraw::FpsMode;

pub mod save_queue;
/// Coalesced settings requests and persistence retries. Retain the original import and documentation path.
#[doc(inline)]
pub use self::save_queue as policy;
pub mod region;

/// Byte widths fit in both the slice and physical-offset domains.
const PAGE_BYTES: u16 = 256;
/// Physical flash program page size in bytes.
pub const PAGE_SIZE: usize = usize::from(PAGE_BYTES);
/// One erase sector spans sixteen physical program pages.
const SECTOR_BYTES: u16 = 16 * PAGE_BYTES;
/// Physical flash erase sector size in bytes.
pub const SECTOR_SIZE: usize = usize::from(SECTOR_BYTES);
/// Journal storage relative to the beginning of the first sector, in bytes.
const STORAGE_BYTES: u16 = 2 * SECTOR_BYTES;
/// Two-sector journal reservation size in bytes.
pub const STORAGE_SIZE: usize = usize::from(STORAGE_BYTES);
/// Each record has one data page and one commit page.
const RECORD_BYTES: u16 = 2 * PAGE_BYTES;
/// Record slots per erase sector.
const PER_SECTOR: u8 = 8;
/// Total slots, also the width of the erased-slot mask.
const RECORDS: u8 = 2 * PER_SECTOR;

/// Whole records must exactly fill a sector so rollover never crosses an erase boundary.
const _: () = assert!(
    u16::from(PER_SECTOR) * RECORD_BYTES == SECTOR_BYTES,
    "whole record slots must fill each sector"
);
/// The erased-slot mask must address every record.
const _: () = assert!(u32::from(RECORDS) == u16::BITS, "one bit per slot");

/// Validated legacy-compatible preference payload; boot normalization resets brightness only.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::render::FpsMode;
/// use dashboard_core::settings::Settings;
/// let old = Settings::new(0, 40, true, FpsMode::Average);
/// assert_eq!(
///     old.map(Settings::restore_brightness),
///     Some(40),
///     "legacy restore value"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    /// Legacy persisted brightness percent in 0..=100; current boot always normalizes to 100.
    brightness: u8,
    /// Legacy nonzero restore brightness percent in 1..=100, normalized to 100 at boot.
    restore_brightness: u8,
    /// Physical dashboard boost preference: true PSI, false bar; fixed widget units ignore it.
    boost_psi: bool,
    /// Software-transfer FPS display mode.
    fps: FpsMode,
}
impl Default for Settings {
    /// Returns Full/100% brightness, bar boost preference and FPS display Off.
    ///
    /// The default brightness fields both encode full scale.
    /// See [`default_pages_reject_corruption`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/settings.rs).
    #[inline]
    fn default() -> Self {
        Self {
            brightness: 100,
            restore_brightness: 100,
            boost_psi: false,
            fps: FpsMode::Off,
        }
    }
}
impl Settings {
    /// Retain the journal format and durable unit/FPS choices, but always boot
    /// fully lit. Runtime brightness changes no longer schedule flash writes.
    /// Returns `self` with both legacy brightness fields set to 100, preserving unit/FPS preferences.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::render::FpsMode;
    /// use dashboard_core::settings::Settings;
    /// let old = Settings::new(0, 40, true, FpsMode::Average);
    /// let boot = Settings::for_boot(old.unwrap_or_default());
    /// assert_eq!(
    ///     Some(boot),
    ///     Settings::new(100, 100, true, FpsMode::Average),
    ///     "preserve units and FPS"
    /// );
    /// ```
    #[must_use = "use the normalized boot settings"]
    #[inline]
    pub const fn for_boot(self) -> Self {
        Self {
            brightness: 100,
            restore_brightness: 100,
            ..self
        }
    }

    /// Returns validated settings from `brightness` percent 0..=100, nonzero
    /// `restore_brightness` percent 1..=100, `boost_psi` preference and `fps` mode.
    /// Invalid brightness ranges return `None`; no persistence or boot normalization occurs.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::render::FpsMode;
    /// use dashboard_core::settings::Settings;
    /// let old = Settings::new(0, 40, true, FpsMode::Average);
    /// assert_eq!(old.map(Settings::brightness), Some(0), "off is valid");
    /// assert_eq!(
    ///     Settings::new(50, 0, false, FpsMode::Off),
    ///     None,
    ///     "restore must be nonzero"
    /// );
    /// ```
    #[must_use = "check both brightness ranges"]
    #[inline]
    pub fn new(
        brightness: u8,
        restore_brightness: u8,
        boost_psi: bool,
        fps: FpsMode,
    ) -> Option<Self> {
        (brightness <= 100 && (1..=100).contains(&restore_brightness)).then_some(Self {
            brightness,
            restore_brightness,
            boost_psi,
            fps,
        })
    }

    /// Returns `self`'s legacy brightness percentage, 0..=100.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::settings::Settings;
    /// use dashboard_core::render::FpsMode;
    /// let old=Settings::new(0,40,true,FpsMode::Average);
    /// assert!(matches!(old,Some(settings) if Settings::brightness(settings)==0),"off before boot");
    /// ```
    #[must_use = "inspect the legacy brightness percent"]
    #[inline]
    pub const fn brightness(self) -> u8 { self.brightness }

    /// Returns `self`'s legacy nonzero restore percentage, 1..=100.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::settings::Settings;
    /// use dashboard_core::render::FpsMode;
    /// let old=Settings::new(0,40,true,FpsMode::Average);
    /// assert!(matches!(old,Some(settings) if Settings::restore_brightness(settings)==40),"nonzero restore");
    /// ```
    #[must_use = "inspect the nonzero restore preference"]
    #[inline]
    pub const fn restore_brightness(self) -> u8 { self.restore_brightness }

    /// Returns whether `self` selects PSI for the dashboard's `FollowBoost` preference.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::settings::Settings;
    /// use dashboard_core::render::FpsMode;
    /// let old=Settings::new(0,40,true,FpsMode::Average);
    /// assert!(matches!(old,Some(settings) if Settings::boost_psi(settings)),"PSI preference");
    /// ```
    #[must_use = "apply the selected boost units"]
    #[inline]
    pub const fn boost_psi(self) -> bool { self.boost_psi }

    /// Returns `self`'s software-transfer FPS display mode.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::settings::Settings;
    /// use dashboard_core::render::FpsMode;
    /// let old=Settings::new(0,40,true,FpsMode::Average);
    /// assert!(matches!(old,Some(settings) if Settings::fps(settings)==FpsMode::Average),"average transfer rate");
    /// ```
    #[must_use = "use the configured display mode"]
    #[inline]
    pub const fn fps(self) -> FpsMode { self.fps }

    /// Returns `self` as the frozen four-byte v1 payload: brightness, restore, canonical
    /// unit boolean and FPS code 0..3. Does not normalize legacy brightness.
    ///
    /// The default payload stores 100, 100, 0, 0.
    /// See [`default_pages_reject_corruption`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/settings.rs).
    const fn bytes(self) -> [u8; 4] {
        [
            self.brightness,
            self.restore_brightness,
            u8::from(self.boost_psi),
            match self.fps {
                FpsMode::Off => 0,
                FpsMode::Instant => 1,
                FpsMode::Average => 2,
                FpsMode::Combined => 3,
            },
        ]
    }

    /// Returns validated settings from exact four-byte `bytes`, or `None` for wrong
    /// width, noncanonical unit/FPS codes or brightness outside admitted ranges.
    ///
    /// Restore brightness zero is rejected.
    /// See [`default_pages_reject_corruption`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/settings.rs).
    fn decode(bytes: &[u8]) -> Option<Self> {
        let [brightness, restore, unit, fps_code] = *bytes else {
            return None;
        };
        let fps = match fps_code {
            0 => FpsMode::Off,
            1 => FpsMode::Instant,
            2 => FpsMode::Average,
            3 => FpsMode::Combined,
            _ => return None,
        };
        if unit > 1 {
            return None;
        }
        Self::new(brightness, restore, unit != 0, fps)
    }
}

/// All offsets are relative to the reserved 8192-byte area. A hardware adapter
/// must enforce this range and exclusive access itself; never expose raw FLASH.
///
/// # Examples
///
/// Read from an in-memory model with the same address limits as the journal.
///
/// ```rust
/// use dashboard_core::settings::{JournalImage, STORAGE_SIZE, Storage};
/// let mut bytes = [255; STORAGE_SIZE];
/// let mut image = JournalImage::new(&mut bytes);
/// let mut first = [0];
/// assert_eq!(
///     Storage::read(&mut image, 0, &mut first),
///     Ok(()),
///     "read first byte"
/// );
/// assert_eq!(first, [255], "initial erased byte");
/// ```
pub trait Storage {
    /// Adapter read/program/erase failure retained unchanged by the journal.
    type Error;
    /// Reads reservation-relative `offset` into all of `out`, returning unit on success.
    /// `self` must enforce bounds/exclusion; errors may leave a partial untrusted output.
    ///
    /// # Errors
    ///
    /// Adapter bounds and I/O errors leave the output untrusted.
    ///
    /// # Examples
    ///
    /// Check the last byte in an erased memory image.
    ///
    /// ```rust
    /// use dashboard_core::settings::{ImageError, JournalImage, STORAGE_SIZE, Storage};
    /// let mut bytes = [255; STORAGE_SIZE];
    /// let mut image = JournalImage::new(&mut bytes);
    /// let mut byte = [0];
    /// assert_eq!(
    ///     Storage::read(&mut image, 8191, &mut byte),
    ///     Ok(()),
    ///     "last byte"
    /// );
    /// assert_eq!(
    ///     Storage::read(&mut image, 8192, &mut byte),
    ///     Err(ImageError::Range),
    ///     "out of bounds"
    /// );
    /// ```
    fn read(
        &mut self,
        offset: u32,
        out: &mut [u8],
    ) -> Result<(), Self::Error>;
    /// Programs complete `page` at page-aligned reservation-relative `offset`, returning
    /// unit after adapter completion. Caller erases/verifies separately; errors may leave
    /// partial programming. `self` owns flash/XIP/core/IRQ exclusion.
    ///
    /// # Errors
    ///
    /// A layout, access or I/O error can leave partially programmed bytes. Reinspect before retrying.
    ///
    /// # Examples
    ///
    /// This in-memory adapter refuses to program a used page.
    ///
    /// ```rust
    /// use dashboard_core::settings::{ImageError, JournalImage, PAGE_SIZE, STORAGE_SIZE, Storage};
    /// let mut bytes = [255; STORAGE_SIZE];
    /// let mut image = JournalImage::new(&mut bytes);
    /// let page = [0; PAGE_SIZE];
    /// assert_eq!(Storage::program(&mut image, 0, &page), Ok(()), "blank page");
    /// assert_eq!(
    ///     Storage::program(&mut image, 0, &page),
    ///     Err(ImageError::Occupied),
    ///     "no second program"
    /// );
    /// ```
    fn program(
        &mut self,
        offset: u32,
        page: &[u8; PAGE_SIZE],
    ) -> Result<(), Self::Error>;
    /// Erases one sector at aligned reservation-relative `offset`, returning unit after
    /// adapter completion. Errors may partially erase; `self` owns exclusive flash access.
    ///
    /// # Errors
    ///
    /// Misalignment, bounds or I/O errors invalidate the erase result. A partial erase is possible.
    ///
    /// # Examples
    ///
    /// Erase a previously programmed sector in the memory model.
    ///
    /// ```rust
    /// use dashboard_core::settings::{ImageError, JournalImage, PAGE_SIZE, STORAGE_SIZE, Storage};
    /// let mut bytes = [255; STORAGE_SIZE];
    /// let mut image = JournalImage::new(&mut bytes);
    /// assert_eq!(
    ///     Storage::program(&mut image, 0, &[0; PAGE_SIZE]),
    ///     Ok(()),
    ///     "program"
    /// );
    /// assert_eq!(
    ///     Storage::erase(&mut image, 1),
    ///     Err(ImageError::Range),
    ///     "unaligned"
    /// );
    /// assert_eq!(Storage::erase(&mut image, 0), Ok(()), "erase");
    /// assert_eq!(bytes.first(), Some(&255), "blank again");
    /// ```
    fn erase(
        &mut self,
        offset: u32,
    ) -> Result<(), Self::Error>;
}

/// Failure to operate on an offline journal image. No device I/O is possible.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::settings::{ImageError, JournalImage, STORAGE_SIZE, Storage};
/// let mut bytes = [255; STORAGE_SIZE];
/// let mut image = JournalImage::new(&mut bytes);
/// assert_eq!(
///     Storage::erase(&mut image, 1),
///     Err(ImageError::Range),
///     "unaligned sector"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageError {
    /// A zero-length, misaligned or out-of-reservation operation.
    Range,
    /// Attempted to program a page that still contains non-erased bytes.
    Occupied,
}

/// Exclusive view of a two-sector RAM image for offline inspection and replay.
///
/// The caller owns all bytes. Creating a view never initializes or erases them.
/// Only explicit mutable storage operations or [`save`] can change this slice.
/// This models successful whole-page operations, not power loss, locking or physical timing.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::settings::{JournalImage, PAGE_SIZE, STORAGE_SIZE, Settings, load, save};
/// let mut bytes = [255; STORAGE_SIZE];
/// let mut image = JournalImage::new(&mut bytes);
/// assert_eq!(
///     save(&mut image, Settings::default()).map(|record| record.generation),
///     Ok(1),
///     "first save"
/// );
/// bytes.copy_within(0..PAGE_SIZE, 512);
/// let mut torn = JournalImage::new(&mut bytes);
/// assert_eq!(
///     load(&mut torn).map(|scan| {
///         (
///             scan.latest().map(|record| record.generation),
///             scan.invalid_records(),
///         )
///     }),
///     Ok((Some(1), 1)),
///     "surviving record and torn slot"
/// );
/// ```
pub struct JournalImage<'image> {
    /// Caller-owned snapshot, exactly the size of the settings reservation.
    bytes: &'image mut [u8; STORAGE_SIZE],
}

impl<'image> JournalImage<'image> {
    /// Returns a view borrowing exactly the supplied journal `bytes` until their last use.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::settings::{JournalImage, STORAGE_SIZE, load};
    /// let mut bytes = [255; STORAGE_SIZE];
    /// let mut image = JournalImage::new(&mut bytes);
    /// assert_eq!(
    ///     load(&mut image).map(|scan| scan.latest()),
    ///     Ok(None),
    ///     "blank journal"
    /// );
    /// ```
    #[must_use = "use the view to inspect or explicitly update the caller-owned journal"]
    #[inline]
    pub const fn new(bytes: &'image mut [u8; STORAGE_SIZE]) -> Self { Self { bytes } }

    /// Returns the image slice for `range` using the checked physical-to-relative conversion.
    ///
    /// # Errors
    ///
    /// Rejects an absent, unrepresentable or out-of-image range before mutation.
    ///
    /// A page at offset one is rejected before modification.
    /// See [`offline_recovery_preserves_committed_preferences`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/settings.rs).
    fn window(
        &mut self,
        range: Option<Range>,
    ) -> Result<&mut [u8], ImageError> {
        let admitted = range.ok_or(ImageError::Range)?;
        let relative = |physical: u32| {
            physical
                .checked_sub(region::BASE)
                .and_then(|offset| usize::try_from(offset).ok())
                .ok_or(ImageError::Range)
        };
        self.bytes
            .get_mut(relative(admitted.start())?..relative(admitted.end())?)
            .ok_or(ImageError::Range)
    }
}
impl fmt::Debug for JournalImage<'_> {
    /// Returns the result of formatting the length into `f` without dumping the image.
    ///
    /// # Errors
    ///
    /// Propagates formatting failures.
    ///
    /// The fixture shows the reservation length without exposing the journal magic.
    /// See [`offline_recovery_preserves_committed_preferences`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/settings.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("JournalImage")
            .field("bytes", &self.bytes.len())
            .finish_non_exhaustive()
    }
}
impl Storage for JournalImage<'_> {
    /// Layout or erased-page failure before any modification.
    type Error = ImageError;

    /// Reads the requested nonempty byte span at `offset` into `out`, returning unit on success.
    ///
    /// # Errors
    ///
    /// An invalid range leaves `out` unchanged.
    ///
    /// An invalid final offset leaves a sentinel byte unchanged.
    /// See [`offline_recovery_preserves_committed_preferences`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/settings.rs).
    #[inline]
    fn read(
        &mut self,
        offset: u32,
        out: &mut [u8],
    ) -> Result<(), Self::Error> {
        let source = self.window(Range::read(offset, out.len()))?;
        out.copy_from_slice(source);
        Ok(())
    }

    /// Copies `page` into an erased page at aligned `offset` and returns unit.
    ///
    /// # Errors
    ///
    /// Misaligned, unreserved or occupied destinations fail without changing bytes.
    ///
    /// A committed data page cannot be overwritten without erasing its sector.
    /// See [`offline_recovery_preserves_committed_preferences`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/settings.rs).
    #[inline]
    fn program(
        &mut self,
        offset: u32,
        page: &[u8; PAGE_SIZE],
    ) -> Result<(), Self::Error> {
        let destination = self.window(Range::program(offset))?;
        if !erased(destination) {
            return Err(ImageError::Occupied);
        }
        destination.copy_from_slice(page);
        Ok(())
    }

    /// Fills one sector at aligned `offset` with erased bytes and returns unit.
    ///
    /// # Errors
    ///
    /// Misaligned or unreserved sectors fail before mutation.
    ///
    /// Erasing the second sector leaves the first generation readable.
    /// See [`offline_recovery_preserves_committed_preferences`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/settings.rs).
    #[inline]
    fn erase(
        &mut self,
        offset: u32,
    ) -> Result<(), Self::Error> {
        self.window(Range::erase(offset))?.fill(255);
        Ok(())
    }
}

/// Journal admission or transaction failure; write errors do not prove no write occurred.
///
/// # Examples
///
/// Two committed copies of generation one are ambiguous.
///
/// ```rust
/// use dashboard_core::settings::{Error, JournalImage, STORAGE_SIZE, Settings, load, save};
/// let mut bytes = [255; STORAGE_SIZE];
/// let mut image = JournalImage::new(&mut bytes);
/// assert_eq!(
///     save(&mut image, Settings::default()).map(|record| record.generation),
///     Ok(1),
///     "first save"
/// );
/// bytes.copy_within(0..512, 512);
/// let mut copied = JournalImage::new(&mut bytes);
/// assert_eq!(
///     load(&mut copied),
///     Err(Error::Ambiguous),
///     "duplicate generation"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error<E> {
    /// Underlying storage operation failed.
    Storage(
        /// Original adapter error, possibly after partial effects.
        E,
    ),
    /// Erase/program/commit readback failed exact equality or envelope admission.
    Readback,
    /// More than one valid record claims the same generation.
    Ambiguous,
    /// Structurally intact unsupported envelope blocks reading/mutation through this version.
    Unsupported,
    /// Latest valid generation cannot be incremented without wrapping.
    Exhausted,
}
/// Fully committed journal record with a nonzero generation.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::settings::{Record,Settings};
/// use dashboard_core::render::FpsMode;
/// let legacy=Settings::new(0,50,true,FpsMode::Instant);
/// assert!(matches!(legacy,Some(settings) if Record{generation:1,settings}.settings.for_boot().brightness()==100),"boot normalization");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Record {
    /// Checked monotonic generation; zero is invalid on storage admission.
    pub generation: u64,
    /// Validated preference payload, retaining legacy brightness bytes.
    pub settings: Settings,
}
/// Complete bounded journal scan, preserving free-slot and corruption evidence for saving.
///
/// # Examples
///
/// Erased slots never count as torn writes.
///
/// ```rust
/// use dashboard_core::settings::{JournalImage, STORAGE_SIZE, Scan, load};
/// let mut bytes = [255; STORAGE_SIZE];
/// let mut image = JournalImage::new(&mut bytes);
/// let scan: Result<Scan, _> = load(&mut image);
/// assert_eq!(
///     scan.map(|found| (found.latest(), found.invalid_records())),
///     Ok((None, 0)),
///     "empty journal"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scan {
    /// Valid record with greatest generation, or absent if no committed record survives.
    latest: Option<Record>,
    /// Nonempty rejected/torn records, at most sixteen; erased slots do not count.
    invalid_records: u8,
    /// Physical record index of `latest`, absent when no valid record exists.
    latest_slot: Option<usize>,
    /// One bit per completely erased two-page record slot.
    erased: u16,
}

impl Scan {
    /// Return the highest committed generation, or `None` if no valid entry survived.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::settings::{JournalImage, STORAGE_SIZE, Scan, Settings, load, save};
    /// let mut bytes = [255; STORAGE_SIZE];
    /// let mut image = JournalImage::new(&mut bytes);
    /// let saved = save(&mut image, Settings::default());
    /// assert!(saved.is_ok(), "first save committed");
    /// let latest = load(&mut image).map(Scan::latest);
    /// assert_eq!(latest, saved.map(Some), "committed record");
    /// ```
    #[inline]
    #[must_use = "Only committed settings are eligible for restoration."]
    pub const fn latest(self) -> Option<Record> { self.latest }

    /// Return the number of nonempty rejected slots, from zero to sixteen.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::settings::{JournalImage, STORAGE_SIZE, Scan, load};
    /// let mut bytes = [255; STORAGE_SIZE];
    /// bytes[0] = 0;
    /// let mut image = JournalImage::new(&mut bytes);
    /// assert_eq!(
    ///     load(&mut image).map(Scan::invalid_records),
    ///     Ok(1),
    ///     "one torn slot"
    /// );
    /// ```
    #[inline]
    #[must_use = "Report damage independently of the surviving settings."]
    pub const fn invalid_records(self) -> u8 { self.invalid_records }
}

/// CRC-32/ISO-HDLC: reflected 0x04C11DB7, init/xorout FFFFFFFF.
///
/// Returns the checksum of `bytes`, zero for empty input; this detects corruption
/// and is not authentication. Implementation uses reflected polynomial 0xEDB88320.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::settings::crc32;
/// assert_eq!(crc32(b"123456789"), 0xCBF4_3926, "ISO-HDLC check vector");
/// assert_eq!(crc32(&[]), 0, "empty input");
/// ```
#[must_use = "compare the checksum with the stored value"]
#[inline]
pub fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0_u8..8 {
            crc = (crc >> 1_u32) ^ (0xEDB8_8320 & 0_u32.wrapping_sub(crc & 1));
        }
    }
    !crc
}
/// Returns whether every byte in `bytes` is erased 0xFF; empty input is vacuously erased.
///
/// An all-ones page is erased. A data page is occupied.
/// See [`default_pages_reject_corruption`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/settings.rs).
fn erased(bytes: &[u8]) -> bool { bytes.iter().all(|byte| *byte == 255) }
/// Returns canonical `(data, commit)` pages for `record`, with 0xFF padding and linked
/// CRC/generation fields. Caller supplies a nonzero generation; this encoder performs no I/O.
///
/// Generation one uses separate data and commit pages.
/// See [`default_pages_reject_corruption`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/settings.rs).
fn encode(record: Record) -> ([u8; PAGE_SIZE], [u8; PAGE_SIZE]) {
    let mut data = [255; PAGE_SIZE];
    data[..4].copy_from_slice(b"EA88");
    data[4..6].copy_from_slice(&1_u16.to_le_bytes());
    data[6..8].copy_from_slice(&4_u16.to_le_bytes());
    data[8..16].copy_from_slice(&record.generation.to_le_bytes());
    data[16..20].copy_from_slice(&record.settings.bytes());
    // Stable envelope: checksum position/coverage never depends on schema or
    // payload length, so future longer schemas can be recognized and protected.
    let checksum = crc32(&data[..252]);
    data[252..].copy_from_slice(&checksum.to_le_bytes());
    let mut commit = [255; PAGE_SIZE];
    commit[..4].copy_from_slice(b"CMT1");
    commit[4..12].copy_from_slice(&record.generation.to_le_bytes());
    commit[12..16].copy_from_slice(&checksum.to_le_bytes());
    let commit_crc = crc32(&commit[..16]);
    commit[16..20].copy_from_slice(&commit_crc.to_le_bytes());
    (data, commit)
}

/// A structurally intact unsupported envelope blocks mutation, so downgrade
/// cannot silently replace a newer schema. Ordinary corrupt/torn slots are inert.
///
/// Returns a committed record from paired `data`/`commit` pages when magic, CRC,
/// generation, reserved bytes and v1 settings agree; corrupt/torn bytes return `Ok(None)`.
///
/// # Errors
///
/// Returns `Err(())` only for an otherwise structurally intact nonzero-generation
/// envelope whose schema/payload-width marker differs from supported v1/four bytes.
///
/// Flipping any one commit or data bit invalidates the pair.
/// See [`default_pages_reject_corruption`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/settings.rs).
fn decode(
    data: &[u8; PAGE_SIZE],
    commit: &[u8; PAGE_SIZE],
) -> Result<Option<Record>, ()> {
    if &data[..4] != b"EA88"
        || &commit[..4] != b"CMT1"
        || crc32(&data[..252]).to_le_bytes() != data[252..]
        || crc32(&commit[..16]).to_le_bytes() != commit[16..20]
        || data[8..16] != commit[4..12]
        || data[252..] != commit[12..16]
        || !erased(&commit[20..])
    {
        return Ok(None);
    }
    let (_, body) = data.split_at(8);
    let (generation_bytes, _payload) = body.split_first_chunk::<8>().ok_or(())?;
    let generation = u64::from_le_bytes(*generation_bytes);
    if generation == 0 {
        return Ok(None);
    }
    if data[4..8] != [1, 0, 4, 0] {
        return Err(());
    }
    if !erased(&data[20..252]) {
        return Ok(None);
    }
    Ok(Settings::decode(&data[16..20]).map(|settings| Record { generation, settings }))
}

/// Returns a complete scan of sixteen record slots through exclusively owned `storage`.
///
/// Selects greatest valid generation, counts nonempty corrupt records and records erased
/// slots. Read-only; no defaults are written and no corruption is erased.
///
/// # Errors
///
/// Any storage error, intact unsupported schema or duplicate valid generation fails the whole scan.
///
/// # Examples
///
/// Duplicate a valid slot to simulate conflicting generations.
///
/// ```rust
/// use dashboard_core::settings::{Error, JournalImage, STORAGE_SIZE, Settings, load, save};
/// let mut bytes = [255; STORAGE_SIZE];
/// let mut image = JournalImage::new(&mut bytes);
/// assert_eq!(
///     load(&mut image).map(|scan| scan.latest()),
///     Ok(None),
///     "erased"
/// );
/// assert_eq!(
///     save(&mut image, Settings::default()).map(|record| record.generation),
///     Ok(1),
///     "first save"
/// );
/// bytes.copy_within(0..512, 512);
/// let mut copied = JournalImage::new(&mut bytes);
/// assert_eq!(
///     load(&mut copied),
///     Err(Error::Ambiguous),
///     "duplicate generation"
/// );
/// ```
#[inline]
pub fn load<S>(storage: &mut S) -> Result<Scan, Error<S::Error>>
where
    S: Storage,
{
    let mut scan = Scan {
        latest: None,
        invalid_records: 0,
        latest_slot: None,
        erased: 0,
    };
    let mut generations = [0_u64; usize::from(RECORDS)];
    let (mut data, mut commit) = ([0; PAGE_SIZE], [0; PAGE_SIZE]);
    for (slot, seen_generation) in (0..RECORDS).zip(&mut generations) {
        let offset = u32::from(slot).strict_mul(u32::from(RECORD_BYTES));
        storage.read(offset, &mut data).map_err(Error::Storage)?;
        storage
            .read(offset.strict_add(u32::from(PAGE_BYTES)), &mut commit)
            .map_err(Error::Storage)?;
        if erased(&data) && erased(&commit) {
            scan.erased |= 1_u16.strict_shl(u32::from(slot));
            continue;
        }
        if let Some(record) = decode(&data, &commit).map_err(|()| Error::Unsupported)? {
            *seen_generation = record.generation;
            if scan.latest.is_none_or(|latest| record.generation > latest.generation) {
                scan.latest = Some(record);
                scan.latest_slot = Some(usize::from(slot));
            }
        } else {
            scan.invalid_records = scan.invalid_records.strict_add(1);
        }
    }
    let mut remaining = generations.as_slice();
    while let Some((&generation, rest)) = remaining.split_first() {
        if generation != 0 && rest.contains(&generation) {
            return Err(Error::Ambiguous);
        }
        remaining = rest;
    }
    Ok(scan)
}

/// One immutable transaction, including readback. Does not feed the watchdog,
/// retry a failed operation, or clear an old valid sector before the new commit.
///
/// Returns the verified record for `settings` using exclusively owned `storage`.
/// Equal latest settings return the existing record without mutation. Otherwise uses
/// an erased record slot, or erases the sector not containing the latest valid record,
/// then writes/verifies data before commit and reverifies their pairing.
///
/// # Errors
///
/// Admission/exhaustion errors precede writes; storage/readback errors can follow partial
/// writes or an already durable commit. Reinspect before an explicit retry; no automatic retry occurs.
///
/// # Examples
///
/// An unchanged preference needs no new slot. A duplicated generation prevents another save.
///
/// ```rust
/// use dashboard_core::settings::{Error, JournalImage, STORAGE_SIZE, Settings, save};
/// let mut bytes = [255; STORAGE_SIZE];
/// let mut image = JournalImage::new(&mut bytes);
/// assert_eq!(
///     save(&mut image, Settings::default()).map(|record| record.generation),
///     Ok(1),
///     "first save"
/// );
/// assert_eq!(
///     save(&mut image, Settings::default()).map(|record| record.generation),
///     Ok(1),
///     "unchanged"
/// );
/// bytes.copy_within(0..512, 512);
/// let mut copied = JournalImage::new(&mut bytes);
/// assert_eq!(
///     save(&mut copied, Settings::default()),
///     Err(Error::Ambiguous),
///     "no mutation"
/// );
/// ```
#[inline]
pub fn save<S>(
    storage: &mut S,
    settings: Settings,
) -> Result<Record, Error<S::Error>>
where
    S: Storage,
{
    let scan = load(storage)?;
    if let Some(latest) = scan.latest
        && latest.settings == settings
    {
        return Ok(latest);
    }
    let generation = scan
        .latest
        .map_or(0, |latest| latest.generation)
        .checked_add(1)
        .ok_or(Error::Exhausted)?;
    let active = scan.latest_slot.is_some_and(|index| index >= usize::from(PER_SECTOR));
    let free = |second: bool| {
        let start = if second { PER_SECTOR } else { 0 };
        (start..start.strict_add(PER_SECTOR)).find(|&slot| scan.erased & 1_u16.strict_shl(u32::from(slot)) != 0)
    };
    let slot = if let Some(slot) = free(active).or_else(|| free(!active)) {
        slot
    } else {
        let second = scan.latest.is_some() && !active;
        let base = if second { u32::from(SECTOR_BYTES) } else { 0 };
        storage.erase(base).map_err(Error::Storage)?;
        let mut page = [0; PAGE_SIZE];
        for position in (base..base.strict_add(u32::from(SECTOR_BYTES))).step_by(PAGE_SIZE) {
            storage.read(position, &mut page).map_err(Error::Storage)?;
            if !erased(&page) {
                return Err(Error::Readback);
            }
        }
        if second { PER_SECTOR } else { 0 }
    };
    let record = Record { generation, settings };
    let (data, commit) = encode(record);
    let offset = u32::from(slot).strict_mul(u32::from(RECORD_BYTES));
    let mut readback = [0; PAGE_SIZE];
    // Recheck both destination pages even if the scan/erase said they were free.
    for position in [offset, offset.strict_add(u32::from(PAGE_BYTES))] {
        storage.read(position, &mut readback).map_err(Error::Storage)?;
        if !erased(&readback) {
            return Err(Error::Readback);
        }
    }
    storage.program(offset, &data).map_err(Error::Storage)?;
    storage.read(offset, &mut readback).map_err(Error::Storage)?;
    if readback != data {
        return Err(Error::Readback);
    }
    storage
        .program(offset.strict_add(u32::from(PAGE_BYTES)), &commit)
        .map_err(Error::Storage)?;
    storage
        .read(offset.strict_add(u32::from(PAGE_BYTES)), &mut readback)
        .map_err(Error::Storage)?;
    if readback != commit {
        return Err(Error::Readback);
    }
    // Read both pages again after commit, since both define durable success.
    let mut committed_data = [0; PAGE_SIZE];
    storage.read(offset, &mut committed_data).map_err(Error::Storage)?;
    if decode(&committed_data, &readback) != Ok(Some(record)) {
        return Err(Error::Readback);
    }
    Ok(record)
}

#[cfg(test)]
/// Offline v1 byte integrity checks without device access.
mod tests {
    extern crate alloc;
    use self::alloc::format;
    use super::{
        ImageError,
        JournalImage,
        PAGE_SIZE,
        Record,
        STORAGE_SIZE,
        Settings,
        Storage as _,
        decode,
        encode,
        erased,
        load,
        save,
    };

    /// Exercises bounds, one-way programming and a torn follow-up slot.
    ///
    /// # Panics
    ///
    /// Panics if failure mutates bytes, diagnostics expose content, or recovery loses generation one.
    #[test]
    fn offline_recovery_preserves_committed_preferences() {
        let mut bytes = [255; STORAGE_SIZE];
        let mut image = JournalImage::new(&mut bytes);
        let mut sentinel = [77];
        assert_eq!(image.read(8192, &mut sentinel), Err(ImageError::Range));
        assert_eq!(sentinel, [77]);
        assert_eq!(image.program(1, &[0; PAGE_SIZE]), Err(ImageError::Range));
        assert_eq!(image.erase(1), Err(ImageError::Range));
        let settings = Settings::default();
        let first = Record {
            settings,
            generation: 1,
        };
        assert_eq!(save(&mut image, settings), Ok(first));
        assert_eq!(image.program(0, &[0; PAGE_SIZE]), Err(ImageError::Occupied));
        let description = format!("{image:?}");
        assert!(description.contains("8192"));
        assert!(!description.contains("69, 65, 56, 56"));
        let (data, _commit) = encode(Record {
            settings,
            generation: 2,
        });
        assert_eq!(image.program(4096, &data), Ok(()));
        assert_eq!(
            load(&mut image).map(|scan| (scan.latest, scan.invalid_records)),
            Ok((Some(first), 1))
        );
        assert_eq!(image.erase(4096), Ok(()));
        assert_eq!(
            load(&mut image).map(|scan| (scan.latest, scan.invalid_records)),
            Ok((Some(first), 0))
        );
    }

    /// Verifies payload codes and corruption rejection across both program pages.
    ///
    /// # Panics
    ///
    /// Panics if a valid record fails to round-trip, a zero restore value passes or a changed bit is accepted.
    #[test]
    fn default_pages_reject_corruption() {
        let settings = Settings::default();
        assert_eq!(settings.bytes(), [100, 100, 0, 0]);
        assert_eq!(Settings::decode(&[100, 0, 0, 0]), None);
        let record = Record {
            settings,
            generation: 1,
        };
        let (data, commit) = encode(record);
        assert_eq!(&data[16..20], &[100, 100, 0, 0]);
        assert_eq!(decode(&data, &commit), Ok(Some(record)));
        assert!(erased(&[255; PAGE_SIZE]));
        assert!(!erased(&data));
        for index in 0..PAGE_SIZE {
            for bit in 0..u8::BITS {
                let mask = 1_u8.strict_shl(bit);
                let mut damaged_data = data;
                let mut damaged_commit = commit;
                let target = damaged_data.get_mut(index).zip(damaged_commit.get_mut(index));
                assert!(target.is_some());
                if let Some((payload, seal)) = target {
                    *payload ^= mask;
                    *seal ^= mask;
                }
                assert_eq!(decode(&damaged_data, &commit), Ok(None), "data {index} bit {bit}");
                assert_eq!(decode(&data, &damaged_commit), Ok(None), "commit {index} bit {bit}");
            }
        }
    }
}
