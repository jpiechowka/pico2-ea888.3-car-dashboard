//! Compile and link synthetic objects through both actual Cortex-M33 memory maps.
//! Only the linker is executed. All sample images stay in owned temporary directories.
use std::env::consts::EXE_SUFFIX;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use tempfile::tempdir_in;

use super::{ARM, SHORT_LIMIT, execute, success};
use crate::image::{Elf, FLASH_START, SETTINGS_START};
use crate::{event, files};

/// Sections required only for the dashboard's linker assertions.
const INPUTS: &str = ".section .dashboard_config,\"a\",%progbits\n.word 1\n.section \
                      .startup_profile,\"a\",%progbits\n.space 16\n.section .startup_asset,\"a\",%progbits\n.byte 0\n";

/// Read the selected compiler's UTF-8 output for `arguments` at `root`.
///
/// The host compiler supplies both its sysroot and verbose version before linking. See
/// [`contracts::linker::tests::bank_limits`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/contracts/linker.rs).
///
/// # Errors
/// Return a bounded process, status or text-decoding failure.
fn rustc(
    root: &Path,
    arguments: &[&str],
) -> Result<String, String> {
    let result = execute(
        Command::new("rustc").current_dir(root).args(arguments),
        "rustc",
        60,
        SHORT_LIMIT,
        SHORT_LIMIT,
    )?;
    String::from_utf8(success(result, "rustc")?).map_err(|_encoding| "invalid rustc output encoding".into())
}

/// Resolve the matching host linker under the pinned compiler selected by `root`.
///
/// Return its executable path.
///
/// The pinned host linker must resolve before validating the temporary map. See
/// [`contracts::linker::tests::bank_limits`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/contracts/linker.rs).
///
/// # Errors
/// Reject compiler failures, invalid host identities and missing linker binaries.
fn linker(root: &Path) -> Result<PathBuf, String> {
    let sysroot = rustc(root, &["--print", "sysroot"])?;
    let version = rustc(root, &["-vV"])?;
    let host = version
        .lines()
        .find_map(|line| line.strip_prefix("host: "))
        .ok_or("missing rustc host")?;
    let path = Path::new(sysroot.trim())
        .join("lib/rustlib")
        .join(host)
        .join("bin")
        .join(format!("rust-lld{EXE_SUFFIX}"));
    if !path.is_file() {
        return Err("missing rust-lld for the pinned compiler".into());
    }
    Ok(path)
}

/// Check `elf` against the requested alignment `power` and exclusive program `limit`
/// in bytes, enforcing both journal and scratch-bank boundaries.
///
/// Return success for compliant geometry.
///
/// Growing one scratch bank by one byte invalidates the otherwise aligned map. See
/// [`contracts::linker::tests::bank_limits`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/contracts/linker.rs).
///
/// # Errors
/// Reject changes to startup placement, RAM bounds, linker symbols or physical payload ranges.
fn layout(
    elf: &Elf,
    power: u32,
    limit: u32,
) -> Result<(), String> {
    let text = elf.section(".text")?;
    let boot = elf.section(".start_block")?;
    let end = boot.address.checked_add(boot.size).ok_or("boot section overflow")?;
    let alignment = 1_u32.checked_shl(power).ok_or("text alignment overflow")?;
    if !text.address.is_multiple_of(alignment) || text.address < end || end >= 0x1000_1000 {
        return Err("text alignment or boot placement regression".into());
    }
    if elf.symbol("__settings_start")?.value != SETTINGS_START || elf.symbol("__settings_end")?.value != 0x1020_0000 {
        return Err("settings reservation regression".into());
    }
    if !(0x2000_0000..=0x2007_8000).contains(&elf.symbol("__sheap")?.value)
        || elf.symbol("_stack_start")?.value != 0x2008_0000
    {
        return Err("heap or stack placement regression".into());
    }
    for (name, origin) in [(".scratch8", 0x2008_0000), (".scratch9", 0x2008_1000)] {
        let bank = elf.section(name)?;
        if bank.address != origin || bank.size != 4096 {
            return Err(format!("invalid {name} bank"));
        }
    }
    if limit != SETTINGS_START
        && (elf.symbol("__captures_start")?.value != limit || elf.symbol("__captures_end")?.value != SETTINGS_START)
    {
        return Err("probe capture reservation regression".into());
    }
    for segment in &elf.segments {
        if segment.kind == 1
            && segment.file_size > 0
            && (FLASH_START..0x2000_0000).contains(&segment.physical)
            && segment
                .physical
                .checked_add(segment.file_size)
                .is_none_or(|stop| stop > limit)
        {
            return Err("physical LOAD crosses a reserved flash region".into());
        }
    }
    Ok(())
}

/// Link one `package` at `root` with `binary`, a text alignment `power`, scratch bank
/// byte `sizes` and a physical flash `limit`. `overflow` names a bank expected to fail.
///
/// Return success for the requested link outcome.
///
/// A missing memory map aborts staging and leaves no temporary object. See
/// [`contracts::linker::tests::bank_limits`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/contracts/linker.rs).
///
/// # Errors
/// Reject a compiler or linker failure, a missing or unrelated negative diagnostic,
/// layout drift, or incomplete temporary cleanup.
fn fixture(
    root: &Path,
    binary: &Path,
    package: &str,
    power: u32,
    sizes: [u32; 2],
    limit: u32,
    overflow: Option<&str>,
) -> Result<(), String> {
    let [first, second] = sizes;
    let input = include_str!("linker-fixture.txt")
        .replace("@DASHBOARD@", if package == "pico2" { INPUTS } else { "" })
        .replace("@POWER@", &power.to_string())
        .replace("@FIRST@", &first.to_string())
        .replace("@SECOND@", &second.to_string());
    let temporary = tempdir_in(root.join("firmware/target")).map_err(|error| format!("linker fixture: {error}"))?;
    let folder = temporary.path();
    let memory = files::read(
        &root.join("firmware").join(package).join("memory.x"),
        SHORT_LIMIT,
        "memory map",
    )?;
    files::create(&folder.join("fixture.rs"), input.as_bytes())?;
    files::create(&folder.join("base.x"), include_bytes!("base.x"))?;
    files::create(&folder.join("memory.x"), &memory)?;
    let _diagnostics = rustc(
        folder,
        &[
            "--crate-type=lib",
            "--emit=obj",
            "--target",
            ARM,
            "-Ctarget-cpu=cortex-m33",
            "-o",
            "fixture.o",
            "fixture.rs",
        ],
    )?;
    let output = execute(
        Command::new(binary).current_dir(folder).args([
            "-flavor",
            "gnu",
            "-T",
            "base.x",
            "-o",
            "fixture.elf",
            "fixture.o",
        ]),
        "rust-lld",
        60,
        SHORT_LIMIT,
        SHORT_LIMIT,
    )?;
    if let Some(bank) = overflow {
        let error = str::from_utf8(&output.stderr).map_err(|_encoding| "invalid linker diagnostic")?;
        if output.status.success()
            || !error.contains("overflowed by 1 bytes")
            || !error.contains(&format!("region '{bank}'"))
        {
            return Err(format!("expected a one-byte overflow of {bank} for {package}"));
        }
    } else {
        let _link_output = success(output, "link fixture")?;
        layout(&Elf::read(&folder.join("fixture.elf"))?, power, limit)?;
    }
    temporary
        .close()
        .map_err(|error| format!("close linker fixture: {error}"))
}

/// Check 16, 32 and 256-byte alignment and reject both independent one-byte bank
/// overflows on the actual dashboard and utility maps under `root`.
///
/// Return success for the full map matrix.
///
/// A missing dashboard map stops the series before any later fixture. See
/// [`contracts::linker::tests::bank_limits`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/contracts/linker.rs).
///
/// # Errors
/// Propagate build, layout, cleanup and logging failures.
pub(super) fn check(root: &Path) -> Result<(), String> {
    let binary = linker(root)?;
    fs::create_dir_all(root.join("firmware/target")).map_err(|error| error.to_string())?;
    for (package, limit) in [("pico2", SETTINGS_START), ("ble-probe", 0x101E_6000)] {
        event(
            "contracts",
            "linker",
            format_args!("checking {package} Cortex-M33 layouts and flash limit 0x{limit:08x}"),
        )?;
        for power in [4, 5, 8] {
            fixture(root, &binary, package, power, [4096, 4096], limit, None)?;
        }
        for (bank, sizes) in [("SRAM8", [4097, 4096]), ("SRAM9", [4096, 4097])] {
            fixture(root, &binary, package, 4, sizes, limit, Some(bank))?;
        }
        event(
            "contracts",
            "linker",
            format_args!("verified {package} alignments=16,32,256 overflow_controls=2"),
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    //! Compile and link boundary cases for reserved memory banks.
    use tempfile::tempdir;

    use super::{Elf, SETTINGS_START, check, layout};
    use crate::checks::{Checked as _, check};
    use crate::image::elf::{Section, Symbol};

    /// A missing memory map stops before ARM compilation. An exact pair of
    /// 4 KiB scratch banks and a 256-byte text alignment admit the supplied map.
    ///
    /// # Errors
    /// Return a missing tool, wrong rejection, stale output or accepted bank drift.
    #[test]
    fn bank_limits() -> Result<(), String> {
        let dir = tempdir().checked()?;
        let rejected = check(dir.path()).err().checked()?;
        check!(rejected.contains("memory map read"));
        check!(
            dir.path()
                .join("firmware/target")
                .read_dir()
                .checked()?
                .next()
                .is_none()
        );
        let sections = [
            (".start_block", 0x1000_0100, 20),
            (".text", 0x1000_0200, 100),
            (".scratch8", 0x2008_0000, 4096),
            (".scratch9", 0x2008_1000, 4096),
        ]
        .into_iter()
        .enumerate()
        .map(|(index, (name, address, size))| {
            Section {
                name: name.into(),
                index,
                kind: 1,
                flags: 2,
                address,
                offset: 0,
                size,
                link: 0,
                entry_size: 0,
            }
        })
        .collect();
        let symbols = [
            ("__settings_start", SETTINGS_START),
            ("__settings_end", 0x1020_0000),
            ("__sheap", 0x2007_8000),
            ("_stack_start", 0x2008_0000),
        ]
        .map(|(name, value)| {
            Symbol {
                name: name.into(),
                value,
                size: 0,
                info: 0,
                index: 0,
            }
        })
        .to_vec();
        let mut elf = Elf {
            data: Vec::new(),
            sections,
            segments: Vec::new(),
            symbols,
        };
        layout(&elf, 8, SETTINGS_START)?;
        check!(layout(&elf, 32, SETTINGS_START).is_err());
        check!(layout(&elf, 8, 0x101E_6000).is_err());
        elf.sections.last_mut().checked()?.size = 4097;
        check!(layout(&elf, 8, SETTINGS_START).err().checked()?.contains(".scratch9"));
        dir.close().checked()
    }
}
