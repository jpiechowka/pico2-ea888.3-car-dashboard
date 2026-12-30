//! Small, nonbootable ARM ELF containers for the unmodified linked lockout helper bodies.
use std::fs;

use tempfile::tempdir;

use super::{Elf, FLASH_START, SETTINGS_START, put, words};
use crate::checks::{Checked as _, check, check_eq};
use crate::image::{check_boundaries, geometry, inspect_program, run};

/// File offset of the flash vector page.
const VECTOR: usize = 0x1000;
/// File offset of the initialized SRAM bytes.
const DATA: usize = 0x2000;

/// Read both reviewed tuples, returning their eight immutable instruction slices as owned byte vectors.
///
/// # Errors
/// Return altered field counts, odd lengths or nonhexadecimal input.
fn helpers() -> Result<[Vec<u8>; 8], String> {
    let mut parts = Vec::new();
    for row in include_str!("lockout.txt")
        .lines()
        .filter(|line| !line.starts_with('#'))
    {
        let (pairs, remainder) = row.as_bytes().as_chunks::<2>();
        check!(remainder.is_empty() && !pairs.is_empty());
        let mut bytes = Vec::new();
        for pair in pairs {
            bytes.push(u8::from_str_radix(str::from_utf8(pair).checked()?, 16).checked()?);
        }
        parts.push(bytes);
    }
    parts
        .try_into()
        .map_err(|values: Vec<Vec<u8>>| format!("expected eight helpers, got {}", values.len()))
}

/// Append `name` to the shared ELF `strings` table, returning its byte index.
///
/// # Errors
/// Reject integer overflow or overlap with the symbol table.
fn append(
    strings: &mut Vec<u8>,
    name: &str,
) -> Result<u32, String> {
    let start = u32::try_from(strings.len()).checked()?;
    strings.extend_from_slice(name.as_bytes());
    strings.push(0);
    check!(strings.len() <= 1024);
    Ok(start)
}

/// Write section headers and program geometry into `data` with names in `strings`.
///
/// # Errors
/// Return bad table offsets or a truncated destination.
fn headers(
    data: &mut [u8],
    strings: &mut Vec<u8>,
) -> Result<(), String> {
    put(data, 0, b"\x7fELF\x01\x01\x01")?;
    words(
        data,
        16,
        &[
            0x0028_0002,
            1,
            FLASH_START,
            52,
            256,
            0,
            0x0020_0034,
            0x0028_0002,
            0x0001_0009,
        ],
    )?;
    words(data, 52, &[1, 4096, FLASH_START, FLASH_START, 4096, 4096, 5, 4])?;
    words(data, 84, &[1, 8192, 0x2000_0000, 0x1000_1000, 4096, 4096, 7, 4])?;
    for (row, (name, kind, flags, address, offset, size, link, stride)) in (296_usize..).step_by(40).zip([
        (".strtab", 3, 0, 0, 1024, 1024, 0, 0),
        (".symtab", 2, 0, 0, 2048, 224, 1, 16),
        (".vector_table", 1, 2, FLASH_START, 4096, 256, 0, 0),
        (".data", 1, 7, 0x2000_0000, 8192, 4096, 0, 0),
        (".bss", 8, 3, 0x2000_1000, 0, 8, 0, 0),
        (".uninit", 8, 3, 0x2000_1008, 0, 8, 0, 0),
        (".end_block", 1, 2, 0x1000_0FF0, 8176, 16, 0, 0),
        (".start_block", 1, 2, 0x1000_0100, 4352, 20, 0, 0),
    ]) {
        words(
            data,
            row,
            &[
                append(strings, name)?,
                kind,
                flags,
                address,
                offset,
                size,
                link,
                0,
                1,
                stride,
            ],
        )?;
    }
    words(data, VECTOR.checked_add(164).checked()?, &[0x2000_0001])?;
    words(data, 4352, &[0xFFFF_DED3, 0x1021_0142, 0x0000_01FF, 0, 0xAB12_3579])
}

/// Return a nonbootable test ELF wrapping the reviewed `parts` at their original SRAM `offsets`.
///
/// # Errors
/// Return string table errors, incorrect extents or fixture arithmetic overflow.
fn container(
    parts: [&[u8]; 4],
    offsets: [u32; 4],
) -> Result<Vec<u8>, String> {
    let mut data = vec![0; 0x3000];
    let mut strings = vec![0];
    headers(&mut data, &mut strings)?;
    let names = [
        "SIO_IRQ_FIFO",
        "multicore12sio_fifo_ram",
        "14jedec_id_inner",
        "17write_flash_inner",
    ];
    for (row, ((name, body), delta)) in (2064_usize..)
        .step_by(16)
        .zip(names.into_iter().zip(parts).zip(offsets))
    {
        let address = 0x2000_0001_u32.checked_add(delta).checked()?;
        let size = u32::try_from(body.len()).checked()?;
        words(
            &mut data,
            row,
            &[append(&mut strings, name)?, address, size, 0x0004_0012],
        )?;
        put(
            &mut data,
            DATA.checked_add(usize::try_from(delta).checked()?).checked()?,
            body,
        )?;
    }
    for (row, (name, value)) in (2128_usize..).step_by(16).zip([
        ("__sdata", 0x2000_0000),
        ("__edata", 0x2000_1000),
        ("__sidata", 0x1000_1000),
        ("__euninit", 0x2000_1010),
        ("__sheap", 0x2000_1010),
        ("_stack_end", 0x2000_1010),
        ("_stack_start", 0x2008_0000),
        ("__settings_start", SETTINGS_START),
        ("__settings_end", 0x1020_0000),
    ]) {
        words(&mut data, row, &[append(&mut strings, name)?, value, 0, 0xFFF1_0010])?;
    }
    put(&mut data, 1024, &strings)?;
    Ok(data)
}

/// Recheck both reviewed helper sets and reject a wrapper from the wrong tuple despite a correct branch target.
///
/// # Errors
/// Return an unexpected admission, missed mutation, changed review hash or fixture error.
#[test]
fn reviewed_lockout_tuples() -> Result<(), String> {
    let folder = tempdir().checked()?;
    let [short, new_fifo, new_id, new_write, long, old_fifo, old_id, old_write] = helpers()?;
    check_eq!(new_id, old_id);
    check_eq!(new_write, old_write);
    let first = container([&short, &new_fifo, &new_id, &new_write], [0, 4, 500, 172])?;
    let second = container([&long, &old_fifo, &old_id, &old_write], [0, 12, 180, 1364])?;
    let mixed = container([&short, &old_fifo, &new_id, &new_write], [0, 4, 500, 172])?;
    let bad = Elf::parse(mixed.clone())?;
    check!(check_boundaries(&bad).is_err_and(|message| message.contains("unreviewed coherent")));
    let short_path = folder.path().join("short.elf");
    let long_path = folder.path().join("long.elf");
    let mixed_path = folder.path().join("mixed.elf");
    for (file, bytes) in [(&short_path, &first), (&long_path, &second)] {
        fs::write(file, bytes).checked()?;
        let elf = Elf::read(file)?;
        check_boundaries(&elf)?;
        check_eq!(geometry(&elf)?, (4112_u32, 520_176_u32));
        check_eq!(inspect_program(&elf)?.1.boot_metadata.root_address, 0x1000_0100_u32);
        let args = [
            file.as_os_str().to_owned(),
            "--flash-lockout".into(),
            "--config".into(),
            "absent.eav".into(),
        ];
        check!(run(&args).is_err_and(|error| error.contains(".dashboard_config")));
    }
    fs::write(&mixed_path, mixed).checked()?;
    run(&[
        "--test-flash-lockout".into(),
        short_path.as_os_str().to_owned(),
        long_path.as_os_str().to_owned(),
        "--rejected".into(),
        mixed_path.into_os_string(),
    ])?;
    check_eq!(fs::read(short_path).checked()?, first);
    check_eq!(fs::read(long_path).checked()?, second);
    Ok(())
}
