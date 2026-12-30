//! Independent, small binary fixtures for the offline image gates.
use std::ffi::OsString;
use std::fs;

use dashboard_config::startup::StartupProfile;
use tempfile::tempdir;

use super::elf::{Section, Segment, Symbol};
use super::program::program_map;
use super::{
    Elf,
    FLASH_START,
    SETTINGS_START,
    geometry,
    inspect_program,
    linked,
    linked_configuration,
    linked_startup,
    mutations,
    options,
    read_uf2,
    verify_uf2,
};
use crate::checks::{Checked as _, check, check_eq};
mod lockout;

/// Write `bytes` to `data` at byte `offset` to construct a fixture.
///
/// # Errors
/// Return a fixture error for an invalid offset or truncated destination.
fn put(
    data: &mut [u8],
    offset: usize,
    bytes: &[u8],
) -> Result<(), String> {
    data.get_mut(offset..)
        .checked()?
        .get_mut(..bytes.len())
        .checked()?
        .copy_from_slice(bytes);
    Ok(())
}

/// Write little-endian `values` to `data` from byte `offset`.
///
/// # Errors
/// Return a fixture error for an invalid range.
fn words(
    data: &mut [u8],
    offset: usize,
    values: &[u32],
) -> Result<(), String> {
    let bytes: Vec<_> = values.iter().flat_map(|value| value.to_le_bytes()).collect();
    put(data, offset, &bytes)
}

/// Construct a complete ELF header with a one-byte program and a name table.
///
/// # Errors
/// Return an error if the fixed fixture layout is inconsistent.
fn small() -> Result<Vec<u8>, String> {
    let mut data = vec![0; 256];
    put(&mut data, 0, b"\x7fELF\x01\x01\x01")?;
    words(
        &mut data,
        16,
        &[
            0x0028_0002,
            1,
            FLASH_START,
            52,
            84,
            0,
            0x0020_0034,
            0x0028_0001,
            0x0001_0002,
        ],
    )?;
    words(&mut data, 52, &[1, 200, FLASH_START, FLASH_START, 1, 1, 5, 1])?;
    words(&mut data, 124, &[0, 3, 0, 0, 180, 1, 0, 0, 1, 0])?;
    put(&mut data, 200, &[0x42])?;
    Ok(data)
}

/// Check every size-bearing header, malformed segment, string table and truncated input.
///
/// # Errors
/// Return a failed fixture or unexpected acceptance with its byte position.
#[test]
fn elf_header_boundaries() -> Result<(), String> {
    let good = small()?;
    let map = program_map(&Elf::parse(good.clone())?)?;
    check_eq!(map.pages.get(&FLASH_START).checked()?.first(), Some(&0x42));
    for size in [0, 6, 51, 60, 130, 200] {
        check!(
            Elf::parse(good.get(..size).checked()?.to_vec()).is_err(),
            "accepted {size} bytes"
        );
    }
    for (offset, value) in [
        (16, 1_u16),
        (18, 3),
        (20, 2),
        (40, 51),
        (42, 31),
        (44, 0),
        (44, 1025),
        (46, 39),
        (48, 4097),
        (50, 2),
    ] {
        let mut bad = good.clone();
        put(&mut bad, offset, &value.to_le_bytes())?;
        check!(Elf::parse(bad).is_err(), "header offset {offset}");
    }
    for (offset, value) in [
        (0, 0),
        (28, u32::MAX),
        (32, u32::MAX),
        (56, u32::MAX),
        (60, u32::MAX),
        (64, u32::MAX),
        (68, 2),
        (80, 3),
        (80, 16),
        (124, 1),
        (128, 8),
        (140, 256),
        (144, 0),
    ] {
        let mut bad = good.clone();
        words(&mut bad, offset, &[value])?;
        check!(Elf::parse(bad).is_err(), "invalid field at {offset}");
    }
    let mut unterminated = good;
    put(&mut unterminated, 180, b"x")?;
    check!(Elf::parse(unterminated).is_err());
    Ok(())
}

/// Require function names to remain unique across both symbol orders and binding types.
/// Return a mismatch if the symbol reader loses or admits an ambiguous entry.
///
/// # Errors
/// Report unexpected rejection of repeated mappings or missed ambiguous definitions.
#[test]
fn elf_symbol_collisions_and_mapping_symbols() -> Result<(), String> {
    let mut data = small()?;
    data.resize(400, 0);
    put(&mut data, 48, &3_u16.to_le_bytes())?;
    let names = b"\0config_fn\0second_fn\0$t\0";
    put(&mut data, 216, names)?;
    words(
        &mut data,
        124,
        &[0, 3, 0, 0, 216, u32::try_from(names.len()).checked()?, 0, 0, 1, 0],
    )?;
    words(&mut data, 164, &[0, 2, 0, 0, 256, 80, 1, 0, 4, 16])?;
    words(&mut data, 272, &[1, 0x1000_0001, 4, 0x0001_0002])?;
    words(&mut data, 288, &[11, 0x1000_0005, 4, 0x0001_0002])?;
    for offset in [304, 320] {
        words(&mut data, offset, &[21, 0x1000_0110, 0, 0x0001_0000])?;
    }
    let elf = Elf::parse(data.clone())?;
    check_eq!(elf.symbols.iter().filter(|row| row.name == "$t").count(), 2);
    check!(elf.symbol("$t").is_err());
    check_eq!(
        elf.functions().map(|body| body.name.as_str()).collect::<Vec<_>>(),
        ["config_fn", "second_fn"]
    );
    check!(elf.function_bytes("config_fn").is_err());
    for info in [0_u32, 1, 2, 18] {
        for size in [0, 4] {
            for (offset, index) in [(272, 11), (288, 1)] {
                let mut bad = data.clone();
                words(&mut bad, offset, &[index, 0x1000_0009, size, 0x0001_0000 | info])?;
                check_eq!(Elf::parse(bad).err().as_deref(), Some("ambiguous ELF function"));
            }
        }
    }
    for (offset, value) in [
        (184, 79),
        (188, 2),
        (200, 15),
        (272, 100),
        (284, 0x0003_0002),
        (312, 4),
        (316, 0x0001_0010),
    ] {
        let mut bad = data.clone();
        words(&mut bad, offset, &[value])?;
        check!(Elf::parse(bad).is_err(), "invalid symbol field at {offset}");
    }
    Ok(())
}

/// Create a file-backed LOAD at `physical` using `size` bytes at file `offset`.
/// Return the corresponding file-backed test segment.
const fn load(
    offset: u32,
    physical: u32,
    size: u32,
) -> Segment {
    Segment {
        kind: 1,
        offset,
        virtual_address: physical,
        physical,
        file_size: size,
        memory_size: size,
        flags: 5,
        alignment: 1,
    }
}

/// Use detached `data` and `segments` for direct geometry and payload controls.
/// Return the assembled in-memory ELF.
const fn fixture(
    data: Vec<u8>,
    segments: Vec<Segment>,
) -> Elf {
    Elf {
        data,
        segments,
        sections: Vec::new(),
        symbols: Vec::new(),
    }
}

/// Three bytes in two nonadjacent sectors, in deliberately noncanonical LOAD order.
/// Return a sparse ELF for comparison with the independent UF2 fixture.
fn sparse() -> Elf {
    fixture(
        vec![0xA1, 0xB2, 0xC3],
        vec![
            load(1, 0x1000_0320, 1),
            load(2, 0x1000_2050, 1),
            load(0, 0x1000_0120, 1),
        ],
    )
}

/// Construct a UF2 independently of the payload mapper and padding code.
///
/// # Errors
/// Return a fixture error for incorrect header or payload offsets.
fn independent_uf2() -> Result<Vec<u8>, String> {
    let mut result = Vec::new();
    let addresses = (0x1000_0000_u32..0x1000_1000).step_by(256).chain([0x1000_2000]);
    for (index, address) in (0_u32..).zip(addresses) {
        let mut block = [0_u8; 512];
        words(
            &mut block,
            0,
            &[0x0A32_4655, 0x9E5D_5157, 0x2000, address, 256, index, 17, 0xE48B_FF59],
        )?;
        words(&mut block, 508, &[0x0AB1_6F30])?;
        match index {
            1 => put(&mut block, 64, &[0xA1])?,
            3 => put(&mut block, 64, &[0xB2])?,
            16 => put(&mut block, 112, &[0xC3])?,
            _ => {}
        }
        result.extend_from_slice(&block);
    }
    Ok(result)
}

/// Check independent canonical pages, exact physical framing and every UF2 field.
///
/// # Errors
/// Return a failed comparison or missed corruption with its location.
#[test]
fn sparse_payload_and_uf2_mutations() -> Result<(), String> {
    let map = program_map(&sparse())?;
    let bytes = independent_uf2()?;
    let record = verify_uf2(&bytes, &map)?;
    check_eq!(record.page_count, 17);
    check_eq!(
        record.payload_sha256,
        "a2d464958ccb1ee9f39dce378cf187ae73a7270468a943dea79c2ced24ac555d"
    );
    check_eq!(
        record.uf2_sha256,
        "4652957d6ff6946db22821d073c94963b84e5d6bf3f7f72005cffffbd8198f80"
    );
    check_eq!(
        record.erase_ranges,
        [(FLASH_START, 0x1000_1000), (0x1000_2000, 0x1000_3000)]
    );
    check_eq!(
        map.verification_ranges,
        [(0x1000_0120, 0x1000_0321), (0x1000_2050, 0x1000_2051)]
    );
    for offset in [0, 4, 8, 12, 16, 20, 24, 28, 32, 287, 288, 507, 508, 532] {
        let mut corrupt = bytes.clone();
        *corrupt.get_mut(offset).checked()? ^= 1;
        check!(verify_uf2(&corrupt, &map).is_err(), "UF2 byte {offset}");
    }
    let mut excess = bytes.clone();
    excess.extend_from_slice(&[0; 512]);
    for bad in [
        &[][..],
        bytes.get(..8703).checked()?,
        bytes.get(512..).checked()?,
        &excess,
    ] {
        check!(verify_uf2(bad, &map).is_err());
    }
    Ok(())
}

/// Check the pinned exclusive-end rule, adjacent bytes, gaps and flash bounds.
///
/// # Errors
/// Return an error on an incorrectly merged, padded or accepted range.
#[test]
fn physical_extents_and_coalescing() -> Result<(), String> {
    let mut elf = fixture(
        vec![0; 8194],
        vec![
            load(0, FLASH_START, 4096),
            load(4096, 0x1000_1000, 4096),
            load(8192, 0x1000_2100, 1),
            load(8193, 0x1000_4000, 1),
        ],
    );
    check_eq!(
        program_map(&elf)?.verification_ranges,
        [(FLASH_START, 0x1000_2101), (0x1000_4000, 0x1000_4001)]
    );
    for address in [0x0FFF_FFFF, 0x2000_0000, SETTINGS_START, u32::MAX] {
        elf.segments = vec![load(0, address, 1)];
        check!(program_map(&elf).is_err());
    }
    elf.segments = vec![load(0, 0x101F_DFFF, 1)];
    check_eq!(program_map(&elf)?.erase_ranges, [(0x101F_D000, SETTINGS_START)]);
    elf.data = b"xy".to_vec();
    elf.segments = vec![load(0, 0x1000_0001, 1), load(1, 0x1000_0003, 1)];
    check_eq!(
        program_map(&elf)?.pages.get(&FLASH_START).checked()?.get(1..4),
        Some(b"x\0y".as_slice())
    );
    elf.segments.push(load(1, 0x1000_0001, 1));
    check!(program_map(&elf).is_err());
    elf.segments = vec![load(1, FLASH_START, 2)];
    check!(program_map(&elf).is_err());
    elf.segments.clear();
    check!(program_map(&elf).is_err());
    Ok(())
}

/// Create an allocated `name` section with explicit `index`, `address`, `offset` and byte `size`.
/// Return a test header for the named data.
fn section(
    name: &str,
    index: usize,
    address: u32,
    offset: u32,
    size: u32,
) -> Section {
    Section {
        name: name.into(),
        index,
        kind: 1,
        flags: 2,
        address,
        offset,
        size,
        link: 0,
        entry_size: 0,
    }
}

/// Check discovery boundaries, self-link enforcement and unambiguous prefix coverage.
///
/// # Errors
/// Return wrong receipt fields, a rejected ordinary literal or a missed second root.
#[test]
fn boot_window_discovery() -> Result<(), String> {
    let root = [0xFFFF_DED3, 0x1021_0142, 0x0000_01FF, 0, 0xAB12_3579];
    let mut elf = fixture(vec![0; 0x4000], vec![load(0, FLASH_START, 0x4000)]);
    words(&mut elf.data, 0x100, &root)?;
    elf.sections.push(section(".start_block", 1, 0x1000_0100, 0x100, 20));
    let (_, record) = inspect_program(&elf)?;
    check_eq!(record.boot_metadata.root_address, 0x1000_0100);
    check_eq!(
        record.boot_metadata.root_sha256,
        "ab45fee7fef6bf144e6cb84545f008d427f5411e9ad3e555e5132761e9147c02"
    );
    let json = serde_json::to_value(&record).checked()?;
    check!(json.get("uf2").is_none());
    check!(json.get("linked_startup").is_none());
    for (offset, extra) in [(0x3000, root.as_slice()), (0x800, &[0xFFFF_DED3, 0])] {
        let mut ordinary = elf.clone();
        words(&mut ordinary.data, offset, extra)?;
        check!(inspect_program(&ordinary).is_ok());
    }
    for (offset, extra) in [
        (0x80, &[0xFFFF_DED3][..]),
        (0x800, &root),
        (0xFFC, &root),
        (0x10C, &[0x2F00]),
    ] {
        let mut bad = elf.clone();
        words(&mut bad.data, offset, extra)?;
        check!(inspect_program(&bad).is_err(), "boot alteration at {offset}");
    }
    let mut duplicate = elf.clone();
    duplicate.sections.push(elf.section(".start_block")?.clone());
    check!(inspect_program(&duplicate).is_err());
    elf.sections.first_mut().checked()?.address = 0x1000_0101;
    elf.sections.first_mut().checked()?.offset = 0x101;
    check!(inspect_program(&elf).is_err());
    Ok(())
}

/// Add `bytes` to a fixture `elf` with the named `stem` and `object` and linker boundaries.
/// Return success once the object and both boundary symbols are present.
///
/// # Errors
/// Report size or address overflow in the test fixture.
fn add_object(
    elf: &mut Elf,
    stem: &str,
    object: &str,
    bytes: &[u8],
) -> Result<(), String> {
    let offset = u32::try_from(elf.data.len()).checked()?;
    let size = u32::try_from(bytes.len()).checked()?;
    let address = FLASH_START.checked_add(offset).checked()?;
    let index = elf.sections.len().checked_add(1).checked()?;
    elf.sections
        .push(section(&format!(".{stem}"), index, address, offset, size));
    for (name, value, width, info) in [
        (String::from(object), address, size, 0x11),
        (format!("__{stem}_start"), address, 0, 0x10),
        (format!("__{stem}_end"), address.checked_add(size).checked()?, 0, 0x10),
    ] {
        elf.symbols.push(Symbol {
            name,
            value,
            size: width,
            info,
            index,
        });
    }
    elf.segments.push(load(offset, address, size));
    elf.data.extend_from_slice(bytes);
    Ok(())
}

/// Confirm identity across empty, ordinary and maximum-length artwork, including the sentinel.
/// Return any difference between accepted bytes, linked contents and the receipt.
///
/// # Errors
/// Report bad input admission, missed storage changes or a lost valid receipt.
#[test]
fn startup_inputs_and_storage() -> Result<(), String> {
    let profile = StartupProfile::DEFAULT.encode().checked()?;
    for asset in [Vec::new(), b"converted asset".to_vec(), vec![0; 512 * 1024]] {
        let mut elf = fixture(Vec::new(), Vec::new());
        add_object(&mut elf, "startup_profile", "DASHBOARD_STARTUP_PROFILE", &profile)?;
        let mut storage = asset.clone();
        storage.push(0);
        add_object(&mut elf, "startup_asset", "DASHBOARD_STARTUP_ASSET", &storage)?;
        let result = linked_startup(&elf, &profile, &asset)?;
        check_eq!(result.asset.bytes, asset.len());
        check_eq!(result.asset.storage.bytes, storage.len());
        check!(linked_startup(&elf, &[0; 16], &asset).is_err());
        let mut altered = asset.clone();
        if let Some(first) = altered.first_mut() {
            *first ^= 1;
            check!(linked_startup(&elf, &profile, &altered).is_err());
            let _last = altered.pop().checked()?;
        } else {
            altered.push(1);
        }
        check!(linked_startup(&elf, &profile, &altered).is_err());
        *elf.data.last_mut().checked()? = 1;
        check!(linked_startup(&elf, &profile, &asset).is_err());
        *elf.data.last_mut().checked()? = 0;
        check_eq!(
            linked_startup(&elf, &profile, &asset)?.asset.storage.sha256,
            result.asset.storage.sha256
        );
        let _lost = elf.sections.pop().checked()?;
        check!(linked_startup(&elf, &profile, &asset).is_err());
    }
    let empty = fixture(Vec::new(), Vec::new());
    for length in [15, 17] {
        check!(
            linked_startup(&empty, &vec![0; length], &[])
                .err()
                .checked()?
                .contains(".startup_profile")
        );
    }
    check!(
        linked_startup(&empty, &profile, &vec![0; 512 * 1024 + 1])
            .err()
            .checked()?
            .contains(".startup_asset")
    );
    Ok(())
}

/// Bind the shipped EAV and reject ambiguous objects, mappings, writable storage and changed input.
///
/// # Errors
/// Return unexpected failures of shared startup checks or an accepted mutation.
#[test]
fn configuration_identity_and_shared_validation() -> Result<(), String> {
    let eav = include_bytes!("../../../../configs/default.eav");
    let default = linked::orientation(eav)?;
    let profile = StartupProfile::DEFAULT.encode().checked()?;
    linked::validate_startup(default, &profile, &[])?;
    check!(linked::validate_startup(default, &profile, b"bad asset").is_err());
    check!(linked::validate_startup(default, &[0; 16], &[]).is_err());
    let mut elf = fixture(Vec::new(), Vec::new());
    add_object(&mut elf, "dashboard_config", "DASHBOARD_EMBEDDED_CONFIG", eav)?;
    check_eq!(linked_configuration(&elf, eav)?.bytes, eav.len());
    let mut changed = eav.to_vec();
    *changed.last_mut().checked()? ^= 1;
    check!(linked::orientation(&changed).is_err());
    check!(linked_configuration(&elf, &changed).is_err());
    elf.symbols.push(elf.symbol("DASHBOARD_EMBEDDED_CONFIG")?.clone());
    check!(
        linked_configuration(&elf, eav)
            .err()
            .checked()?
            .contains("DASHBOARD_EMBEDDED_CONFIG")
    );
    let _duplicate = elf.symbols.pop().checked()?;
    elf.segments.push(*elf.segments.first().checked()?);
    check!(
        linked_configuration(&elf, eav)
            .err()
            .checked()?
            .contains("load mapping")
    );
    let _load = elf.segments.pop().checked()?;
    elf.sections.first_mut().checked()?.flags = 3;
    check!(linked_configuration(&elf, eav).is_err());
    elf.sections.first_mut().checked()?.flags = 2;
    elf.symbols.first_mut().checked()?.info = 0x12;
    check!(linked_configuration(&elf, eav).is_err());
    elf.symbols.first_mut().checked()?.info = 0x11;
    elf.symbols.last_mut().checked()?.value = 0;
    check!(linked_configuration(&elf, eav).is_err());
    Ok(())
}

/// Check exact headroom, alignment and the initial stack pointer without target execution.
/// Return any discrepancy in calculated bytes or rejected layouts.
///
/// # Errors
/// Report missing required failures or rejection at the unchanged reserve floor.
#[test]
fn memory_geometry_and_reserves() -> Result<(), String> {
    let mut elf = fixture(Vec::new(), Vec::new());
    for (index, name) in [".data", ".bss", ".uninit"].into_iter().enumerate() {
        elf.sections.push(section(name, index, 0x2000_0000, 0, 0x0006_FFFF));
    }
    for (name, value) in [
        ("__euninit", 0x2006_FFFF),
        ("__sheap", 0x2007_0000),
        ("_stack_end", 0x2007_0000),
        ("_stack_start", 0x2008_0000),
    ] {
        elf.symbols.push(Symbol {
            name: name.into(),
            value,
            size: 0,
            info: 0x10,
            index: 0,
        });
    }
    check_eq!(geometry(&elf)?, (448 * 1024, 64 * 1024));
    let mut bad = elf.clone();
    bad.symbols.last_mut().checked()?.value = 0;
    check_eq!(geometry(&bad).err().as_deref(), Some("unexpected core 0 stack top"));
    elf.sections.last_mut().checked()?.size = 0x0007_0001;
    for (row, value) in elf.symbols.iter_mut().zip([0x2007_0001, 0x2007_0008, 0x2007_0008]) {
        row.value = value;
    }
    check_eq!(
        geometry(&elf).err().as_deref(),
        Some("less than 64 KiB core 0 stack headroom")
    );
    Ok(())
}

/// Exercise CLI selection, file-size probes and malformed fixture requests.
///
/// # Errors
/// Return missing input checks and fixture setup or cleanup failures.
#[test]
fn bounds_and_arguments() -> Result<(), String> {
    let args = ["--uf2=firmware.uf2", "firmware.elf", "--flash-lockout"].map(OsString::from);
    let parsed = options(&args)?;
    check!(parsed.lockout);
    check_eq!(parsed.uf2.checked()?.as_os_str(), "firmware.uf2");
    for invalid in [
        vec![],
        vec!["elf", "--uf2"],
        vec!["elf", "--asset", "a"],
        vec!["elf", "--profile", "p"],
        vec!["elf", "--uf2=a", "--uf2=b"],
        vec!["elf", "--unknown", "x"],
        vec!["elf", "--flash-lockout", "--flash-lockout"],
    ] {
        let paths = invalid.into_iter().map(OsString::from).collect::<Vec<_>>();
        check!(options(&paths).is_err());
    }
    check!(mutations::exercise(&[]).is_err());
    check!(mutations::exercise(&["ok", "--rejected"].map(OsString::from)).is_err());
    let folder = tempdir().checked()?;
    let file = folder.path().join("large");
    fs::File::create(&file).checked()?.set_len(8160 * 512 + 1).checked()?;
    check!(read_uf2(&file).is_err());
    fs::File::create(&file)
        .checked()?
        .set_len(32 * 1024 * 1024 + 1)
        .checked()?;
    check!(Elf::read(&file).is_err());
    folder.close().checked()
}
