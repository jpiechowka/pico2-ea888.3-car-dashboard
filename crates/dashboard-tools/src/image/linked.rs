//! Bind already accepted configuration, startup and artwork bytes to named ELF objects.
//! Keeping the byte comparison independent allows the same checks to run on a frozen capture.

use dashboard_config::startup::StartupProfile;
use dashboard_config::startup_asset::{Asset, MAX_ASSET_BYTES};
use dashboard_config::{MAX_FILE_BYTES, Orientation, VERSION, decode};
use dashboard_config_tools::project::validate_startup_geometry;
use serde::Serialize;

use super::elf::PROGBITS;
use super::{Elf, FLASH_START, SETTINGS_START, sha};

/// Exact file-backed object receipt, including storage padding if applicable.
#[derive(Debug, Serialize)]
pub(crate) struct LinkedRecord {
    /// Number of bytes present in the ELF.
    pub bytes: usize,
    /// Physical byte address of the stored bytes in program flash.
    pub physical_address: u32,
    /// Lowercase SHA-256 of exactly the linked extent.
    pub sha256: String,
}

/// Input artwork receipt. The required storage sentinel is checked independently.
#[derive(Debug, Serialize)]
pub(crate) struct AssetRecord {
    /// Source length in bytes, excluding the sentinel. Zero means no artwork.
    pub bytes: usize,
    /// Lowercase SHA-256 of the accepted input, including a possible empty input.
    pub sha256: String,
    /// Complete ELF object, including one trailing zero byte.
    pub storage: LinkedRecord,
}

/// Identity of both inputs to the startup renderer.
#[derive(Debug, Serialize)]
pub(crate) struct StartupRecord {
    /// Converted artwork input and its physical storage.
    pub asset: AssetRecord,
    /// Fixed 16-byte startup profile.
    pub profile: LinkedRecord,
}

/// Match `expected` against one read-only allocated `object` and both linker
/// boundaries in the section identified by `stem` in `elf`. Return its identity.
///
/// A matching byte sequence must still pass the shared configuration decoder. See
/// [`configuration_identity_and_shared_validation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests.rs).
///
/// # Errors
/// Reject ambiguous, wrongly mapped, malformed or mismatched content.
fn linked_bytes(
    elf: &Elf,
    expected: &[u8],
    stem: &str,
    object: &str,
) -> Result<LinkedRecord, String> {
    let name = format!(".{stem}");
    let section = elf.section(&name)?;
    if section.kind != PROGBITS || section.flags & 3 != 2 {
        return Err(format!("{name} section flags"));
    }
    if expected.is_empty() || usize::try_from(section.size) != Ok(expected.len()) {
        return Err(format!("{name} length mismatch"));
    }
    let symbol = |key: &str| elf.symbol(key).map_err(|error| format!("{name} {error}"));
    let owner = symbol(object)?;
    if owner.info & 15 != 1 || (owner.value, owner.size, owner.index) != (section.address, section.size, section.index)
    {
        return Err(format!("{name} object mismatch"));
    }
    let start = symbol(&format!("__{stem}_start"))?;
    let end = symbol(&format!("__{stem}_end"))?;
    if start.value != section.address || section.address.checked_add(section.size) != Some(end.value) {
        return Err(format!("{name} linker boundary mismatch"));
    }
    let physical = elf.physical(section, section.size)?;
    if physical < FLASH_START
        || physical
            .checked_add(section.size)
            .is_none_or(|limit| limit > SETTINGS_START)
    {
        return Err(format!("{name} load mapping outside program flash"));
    }
    let bytes = elf.section_bytes(&name)?;
    if bytes != expected {
        return Err(format!("{name} differs from accepted input"));
    }
    Ok(LinkedRecord {
        bytes: bytes.len(),
        physical_address: physical,
        sha256: sha(bytes),
    })
}

/// Bind the accepted EAV `expected` to `elf` and return its identity.
///
/// A matching byte sequence must still pass the shared configuration decoder. See
/// [`configuration_identity_and_shared_validation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests.rs).
///
/// # Errors
/// Reject size, symbol, mapping or byte differences.
pub(crate) fn linked_configuration(
    elf: &Elf,
    expected: &[u8],
) -> Result<LinkedRecord, String> {
    if expected.len() > MAX_FILE_BYTES {
        return Err(".dashboard_config input exceeds EAV byte limit".into());
    }
    linked_bytes(elf, expected, "dashboard_config", "DASHBOARD_EMBEDDED_CONFIG")
}

/// Bind the accepted 16-byte `profile` and up to 512 KiB of `asset` to `elf`.
/// Return the profile and asset receipts with separate input and storage lengths.
///
/// The declared profile and converted storage must agree with the linked startup data. See
/// [`startup_inputs_and_storage`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests.rs).
///
/// # Errors
/// Reject size, symbol, mapping or byte differences, including a missing storage sentinel.
pub(crate) fn linked_startup(
    elf: &Elf,
    profile: &[u8],
    asset: &[u8],
) -> Result<StartupRecord, String> {
    if profile.len() != 16 {
        return Err(".startup_profile must be exactly 16 bytes".into());
    }
    if asset.len() > MAX_ASSET_BYTES {
        return Err(format!(".startup_asset input exceeds {MAX_ASSET_BYTES} bytes"));
    }
    let profile_record = linked_bytes(elf, profile, "startup_profile", "DASHBOARD_STARTUP_PROFILE")?;
    let mut stored = asset.to_vec();
    stored.push(0);
    let storage = linked_bytes(elf, &stored, "startup_asset", "DASHBOARD_STARTUP_ASSET")?;
    Ok(StartupRecord {
        profile: profile_record,
        asset: AssetRecord {
            bytes: asset.len(),
            sha256: sha(asset),
            storage,
        },
    })
}

/// Return the device orientation from a current-schema `eav`.
///
/// A matching byte sequence must still pass the shared configuration decoder. See
/// [`configuration_identity_and_shared_validation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests.rs).
///
/// # Errors
/// Reject legacy, malformed,
/// noncanonical or otherwise invalid bytes using the firmware's shared decoder.
pub(crate) fn orientation(eav: &[u8]) -> Result<Orientation, String> {
    if eav.get(4..6) != Some(VERSION.to_le_bytes().as_slice()) {
        return Err("linked EAV schema mismatch".into());
    }
    let config = decode(eav).map_err(|_invalid| "invalid linked EAV envelope, checksum or payload")?;
    Ok(config.config().orientation)
}

/// Validate CLI `profile` and `asset` against the effective splash shape for `default`.
/// Return success for inputs admitted by the shared project validator.
///
/// A matching byte sequence must still pass the shared configuration decoder. See
/// [`configuration_identity_and_shared_validation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests.rs).
///
/// # Errors
/// Fail on malformed inputs, missing or surplus custom data, or mismatched geometry.
pub(crate) fn validate_startup(
    default: Orientation,
    profile: &[u8],
    asset: &[u8],
) -> Result<(), String> {
    let startup = StartupProfile::decode(profile).ok_or("invalid startup profile")?;
    let shape = if asset.is_empty() {
        None
    } else {
        Some(
            Asset::parse(asset)
                .map_err(|_invalid| "invalid startup artwork")?
                .geometry(),
        )
    };
    validate_startup_geometry(default, startup, shape)
        .map(|_geometry| ())
        .map_err(|_mismatch| "startup profile, artwork or orientation mismatch".into())
}
