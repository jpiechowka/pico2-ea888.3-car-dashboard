//! Utility identity markers and reserved ranges. Check physical flash independently of virtual placement.
use alloc::collections::BTreeMap;

use dashboard_config_tools::hex_bytes;
use serde_json::{Value, json};

use super::TOOLS;
use crate::image::{Elf, FLASH_START, ProgramMap, SETTINGS_START};

/// First byte of the 96 KiB capture journal, immediately below the settings sectors.
const START: u32 = 0x101E_6000;

/// Verify that the half-open interval from `start` to `end` is below captured evidence.
///
/// A program page inside the reserved capture journal must fail image admission. See
/// [`journal`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/probe/tests.rs).
///
/// # Errors
/// Return a range error on empty intervals, invalid flash addresses or overlap.
fn program(
    start: u32,
    end: u32,
) -> Result<(), String> {
    if start >= FLASH_START && start < end && end <= START {
        Ok(())
    } else {
        Err("program range overlaps capture slots or leaves flash".into())
    }
}

/// Return the verified capture reservation for `elf` and `map`.
///
/// A program page inside the reserved capture journal must fail image admission. See
/// [`journal`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/probe/tests.rs).
///
/// # Errors
/// Reject missing or duplicate boundary symbols, conflicting physical mappings, erases or pages.
pub(crate) fn reservation(
    elf: &Elf,
    map: &ProgramMap,
) -> Result<Value, String> {
    for (key, expected) in [
        ("__captures_start", START),
        ("__captures_end", SETTINGS_START),
        ("__settings_start", SETTINGS_START),
        ("__settings_end", 0x1020_0000),
    ] {
        if elf.symbol(key)?.value != expected {
            return Err(format!("invalid capture boundary {key}"));
        }
    }
    for seg in elf.segments.iter().filter(|section| section.kind == 1) {
        let size = if seg.file_size != 0 {
            seg.file_size
        } else if seg.memory_size != 0 && (FLASH_START..0x1020_0000).contains(&seg.physical) {
            seg.memory_size
        } else {
            continue;
        };
        program(
            seg.physical,
            seg.physical.checked_add(size).ok_or("physical extent overflow")?,
        )?;
    }
    for &(start, end) in map
        .payload_ranges
        .iter()
        .chain(&map.erase_ranges)
        .chain(&map.verification_ranges)
    {
        program(start, end)?;
    }
    for &address in map.pages.keys() {
        if !address.is_multiple_of(256) {
            return Err("unaligned utility page".into());
        }
        program(address, address.checked_add(256).ok_or("page overflow")?)?;
    }
    Ok(
        json!({"captures_start":START,"captures_end":SETTINGS_START,"bytes":SETTINGS_START-START,"settings_start":SETTINGS_START,"policy":"program_LOAD_erase_verification_and_UF2_exclude_captures"}),
    )
}

/// Return the physical address and bytes for a single `name` section with one `owner` in `elf`.
///
/// A duplicate symbol or overlapping physical mapping cannot establish a trusted source marker. See
/// [`markers`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/probe/tests.rs).
///
/// # Errors
/// Reject wrong lengths, mutable or executable sections, aliases or mismatched LOAD mappings.
fn marker<const N: usize>(
    elf: &Elf,
    name: &str,
    owner: &str,
) -> Result<(u32, [u8; N]), String> {
    let section = elf.section(name)?;
    let address = section.address;
    let size = u32::try_from(N).map_err(|error| error.to_string())?;
    // SHF_GNU_RETAIN is the only permitted flag in addition to allocation.
    if section.kind != 1 || !matches!(section.flags, 2 | 0x0020_0002) || section.size != size {
        return Err(format!("invalid marker section {name}"));
    }
    let symbol = elf.symbol(owner)?;
    if symbol.value != address
        || symbol.size != size
        || symbol.index != section.index
        || symbol.info & 15 != 1
        || elf.physical(section, size)? != address
    {
        return Err(format!("invalid marker mapping {name}"));
    }
    program(address, address.checked_add(size).ok_or("marker overflow")?)?;
    Ok((
        address,
        elf.section_bytes(name)?
            .try_into()
            .map_err(|error| format!("marker length: {error}"))?,
    ))
}

/// Return the linked operation in `elf`, checking `expected` when provided.
///
/// All 256 possible linked byte values must select exactly the supported utility or fail. See
/// [`policy`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/probe/tests.rs).
///
/// # Errors
/// Never substitute a filename for a missing or conflicting policy marker.
pub(crate) fn tool(
    elf: &Elf,
    expected: Option<&str>,
) -> Result<&'static str, String> {
    let (_, [code]) = marker(elf, ".probe_tool", "BLE_PROBE_TOOL_KIND")?;
    let actual = *TOOLS.get(usize::from(code)).ok_or("unknown linked utility")?;
    if expected.is_some_and(|required| required != actual) {
        return Err("linked utility differs from requested policy".into());
    }
    Ok(actual)
}

/// Return the source marker from `elf` with the optional `expected` digest binding.
///
/// A duplicate symbol or overlapping physical mapping cannot establish a trusted source marker. See
/// [`markers`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/probe/tests.rs).
///
/// # Errors
/// Only layout checks accept a zero identity. Reject mismatches in admitted images.
pub(super) fn identity(
    elf: &Elf,
    expected: Option<&str>,
) -> Result<Value, String> {
    let (address, raw) = marker::<32>(elf, ".probe_identity", "BLE_PROBE_SOURCE_DIGEST")?;
    let digest = hex_bytes(&raw);
    let available = raw != [0; 32];
    if expected.is_some_and(|required| !available || required != digest) {
        return Err("linked utility source digest differs".into());
    }
    Ok(
        json!({"digest":digest,"available":available,"snapshot_bound":expected.is_some(),"physical_address":address,"bytes":32}),
    )
}

/// Return the expected byte sizes after checking the two framebuffers and render stack of `elf`.
///
/// Linked utility objects must satisfy their individual storage constraints. See
/// [`ram`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/probe/tests.rs).
///
/// # Errors
/// Reject aliases, non-objects, wrong sizes and any range outside main SRAM.
pub(super) fn objects(elf: &Elf) -> Result<BTreeMap<&'static str, u32>, String> {
    let sizes = BTreeMap::from([
        ("BLE_PROBE_FRAMEBUFFER_0", 153_600_u32),
        ("BLE_PROBE_FRAMEBUFFER_1", 153_600_u32),
        ("BLE_PROBE_CORE1_STACK", 0x8000_u32),
    ]);
    let mut ranges = Vec::new();
    for (&name, &size) in &sizes {
        let obj = elf.symbol(name)?;
        let end = obj.value.checked_add(size).ok_or("SRAM extent overflow")?;
        if obj.value < 0x2000_0000 || end > 0x2008_0000 || obj.info & 15 != 1 || obj.size != size {
            return Err(format!("invalid SRAM object {name}"));
        }
        if ranges.iter().any(|&(first, last)| obj.value < last && end > first) {
            return Err("utility SRAM objects overlap".into());
        }
        ranges.push((obj.value, end));
    }
    Ok(sizes)
}
