//! Canonical physical payload and UF2 checks for the pinned picotool producer.
//! Addresses are byte addresses. Ranges always use an exclusive upper bound.
use alloc::collections::BTreeMap;
use std::path::Path;

use serde::Serialize;
use sha2::{Digest as _, Sha256};

use super::boot::{BootRecord, boot_metadata};
use super::elf::LOAD;
use super::linked::{LinkedRecord, StartupRecord};
use super::{Elf, FLASH_START, SETTINGS_START, bounded, extent, sha, word};

/// Maximum number of 256-byte pages below the two reserved settings sectors.
const PAGE_LIMIT: usize = 8160;
/// Upper bound for the complete UF2 byte stream.
const UF2_LIMIT: usize = PAGE_LIMIT * 512;
/// Only the RP2350 secure ARM UF2 family is accepted.
const FAMILY: u32 = 0xE48B_FF59;

/// Validated flash contents, including zero padding required by the pinned producer.
#[derive(Debug)]
pub(crate) struct ProgramMap {
    /// Physical LOAD payloads, sorted by start address.
    pub payload_ranges: Vec<(u32, u32)>,
    /// Coalesced byte ranges for verification.
    pub verification_ranges: Vec<(u32, u32)>,
    /// Union of touched erase sectors in physical flash.
    pub erase_ranges: Vec<(u32, u32)>,
    /// Canonical UF2 pages in ascending physical address order.
    pub pages: BTreeMap<u32, [u8; 256]>,
    /// Lowercase SHA-256 of the domain, each address and length, and the original bytes.
    pub payload_sha256: String,
}

/// Schema 1 UF2 evidence, limited to file equality with the validated program map.
#[derive(Debug, Serialize)]
pub(crate) struct Uf2Record {
    /// Physical sector ranges, excluding untouched gaps.
    pub erase_ranges: Vec<(u32, u32)>,
    /// RP2350 secure ARM family ID.
    pub family: u32,
    /// Number of 512-byte UF2 records.
    pub page_count: usize,
    /// Framed physical payload digest.
    pub payload_sha256: String,
    /// Evidence schema, presently 1.
    pub schema_version: u8,
    /// Fixed claim describing the equality check.
    pub scope: &'static str,
    /// Lowercase SHA-256 of the complete UF2, including padding.
    pub uf2_sha256: String,
}

/// Schema 1 program evidence. File checks grant no device or execution authority.
#[derive(Debug, Serialize)]
pub(crate) struct ProgramRecord {
    /// Checked physical root and accepted boot policy.
    pub boot_metadata: BootRecord,
    /// Lowercase SHA-256 of every ELF byte.
    pub elf_sha256: String,
    /// Physical erase ranges in bytes.
    pub erase_ranges: Vec<(u32, u32)>,
    /// Required number of 512-byte UF2 blocks.
    pub expected_uf2_pages: usize,
    /// Present only when an accepted EAV is compared to the linked configuration.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub linked_configuration: Option<LinkedRecord>,
    /// Present only when startup and converted artwork are compared to linked bytes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub linked_startup: Option<StartupRecord>,
    /// Sorted physical LOAD ranges, excluding padding.
    pub payload_ranges: Vec<(u32, u32)>,
    /// Domain-separated physical payload digest.
    pub payload_sha256: String,
    /// Evidence schema, presently 1.
    pub schema_version: u8,
    /// Scope of this record, separate from optional UF2 equality.
    pub scope: &'static str,
    /// Present only when a UF2 was supplied and compared successfully.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uf2: Option<Uf2Record>,
    /// Coalesced verification ranges in bytes.
    pub verification_ranges: Vec<(u32, u32)>,
}

/// Merge or append the new byte range from `start` up to but excluding `end` into sorted `ranges` according to
/// `join`, which compares the previous exclusive end with the new start.
///
/// Adjacent spans coalesce while a physical gap remains distinct. See
/// [`physical_extents_and_coalescing`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests.rs).
fn append_range(
    ranges: &mut Vec<(u32, u32)>,
    start: u32,
    end: u32,
    join: fn(u32, u32) -> bool,
) {
    if let Some(previous) = ranges.last_mut().filter(|previous| join(previous.1, start)) {
        previous.1 = previous.1.max(end);
    } else {
        ranges.push((start, end));
    }
}

/// Copy `data` at validated physical range from `start` up to but excluding `end` into `pages`.
/// Preserve other fragments sharing a page.
/// Return success when all bytes have been mapped to their pages.
///
/// Adjacent spans coalesce while a physical gap remains distinct. See
/// [`physical_extents_and_coalescing`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests.rs).
///
/// # Errors
/// Fail on any range or length inconsistency.
fn populate(
    pages: &mut BTreeMap<u32, [u8; 256]>,
    start: u32,
    end: u32,
    data: &[u8],
) -> Result<(), String> {
    let mut remaining = data;
    for address in ((start & !255)..end).step_by(256) {
        let page = pages.entry(address).or_insert([0; 256]);
        let offset = usize::try_from(start.saturating_sub(address)).map_err(|error| error.to_string())?;
        let destination = page.get_mut(offset..).ok_or("program page offset")?;
        let chunk = destination.len().min(remaining.len());
        let (source, tail) = remaining.split_at_checked(chunk).ok_or("program fragment length")?;
        destination
            .get_mut(..chunk)
            .ok_or("program page length")?
            .copy_from_slice(source);
        remaining = tail;
    }
    if !remaining.is_empty() {
        return Err("unmapped program bytes".into());
    }
    Ok(())
}

/// Construct the sorted physical LOAD map for `elf`.
/// Return ordered payload, erase and verification ranges, pages and digest.
///
/// Adjacent spans coalesce while a physical gap remains distinct. See
/// [`physical_extents_and_coalescing`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests.rs).
///
/// # Errors
/// Reject overlaps, empty maps, invalid extents or any data or erase sector in reserved flash.
pub(super) fn program_map(elf: &Elf) -> Result<ProgramMap, String> {
    let mut loads: Vec<_> = elf
        .segments
        .iter()
        .filter(|segment| segment.kind == LOAD && segment.file_size > 0)
        .collect();
    loads.sort_unstable_by_key(|segment| segment.physical);
    let mut pages = BTreeMap::new();
    let mut payload_ranges = Vec::new();
    let mut verification_ranges = Vec::new();
    let mut erase_ranges = Vec::new();
    let mut digest = Sha256::new();
    digest.update(b"StudioPhysicalPayloadV1\0");
    let mut previous_end = FLASH_START;
    for segment in loads {
        segment.validate(&elf.data)?;
        let start = segment.physical;
        let end = start
            .checked_add(segment.file_size)
            .ok_or("physical program address overflow")?;
        if start < FLASH_START || end > SETTINGS_START {
            return Err("program physical range outside flash".into());
        }
        if start < previous_end {
            return Err("overlapping physical program payload".into());
        }
        previous_end = end;
        let data = extent(&elf.data, segment.offset, segment.file_size)?;
        payload_ranges.push((start, end));
        digest.update(start.to_le_bytes());
        digest.update(segment.file_size.to_le_bytes());
        digest.update(data);
        // Pinned picotool compares the exclusive end sector, even at a sector boundary.
        append_range(&mut verification_ranges, start, end, |prior, next| {
            prior >> 12_u32 == next >> 12_u32
        });
        let low = start & !4095;
        let high = end.checked_next_multiple_of(4096).ok_or("erase envelope overflow")?;
        if low < FLASH_START || low >= high || high > SETTINGS_START {
            return Err("erase envelope outside program flash".into());
        }
        append_range(&mut erase_ranges, low, high, |prior, next| next <= prior);
        populate(&mut pages, start, end, data)?;
    }
    let last = *pages.keys().next_back().ok_or("empty program map")?;
    // Only fill touched sectors, and never extend past the last actual page.
    for &(start, end) in &erase_ranges {
        for address in (start..end.min(last)).step_by(256) {
            let _retained = pages.entry(address).or_insert([0; 256]);
        }
    }
    if pages.len() > PAGE_LIMIT {
        return Err("program page bound".into());
    }
    Ok(ProgramMap {
        pages,
        payload_ranges,
        verification_ranges,
        erase_ranges,
        payload_sha256: dashboard_config_tools::hex_bytes(&digest.finalize()),
    })
}

/// Return the verified map and boot record for `elf`.
///
/// A second complete boot root makes the program identity ambiguous. See
/// [`boot_window_discovery`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests.rs).
///
/// # Errors
/// Fail before emitting evidence
/// if the payload or boot-window checks reject this image.
pub(crate) fn inspect_program(elf: &Elf) -> Result<(ProgramMap, ProgramRecord), String> {
    let map = program_map(elf)?;
    let record = ProgramRecord {
        boot_metadata: boot_metadata(elf, &map)?,
        elf_sha256: sha(&elf.data),
        erase_ranges: map.erase_ranges.clone(),
        expected_uf2_pages: map.pages.len(),
        linked_configuration: None,
        linked_startup: None,
        payload_ranges: map.payload_ranges.clone(),
        payload_sha256: map.payload_sha256.clone(),
        schema_version: 1,
        scope: "program_ranges_and_boot_metadata_only",
        uf2: None,
        verification_ranges: map.verification_ranges.clone(),
    };
    Ok((map, record))
}

/// Read UF2 `path` with a one-byte oversize probe.
/// Return all raw UF2 bytes within the file limit.
///
/// A file one byte beyond the maximum UF2 size is never admitted. See
/// [`bounds_and_arguments`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests.rs).
///
/// # Errors
/// Propagate file errors and reject
/// files exceeding the maximum stored page count before comparison.
pub(crate) fn read_uf2(path: &Path) -> Result<Vec<u8>, String> { bounded(path, UF2_LIMIT, "UF2") }

/// Compare UF2 `data` to `map` in canonical ascending page order and return equality evidence.
///
/// A modified page header, payload or trailer must fail even when the remaining pages are correct. See
/// [`sparse_payload_and_uf2_mutations`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests.rs).
///
/// # Errors
/// Reject any mismatched byte, including nonzero extension space.
pub(crate) fn verify_uf2(
    data: &[u8],
    map: &ProgramMap,
) -> Result<Uf2Record, String> {
    if data.is_empty() || data.len() > UF2_LIMIT || !data.len().is_multiple_of(512) {
        return Err("UF2 byte bound or framing".into());
    }
    let blocks = data.as_chunks::<512>().0.iter();
    let count = blocks.len();
    if count != map.pages.len() {
        return Err("UF2 page count mismatch".into());
    }
    for (number, (block, (&address, expected))) in blocks.zip(&map.pages).enumerate() {
        if word(block, 0)? != 0x0A32_4655 || word(block, 4)? != 0x9E5D_5157 || word(block, 508)? != 0x0AB1_6F30 {
            return Err(format!("UF2 magic at block {number}"));
        }
        if word(block, 8)? != 0x2000 || word(block, 28)? != FAMILY || word(block, 16)? != 256 {
            return Err(format!("UF2 flags, family or payload size at block {number}"));
        }
        if word(block, 12)? != address
            || usize::try_from(word(block, 20)?) != Ok(number)
            || usize::try_from(word(block, 24)?) != Ok(count)
        {
            return Err(format!("UF2 canonical address or sequence at block {number}"));
        }
        if block.get(32..288) != Some(expected.as_slice()) {
            return Err(format!("UF2 payload mismatch at block {number}"));
        }
        if block.get(288..508) != Some([0; 220].as_slice()) {
            return Err(format!("UF2 unsupported extension bytes at block {number}"));
        }
    }
    Ok(Uf2Record {
        erase_ranges: map.erase_ranges.clone(),
        family: FAMILY,
        page_count: count,
        payload_sha256: map.payload_sha256.clone(),
        schema_version: 1,
        scope: "program_map_and_uf2_equality_only",
        uf2_sha256: sha(data),
    })
}
