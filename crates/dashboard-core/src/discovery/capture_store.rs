//! Bounded opaque capture journal. Hardware adapters own flash exclusion.

/// Flash program-page and journal-envelope size in bytes.
pub const PAGE_BYTES: usize = 256;
/// Flash erase-sector size in bytes; operations never combine sectors.
pub const SECTOR_BYTES: usize = 4096;
/// Bytes per physical copy: three sectors including header, payload and final commit page.
pub const COPY_BYTES: usize = 12288;
/// Bytes per logical slot, containing two independently committed copies.
pub const SLOT_BYTES: usize = 24576;
/// Physical flash byte offset of the four-slot reservation; excludes the XIP base address.
pub const FLASH_OFFSET: u32 = 0x1E6000;
/// Maximum opaque capture payload length in bytes; journal does not interpret payload schema.
pub const PAYLOAD_MAX: usize = 8192;
/// Number of logical slots; valid public slot indices are 0..4.
pub const SLOT_COUNT: u8 = 4;

/// All offsets are physical flash offsets, confined to the capture reservation.
/// Implementations must serialize journal access for the entire public operation.
/// Each mutation performs exactly one sector erase or page program; hardware owns
/// its bounded maintenance ticket, XIP exclusion and cancellation safety.
/// Futures borrow the owner until completion and need not be Send. Keep them on the owning executor.
pub trait Storage {
    /// Adapter-specific read/erase/program error, retained unchanged inside [`Error::Storage`].
    type Error;
    /// Reads physical byte `offset` into all of `bytes`, returning `Ok(())` on success.
    /// Journal requests are at most one page and within the reservation. An error may
    /// leave a partially modified destination; `self` owns adapter serialization and XIP safety.
    fn read(
        &mut self,
        offset: u32,
        bytes: &mut [u8],
    ) -> impl Future<Output = Result<(), Self::Error>>;
    /// Erases one sector at sector-aligned physical `offset`, returning `Ok(())` when
    /// the adapter finishes. The journal reads back erase state separately. Errors or
    /// cancellation may leave a partial erase; `self` must retain safe hardware ownership.
    fn erase_sector(
        &mut self,
        offset: u32,
    ) -> impl Future<Output = Result<(), Self::Error>>;
    /// Programs the complete `bytes` page at page-aligned physical `offset`, returning
    /// `Ok(())` after adapter completion. Caller erases first and verifies separately.
    /// Errors/cancellation can leave partial programming; `self` owns exclusion and cleanup.
    fn program_page(
        &mut self,
        offset: u32,
        bytes: &[u8; PAGE_BYTES],
    ) -> impl Future<Output = Result<(), Self::Error>>;
}

/// Journal envelope identity; supplied metadata must be reverified before addressing flash.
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
/// ```
/// use dashboard_core::discovery::capture_store::{CopyIssue, StoredCapture};
/// let copy: Result<StoredCapture, CopyIssue> = Err(CopyIssue::UnsupportedSchema(2));
/// assert_ne!(copy, Err(CopyIssue::Empty));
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
    pub fn copies(&self) -> &[Result<StoredCapture, CopyIssue>; 2] { &self.copies }

    /// Returns the admitted highest-generation envelope, or None without a valid
    /// selected index/state. Bounds and physical copy identity are checked before access;
    /// equal valid generations are rejected by [`inspect_slot`] before publishing `self`.
    /// This snapshot grants no addressing authority without later storage reverification.
    pub fn selected(&self) -> Option<StoredCapture> {
        let index = self.selected?;
        match self.copies.get(usize::from(index))? {
            Ok(capture) if capture.copy == index => Some(*capture),
            _ => None,
        }
    }
}

/// Journal operation failure; mutation errors do not imply that flash stayed unchanged.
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

/// Returns the unfinalized reflected CRC state after folding `bytes` into initial `crc`.
/// Uses polynomial 0xEDB88320; callers supply initialization and final XOR.
fn crc_update(
    mut crc: u32,
    bytes: &[u8],
) -> u32 {
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & 0u32.wrapping_sub(crc & 1));
        }
    }
    crc
}

/// CRC-32/ISO-HDLC: reflected polynomial, all-ones initial value and final XOR.
/// Returns the checksum of `bytes`; an empty slice returns zero. Detects corruption,
/// not malicious replacement or authenticity.
pub fn crc32(bytes: &[u8]) -> u32 { !crc_update(u32::MAX, bytes) }

/// Returns the envelope checksum of `bytes`, excluding its checksum field at bytes 32..36.
fn page_crc(bytes: &[u8; PAGE_BYTES]) -> u32 { !crc_update(crc_update(u32::MAX, &bytes[..32]), &bytes[36..]) }

/// Returns little-endian u16 from `bytes` at byte `at`; panics unless two bytes remain.
fn u16_at(
    bytes: &[u8],
    at: usize,
) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}
/// Returns little-endian u32 from `bytes` at byte `at`; panics unless four bytes remain.
fn u32_at(
    bytes: &[u8],
    at: usize,
) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}
/// Returns little-endian u64 from `bytes` at byte `at`; panics unless eight bytes remain.
fn u64_at(
    bytes: &[u8],
    at: usize,
) -> u64 {
    u64::from_le_bytes([
        bytes[at],
        bytes[at + 1],
        bytes[at + 2],
        bytes[at + 3],
        bytes[at + 4],
        bytes[at + 5],
        bytes[at + 6],
        bytes[at + 7],
    ])
}

/// Returns the physical byte offset for `slot` and `copy`; callers must first bound
/// slot below four and copy below two. Arithmetic itself does not enforce the reservation.
fn base(
    slot: u8,
    copy: u8,
) -> u32 {
    FLASH_OFFSET + u32::from(slot) * SLOT_BYTES as u32 + u32::from(copy) * COPY_BYTES as u32
}

/// Writes canonical envelope for `capture` into `page`, filling reserved bytes with
/// 0xFF, and returns its CRC. Does not validate supplied metadata or access flash.
fn header(
    page: &mut [u8; PAGE_BYTES],
    capture: StoredCapture,
) -> u32 {
    page.fill(255);
    page[..8].copy_from_slice(HEADER_MAGIC);
    page[8..10].copy_from_slice(&VERSION.to_le_bytes());
    page[10..12].copy_from_slice(&(PAGE_BYTES as u16).to_le_bytes());
    page[12] = capture.slot;
    page[13] = capture.copy;
    page[16..24].copy_from_slice(&capture.generation.to_le_bytes());
    page[24..28].copy_from_slice(&capture.length.to_le_bytes());
    page[28..32].copy_from_slice(&capture.payload_crc.to_le_bytes());
    let crc = page_crc(page);
    page[32..36].copy_from_slice(&crc.to_le_bytes());
    crc
}

/// Returns the header classification of `page` for expected `slot`/`copy`, checking
/// lengths, nonzero generation, reserved bytes and CRC for version one.
/// Unknown versions are protected before other semantic checks; erased pages require
/// the separate whole-copy empty check and classify corrupt here.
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
    let version = u16_at(page, 8);
    if version != VERSION {
        return Err(CopyIssue::UnsupportedSchema(version));
    }
    let generation = u64_at(page, 16);
    let length = u32_at(page, 24);
    if u16_at(page, 10) != PAGE_BYTES as u16
        || page[12] != slot
        || page[13] != copy
        || page[14..16] != [255; 2]
        || page[36..].iter().any(|&b| b != 255)
        || generation == 0
        || length == 0
        || length > PAYLOAD_MAX as u32
        || page_crc(page) != u32_at(page, 32)
    {
        return Err(CopyIssue::Corrupt);
    }
    Ok(StoredCapture {
        slot,
        copy,
        generation,
        length,
        payload_crc: u32_at(page, 28),
    })
}

/// Writes a canonical commit envelope into `page`, binding `capture` and `header_crc`,
/// filling reserved bytes with 0xFF and inserting the commit CRC. Returns unit; no flash I/O.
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
fn valid_commit(
    page: &[u8; PAGE_BYTES],
    capture: StoredCapture,
    header_crc: u32,
) -> bool {
    &page[..8] == COMMIT_MAGIC
        && u16_at(page, 8) == VERSION
        && page[10] == capture.slot
        && page[11] == capture.copy
        && u64_at(page, 12) == capture.generation
        && u32_at(page, 20) == capture.length
        && u32_at(page, 24) == capture.payload_crc
        && u32_at(page, 28) == header_crc
        && page[36..].iter().all(|&b| b == 255)
        && page_crc(page) == u32_at(page, 32)
}

/// Reads the copy at physical `address` through exclusively owned `storage`, reusing
/// `page` as scratch. Returns true only if all copy bytes are 0xFF, false at the first
/// nonerased page, or the adapter error. Read-only; cancellation may leave scratch changed.
async fn erased<S: Storage>(
    storage: &mut S,
    address: u32,
    page: &mut [u8; PAGE_BYTES],
) -> Result<bool, Error<S::Error>> {
    for offset in (0..COPY_BYTES).step_by(PAGE_BYTES) {
        storage
            .read(address + offset as u32, page)
            .await
            .map_err(Error::Storage)?;
        if page.iter().any(|&b| b != 255) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Returns whether admitted `capture`'s payload CRC matches flash read through exclusive
/// `storage`, using `page` scratch. Metadata must already be bounded by header admission.
/// Propagates read errors; cancellation affects scratch only and never programs flash.
async fn payload_valid<S: Storage>(
    storage: &mut S,
    capture: StoredCapture,
    page: &mut [u8; PAGE_BYTES],
) -> Result<bool, Error<S::Error>> {
    let mut crc = u32::MAX;
    let length = capture.length as usize;
    for offset in (0..length).step_by(PAGE_BYTES) {
        let count = (length - offset).min(PAGE_BYTES);
        storage
            .read(
                base(capture.slot, capture.copy) + PAGE_BYTES as u32 + offset as u32,
                &mut page[..count],
            )
            .await
            .map_err(Error::Storage)?;
        crc = crc_update(crc, &page[..count]);
    }
    Ok(!crc == capture.payload_crc)
}

/// Returns full physical-copy admission for prevalidated `slot`/`copy` using exclusive
/// `storage`: whole-copy erasure or header/commit/payload integrity. Adapter read errors
/// propagate; unknown journal versions remain protected without payload interpretation.
async fn inspect_copy<S: Storage>(
    storage: &mut S,
    slot: u8,
    copy: u8,
) -> Result<Result<StoredCapture, CopyIssue>, Error<S::Error>> {
    let mut page = [0; PAGE_BYTES];
    let address = base(slot, copy);
    storage.read(address, &mut page).await.map_err(Error::Storage)?;
    if page.iter().all(|&b| b == 255) {
        return Ok(if erased(storage, address, &mut page).await? {
            Err(CopyIssue::Empty)
        } else {
            Err(CopyIssue::Corrupt)
        });
    }
    let state = parse_header(&page, slot, copy);
    let Ok(capture) = state else {
        return Ok(state);
    };
    let header_crc = u32_at(&page, 32);
    storage
        .read(address + COMMIT_OFFSET as u32, &mut page)
        .await
        .map_err(Error::Storage)?;
    if !valid_commit(&page, capture, header_crc) || !payload_valid(storage, capture, &mut page).await? {
        return Ok(Err(CopyIssue::Corrupt));
    }
    Ok(state)
}

/// Inspect both copies including payload integrity. Unknown formats stay visible.
/// Reads zero-based `slot` through exclusively held `storage`, returning both states
/// and the highest valid generation. Invalid slots, equal valid generations or adapter
/// failures return errors. Read-only and cancellable without flash mutation.
pub async fn inspect_slot<S: Storage>(
    storage: &mut S,
    slot: u8,
) -> Result<SlotInfo, Error<S::Error>> {
    if slot >= SLOT_COUNT {
        return Err(Error::InvalidSlot);
    }
    let mut info = SlotInfo {
        copies: [Err(CopyIssue::Empty); 2],
        selected: None,
    };
    for copy in 0..2 {
        let state = inspect_copy(storage, slot, copy).await?;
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
        }
        info.copies[usize::from(copy)] = state;
    }
    Ok(info)
}

/// Returns the no-selected-copy error for `info`: first unknown schema, all-empty,
/// otherwise corrupt. Caller must already establish that `selected` is absent.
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
/// The storage adapter must exclusively own this journal for the entire future.
/// Returns the newest verified envelope in zero-based `slot`, loading its exact payload
/// prefix into `destination` through `storage`; destination tail stays unchanged.
/// Propagates slot/admission/read/CRC errors and rejects a destination shorter than payload.
pub async fn load_slot<S: Storage>(
    storage: &mut S,
    slot: u8,
    destination: &mut [u8],
) -> Result<StoredCapture, Error<S::Error>> {
    let info = inspect_slot(storage, slot).await?;
    let capture = info.selected().ok_or_else(|| unavailable(info))?;
    read_payload(storage, capture, destination).await
}

/// Reverifies exact `capture` against exclusively held `storage`, returning unit on
/// identity/integrity equality. Rejects out-of-range slot/copy and changed/invalid bytes;
/// read failures propagate. Performs no writes.
async fn checked_copy<S: Storage>(
    storage: &mut S,
    capture: StoredCapture,
) -> Result<(), Error<S::Error>> {
    if capture.slot >= SLOT_COUNT || capture.copy >= 2 {
        return Err(Error::InvalidSlot);
    }
    if inspect_copy(storage, capture.slot, capture.copy).await? != Ok(capture) {
        return Err(Error::VerifyFailed);
    }
    Ok(())
}

/// Read at most one page from a fully verified copy. Supplied metadata is checked
/// against flash, not trusted as an address. Retain exclusive storage ownership.
/// Fills `prefix` from exact `capture` through `storage`, returning unit on success.
/// Rejects lengths above 256 or payload size, then reverifies the entire copy before
/// reading; zero length is allowed. On read error the prefix may be partially changed.
pub async fn read_prefix<S: Storage>(
    storage: &mut S,
    capture: StoredCapture,
    prefix: &mut [u8],
) -> Result<(), Error<S::Error>> {
    if prefix.len() > PAGE_BYTES || prefix.len() > capture.length as usize {
        return Err(Error::InvalidLength);
    }
    checked_copy(storage, capture).await?;
    storage
        .read(base(capture.slot, capture.copy) + PAGE_BYTES as u32, prefix)
        .await
        .map_err(Error::Storage)
}

/// Load a particular verified generation, including an older supported payload
/// when the newer copy has an unsupported application format. Never mutates flash.
/// Returns exact `capture` after reverification through exclusive `storage` and filling
/// `destination`'s payload prefix. Rejects changed metadata, short destination and CRC/read
/// failures; errors/cancellation may leave partial untrusted destination bytes.
pub async fn load_copy<S: Storage>(
    storage: &mut S,
    capture: StoredCapture,
    destination: &mut [u8],
) -> Result<StoredCapture, Error<S::Error>> {
    checked_copy(storage, capture).await?;
    read_payload(storage, capture, destination).await
}

/// Reads already-admitted `capture` through exclusive `storage` into `destination`'s
/// payload prefix and returns its envelope after CRC validation. Destination tail is
/// untouched. Short buffers fail before reading; later failures/cancellation can leave
/// a partial untrusted prefix. Caller supplies bounded slot/copy/length metadata.
async fn read_payload<S: Storage>(
    storage: &mut S,
    capture: StoredCapture,
    destination: &mut [u8],
) -> Result<StoredCapture, Error<S::Error>> {
    let length = capture.length as usize;
    if destination.len() < length {
        return Err(Error::BufferTooSmall);
    }
    for (index, chunk) in destination[..length].chunks_mut(PAGE_BYTES).enumerate() {
        storage
            .read(
                base(capture.slot, capture.copy) + PAGE_BYTES as u32 + (index * PAGE_BYTES) as u32,
                chunk,
            )
            .await
            .map_err(Error::Storage)?;
    }
    if crc32(&destination[..length]) != capture.payload_crc {
        return Err(Error::VerifyFailed);
    }
    Ok(capture)
}

/// Replace the inactive copy only. A failed/cancelled future must never be resumed
/// as an implicit retry. Reinspect after an unknown commit outcome.
/// Saves nonempty `payload` (at most 8192 bytes) to zero-based `slot` through exclusive
/// `storage`, returning its readback-verified new envelope. Refuses either unknown journal
/// copy, ambiguous/exhausted generations and nonempty slots without a valid copy.
/// Erases only the inactive copy, writes/verifies header and payload, then commits last.
/// Adapter/verification failure can occur after the new copy committed; prior valid copy
/// remains intact, but an interrupted first save can require explicit reset.
pub async fn save_slot<S: Storage>(
    storage: &mut S,
    slot: u8,
    payload: &[u8],
) -> Result<StoredCapture, Error<S::Error>> {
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
                1 - previous.copy,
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
        length: payload.len() as u32,
        payload_crc: crc32(payload),
    };
    let address = base(slot, copy);
    for offset in (0..COPY_BYTES).step_by(SECTOR_BYTES) {
        storage
            .erase_sector(address + offset as u32)
            .await
            .map_err(Error::Storage)?;
    }
    let mut page = [255; PAGE_BYTES];
    if !erased(storage, address, &mut page).await? {
        return Err(Error::VerifyFailed);
    }
    let header_crc = header(&mut page, capture);
    storage.program_page(address, &page).await.map_err(Error::Storage)?;
    for (index, chunk) in payload.chunks(PAGE_BYTES).enumerate() {
        page.fill(255);
        page[..chunk.len()].copy_from_slice(chunk);
        storage
            .program_page(address + PAGE_BYTES as u32 + (index * PAGE_BYTES) as u32, &page)
            .await
            .map_err(Error::Storage)?;
    }
    storage.read(address, &mut page).await.map_err(Error::Storage)?;
    if parse_header(&page, slot, copy) != Ok(capture)
        || u32_at(&page, 32) != header_crc
        || !payload_valid(storage, capture, &mut page).await?
    {
        return Err(Error::VerifyFailed);
    }
    commit(&mut page, capture, header_crc);
    storage
        .program_page(address + COMMIT_OFFSET as u32, &page)
        .await
        .map_err(Error::Storage)?;
    if inspect_copy(storage, slot, copy).await? != Ok(capture) {
        return Err(Error::VerifyFailed);
    }
    Ok(capture)
}

/// Destructive recovery, exclusively after explicit local confirmation. This
/// erases both copies, including unknown schemas; it is never called by save.
/// Interruption may destroy this slot's only valid copy. Other slots are untouched.
/// Erases zero-based `slot` through exclusive `storage`, returning unit only after both
/// copies read entirely 0xFF. Rejects invalid slot before mutation; adapter/readback errors
/// can leave a partially erased slot. This function does not implement user confirmation.
pub async fn reset_slot<S: Storage>(
    storage: &mut S,
    slot: u8,
) -> Result<(), Error<S::Error>> {
    if slot >= SLOT_COUNT {
        return Err(Error::InvalidSlot);
    }
    let address = base(slot, 0);
    for offset in (0..SLOT_BYTES).step_by(SECTOR_BYTES) {
        storage
            .erase_sector(address + offset as u32)
            .await
            .map_err(Error::Storage)?;
    }
    let mut page = [0; PAGE_BYTES];
    for copy in 0..2 {
        if !erased(storage, base(slot, copy), &mut page).await? {
            return Err(Error::VerifyFailed);
        }
    }
    Ok(())
}
