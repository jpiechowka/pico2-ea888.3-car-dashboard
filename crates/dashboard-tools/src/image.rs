//! Offline checks of ARM ELF files, physical program bytes and canonical UF2 files.
//! Only the requested checks run. A receipt never authorizes a device operation.
use std::ffi::OsString;
use std::path::Path;

use dashboard_config::MAX_FILE_BYTES;
use dashboard_config::startup_asset::MAX_ASSET_BYTES;

use crate::{event, output, sha};
pub mod boot;
pub mod elf;
pub mod linked;
pub mod lockout;
pub mod mutations;
pub mod program;
#[cfg(test)]
mod tests;

pub(crate) use self::elf::Elf;
pub(crate) use self::linked::{linked_configuration, linked_startup};
pub(crate) use self::lockout::{check_boundaries, check_flash_lockout, geometry};
pub(crate) use self::program::{ProgramMap, ProgramRecord, inspect_program, read_uf2, verify_uf2};

/// First physical byte of program flash.
pub(crate) const FLASH_START: u32 = 0x1000_0000;
/// First byte of the two reserved settings sectors. Program ranges must end by this address.
pub(crate) const SETTINGS_START: u32 = 0x101F_E000;
/// Supported arguments following the image command.
const USAGE: &str =
    "usage: dashboard-tools image ELF [--uf2 FILE] [--flash-lockout] [--config EAV] [--profile EASP --asset EASA]";

/// Return the only element of `entries`, or no value if missing or ambiguous.
///
/// Repeated local mapping names may coexist but cannot identify one unambiguous symbol. See
/// [`elf_symbol_collisions_and_mapping_symbols`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests.rs).
fn unique<Entries>(mut entries: Entries) -> Option<Entries::Item>
where
    Entries: Iterator,
{
    let first = entries.next()?;
    entries.next().is_none().then_some(first)
}

/// Return the regular file at `path` up to `limit` bytes. Report the trusted
/// input role `label` without disclosing paths.
///
/// An incomplete startup pair or a file exceeding its byte limit fails before image admission. See
/// [`bounds_and_arguments`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests.rs).
///
/// # Errors
/// Reject oversized inputs, non-files and read errors.
fn bounded(
    path: &Path,
    limit: usize,
    label: &str,
) -> Result<Vec<u8>, String> {
    dashboard_config_tools::read_bounded(path, limit)
        .map_err(|error| format!("{label} input (maximum {limit} bytes) failed: {error}"))
}

/// Return `size` bytes at byte `offset` in `data`.
///
/// A short file or an out-of-range section header must stop decoding. See
/// [`elf_header_boundaries`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests.rs).
///
/// # Errors
/// Reject unrepresentable or truncated extents.
fn extent(
    data: &[u8],
    offset: u32,
    size: u32,
) -> Result<&[u8], String> {
    let start = usize::try_from(offset).map_err(|error| error.to_string())?;
    let count = usize::try_from(size).map_err(|error| error.to_string())?;
    data.get(start..)
        .and_then(|tail| tail.get(..count))
        .ok_or_else(|| "truncated ELF extent".into())
}

/// Decode a little-endian word at byte `offset` in `data`.
/// Return the complete 32-bit value.
///
/// A short file or an out-of-range section header must stop decoding. See
/// [`elf_header_boundaries`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests.rs).
///
/// # Errors
/// Reject a missing or partial field.
fn word(
    data: &[u8],
    offset: usize,
) -> Result<u32, String> {
    let field = data
        .get(offset..)
        .and_then(<[u8]>::first_chunk)
        .ok_or("truncated little-endian word")?;
    Ok(u32::from_le_bytes(*field))
}

/// User-selected checks. OS-native paths are borrowed and never logged.
#[derive(Default)]
struct Options<'args> {
    /// Input executable, required for all checks.
    elf: Option<&'args Path>,
    /// Optional UF2 to compare with the executable's physical payload.
    uf2: Option<&'args Path>,
    /// Optional accepted dashboard configuration.
    config: Option<&'args Path>,
    /// Startup profile, required when artwork is supplied.
    profile: Option<&'args Path>,
    /// Converted artwork, including a zero-byte file for a procedural theme.
    asset: Option<&'args Path>,
    /// Require reviewed code, SRAM copy, linker and static geometry checks.
    lockout: bool,
}

/// Parse `args` without resolving paths.
/// Return the requested checks with borrowed paths.
///
/// An incomplete startup pair or a file exceeding its byte limit fails before image admission. See
/// [`bounds_and_arguments`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests.rs).
///
/// # Errors
/// Reject repeated switches, missing files and unpaired startup inputs.
fn options(args: &[OsString]) -> Result<Options<'_>, String> {
    let mut result = Options::default();
    let mut words = args.iter();
    while let Some(arg) = words.next() {
        if arg == "--flash-lockout" && !result.lockout {
            result.lockout = true;
            continue;
        }
        let (key, value) = if arg.as_encoded_bytes().starts_with(b"--") {
            if let Some((key, value)) = arg.to_str().and_then(|text| text.split_once('=')) {
                (key, Path::new(value))
            } else {
                let value = words
                    .next()
                    .filter(|path| !path.as_encoded_bytes().starts_with(b"--"))
                    .ok_or(USAGE)?;
                (arg.to_str().ok_or(USAGE)?, Path::new(value))
            }
        } else {
            ("", Path::new(arg))
        };
        let slot = match key {
            "" => &mut result.elf,
            "--uf2" => &mut result.uf2,
            "--config" => &mut result.config,
            "--profile" => &mut result.profile,
            "--asset" => &mut result.asset,
            _ => return Err(USAGE.into()),
        };
        if value.as_os_str().is_empty() || slot.replace(value).is_some() {
            return Err(USAGE.into());
        }
    }
    if result.elf.is_none() || result.profile.is_some() != result.asset.is_some() {
        return Err(USAGE.into());
    }
    Ok(result)
}

/// Check optional accepted input files from `selection` against `elf`, appending
/// receipts to `record`.
/// Return success after all selected inputs match.
///
/// A checked lockout layout still cannot supply a missing embedded dashboard configuration. See
/// [`reviewed_lockout_tuples`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests/lockout.rs).
///
/// # Errors
/// Reject malformed or mismatched startup, artwork and EAV bytes.
/// On failure the in-memory record is incomplete and must not be published.
fn inputs(
    selection: &Options<'_>,
    elf: &Elf,
    record: &mut ProgramRecord,
) -> Result<(), String> {
    if selection.config.is_none() && selection.profile.is_none() {
        return Ok(());
    }
    let embedded = elf.section_bytes(".dashboard_config")?;
    let default = linked::orientation(embedded)?;
    if let Some(path) = selection.config {
        let config = bounded(path, MAX_FILE_BYTES, "EAV")?;
        record.linked_configuration = Some(linked_configuration(elf, &config)?);
        event(
            "image",
            "configuration",
            format_args!("matched {} EAV bytes", config.len()),
        )?;
    }
    if let (Some(profile_path), Some(asset_path)) = (selection.profile, selection.asset) {
        let profile = bounded(profile_path, 16, "startup profile")?;
        let asset = bounded(asset_path, MAX_ASSET_BYTES, "startup artwork")?;
        linked::validate_startup(default, &profile, &asset)?;
        record.linked_startup = Some(linked_startup(elf, &profile, &asset)?);
        event(
            "image",
            "startup",
            format_args!(
                "matched profile and {} artwork bytes plus storage sentinel",
                asset.len()
            ),
        )?;
    }
    Ok(())
}

/// Check a local executable and optional files selected by `args`.
/// Successful output is one JSON record. No hardware connection is opened.
/// Return success once the selected checks and output have completed.
///
/// A checked lockout layout still cannot supply a missing embedded dashboard configuration. See
/// [`reviewed_lockout_tuples`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests/lockout.rs).
///
/// # Errors
/// Reject invalid arguments, file access, validation, serialization or diagnostic failures.
pub(crate) fn run(args: &[OsString]) -> Result<(), String> {
    if let Some((action, paths)) = args.split_first()
        && action == "--test-flash-lockout"
    {
        return mutations::exercise(paths);
    }
    let selection = options(args)?;
    event("image", "read", format_args!("checking bounded ARM ELF32 input"))?;
    let elf = Elf::read(selection.elf.ok_or(USAGE)?)?;
    let code = elf
        .segments
        .iter()
        .filter(|segment| segment.kind == elf::LOAD && segment.flags & 1 != 0)
        .count();
    event(
        "image",
        "elf",
        format_args!(
            "bytes={} sections={} symbols={} executable_loads={code}",
            elf.data.len(),
            elf.sections.len(),
            elf.symbols.len()
        ),
    )?;
    let (map, mut record) = inspect_program(&elf)?;
    event(
        "image",
        "program",
        format_args!(
            "payload_ranges={} erase_ranges={} boot_root=0x{:08x} expected_pages={}",
            map.payload_ranges.len(),
            map.erase_ranges.len(),
            record.boot_metadata.root_address,
            map.pages.len()
        ),
    )?;
    if selection.lockout {
        let (usage, headroom) = geometry(&elf)?;
        check_boundaries(&elf)?;
        event(
            "image",
            "lockout",
            format_args!(
                "verified startup copy, helper tuple, branch and IRQ25 vector, static_bytes={usage} \
                 headroom_bytes={headroom}"
            ),
        )?;
    }
    inputs(&selection, &elf, &mut record)?;
    if let Some(path) = selection.uf2 {
        let data = read_uf2(path)?;
        record.uf2 = Some(verify_uf2(&data, &map)?);
        event(
            "image",
            "uf2",
            format_args!("matched {} bytes across {} pages", data.len(), map.pages.len()),
        )?;
    }
    let json = serde_json::to_vec(&record).map_err(|error| error.to_string())?;
    output(&json)
}
