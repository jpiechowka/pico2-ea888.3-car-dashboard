//! Native operation owners. The server alone coordinates their shared resources.
//!
//! Descriptor, build and prerequisite entry points keep their original public paths.
//! Internal leases, cleanup, process supervision and device operations are scoped
//! to this module. The portable protocol and job state have no access to them.
mod artifacts;
pub mod build_input;
mod build_storage;
mod device_inspection;
pub mod devices;
mod diagnostics;
mod file_locks;
mod flash;
mod flash_cleanup;
mod flash_intent;
mod host;
pub mod prerequisites;
mod process;
pub mod relay;
pub mod server;
mod terminal;

/// Return `2 * N` lowercase hex characters from `N` OS entropy bytes.
/// Callers store only the resulting session, capability or correlation token.
///
/// # Errors
/// Return the OS error on failed entropy collection, without issuing any token.
///
/// Six 16-byte selections produce 32 lowercase hexadecimal digits each. See
/// [`missing_and_duplicate_serials_remain_unqualified`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/devices.rs).
fn random_hex<const N: usize>() -> Result<String, String> {
    use dashboard_config_tools::hex_bytes;
    let mut bytes = [0_u8; N];
    getrandom::fill(&mut bytes).map_err(|error| format!("OS entropy unavailable: {error}"))?;
    Ok(hex_bytes(&bytes))
}
