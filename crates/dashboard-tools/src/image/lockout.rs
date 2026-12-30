//! Exact reviewed RP2350 instruction bodies, SRAM copy, IRQ and linker contracts.
//!
//! The disassembly review in `docs/hardware/flash-persistence.md` governs updates.
//! Never regenerate accepted hashes from a candidate image.

use core::array::from_fn;

use super::elf::{LOAD, PROGBITS, Section, Symbol};
use super::{Elf, FLASH_START, SETTINGS_START, sha, unique, word};

/// First byte of the main 512 KiB arena. Scratch banks are excluded.
const RAM_START: u32 = 0x2000_0000;
/// Exclusive end of main SRAM and initial core 0 stack pointer.
const RAM_END: u32 = 0x2008_0000;
/// Secure vector entry offset for external interrupt 25, in bytes.
pub(super) const VECTOR_OFFSET: usize = 4 * (16 + 25);

/// Complete reviewed tuples in wrapper, FIFO, JEDEC and write order. The first is
/// the December 27 Speed3 form with a two-byte Thumb E000 branch to offset four.
const REVIEWED: [([(u32, &str); 4], u32); 5] = [
    (
        [
            (2, "548431144999ce11132441250358e8e03153d5cd91cb82cc27a8dbdcf8e1e80d"),
            (168, "5d9cecf39a4f172c69ff344281e9b20a22b67d1d980caf2f7b09c20e913c6bdf"),
            (1184, "a45a5800403e13de2cafd0c6d27e232397784cf812cb81edd53327e0ee69a24e"),
            (328, "767c70efd1162ef93b11f51b87f9f54eb8b7797de4aaf1fa7ab05c630468f5f2"),
        ],
        4,
    ),
    (
        [
            (10, "deb277f063c302877b6bf7e748344c9ab01f406e86c67469c3bf53decc60ba39"),
            (168, "8448334fffeaab20dc3c599cb17ce58ae694dff3e3b5d5f74fcf1df6c461c4fc"),
            (1184, "a45a5800403e13de2cafd0c6d27e232397784cf812cb81edd53327e0ee69a24e"),
            (328, "767c70efd1162ef93b11f51b87f9f54eb8b7797de4aaf1fa7ab05c630468f5f2"),
        ],
        12,
    ),
    (
        [
            (10, "deb277f063c302877b6bf7e748344c9ab01f406e86c67469c3bf53decc60ba39"),
            (142, "285fe5bb86161cff8b946361acaa40fb767cc0e53bb287ad70312f556accbf0a"),
            (1128, "a01fc3e709be03acf07ef2fa79420b3b95bc630821bbab3637017ee3bf5e91e3"),
            (328, "767c70efd1162ef93b11f51b87f9f54eb8b7797de4aaf1fa7ab05c630468f5f2"),
        ],
        12,
    ),
    (
        [
            (10, "8bff0aa1caea106d62cfbc88439aaceb4f99087e2c717ae7a05fdb10846f4393"),
            (144, "bbf829702e89f2c13a7d39e0413617dd54429c474226e019dbb3fe4d59f0e8ce"),
            (418, "73bcf3be90b64e83c7f799b38a54596ea4c7c2343f69972170e99e7506b5974e"),
            (332, "282497a7f4ebfd76a157aebfb89e8d185427e7da3c6fc50fe571417be3726154"),
        ],
        10,
    ),
    (
        [
            (10, "deb277f063c302877b6bf7e748344c9ab01f406e86c67469c3bf53decc60ba39"),
            (128, "7c43ff68a0b7534569f27d4239c4060cb286c2ad58ccd89b112230a741f6e787"),
            (372, "c1b97f0e26290b74f1b1242210e2fcfd7f1f5a668a58aac9039d77c663e4c80e"),
            (284, "e00b89c23781166351889251a58c734911fe52a0082c7b8a3b303c0dc851b4e2"),
        ],
        12,
    ),
];

/// Return aligned static allocation and remaining core 0 headroom in bytes for `elf`.
/// Actual stack consumption is unmeasured.
///
/// Alignment at the last available byte can change whether the minimum stack reserve still fits. See
/// [`memory_geometry_and_reserves`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests.rs).
///
/// # Errors
/// Reject missing, ambiguous or moved boundaries and less than 64 KiB of headroom.
pub(crate) fn geometry(elf: &Elf) -> Result<(u32, u32), String> {
    let mut static_end = None;
    for section in &elf.sections {
        if section.flags & 2 != 0 && (RAM_START..RAM_END).contains(&section.address) {
            let end = section
                .address
                .checked_add(section.size)
                .ok_or("allocated SRAM extent overflow")?;
            static_end = Some(static_end.unwrap_or(RAM_START).max(end));
        }
    }
    let raw = static_end.ok_or("missing allocated RAM sections")?;
    let aligned = raw.checked_next_multiple_of(8).ok_or("aligned SRAM extent overflow")?;
    for name in [".data", ".bss", ".uninit"] {
        let section = elf.section(name)?;
        if section.address < RAM_START
            || section
                .address
                .checked_add(section.size)
                .is_none_or(|end| end > RAM_END)
            || section.flags & 2 == 0
        {
            return Err(format!("{name} must be allocated in main SRAM"));
        }
    }
    for (name, expected) in [("__euninit", raw), ("__sheap", aligned), ("_stack_end", aligned)] {
        let actual = elf.symbol(name)?.value;
        if actual != expected {
            return Err(format!("{name}=0x{actual:08x}, expected=0x{expected:08x}"));
        }
    }
    if elf.symbol("_stack_start")?.value != RAM_END {
        return Err("unexpected core 0 stack top".into());
    }
    let headroom = RAM_END
        .checked_sub(aligned)
        .filter(|&bytes| bytes >= 64 * 1024)
        .ok_or("less than 64 KiB core 0 stack headroom")?;
    let usage = aligned
        .checked_sub(RAM_START)
        .ok_or("static RAM allocation underflow")?;
    Ok((usage, headroom))
}

/// Verify `elf` has a single initialized SRAM copy of the complete executable
/// data section and return that section.
///
/// A wrapper and FIFO from different approved builds cannot form a new accepted pair. See
/// [`reviewed_lockout_tuples`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests/lockout.rs).
///
/// # Errors
/// Fail on any size, mapping or symbol mismatch.
fn initialized(elf: &Elf) -> Result<&Section, String> {
    let section = elf.section(".data")?;
    if section.kind != PROGBITS || section.flags & 7 != 7 {
        return Err("RAM pause section must be allocated writable executable PROGBITS".into());
    }
    let end = section
        .address
        .checked_add(section.size)
        .ok_or("SRAM section overflow")?;
    if section.address < RAM_START || section.size == 0 || end > RAM_END {
        return Err("complete initialized pause section must fit SRAM".into());
    }
    if elf.symbol("__sdata")?.value != section.address || elf.symbol("__edata")?.value != end {
        return Err("startup must copy all pause code".into());
    }
    let source = elf.physical(section, section.size)?;
    if elf.symbol("__sidata")?.value != source
        || source < FLASH_START
        || source
            .checked_add(section.size)
            .is_none_or(|limit| limit > SETTINGS_START)
    {
        return Err("startup RAM copy source mismatch".into());
    }
    Ok(section)
}

/// Resolve the four reviewed functions in `elf` in tuple order.
/// Flash entry thunks are excluded from inner helper matches.
/// Return references in wrapper, FIFO, JEDEC and write order.
///
/// A wrapper and FIFO from different approved builds cannot form a new accepted pair. See
/// [`reviewed_lockout_tuples`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests/lockout.rs).
///
/// # Errors
/// Reject missing or ambiguous definitions.
pub(super) fn bodies(elf: &Elf) -> Result<[&Symbol; 4], String> {
    let wrapper = elf.function("SIO_IRQ_FIFO")?;
    let fifo = unique(
        elf.functions()
            .filter(|symbol| symbol.name.contains("multicore12sio_fifo_ram")),
    )
    .ok_or("missing or ambiguous pause helper")?;
    let inner = |suffix: &str| {
        unique(
            elf.functions()
                .filter(|symbol| symbol.name.ends_with(suffix) && !symbol.name.starts_with("__")),
        )
        .ok_or("missing or ambiguous core0 flash helper")
    };
    Ok([wrapper, fifo, inner("14jedec_id_inner")?, inner("17write_flash_inner")?])
}

/// Require one matching review for `actual` body sizes and hashes in tuple order.
/// Return the matching branch displacement in bytes.
///
/// A wrapper and FIFO from different approved builds cannot form a new accepted pair. See
/// [`reviewed_lockout_tuples`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests/lockout.rs).
///
/// # Errors
/// Reject unreviewed, mixed and ambiguous tuples.
fn displacement(actual: &[(u32, String); 4]) -> Result<u32, String> {
    let matches = REVIEWED.iter().filter_map(|&(review, delta)| {
        actual
            .iter()
            .zip(review)
            .all(|(entry, (size, digest))| entry.0 == size && entry.1 == digest)
            .then_some(delta)
    });
    unique(matches).ok_or_else(|| "unreviewed coherent flash helper tuple, review complete bodies".into())
}

/// Check the SRAM helpers, startup copy, secure vector and settings reservation
/// in `elf`. This never executes the target.
/// Return success only for an exact reviewed tuple and branch target.
///
/// A wrapper and FIFO from different approved builds cannot form a new accepted pair. See
/// [`reviewed_lockout_tuples`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests/lockout.rs).
///
/// # Errors
/// Reject changed code or metadata.
pub(crate) fn check_flash_lockout(elf: &Elf) -> Result<(), String> {
    let data = initialized(elf)?;
    let functions = bodies(elf)?;
    let mut actual = from_fn(|_| (0_u32, String::new()));
    for (entry, body) in actual.iter_mut().zip(functions) {
        let address = body.value & !1;
        if body.value & 1 == 0 || address < RAM_START || address.checked_add(body.size).is_none_or(|end| end > RAM_END)
        {
            return Err("flash helper extent not in SRAM".into());
        }
        if body.index != data.index {
            return Err("flash helper must be initialized SRAM".into());
        }
        *entry = (body.size, sha(elf.function_bytes(&body.name)?));
    }
    let [wrapper, fifo, _, _] = functions;
    if wrapper.value.checked_add(displacement(&actual)?) != Some(fifo.value) {
        return Err("pause branch target moved".into());
    }
    let vector = elf.section(".vector_table")?;
    if elf.physical(vector, vector.size)? != FLASH_START
        || word(elf.section_bytes(".vector_table")?, VECTOR_OFFSET)? != wrapper.value
    {
        return Err("secure FIFO IRQ25 vector bypasses the RAM wrapper".into());
    }
    if elf.symbol("__settings_start")?.value != SETTINGS_START || elf.symbol("__settings_end")?.value != 0x1020_0000 {
        return Err("settings reservation mismatch".into());
    }
    Ok(())
}

/// Verify the boot footer, physical LOADs, all pause handlers and complete lockout
/// in `elf`.
/// Return success when all checked boundaries and handler locations are valid.
///
/// A wrapper and FIFO from different approved builds cannot form a new accepted pair. See
/// [`reviewed_lockout_tuples`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests/lockout.rs).
///
/// # Errors
/// Fail on misplaced data, missing handlers or changed reviewed helpers.
pub(crate) fn check_boundaries(elf: &Elf) -> Result<(), String> {
    if !(FLASH_START..SETTINGS_START).contains(&elf.section(".end_block")?.address) {
        return Err("boot info outside program flash".into());
    }
    for segment in &elf.segments {
        if segment.kind == LOAD
            && segment.file_size > 0
            && (FLASH_START..RAM_START).contains(&segment.physical)
            && segment
                .physical
                .checked_add(segment.file_size)
                .is_none_or(|end| end > SETTINGS_START)
        {
            return Err("flash LOAD overlaps reserved settings".into());
        }
    }
    for symbol in &elf.symbols {
        if (symbol.name == "SIO_IRQ_FIFO"
            || symbol.name.contains("__cortex_m_rt_SIO_IRQ_FIFO")
            || symbol.name.contains("sio_fifo_ram"))
            && !(RAM_START..RAM_END).contains(&(symbol.value & !1))
        {
            return Err("lockout handler executes outside RAM".into());
        }
    }
    check_flash_lockout(elf)
}
