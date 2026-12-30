//! Physical marker, slot and RAM validation without a board.
use alloc::collections::BTreeMap;

use super::{TOOLS, layout};
use crate::checks::{Checked as _, check, check_eq};
use crate::image::elf::{Section, Segment, Symbol};
use crate::image::{Elf, ProgramMap};

/// Return a synthetic linked identity marker and contiguous source bytes.
fn fixture() -> Elf {
    let address = 0x1000_0100;
    let section = Section {
        name: ".probe_identity".into(),
        index: 0,
        kind: 1,
        flags: 2,
        address,
        offset: 0,
        size: 32,
        link: 0,
        entry_size: 0,
    };
    let symbol = Symbol {
        name: "BLE_PROBE_SOURCE_DIGEST".into(),
        value: address,
        size: 32,
        info: 17,
        index: 0,
    };
    let segment = Segment {
        kind: 1,
        offset: 0,
        virtual_address: address,
        physical: address,
        file_size: 32,
        memory_size: 32,
        flags: 4,
        alignment: 1,
    };
    Elf {
        data: vec![0; 32],
        sections: vec![section],
        symbols: vec![symbol],
        segments: vec![segment],
    }
}
/// Return a mismatch on incorrect acceptance of unavailable, ambiguous or non-read-only identities.
///
/// # Errors
/// Return a malformed fixture or mismatched assertion.
#[test]
fn markers() -> Result<(), String> {
    let mut elf = fixture();
    let _observed = layout::identity(&elf, None)?;
    check!(layout::identity(&elf, Some(&"00".repeat(32))).is_err());
    elf.data.fill(170);
    let digest = "aa".repeat(32);
    let _verified = layout::identity(&elf, Some(&digest))?;
    check!(layout::identity(&elf, Some(&"ab".repeat(32))).is_err());
    for flags in [1_u32, 3, 6, 0x0020_0006, 0x0020_0002, 2] {
        elf.sections.first_mut().checked()?.flags = flags;
        check_eq!(layout::identity(&elf, None).is_ok(), matches!(flags, 2 | 0x0020_0002));
    }
    let mut invalid = elf.clone();
    invalid.segments.first_mut().checked()?.physical = 0x1000_0200;
    check!(layout::identity(&invalid, None).is_err());
    invalid = elf.clone();
    invalid.data.truncate(31);
    check!(layout::identity(&invalid, None).is_err());
    invalid = elf.clone();
    invalid.symbols.extend_from_within(..);
    check!(layout::identity(&invalid, None).is_err());
    invalid = elf.clone();
    invalid.sections.extend_from_within(..);
    check!(layout::identity(&invalid, None).is_err());
    elf.segments.extend_from_within(..);
    check!(layout::identity(&elf, None).is_err());
    Ok(())
}
/// Check each linked discriminator and return mismatches, including out-of-range bytes.
///
/// # Errors
/// Return an unexpected policy result.
#[test]
fn policy() -> Result<(), String> {
    let mut elf = fixture();
    let section = elf.sections.first_mut().checked()?;
    section.name = ".probe_tool".into();
    section.size = 1;
    let symbol = elf.symbols.first_mut().checked()?;
    symbol.name = "BLE_PROBE_TOOL_KIND".into();
    symbol.size = 1;
    for code in 0_u8..=u8::MAX {
        elf.data.fill(code);
        check_eq!(layout::tool(&elf, None).ok(), TOOLS.get(usize::from(code)).copied());
        for tool in TOOLS {
            check_eq!(
                layout::tool(&elf, Some(tool)).ok(),
                TOOLS.get(usize::from(code)).filter(|&&name| name == tool).copied()
            );
        }
    }
    Ok(())
}
/// Return a test symbol for `name` at `value` spanning `size` bytes.
fn object(
    name: &str,
    value: u32,
    size: u32,
) -> Symbol {
    Symbol {
        name: name.into(),
        value,
        size,
        info: 17,
        index: 0,
    }
}
/// Return a mismatch if the utility can occupy another object's memory or wrap its extent.
///
/// # Errors
/// Return fixture construction or assertion errors.
#[test]
fn ram() -> Result<(), String> {
    let mut elf = fixture();
    elf.symbols = vec![
        object("BLE_PROBE_FRAMEBUFFER_0", 0x2000_0000, 153_600),
        object("BLE_PROBE_FRAMEBUFFER_1", 0x2002_5800, 153_600),
        object("BLE_PROBE_CORE1_STACK", 0x2007_8000, 0x8000),
    ];
    let _objects = layout::objects(&elf)?;
    for address in [0x2000_0000, 0x2004_AFFF, 0x2007_8001, u32::MAX] {
        elf.symbols.last_mut().checked()?.value = address;
        check!(layout::objects(&elf).is_err());
    }
    Ok(())
}
/// Return errors if a physical erase, verification, load or page can touch the first capture byte.
///
/// # Errors
/// Return a changed boundary decision.
#[test]
fn journal() -> Result<(), String> {
    let mut elf = fixture();
    let start = 0x101E_6000_u32;
    elf.symbols = vec![
        object("__captures_start", start, 0),
        object("__captures_end", 0x101F_E000, 0),
        object("__settings_start", 0x101F_E000, 0),
        object("__settings_end", 0x1020_0000, 0),
    ];
    let mut map = ProgramMap {
        pages: BTreeMap::from([(0x101E_5F00, [0; 256])]),
        payload_ranges: vec![],
        verification_ranges: vec![],
        erase_ranges: vec![(0x101E_5000, start)],
        payload_sha256: String::new(),
    };
    let _reservation = layout::reservation(&elf, &map)?;
    let bad = (0x101E_5000, 0x101E_6001);
    map.erase_ranges.push(bad);
    check!(layout::reservation(&elf, &map).is_err());
    map.erase_ranges.clear();
    map.verification_ranges.push(bad);
    check!(layout::reservation(&elf, &map).is_err());
    map.verification_ranges.clear();
    map.payload_ranges.push(bad);
    check!(layout::reservation(&elf, &map).is_err());
    map.payload_ranges.clear();
    check!(map.pages.insert(start, [0; 256]).is_none());
    check!(layout::reservation(&elf, &map).is_err());
    map.pages.clear();
    let load = elf.segments.first_mut().checked()?;
    load.physical = start;
    load.file_size = 0;
    check!(layout::reservation(&elf, &map).is_err());
    Ok(())
}

/// Refuse an unqualified tool marker and preserve the output when the input is not an ELF.
///
/// # Errors
/// Return unexpected acceptance or publication.
#[test]
fn rejected_utility_never_publishes() -> Result<(), String> {
    use std::fs;

    use tempfile::tempdir;

    use super::{inspect, run};
    let identity = fixture();
    check!(inspect(&identity, (Some("ble-probe"), None)).is_err_and(|error| error.contains(".probe_tool")));
    let dir = tempdir().checked()?;
    let input = dir.path().join("input.elf");
    let result = dir.path().join("result.json");
    fs::write(&input, b"invalid").checked()?;
    let arguments = [
        input.into_os_string(),
        "--elf-only".into(),
        "--expected-tool".into(),
        "ble-probe".into(),
        "--result".into(),
        result.as_os_str().to_owned(),
    ];
    check!(run(&arguments).is_err_and(|error| error.contains("truncated ELF")));
    check!(!result.try_exists().checked()?);
    Ok(())
}
