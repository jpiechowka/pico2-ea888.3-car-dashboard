//! Discovery of the single reviewed slot-zero image definition in the first flash sector.
use serde::Serialize;

use super::{Elf, FLASH_START, ProgramMap, sha};

/// First byte past the 4096-byte ROM discovery window.
const WINDOW_END: u32 = FLASH_START + 4096;
/// Start marker for a linked block.
const START: u32 = 0xFFFF_DED3;
/// Closing marker required after the link word.
const END: u32 = 0xAB12_3579;
/// Exact little-endian words of the supported secure ARM root with a self link.
const ROOT: [u32; 5] = [START, 0x1021_0142, 0x0000_01FF, 0, END];

/// Supported root identity. Device boot state remains a separate qualification.
#[derive(Debug, Serialize)]
pub(crate) struct BootRecord {
    /// Name of the approved boot block contract.
    pub policy: &'static str,
    /// Physical byte address of the block start.
    pub root_address: u32,
    /// SHA-256 of exactly twenty verified root bytes, lowercase hexadecimal.
    pub root_sha256: String,
}

/// Read word `index` relative to aligned byte `base` from the physical pages in `map`.
/// Return no word for absent pages, overflow or a partially covered word.
///
/// Only one fully backed boot root in the permitted window may identify the image. See
/// [`boot_window_discovery`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests.rs).
fn read(
    map: &ProgramMap,
    base: u32,
    index: u32,
) -> Option<u32> {
    let address = base.checked_add(index.checked_mul(4)?)?;
    let page = map.pages.get(&(address & !255))?;
    let offset = usize::try_from(address & 255).ok()?;
    Some(u32::from_le_bytes(*page.get(offset..)?.first_chunk()?))
}

/// Recognize a complete second block beginning at `address` in `map`. A start marker
/// alone can be literal data. The last legal start can have a tail beyond the first sector.
///
/// Only one fully backed boot root in the permitted window may identify the image. See
/// [`boot_window_discovery`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests.rs).
///
/// Return `Some(())` only for a complete block, including its link and trailer.
///
/// Stop on the first invalid item or uncovered word and cap traversal at 160 words.
fn complete_envelope(
    map: &ProgramMap,
    address: u32,
) -> Option<()> {
    let mut cursor = 1_u32;
    for _ in 0..160_u32 {
        let item = read(map, address, cursor)?;
        let tag = item & 255;
        if tag == 255 {
            let count = (item >> 8_u32) & 0xFFFF;
            let _link = read(map, address, cursor.checked_add(1)?)?;
            let closing = read(map, address, cursor.checked_add(2)?)?;
            return (item >> 24 == 0 && count == cursor.checked_sub(1)? && closing == END).then_some(());
        }
        let size = (item >> 8_u32) & if tag & 128 == 0 { 255 } else { 0xFFFF };
        let next = cursor.checked_add(size)?;
        // Item content can extend to byte 628 relative to the block marker.
        if size == 0 || next > 157 {
            return None;
        }
        for index in cursor..next {
            let _covered = read(map, address, index)?;
        }
        cursor = next;
    }
    None
}

/// Verify `elf` has exactly one file-backed start section with a unique mapping in
/// `map`. Return the validated root identity.
///
/// Only one fully backed boot root in the permitted window may identify the image. See
/// [`boot_window_discovery`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests.rs).
///
/// # Errors
/// Reject unsupported roots, incomplete discovery prefixes and additional blocks.
pub(super) fn boot_metadata(
    elf: &Elf,
    map: &ProgramMap,
) -> Result<BootRecord, String> {
    let section = elf.section(".start_block")?;
    let root = elf.physical(section, 20)?;
    if !root.is_multiple_of(4) || root < FLASH_START || root.checked_add(20).is_none_or(|end| end > WINDOW_END) {
        return Err("start block outside boot window".into());
    }
    let mut bytes = Vec::with_capacity(20);
    for (index, expected) in (0_u32..).zip(ROOT) {
        if read(map, root, index) != Some(expected) {
            return Err("unsupported boot root or linked metadata".into());
        }
        bytes.extend_from_slice(&expected.to_le_bytes());
    }
    for address in (FLASH_START..WINDOW_END).step_by(4) {
        let first = read(map, address, 0);
        if address < root && first.ok_or("boot search prefix coverage")? == START {
            return Err("unsupported boot search prefix".into());
        }
        if address > root && first == Some(START) && complete_envelope(map, address).is_some() {
            return Err("additional boot-window block".into());
        }
    }
    Ok(BootRecord {
        policy: "slot0_secure_self_link_v1",
        root_address: root,
        root_sha256: sha(&bytes),
    })
}
