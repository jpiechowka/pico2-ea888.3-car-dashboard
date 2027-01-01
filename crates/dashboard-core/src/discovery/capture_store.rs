//! Bounded opaque capture journal. Hardware adapters own flash exclusion.
//!
//! # Examples
//!
//! ```rust
//! use dashboard_core::discovery::capture_store::crc32;
//! assert_eq!(crc32(b"123456789"), 0xCBF4_3926, "standard check vector");
//! ```
use core::fmt;
use core::future::{poll_fn, ready};
use core::task::Poll;

use dashboard_config::crc_update;

/// Flash program-page and journal-envelope size in bytes.
pub const PAGE_BYTES: usize = 256;
/// Flash erase-sector size in bytes; operations never combine sectors.
pub const SECTOR_BYTES: usize = 4096;
/// Bytes per physical copy: three sectors including header, payload and final commit page.
pub const COPY_BYTES: usize = 12288;
/// Bytes per logical slot, containing two independently committed copies.
pub const SLOT_BYTES: usize = 24576;
/// Physical flash byte offset of the four-slot reservation; excludes the XIP base address.
pub const FLASH_OFFSET: u32 = 0x001E_6000;
/// Maximum opaque capture payload length in bytes; journal does not interpret payload schema.
pub const PAYLOAD_MAX: usize = 8192;
/// Number of logical slots; valid public slot indices are 0..4.
pub const SLOT_COUNT: u8 = 4;

/// Exact byte length of a journal-only backup, with both copies of every slot.
pub const JOURNAL_BYTES: usize = SLOT_BYTES.strict_mul(usize::from(SLOT_COUNT));

/// Run journal operations on the same immutable all-erased image without device access.
///
/// An empty slot has no committed generation. See
/// [`journal_image_matches_ram_and_never_mutates`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/probe_capture_recovery_ui.rs).
macro_rules! journal_example {
    ($example:literal) => {
        concat!(
            r#"```rust
# use core::pin::pin;
# use core::task::{Context, Poll, Waker};
#
use dashboard_core::discovery::capture_store;
# /// A blank offline journal, placed in static storage instead of the stack.
static ERASED: [u8; capture_store::JOURNAL_BYTES] = [255; capture_store::JOURNAL_BYTES];
# /// Return the first poll of the synthetic operation.
# fn poll<F>(operation: F) -> Poll<F::Output>
# where
#     F: Future,
# {
#     pin!(operation).poll(&mut Context::from_waker(Waker::noop()))
# }
"#,
            $example,
            "\n```"
        )
    };
}
pub(super) use journal_example;

/// All offsets are physical flash offsets, confined to the capture reservation.
///
/// Implementations must serialize journal access for the entire public operation.
/// Each mutation performs exactly one sector erase or page program; hardware owns
/// its bounded maintenance ticket, XIP exclusion and cancellation safety.
/// Futures borrow the owner until completion and need not be Send. Keep them on the owning executor.
///
/// # Examples
///
/// Inspect the first byte of a blank offline journal without accessing flash.
#[doc = journal_example!(r#"use dashboard_core::discovery::capture_store::Storage;
let mut image = capture_store::JournalImage::from(&ERASED);
let read = poll(Storage::read(
    &mut image,
    capture_store::FLASH_OFFSET,
    &mut [0],
));
assert_eq!(read, Poll::Ready(Ok(())), "read within the reservation");"#)]
pub trait Storage {
    /// Adapter-specific read/erase/program error, retained unchanged inside [`Error::Storage`].
    type Error;
    /// Reads physical byte `offset` into all of `bytes`, returning `Ok(())` on success.
    /// Journal requests start at a page boundary, occupy at most one page and stay inside the reservation. An error may
    /// leave a partially modified destination. `self` owns adapter serialization and XIP safety.
    ///
    /// # Errors
    ///
    /// A failed read returns the adapter error and leaves all output untrusted.
    ///
    /// # Examples
    ///
    /// The offline image rejects offsets below the reservation.
    #[doc = journal_example!(r#"use dashboard_core::discovery::capture_store::Storage;
let mut image = capture_store::JournalImage::from(&ERASED);
let mut first = [0];
assert_eq!(
    poll(Storage::read(&mut image, 0, &mut first)),
    Poll::Ready(Err(capture_store::ImageError::OutsideReservation)),
    "below the reservation"
);
assert_eq!(
    poll(Storage::read(
        &mut image,
        capture_store::FLASH_OFFSET,
        &mut first
    )),
    Poll::Ready(Ok(())),
    "read one byte"
);
assert_eq!(first, [255], "erased byte");"#)]
    fn read(
        &mut self,
        offset: u32,
        bytes: &mut [u8],
    ) -> impl Future<Output = Result<(), Self::Error>>;
    /// Erases one sector at sector-aligned physical `offset`, returning `Ok(())` when
    /// the adapter finishes. The journal reads back erase state separately. Errors or
    /// cancellation may leave a partial erase. `self` must retain safe hardware ownership.
    ///
    /// # Errors
    ///
    /// A failed erase returns the adapter error. Reinspect before any retry.
    ///
    /// # Examples
    ///
    /// The offline image rejects an entire sector erase.
    #[doc = journal_example!(r#"use dashboard_core::discovery::capture_store::Storage;
let mut image = capture_store::JournalImage::from(&ERASED);
let offset = capture_store::FLASH_OFFSET;
let result = poll(Storage::erase_sector(&mut image, offset));
assert_eq!(
    result,
    Poll::Ready(Err(capture_store::ImageError::ReadOnly {
        offset,
        bytes: 4096
    })),
    "read-only sector"
);"#)]
    fn erase_sector(
        &mut self,
        offset: u32,
    ) -> impl Future<Output = Result<(), Self::Error>>;
    /// Programs the complete `bytes` page at page-aligned physical `offset`, returning
    /// `Ok(())` after adapter completion. Caller erases first and verifies separately.
    /// `self` owns exclusion and cleanup even if cancelled.
    ///
    /// # Errors
    ///
    /// An error can leave the page partially programmed. Reinspect before further mutation.
    ///
    /// # Examples
    ///
    /// The offline image rejects a full page program.
    #[doc = journal_example!(r#"use dashboard_core::discovery::capture_store::Storage;
let mut image = capture_store::JournalImage::from(&ERASED);
let offset = capture_store::FLASH_OFFSET;
let page = [0; capture_store::PAGE_BYTES];
let result = poll(Storage::program_page(&mut image, offset, &page));
assert_eq!(
    result,
    Poll::Ready(Err(capture_store::ImageError::ReadOnly {
        offset,
        bytes: 256
    })),
    "read-only page"
);"#)]
    fn program_page(
        &mut self,
        offset: u32,
        bytes: &[u8; PAGE_BYTES],
    ) -> impl Future<Output = Result<(), Self::Error>>;
}

/// Reason a journal-only backup could not supply an operation.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::discovery::capture_store::{ImageError, JournalImage};
/// let invalid = JournalImage::new(b"short");
/// assert!(
///     matches!(invalid, Err(ImageError::InvalidLength { actual: 5 })),
///     "reject partial backups"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageError {
    /// A journal-only backup must cover all four complete slots.
    InvalidLength {
        /// Supplied length in bytes.
        actual: usize,
    },
    /// The read starts outside the reserved physical address range.
    OutsideReservation,
    /// The read would cross a page boundary or is longer than a page.
    PageBoundary,
    /// A destructive operation was refused without touching the image.
    ReadOnly {
        /// Requested physical flash byte offset, never dereferenced.
        offset: u32,
        /// Attempted sector or page length in bytes.
        bytes: usize,
    },
}

/// Borrowed, immutable view of an offline [`JOURNAL_BYTES`]-byte capture reservation.
///
/// The first byte represents [`FLASH_OFFSET`]. The view has no path to flash, stores
/// one reference and never copies a slot. Use [`inspect_slot`] and [`load_slot`] for
/// integrity checks. A successful load still needs capture-schema admission.
///
/// # Examples
///
/// Read one erased page prefix. The offline operations are ready on the first poll.
///
/// ```rust
/// use core::pin::pin;
/// use core::task::{Context, Poll, Waker};
///
/// use dashboard_core::discovery::capture_store::{
///     FLASH_OFFSET,
///     JOURNAL_BYTES,
///     JournalImage,
///     Storage,
/// };
/// # /// One fixed backup borrowed by the offline reader.
/// static BACKUP: [u8; JOURNAL_BYTES] = [255; JOURNAL_BYTES];
/// let mut image = JournalImage::from(&BACKUP);
/// let mut bytes = [0; 2];
/// let result = pin!(Storage::read(&mut image, FLASH_OFFSET, &mut bytes))
///     .poll(&mut Context::from_waker(Waker::noop()));
/// assert_eq!(result, Poll::Ready(Ok(())), "immediate in-memory read");
/// assert_eq!(bytes, [255; 2], "first two bytes of the backup");
/// ```
#[derive(Clone, Copy)]
pub struct JournalImage<'backup> {
    /// All four slots in ascending physical address order. Never logged.
    bytes: &'backup [u8; JOURNAL_BYTES],
}

impl<'backup> JournalImage<'backup> {
    /// Return a view borrowing exactly the journal region in `bytes`.
    ///
    /// The constructor checks size only. Corrupt or unsupported copies remain available
    /// for read-only inspection. No input bytes are modified.
    ///
    /// # Errors
    ///
    /// [`ImageError::InvalidLength`] reports any missing or extra bytes.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::discovery::capture_store::{ImageError, JOURNAL_BYTES, JournalImage};
    /// # /// A complete, all-erased journal.
    /// static BACKUP: [u8; JOURNAL_BYTES] = [255; JOURNAL_BYTES];
    /// assert!(JournalImage::new(&BACKUP).is_ok(), "admit all four slots");
    /// assert!(
    ///     matches!(
    ///         JournalImage::new(&[]),
    ///         Err(ImageError::InvalidLength { actual: 0 })
    ///     ),
    ///     "missing journal"
    /// );
    /// ```
    #[inline]
    pub fn new(bytes: &'backup [u8]) -> Result<Self, ImageError> {
        let region = <&[u8; JOURNAL_BYTES]>::try_from(bytes)
            .map_err(|_mismatched_length| ImageError::InvalidLength { actual: bytes.len() })?;
        Ok(Self::from(region))
    }
}
impl<'backup> From<&'backup [u8; JOURNAL_BYTES]> for JournalImage<'backup> {
    /// Return a view borrowing the already size-checked `bytes` without allocating.
    ///
    /// All four blank slots can be inspected with the same borrowed reference.
    /// See [`journal_image_matches_ram_and_never_mutates`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/probe_capture_recovery_ui.rs).
    #[inline]
    fn from(bytes: &'backup [u8; JOURNAL_BYTES]) -> Self { Self { bytes } }
}
impl fmt::Debug for JournalImage<'_> {
    /// Return the result of reporting only the backup length to `f`.
    ///
    /// No payload bytes appear in
    /// [`image_bounds_and_redaction`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/probe_capture_recovery_ui.rs).
    ///
    /// # Errors
    ///
    /// Propagates errors from the formatter.
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("JournalImage")
            .field("length", &self.bytes.len())
            .finish_non_exhaustive()
    }
}
impl Storage for JournalImage<'_> {
    /// Offline operations never issue a device request.
    type Error = ImageError;

    /// Read `bytes` from physical byte `offset` and return unit on the first poll.
    ///
    /// Unaligned starts and empty reads are valid inside the reservation if the
    /// request stays on one page. [`image_bounds_and_redaction`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/probe_capture_recovery_ui.rs)
    /// checks the last valid byte and an unaligned three-byte prefix.
    ///
    /// # Errors
    ///
    /// Returns [`ImageError::OutsideReservation`] for an invalid start or
    /// [`ImageError::PageBoundary`] for a crossing. Failures leave the output unchanged.
    #[inline]
    fn read(
        &mut self,
        offset: u32,
        bytes: &mut [u8],
    ) -> impl Future<Output = Result<(), Self::Error>> {
        poll_fn(move |_| {
            let start = offset
                .checked_sub(FLASH_OFFSET)
                .and_then(|distance| usize::try_from(distance).ok())
                .filter(|&relative| relative < JOURNAL_BYTES)
                .ok_or(ImageError::OutsideReservation)?;
            let within = start.checked_rem(PAGE_BYTES).ok_or(ImageError::PageBoundary)?;
            if bytes.len() > PAGE_BYTES.strict_sub(within) {
                return Poll::Ready(Err(ImageError::PageBoundary));
            }
            let source = self
                .bytes
                .get(start..)
                .and_then(|tail| tail.get(..bytes.len()))
                .ok_or(ImageError::OutsideReservation)?;
            bytes.copy_from_slice(source);
            Poll::Ready(Ok(()))
        })
    }

    /// Reject a sector erase at physical byte `offset` on the first poll.
    ///
    /// # Errors
    ///
    /// Always returns [`ImageError::ReadOnly`], even outside the image.
    /// See [`journal_image_matches_ram_and_never_mutates`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/probe_capture_recovery_ui.rs).
    #[inline]
    fn erase_sector(
        &mut self,
        offset: u32,
    ) -> impl Future<Output = Result<(), Self::Error>> {
        ready(Err(ImageError::ReadOnly {
            offset,
            bytes: SECTOR_BYTES,
        }))
    }

    /// Reject programming `bytes` at physical byte `offset` on the first poll.
    ///
    /// # Errors
    ///
    /// Always returns [`ImageError::ReadOnly`]. The rejection exposes only
    /// the attempted range as in [`journal_image_matches_ram_and_never_mutates`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/probe_capture_recovery_ui.rs).
    #[inline]
    fn program_page(
        &mut self,
        offset: u32,
        bytes: &[u8; PAGE_BYTES],
    ) -> impl Future<Output = Result<(), Self::Error>> {
        ready(Err(ImageError::ReadOnly {
            offset,
            bytes: bytes.len(),
        }))
    }
}

/// Journal envelope identity; supplied metadata must be reverified before addressing flash.
///
/// # Examples
///
/// An offline image cannot be addressed with a forged third copy.
#[doc = journal_example!(r#"use dashboard_core::discovery::capture_store::{Error, StoredCapture, load_copy};
let mut image = capture_store::JournalImage::from(&ERASED);
let forged = StoredCapture {
    slot: 0,
    copy: 2,
    generation: 1,
    length: 1,
    payload_crc: 0,
};
let result = poll(load_copy(&mut image, forged, &mut [0]));
assert_eq!(
    result,
    Poll::Ready(Err(Error::InvalidSlot)),
    "only copies zero and one are addressable"
);"#)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StoredCapture {
    /// Zero-based logical slot, below [`SLOT_COUNT`] after admission.
    pub slot: u8,
    /// Physical copy index, zero or one after admission.
    pub copy: u8,
    /// Nonzero monotonically increasing generation; never compared with wrapping arithmetic.
    pub generation: u64,
    /// Opaque payload length in bytes, 1..=8192 after admission.
    pub length: u32,
    /// CRC-32/ISO-HDLC of exactly `length` payload bytes; not authenticity evidence.
    pub payload_crc: u32,
}

/// Reason a physical copy cannot provide an admitted capture. An unsupported
/// journal format blocks replacement even when the other copy remains readable.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::capture_store::{CopyIssue, StoredCapture};
/// let copy: Result<StoredCapture, CopyIssue> = Err(CopyIssue::UnsupportedSchema(2));
/// assert_ne!(
///     copy,
///     Err(CopyIssue::Empty),
///     "unknown copies remain protected"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyIssue {
    /// Every byte of the whole physical copy reads as erased 0xFF.
    Empty,
    /// Header, payload, commit or erased-state consistency failed.
    Corrupt,
    /// Recognized journal magic with a different version; no payload interpretation follows.
    UnsupportedSchema(
        /// Unrecognized little-endian journal version.
        u16,
    ),
}

/// Admission of both copies, preserving inactive unknown formats even when one copy is readable.
///
/// # Examples
///
/// Inspect both copies in a blank backup.
#[doc = journal_example!(r#"use dashboard_core::discovery::capture_store::{SlotInfo, inspect_slot};
let mut image = capture_store::JournalImage::from(&ERASED);
let inspected = poll(inspect_slot(&mut image, 0));
assert!(matches!(inspected, Poll::Ready(Ok(info)) if SlotInfo::selected(&info).is_none()), "no generation on a blank slot");"#)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlotInfo {
    /// Physical copies in index order. Success requires matching header, commit,
    /// slot, copy and payload CRC. Errors retain the exact admission issue.
    copies: [Result<StoredCapture, CopyIssue>; 2],
    /// Index of the valid highest-generation copy, absent if neither is valid.
    /// Metadata remains in `copies` rather than a duplicated envelope.
    selected: Option<u8>,
}

impl SlotInfo {
    /// Returns borrowed admitted copy states in physical index order, including inactive
    /// unknown formats. The immutable view preserves selection coherence; no I/O occurs.
    ///
    /// # Examples
    ///
    /// Both copies in this backup contain only erased pages.
    #[doc = journal_example!(r#"use dashboard_core::discovery::capture_store::{CopyIssue,SlotInfo, inspect_slot};
let mut image = capture_store::JournalImage::from(&ERASED);
let inspected = poll(inspect_slot(&mut image, 0));
assert!(matches!(inspected, Poll::Ready(Ok(info)) if SlotInfo::copies(&info) == &[Err(CopyIssue::Empty); 2]), "both copies checked");"#)]
    #[inline]
    #[must_use = "Inspect both copies before deciding whether replacement is permitted."]
    pub const fn copies(&self) -> &[Result<StoredCapture, CopyIssue>; 2] { &self.copies }

    /// Returns the admitted highest-generation envelope, or None without a valid
    /// selected index/state. Bounds and physical copy identity are checked before access;
    /// equal valid generations are rejected by [`inspect_slot`] before publishing `self`.
    /// This snapshot grants no addressing authority without later storage reverification.
    ///
    /// # Examples
    ///
    /// The erased directory has no selected generation.
    #[doc = journal_example!(r#"use dashboard_core::discovery::capture_store::{SlotInfo, inspect_slot};
let mut image = capture_store::JournalImage::from(&ERASED);
let inspected = poll(inspect_slot(&mut image, 0));
let selected = inspected.map(|result| result.map(|info| SlotInfo::selected(&info)));
assert_eq!(
    selected,
    Poll::Ready(Ok(None)),
    "no arbitrary default generation"
);"#)]
    #[inline]
    #[must_use = "Use the admitted generation or handle its absence."]
    pub fn selected(&self) -> Option<StoredCapture> {
        let index = self.selected?;
        let &Ok(capture) = self.copies.get(usize::from(index))? else {
            return None;
        };
        (capture.copy == index).then_some(capture)
    }
}

/// Journal operation failure; mutation errors do not imply that flash stayed unchanged.
///
/// # Examples
///
/// Use a blank backup to test an invalid slot.
#[doc = journal_example!(r#"use dashboard_core::discovery::capture_store::{Error, inspect_slot};
let mut image = capture_store::JournalImage::from(&ERASED);
assert_eq!(
    poll(inspect_slot(&mut image, 4)),
    Poll::Ready(Err(Error::InvalidSlot)),
    "four-slot boundary"
);"#)]
#[derive(Debug, PartialEq, Eq)]
pub enum Error<E> {
    /// Adapter operation failed, possibly after partial mutation/read.
    Storage(
        /// Original adapter error.
        E,
    ),
    /// Logical slot or supplied physical-copy index lies outside the reservation.
    InvalidSlot,
    /// Payload is empty/oversized, or requested prefix exceeds page/payload length.
    InvalidLength,
    /// Destination cannot hold the admitted payload.
    BufferTooSmall,
    /// Both physical copies are fully erased.
    Empty,
    /// No valid copy exists and nonempty corruption prevents implicit initialization.
    Corrupt,
    /// Unknown journal version blocks interpretation or overwrite.
    UnsupportedSchema(
        /// Unsupported journal version.
        u16,
    ),
    /// Both valid copies claim the same generation, so no newest copy is selected.
    AmbiguousGeneration,
    /// Current generation is `u64::MAX`; explicit reset is required before saving.
    GenerationExhausted,
    /// Readback, supplied identity or payload integrity disagrees with the expected bytes.
    VerifyFailed,
}

/// Eight-byte journal header discriminator, distinct from application payload magic.
const HEADER_MAGIC: &[u8; 8] = b"BLECAPJ1";
/// Eight-byte commit-page discriminator written only after header/payload verification.
const COMMIT_MAGIC: &[u8; 8] = b"BLECOMT1";
/// Journal envelope version, independent of payload and USB protocol versions.
const VERSION: u16 = 1;
/// Byte offset of the final page within one copy.
const COMMIT_OFFSET: usize = COPY_BYTES - PAGE_BYTES;

/// CRC-32/ISO-HDLC: reflected polynomial, all-ones initial value and final XOR.
/// Returns the checksum of `bytes`; an empty slice returns zero. Detects corruption,
/// not malicious replacement or authenticity.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::discovery::capture_store::crc32;
/// assert_eq!(crc32(b""), 0, "empty payload");
/// assert_eq!(crc32(b"abc"), 0x3524_41C2, "three-byte payload");
/// ```
#[inline]
#[must_use = "Compare the checksum with the expected payload or envelope CRC."]
pub fn crc32(bytes: &[u8]) -> u32 { dashboard_config::crc32(bytes) }

/// Returns the envelope checksum of `bytes`, excluding its checksum field at bytes 32..36.
///
/// The header and final page for abc match independent CRCs.
/// See [`canonical_envelopes_match_independent_python_zlib_fixture`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/probe_capture_store.rs).
fn page_crc(bytes: &[u8; PAGE_BYTES]) -> u32 { !crc_update(crc_update(u32::MAX, &bytes[..32]), &bytes[36..]) }

/// Return the `WIDTH` wire bytes starting at `offset` within one journal `page`.
///
/// [`metadata_and_commit_are_bound_to_slot_copy_generation_length_and_payload`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/probe_capture_store.rs)
/// checks both the generation field and its commit counterpart.
///
/// # Errors
///
/// Returns [`CopyIssue::Corrupt`] when the field does not fit the page.
fn field<const WIDTH: usize>(
    page: &[u8; PAGE_BYTES],
    offset: usize,
) -> Result<[u8; WIDTH], CopyIssue> {
    page.get(offset..)
        .and_then(|tail| tail.first_chunk())
        .copied()
        .ok_or(CopyIssue::Corrupt)
}

/// Returns the physical flash address of a complete page at byte `offset` in `slot` and `copy`.
///
/// [`four_slots_keep_independent_payloads_across_alternating_commits`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/probe_capture_store.rs)
/// checks that writing one copy never targets another logical slot.
///
/// # Errors
///
/// Invalid indices return [`Error::InvalidSlot`]. Misaligned, unrepresentable or
/// out-of-reservation offsets return [`Error::InvalidLength`] before storage access.
fn page_address<E>(
    slot: u8,
    copy: u8,
    offset: usize,
) -> Result<u32, Error<E>> {
    if slot >= SLOT_COUNT || copy >= 2 {
        return Err(Error::InvalidSlot);
    }
    if offset > COMMIT_OFFSET || !offset.is_multiple_of(PAGE_BYTES) {
        return Err(Error::InvalidLength);
    }
    // Four consecutive 24 KiB slots, each split into two 12 KiB copies.
    let relative = usize::from(slot)
        .strict_mul(SLOT_BYTES)
        .strict_add(usize::from(copy).strict_mul(COPY_BYTES))
        .strict_add(offset);
    let distance = u32::try_from(relative).map_err(|_overflow| Error::InvalidLength)?;
    FLASH_OFFSET.checked_add(distance).ok_or(Error::InvalidLength)
}

/// Writes canonical envelope for `capture` into `page`, filling reserved bytes with
/// 0xFF, and returns its CRC. Does not validate supplied metadata or access flash.
///
/// [`canonical_envelopes_match_independent_python_zlib_fixture`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/probe_capture_store.rs)
/// checks the fixed envelope for an ASCII abc payload.
///
/// # Errors
///
/// Returns [`Error::InvalidLength`] if the page width cannot fit its 16-bit field.
fn header<E>(
    page: &mut [u8; PAGE_BYTES],
    capture: StoredCapture,
) -> Result<u32, Error<E>> {
    let width = u16::try_from(PAGE_BYTES).map_err(|_overflow| Error::InvalidLength)?;
    page.fill(255);
    page[..8].copy_from_slice(HEADER_MAGIC);
    page[8..10].copy_from_slice(&VERSION.to_le_bytes());
    page[10..12].copy_from_slice(&width.to_le_bytes());
    page[12] = capture.slot;
    page[13] = capture.copy;
    page[16..24].copy_from_slice(&capture.generation.to_le_bytes());
    page[24..28].copy_from_slice(&capture.length.to_le_bytes());
    page[28..32].copy_from_slice(&capture.payload_crc.to_le_bytes());
    let crc = page_crc(page);
    page[32..36].copy_from_slice(&crc.to_le_bytes());
    Ok(crc)
}

/// Returns the header classification of `page` for expected `slot`/`copy`, checking
/// lengths, nonzero generation, reserved bytes and CRC for version one.
///
/// Unknown versions are protected before other semantic checks; erased pages require
/// the separate whole-copy empty check and classify corrupt here.
///
/// An unknown journal version blocks replacement even with a readable sibling.
/// See [`unknown_schema_is_reported_and_never_overwritten_even_with_valid_other_copy`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/probe_capture_store.rs).
///
/// # Errors
/// Returns an unsupported version for recognized foreign headers, otherwise
/// corruption for any invalid header. A valid header still requires payload and commit checks.
fn parse_header(
    page: &[u8; PAGE_BYTES],
    slot: u8,
    copy: u8,
) -> Result<StoredCapture, CopyIssue> {
    if &page[..8] != HEADER_MAGIC {
        return Err(CopyIssue::Corrupt);
    }
    let version = u16::from_le_bytes(field(page, 8)?);
    if version != VERSION {
        return Err(CopyIssue::UnsupportedSchema(version));
    }
    let generation = u64::from_le_bytes(field(page, 16)?);
    let length = u32::from_le_bytes(field(page, 24)?);
    if usize::from(u16::from_le_bytes(field(page, 10)?)) != PAGE_BYTES
        || page[12] != slot
        || page[13] != copy
        || page[14..16] != [255; 2]
        || page[36..].iter().any(|&byte| byte != 255)
        || generation == 0
        || length == 0
        || usize::try_from(length).map_or(true, |bytes| bytes > PAYLOAD_MAX)
        || page_crc(page) != u32::from_le_bytes(field(page, 32)?)
    {
        return Err(CopyIssue::Corrupt);
    }
    Ok(StoredCapture {
        slot,
        copy,
        generation,
        length,
        payload_crc: u32::from_le_bytes(field(page, 28)?),
    })
}

/// Writes a canonical commit envelope into `page`, binding `capture` and `header_crc`,
/// filling reserved bytes with 0xFF and inserting the commit CRC. Returns unit; no flash I/O.
///
/// The final page binds the abc payload to generation one.
/// See [`canonical_envelopes_match_independent_python_zlib_fixture`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/probe_capture_store.rs).
fn commit(
    page: &mut [u8; PAGE_BYTES],
    capture: StoredCapture,
    header_crc: u32,
) {
    page.fill(255);
    page[..8].copy_from_slice(COMMIT_MAGIC);
    page[8..10].copy_from_slice(&VERSION.to_le_bytes());
    page[10] = capture.slot;
    page[11] = capture.copy;
    page[12..20].copy_from_slice(&capture.generation.to_le_bytes());
    page[20..24].copy_from_slice(&capture.length.to_le_bytes());
    page[24..28].copy_from_slice(&capture.payload_crc.to_le_bytes());
    page[28..32].copy_from_slice(&header_crc.to_le_bytes());
    let crc = page_crc(page);
    page[32..36].copy_from_slice(&crc.to_le_bytes());
}

/// Returns whether `page` is a canonical commit for exact `capture` and `header_crc`,
/// including version, reserved bytes and commit-page CRC.
///
/// A damaged commit discards the newest copy without losing the previous generation.
/// See [`corrupted_newest_header_payload_or_commit_falls_back_to_previous`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/probe_capture_store.rs).
fn valid_commit(
    page: &[u8; PAGE_BYTES],
    capture: StoredCapture,
    header_crc: u32,
) -> bool {
    &page[..8] == COMMIT_MAGIC
        && page[8..10] == VERSION.to_le_bytes()
        && page[10] == capture.slot
        && page[11] == capture.copy
        && page[12..20] == capture.generation.to_le_bytes()
        && page[20..24] == capture.length.to_le_bytes()
        && page[24..28] == capture.payload_crc.to_le_bytes()
        && page[28..32] == header_crc.to_le_bytes()
        && page[36..].iter().all(|&byte| byte == 255)
        && page[32..36] == page_crc(page).to_le_bytes()
}

/// Reads physical `copy` of `slot` through exclusively owned `storage`, reusing `page` as scratch.
///
/// Returns true only if all copy bytes are 0xFF, false at the first nonerased page, or the adapter error.
/// Read-only; cancellation may leave scratch changed.
///
/// A nonerased byte prevents an apparently empty slot from being initialized.
/// See [`garbage_is_not_empty_and_no_valid_copy_never_autoformats`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/probe_capture_store.rs).
///
/// # Errors
///
/// Propagates invalid copy addresses and adapter read failures.
async fn erased<S>(
    storage: &mut S,
    slot: u8,
    copy: u8,
    page: &mut [u8; PAGE_BYTES],
) -> Result<bool, Error<S::Error>>
where
    S: Storage,
{
    for offset in (0..COPY_BYTES).step_by(PAGE_BYTES) {
        storage
            .read(page_address(slot, copy, offset)?, page)
            .await
            .map_err(Error::Storage)?;
        if page.iter().any(|&byte| byte != 255) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Returns whether admitted `capture`'s payload CRC matches flash read through exclusive `storage`, using
/// `page` scratch.
///
/// Copies up to one page of payload into zeroed `prefix` scratch,
/// which stays untrusted unless the complete CRC matches.
///
/// Metadata must already be bounded by header admission. Propagates read errors; cancellation affects
/// scratch only and never programs flash.
///
/// Corruption in the newest payload leaves only the previous copy usable.
/// See [`corrupted_newest_header_payload_or_commit_falls_back_to_previous`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/probe_capture_store.rs).
///
/// # Errors
///
/// Propagates invalid lengths, invalid addresses and adapter failures. CRC mismatch returns `Ok(false)`.
async fn payload_valid<S>(
    storage: &mut S,
    capture: StoredCapture,
    page: &mut [u8; PAGE_BYTES],
    prefix: &mut [u8],
) -> Result<bool, Error<S::Error>>
where
    S: Storage,
{
    let mut crc = u32::MAX;
    let length = usize::try_from(capture.length).map_err(|_overflow| Error::InvalidLength)?;
    for offset in (0..length).step_by(PAGE_BYTES) {
        let count = length.strict_sub(offset).min(PAGE_BYTES);
        let address = page_address(capture.slot, capture.copy, PAGE_BYTES.strict_add(offset))?;
        // Keep only the length across suspension, not a second live page slice.
        storage
            .read(address, page.get_mut(..count).ok_or(Error::InvalidLength)?)
            .await
            .map_err(Error::Storage)?;
        let payload = page.get(..count).ok_or(Error::InvalidLength)?;
        if offset == 0 && !prefix.is_empty() {
            let retained = count.min(prefix.len());
            prefix
                .split_at_mut(retained)
                .0
                .copy_from_slice(payload.split_at(retained).0);
        }
        crc = crc_update(crc, payload);
    }
    Ok(!crc == capture.payload_crc)
}

/// Returns full physical-copy admission for prevalidated `slot`/`copy` using exclusive `storage`: whole-copy
/// erasure or header/commit/payload integrity.
///
/// Adapter read errors propagate. Unknown journal versions remain protected.
/// Only a verified copy admits its zero-padded payload `prefix` scratch.
///
/// The reader falls back to a prior generation after damage to the newest header.
/// See [`corrupted_newest_header_payload_or_commit_falls_back_to_previous`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/probe_capture_store.rs).
///
/// # Errors
///
/// Propagates address and read errors. Copy issues stay in the inner result.
async fn inspect_copy<S>(
    storage: &mut S,
    slot: u8,
    copy: u8,
    prefix: &mut [u8],
) -> Result<Result<StoredCapture, CopyIssue>, Error<S::Error>>
where
    S: Storage,
{
    let mut page = [0; PAGE_BYTES];
    let address = page_address(slot, copy, 0)?;
    storage.read(address, &mut page).await.map_err(Error::Storage)?;
    if page.iter().all(|&byte| byte == 255) {
        return Ok(if erased(storage, slot, copy, &mut page).await? {
            Err(CopyIssue::Empty)
        } else {
            Err(CopyIssue::Corrupt)
        });
    }
    let state = parse_header(&page, slot, copy);
    let Ok(capture) = state else {
        return Ok(state);
    };
    let header_crc = u32::from_le_bytes(field(&page, 32).map_err(|_invalid| Error::VerifyFailed)?);
    storage
        .read(page_address(slot, copy, COMMIT_OFFSET)?, &mut page)
        .await
        .map_err(Error::Storage)?;
    if !valid_commit(&page, capture, header_crc) || !payload_valid(storage, capture, &mut page, prefix).await? {
        return Ok(Err(CopyIssue::Corrupt));
    }
    Ok(state)
}

/// Inspect both copies including payload integrity.
///
/// Unknown formats stay visible. Reads zero-based `slot` through exclusively held `storage`, returning both
/// states and the highest valid generation. Invalid slots, equal valid generations or adapter failures
/// return errors. Read-only and cancellable without flash mutation.
///
/// # Errors
///
/// Returns invalid-slot, ambiguous-generation or adapter errors without writing storage.
///
/// # Examples
///
/// Inspect an erased backup without programming it.
#[doc = journal_example!(r#"use dashboard_core::discovery::capture_store::{Error, inspect_slot};
let mut image = capture_store::JournalImage::from(&ERASED);
let valid = poll(inspect_slot(&mut image, 3));
assert!(matches!(valid, Poll::Ready(Ok(info)) if info.selected().is_none()), "last erased slot");
assert_eq!(poll(inspect_slot(&mut image, 4)), Poll::Ready(Err(Error::InvalidSlot)), "first invalid slot");"#)]
#[inline]
pub async fn inspect_slot<S>(
    storage: &mut S,
    slot: u8,
) -> Result<SlotInfo, Error<S::Error>>
where
    S: Storage,
{
    inspect_slot_with_prefixes::<S, 0>(storage, slot)
        .await
        .map(|(info, _empty)| info)
}

/// Inspects both copies of zero-based `slot` through exclusive `storage` and
/// returns the usual admission plus up to `N` opaque bytes per physical copy.
///
/// The prefixes come from the same reads as the payload CRC. A valid short copy
/// is zero-padded beyond its declared length. Invalid copies return only zeros.
/// Use only the corresponding admitted length, within this transaction. A later
/// read or mutation still requires fresh checks. Cancellation never writes storage.
///
/// # Errors
/// Rejects invalid slots, `N` greater than one page, ambiguous generations and
/// adapter errors. No prefixes escape on failure.
///
/// # Examples
///
/// A blank journal cannot provide a committed prefix.
#[doc = journal_example!(r#"use dashboard_core::discovery::capture_store::inspect_slot_with_prefixes;
let mut image = capture_store::JournalImage::from(&ERASED);
let result = poll(inspect_slot_with_prefixes::<_, 8>(&mut image, 0));
assert!(
    matches!(result, Poll::Ready(Ok((info, bytes))) if info.selected().is_none() && bytes == [[0; 8]; 2]),
    "blank slot has no prefix"
);"#)]
#[inline]
pub async fn inspect_slot_with_prefixes<S, const N: usize>(
    storage: &mut S,
    slot: u8,
) -> Result<(SlotInfo, [[u8; N]; 2]), Error<S::Error>>
where
    S: Storage,
{
    if slot >= SLOT_COUNT {
        return Err(Error::InvalidSlot);
    }
    if N > PAGE_BYTES {
        return Err(Error::InvalidLength);
    }
    let mut prefixes = [[0; N]; 2];
    let mut info = SlotInfo {
        copies: [Err(CopyIssue::Empty); 2],
        selected: None,
    };
    for (copy, prefix) in (0_u8..2).zip(&mut prefixes) {
        let state = inspect_copy(storage, slot, copy, prefix).await?;
        if let Ok(candidate) = state {
            if let Some(previous) = info.selected() {
                if candidate.generation == previous.generation {
                    return Err(Error::AmbiguousGeneration);
                }
                if candidate.generation > previous.generation {
                    info.selected = Some(copy);
                }
            } else {
                info.selected = Some(copy);
            }
        } else {
            prefix.fill(0);
        }
        *info.copies.get_mut(usize::from(copy)).ok_or(Error::InvalidSlot)? = state;
    }
    Ok((info, prefixes))
}

/// Returns the no-selected-copy error for `info`: first unknown schema, all-empty,
/// otherwise corrupt. Caller must already establish that `selected` is absent.
///
/// A nonempty damaged slot is reported as corrupt.
/// See [`garbage_is_not_empty_and_no_valid_copy_never_autoformats`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/probe_capture_store.rs).
fn unavailable<E>(info: SlotInfo) -> Error<E> {
    for state in info.copies {
        if let Err(CopyIssue::UnsupportedSchema(version)) = state {
            return Error::UnsupportedSchema(version);
        }
    }
    if info.copies == [Err(CopyIssue::Empty); 2] {
        Error::Empty
    } else {
        Error::Corrupt
    }
}

/// On any error the destination is untrusted and may contain a partial payload.
///
/// The storage adapter must exclusively own this journal for the entire future. Returns the newest verified
/// envelope in zero-based `slot`, loading its exact payload prefix into `destination` through `storage`;
/// destination tail stays unchanged. Propagates slot/admission/read/CRC errors and rejects a destination
/// shorter than payload.
///
/// # Errors
///
/// Rejects a missing or ambiguous generation and short output. Readback or CRC failures invalidate the
/// output.
///
/// # Examples
///
/// An empty backup slot provides no bytes.
#[doc = journal_example!(r#"use dashboard_core::discovery::capture_store::{Error, load_slot};
let mut image = capture_store::JournalImage::from(&ERASED);
let mut output = [0xAA; 3];
let result = poll(load_slot(&mut image, 0, &mut output));
assert_eq!(
    result,
    Poll::Ready(Err(Error::Empty)),
    "no committed generation"
);
assert_eq!(output, [0xAA; 3], "no copy selected");"#)]
#[inline]
pub async fn load_slot<S>(
    storage: &mut S,
    slot: u8,
    destination: &mut [u8],
) -> Result<StoredCapture, Error<S::Error>>
where
    S: Storage,
{
    let info = inspect_slot(storage, slot).await?;
    let capture = info.selected().ok_or_else(|| unavailable(info))?;
    read_payload(storage, capture, destination).await
}

/// Reverifies exact `capture` against exclusively held `storage`, returning unit on identity/integrity
/// equality.
///
/// Rejects out-of-range slot/copy and changed/invalid bytes; read failures propagate. Performs no writes.
///
/// A forged copy cannot be read with unverified metadata.
/// See [`checked_copy_reads_reject_forged_metadata_and_oversized_prefix`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/probe_capture_store.rs).
///
/// # Errors
///
/// Returns invalid-slot, storage or verification errors before callers use the supplied address.
async fn checked_copy<S>(
    storage: &mut S,
    capture: StoredCapture,
) -> Result<(), Error<S::Error>>
where
    S: Storage,
{
    if capture.slot >= SLOT_COUNT || capture.copy >= 2 {
        return Err(Error::InvalidSlot);
    }
    if inspect_copy(storage, capture.slot, capture.copy, &mut []).await? != Ok(capture) {
        return Err(Error::VerifyFailed);
    }
    Ok(())
}

/// Read at most one page from a fully verified copy.
///
/// Supplied metadata is checked against flash, not trusted as an address. Retain exclusive storage
/// ownership. Fills `prefix` from exact `capture` through `storage`, returning unit on success. Rejects
/// lengths above 256 or payload size, then reverifies the entire copy before reading; zero length is
/// allowed. On read error the prefix may be partially changed.
///
/// # Errors
///
/// Rejects oversized requests and stale metadata. Adapter errors may leave the prefix partially filled.
///
/// # Examples
///
/// A two-byte prefix is invalid for this one-byte synthetic payload.
#[doc = journal_example!(r#"use dashboard_core::discovery::capture_store::{Error, StoredCapture, read_prefix};
let mut image = capture_store::JournalImage::from(&ERASED);
let capture = StoredCapture {
    slot: 0,
    copy: 0,
    generation: 1,
    length: 1,
    payload_crc: 0,
};
let result = poll(read_prefix(&mut image, capture, &mut [0; 2]));
assert_eq!(
    result,
    Poll::Ready(Err(Error::InvalidLength)),
    "prefix longer than the payload"
);"#)]
#[inline]
pub async fn read_prefix<S>(
    storage: &mut S,
    capture: StoredCapture,
    prefix: &mut [u8],
) -> Result<(), Error<S::Error>>
where
    S: Storage,
{
    if prefix.len() > PAGE_BYTES
        || prefix.len() > usize::try_from(capture.length).map_err(|_overflow| Error::InvalidLength)?
    {
        return Err(Error::InvalidLength);
    }
    checked_copy(storage, capture).await?;
    storage
        .read(page_address(capture.slot, capture.copy, PAGE_BYTES)?, prefix)
        .await
        .map_err(Error::Storage)
}

/// Load a particular verified generation, including an older supported payload when the newer copy has an
/// unsupported application format.
///
/// Never mutates flash. Returns exact `capture` after reverification through exclusive `storage` and filling
/// `destination`'s payload prefix. Rejects changed metadata, short destination and CRC/read failures;
/// errors/cancellation may leave partial untrusted destination bytes.
///
/// # Errors
///
/// Rejects invalid or changed copies and short output. Read or checksum failures invalidate the output.
///
/// # Examples
///
/// A fabricated identity cannot authorize a load from erased storage.
#[doc = journal_example!(r#"use dashboard_core::discovery::capture_store::{Error, StoredCapture, load_copy};
let mut image = capture_store::JournalImage::from(&ERASED);
let capture = StoredCapture {
    slot: 0,
    copy: 0,
    generation: 1,
    length: 1,
    payload_crc: 0,
};
let result = poll(load_copy(&mut image, capture, &mut [0]));
assert_eq!(
    result,
    Poll::Ready(Err(Error::VerifyFailed)),
    "missing capture"
);"#)]
#[inline]
pub async fn load_copy<S>(
    storage: &mut S,
    capture: StoredCapture,
    destination: &mut [u8],
) -> Result<StoredCapture, Error<S::Error>>
where
    S: Storage,
{
    checked_copy(storage, capture).await?;
    read_payload(storage, capture, destination).await
}

/// Reads already-admitted `capture` through exclusive `storage` into `destination`'s payload prefix and
/// returns its envelope after CRC validation.
///
/// Destination tail is untouched. Short buffers fail before reading; later failures/cancellation can leave a
/// partial untrusted prefix. Caller supplies bounded slot/copy/length metadata.
///
/// A short destination cannot be used to publish an incomplete capture.
/// See [`rejects_invalid_slots_lengths_and_short_destination_without_writes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/probe_capture_store.rs).
///
/// # Errors
///
/// Rejects short output or invalid addressing and propagates adapter or payload CRC errors.
async fn read_payload<S>(
    storage: &mut S,
    capture: StoredCapture,
    destination: &mut [u8],
) -> Result<StoredCapture, Error<S::Error>>
where
    S: Storage,
{
    let length = usize::try_from(capture.length).map_err(|_overflow| Error::InvalidLength)?;
    let payload = destination.get_mut(..length).ok_or(Error::BufferTooSmall)?;
    for (index, chunk) in payload.chunks_mut(PAGE_BYTES).enumerate() {
        let offset = index.strict_add(1).strict_mul(PAGE_BYTES);
        storage
            .read(page_address(capture.slot, capture.copy, offset)?, chunk)
            .await
            .map_err(Error::Storage)?;
    }
    if crc32(payload) != capture.payload_crc {
        return Err(Error::VerifyFailed);
    }
    Ok(capture)
}

/// Replace the inactive copy only.
///
/// A failed/cancelled future must never be resumed as an implicit retry. Reinspect after an unknown commit
/// outcome. Saves nonempty `payload` (at most 8192 bytes) to zero-based `slot` through exclusive `storage`,
/// returning its readback-verified new envelope. Refuses either unknown journal copy, ambiguous/exhausted
/// generations and nonempty slots without a valid copy. Erases only the inactive copy, writes/verifies
/// header and payload, then commits last. Adapter/verification failure can occur after the new copy
/// committed; prior valid copy remains intact, but an interrupted first save can require explicit reset.
///
/// # Errors
///
/// Rejects invalid input, unknown formats, unusable slots and ambiguous or exhausted generations before
/// erase. Later storage or verification failures may leave an uncommitted copy or a committed save.
///
/// # Examples
///
/// An erased offline image rejects writes and reports the failed erase address.
#[doc = journal_example!(r#"use dashboard_core::discovery::capture_store::{Error, save_slot};
let mut image = capture_store::JournalImage::from(&ERASED);
let result = poll(save_slot(&mut image, 0, b"abc"));
assert_eq!(
    result,
    Poll::Ready(Err(Error::Storage(capture_store::ImageError::ReadOnly {
        offset: capture_store::FLASH_OFFSET,
        bytes: 4096
    }))),
    "first erase refused"
);"#)]
#[inline]
pub async fn save_slot<S>(
    storage: &mut S,
    slot: u8,
    payload: &[u8],
) -> Result<StoredCapture, Error<S::Error>>
where
    S: Storage,
{
    if slot >= SLOT_COUNT {
        return Err(Error::InvalidSlot);
    }
    if payload.is_empty() || payload.len() > PAYLOAD_MAX {
        return Err(Error::InvalidLength);
    }
    let info = inspect_slot(storage, slot).await?;
    for state in info.copies {
        if let Err(CopyIssue::UnsupportedSchema(version)) = state {
            return Err(Error::UnsupportedSchema(version));
        }
    }
    let (copy, generation) = match info.selected() {
        Some(previous) => {
            (
                previous.copy ^ 1,
                previous.generation.checked_add(1).ok_or(Error::GenerationExhausted)?,
            )
        }
        None if info.copies == [Err(CopyIssue::Empty); 2] => (0, 1),
        None => return Err(Error::Corrupt),
    };
    let capture = StoredCapture {
        slot,
        copy,
        generation,
        length: u32::try_from(payload.len()).map_err(|_overflow| Error::InvalidLength)?,
        payload_crc: crc32(payload),
    };
    let address = page_address(slot, copy, 0)?;
    for offset in (0..COPY_BYTES).step_by(SECTOR_BYTES) {
        storage
            .erase_sector(page_address(slot, copy, offset)?)
            .await
            .map_err(Error::Storage)?;
    }
    let mut page = [255; PAGE_BYTES];
    if !erased(storage, slot, copy, &mut page).await? {
        return Err(Error::VerifyFailed);
    }
    let header_crc = header(&mut page, capture)?;
    storage.program_page(address, &page).await.map_err(Error::Storage)?;
    for (index, chunk) in payload.chunks(PAGE_BYTES).enumerate() {
        page.fill(255);
        page.get_mut(..chunk.len())
            .ok_or(Error::InvalidLength)?
            .copy_from_slice(chunk);
        storage
            .program_page(
                page_address(slot, copy, index.strict_add(1).strict_mul(PAGE_BYTES))?,
                &page,
            )
            .await
            .map_err(Error::Storage)?;
    }
    storage.read(address, &mut page).await.map_err(Error::Storage)?;
    if parse_header(&page, slot, copy) != Ok(capture)
        || page[32..36] != header_crc.to_le_bytes()
        || !payload_valid(storage, capture, &mut page, &mut []).await?
    {
        return Err(Error::VerifyFailed);
    }
    commit(&mut page, capture, header_crc);
    storage
        .program_page(page_address(slot, copy, COMMIT_OFFSET)?, &page)
        .await
        .map_err(Error::Storage)?;
    if inspect_copy(storage, slot, copy, &mut []).await? != Ok(capture) {
        return Err(Error::VerifyFailed);
    }
    Ok(capture)
}

/// Destructive recovery, exclusively after explicit local confirmation.
///
/// This erases both copies, including unknown schemas; it is never called by save. Interruption may destroy
/// this slot's only valid copy. Other slots are untouched. Erases zero-based `slot` through exclusive
/// `storage`, returning unit only after both copies read entirely 0xFF. Rejects invalid slot before
/// mutation; adapter/readback errors can leave a partially erased slot. This function does not implement
/// user confirmation.
///
/// # Errors
///
/// Rejects invalid indices before mutation. Storage or erase verification errors may leave a partially
/// erased slot.
///
/// # Examples
///
/// The offline image cannot reset a nonexistent slot.
#[doc = journal_example!(r#"use dashboard_core::discovery::capture_store::{Error, reset_slot};
let mut image = capture_store::JournalImage::from(&ERASED);
let result = poll(reset_slot(&mut image, 4));
assert_eq!(
    result,
    Poll::Ready(Err(Error::InvalidSlot)),
    "invalid slot rejected before erase"
);"#)]
#[inline]
pub async fn reset_slot<S>(
    storage: &mut S,
    slot: u8,
) -> Result<(), Error<S::Error>>
where
    S: Storage,
{
    if slot >= SLOT_COUNT {
        return Err(Error::InvalidSlot);
    }
    for copy in 0..2 {
        for offset in (0..COPY_BYTES).step_by(SECTOR_BYTES) {
            storage
                .erase_sector(page_address(slot, copy, offset)?)
                .await
                .map_err(Error::Storage)?;
        }
    }
    let mut page = [0; PAGE_BYTES];
    for copy in 0..2 {
        if !erased(storage, slot, copy, &mut page).await? {
            return Err(Error::VerifyFailed);
        }
    }
    Ok(())
}
