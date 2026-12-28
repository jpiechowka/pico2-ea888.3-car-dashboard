//! Descriptor-only BOOTSEL discovery using [nusb](https://docs.rs/nusb/latest/nusb/struct.DeviceInfo.html).
//!
//! A descriptor can be missing or ambiguous. No PICOBOOT interface is opened.
//! The fixed child process can enumerate visible USB devices and write one report.
//! Its returned IDs expire with the current helper scan.
//!
//! # Examples
//!
//! This requires the supervised helper child with exclusive use of its output
//! stream. It queries USB descriptors, so ordinary documentation tests only compile it.
//!
//! ```no_run
//! use studio_helper::devices;
//! assert_eq!(
//!     devices::enumerate_child(),
//!     0_i32,
//!     "descriptor report written"
//! );
//! ```
use std::env::current_exe;
use std::io::{self, Write as _};
use std::path::Path;

use dashboard_helper_protocol::{
    BoundedVec,
    DeviceCapacity,
    DeviceCapacityState,
    DeviceId,
    DeviceScanReport,
    DeviceStatus,
    DeviceSummary,
    SessionId,
    Sha256,
    Text,
    Wire as _,
    decode,
    encode,
    serial_supported,
};
use nusb::{DeviceInfo, MaybeFuture as _, list_devices};

use super::build_input::identity;
use super::diagnostics::summary;
use super::process::ProcessContext;
use super::random_hex;

/// Return the capacity observation before explicit board confirmation.
///
/// Even a unique serial supplies no measured capacity. See
/// [`missing_and_duplicate_serials_remain_unqualified`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/devices.rs).
pub(super) const fn descriptor_only() -> DeviceCapacity {
    DeviceCapacity {
        state: DeviceCapacityState::Unverified,
        bytes: None,
        provenance: None,
    }
}

/// Return the nonempty, control-free `descriptor` within `N` UTF-8 bytes.
/// Missing, oversized and control-bearing values are never truncated into selectors.
///
/// A 127-byte serial is omitted at the 126-byte limit. See
/// [`descriptor_controls_and_oversize_are_not_displayed`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/devices.rs).
fn text<const N: usize>(descriptor: Option<&str>) -> Option<Text<N>> {
    let value = descriptor.filter(|input| !input.is_empty() && !input.chars().any(char::is_control))?;
    Text::new(value).ok()
}

/// Return an incomplete report for `session` with a bounded `reason`.
/// Neither device absence nor capacity follows from an incomplete result.
///
/// A long Unicode reason stays incomplete and fits the wire bound. See
/// [`failure_reason_accepts_long_unicode_without_panicking`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/devices.rs).
pub(super) fn empty(
    session: SessionId,
    reason: &str,
) -> DeviceScanReport {
    DeviceScanReport {
        schema_version: 1,
        session_id: session,
        complete: false,
        reason: summary(reason),
        devices: BoundedVec::default(),
    }
}

/// Return a random 128-bit selection token for one scan. This is separate from the USB serial.
///
/// # Errors
/// Return the OS randomness failure or an encoding error before publishing a device.
///
/// Each synthetic selection has a 32-digit lowercase hexadecimal token. See
/// [`missing_and_duplicate_serials_remain_unqualified`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/devices.rs).
fn id() -> Result<DeviceId, String> { DeviceId::new(random_hex::<16>()?).map_err(|error| error.to_string()) }

/// Mark duplicate serials in `devices` ambiguous and unusable serials unsupported.
///
/// Examine both halves of the bounded list without cloning serials. Update
/// status and reason only, preserving descriptor bytes, order and capacity.
///
/// Three identical serials are all marked ambiguous. See
/// [`missing_and_duplicate_serials_remain_unqualified`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/devices.rs).
fn qualify(devices: &mut [DeviceSummary]) {
    for index in 0..devices.len() {
        let (before, tail) = devices.split_at_mut(index);
        let Some((device, after)) = tail.split_first_mut() else {
            break;
        };
        let ambiguous = device.serial.is_some()
            && before
                .iter()
                .chain(after.iter())
                .any(|other| other.serial == device.serial);
        if ambiguous {
            device.status = DeviceStatus::Ambiguous;
            device.reason = summary("Duplicate descriptor serial; device identity is ambiguous");
            continue;
        }
        if !device.serial.as_deref().is_some_and(serial_supported) {
            device.status = DeviceStatus::Unsupported;
            device.reason = summary("Missing or unsupported descriptor serial; no device command is authorized");
        }
    }
}

/// Append `value` with a little-endian u32 byte count to the canonical `bytes` sequence.
///
/// # Errors
/// Return an error above `maximum` bytes or outside u32 before modifying `bytes`.
///
/// A three-byte field rejected at a two-byte bound appends nothing. See
/// [`descriptor_lengths_are_lossless`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/devices.rs).
fn field(
    bytes: &mut Vec<u8>,
    value: &[u8],
    maximum: usize,
) -> Result<(), String> {
    if value.len() > maximum {
        return Err("Descriptor identity bound".into());
    }
    let length = u32::try_from(value.len()).map_err(|error| format!("Descriptor length overflow: {error}"))?;
    bytes.extend_from_slice(&length.to_le_bytes());
    bytes.extend_from_slice(value);
    Ok(())
}

/// Return the length-prefixed descriptor and topology digest for `device`.
///
/// Windows includes raw UTF-16LE instance and location data. Reattachment
/// can change that evidence. The address and port are observations only.
///
/// # Errors
/// Reject oversized fields, more than eight location paths or an invalid digest.
fn descriptor_digest(device: &DeviceInfo) -> Result<Sha256, String> {
    let mut bytes = Vec::new();
    field(&mut bytes, &device.vendor_id().to_le_bytes(), 2)?;
    field(&mut bytes, &device.product_id().to_le_bytes(), 2)?;
    field(&mut bytes, device.serial_number().unwrap_or("").as_bytes(), 126)?;
    field(&mut bytes, device.bus_id().as_bytes(), 1024)?;
    field(&mut bytes, device.port_chain(), 16)?;
    field(&mut bytes, &[device.device_address()], 1)?;
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt as _;
        for value in [device.instance_id(), device.parent_instance_id()] {
            // Include one excess code unit so a long field can never alias its prefix.
            let raw = value
                .encode_wide()
                .take(201)
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<_>>();
            field(&mut bytes, &raw, 400)?;
        }
        if device.location_paths().len() > 8 {
            return Err("Device location count bound".into());
        }
        for value in device.location_paths() {
            let raw = value
                .encode_wide()
                .take(1025)
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<_>>();
            field(&mut bytes, &raw, 2048)?;
        }
    }
    identity(&bytes)
}

/// Return up to 16 RP2350 BOOTSEL descriptor observations in discovery order.
///
/// The fixed child owns this blocking operation. A seventeenth candidate
/// yields an incomplete empty report. OS visibility can itself be incomplete.
///
/// # Errors
/// Return failure on enumeration, identity or protocol validation errors.
fn enumerate() -> Result<DeviceScanReport, String> {
    let mut report = empty(
        SessionId::new("0".repeat(32)).map_err(|error| error.to_string())?,
        "Descriptor observation only; capacity, model, security and partition state are unverified",
    );
    let mut devices = Vec::new();
    for device in list_devices()
        .wait()
        .map_err(|error| format!("Descriptor enumeration failed: {error}"))?
    {
        if device.vendor_id() != 0x2E8A || device.product_id() != 0x000F {
            continue;
        }
        if devices.len() == 16 {
            return Ok(empty(
                report.session_id,
                "More than 16 BOOTSEL descriptors; scan is incomplete and no devices are admitted",
            ));
        }
        devices.push(DeviceSummary {
            device_id: id()?,
            descriptor_sha256: descriptor_digest(&device)?,
            vid: device.vendor_id(),
            pid: device.product_id(),
            serial: text(device.serial_number()),
            product: text(device.product_string()),
            status: DeviceStatus::DescriptorOnly,
            reason: summary("BOOTSEL VID/PID observed; descriptor identity only, not confirmed Pico 2 W hardware"),
            capacity: descriptor_only(),
            flash_ready: false,
        });
    }
    qualify(&mut devices);
    report.complete = true;
    report.devices = BoundedVec::new(devices).map_err(|error| error.to_string())?;
    report.validate().map_err(|error| error.to_string())?;
    Ok(report)
}

/// Enumerate in a supervised child and write the encoded report to stdout.
///
/// Return exit code zero only after a complete write. Enumeration, encoding
/// and output failures return one. The parent must still check the report's
/// completeness and selection policy.
///
/// # Examples
///
/// This requires a supervised Windows helper child. The operation queries USB
/// descriptors and writes a machine report to process stdout.
///
/// ```no_run
/// use studio_helper::devices::enumerate_child;
/// let status = enumerate_child();
/// assert_eq!(status, 0_i32, "descriptor report was written");
/// ```
#[inline]
#[must_use = "exit the dedicated child with this status"]
pub fn enumerate_child() -> i32 {
    let result = enumerate().and_then(|report| encode(&report).map_err(|error| error.to_string()));
    let Ok(bytes) = result else {
        return match writeln!(
            io::stderr().lock(),
            "Descriptor enumeration failed; no devices admitted"
        ) {
            Ok(()) => 1,
            Err(error) => {
                super::terminal::event(true, "descriptor", &error.to_string());
                1
            }
        };
    };
    let mut stdout = io::stdout().lock();
    i32::from(stdout.write_all(&bytes).and_then(|()| stdout.flush()).is_err())
}

/// Return an observation bound to `session` from the fixed descriptor child in `repo`.
///
/// `process` owns the deadline, cancellation and pipe cleanup. Child and
/// decoding failures return incomplete reports. No picotool command is run.
///
/// An exhausted process budget leaves the selection unconfirmed. See
/// [`expired_scan_cannot_confirm_a_descriptor`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/device_inspection.rs).
pub(super) fn scan(
    process: &mut ProcessContext,
    repo: &Path,
    session: SessionId,
) -> DeviceScanReport {
    let result = current_exe()
        .map_err(|error| error.to_string())
        .and_then(|exe| process.run(&exe, &["--internal-device-descriptors"], repo))
        .and_then(|output| {
            if output.code != Some(0_i32) || !output.raw_stderr.is_empty() {
                return Err(format!("Descriptor child exited {:?}: {}", output.code, output.stderr));
            }
            decode::<DeviceScanReport>(&output.raw_stdout)
                .map_err(|error| format!("Invalid descriptor report: {error}"))
        });
    match result {
        Ok(mut report) => {
            report.session_id = session;
            report
        }
        Err(error) => empty(session, &format!("Descriptor scan failed: {error}")),
    }
}

#[cfg(test)]
mod tests {
    //! Pure selector, byte-order and bounded failure regressions without USB I/O.
    use dashboard_helper_protocol::{DeviceStatus, DeviceSummary, SessionId, Sha256, Text, Wire as _};

    use super::{descriptor_only, empty, field, id, qualify, serial_supported, text};
    use crate::fixture_checks::{Checked as _, check, check_eq};

    /// Keep a failure readable, bounded to 512 bytes and explicitly incomplete.
    ///
    /// # Errors
    /// Return an error for invalid session, damaged Unicode, overrun or a wire mismatch.
    #[test]
    fn failure_reason_accepts_long_unicode_without_panicking() -> Result<(), String> {
        for value in ["\u{e9}", "\u{754c}", "\u{1f600}"] {
            let report = empty(
                SessionId::new("0".repeat(32)).checked()?,
                &format!("Descriptor scan failed: {}", value.repeat(350)),
            );
            check!(!report.complete);
            check!(report.reason.as_str().len() <= 512);
            check!(report.reason.as_str().starts_with("Descriptor scan failed: "));
            check!(report.reason.as_str().ends_with("..."));
            report.validate().checked()?;
        }
        Ok(())
    }

    /// Return an unqualified BOOTSEL fixture with optional filtered `serial`.
    ///
    /// # Errors
    /// Return an error for OS entropy or schema failures without fabricating a selector.
    fn device(serial: Option<&str>) -> Result<DeviceSummary, String> {
        Ok(DeviceSummary {
            device_id: id()?,
            descriptor_sha256: Sha256::new("1".repeat(64)).checked()?,
            vid: 0x2E8A,
            pid: 0x000F,
            serial: text(serial),
            product: None,
            status: DeviceStatus::DescriptorOnly,
            reason: Text::new("descriptor").checked()?,
            capacity: descriptor_only(),
            flash_ready: false,
        })
    }

    /// Duplicates at either end stay ambiguous even beside invalid serials.
    ///
    /// # Errors
    /// Return an error for a fixture failure or a change to selection and capacity semantics.
    #[test]
    fn missing_and_duplicate_serials_remain_unqualified() -> Result<(), String> {
        let mut devices = [
            device(Some("same"))?,
            device(Some("same"))?,
            device(None)?,
            device(Some("valid"))?,
            device(Some("same"))?,
            device(Some("-x"))?,
        ];
        for entry in &devices {
            let token = entry.device_id.as_str();
            check_eq!(token.len(), 32);
            check!(
                token
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            );
        }
        qualify(&mut devices);
        let [first, second, missing, unique, last, option] = devices.each_ref();
        for duplicate in [first, second, last] {
            check_eq!(duplicate.status, DeviceStatus::Ambiguous);
        }
        for unsupported in [missing, option] {
            check_eq!(unsupported.status, DeviceStatus::Unsupported);
        }
        check_eq!(unique.status, DeviceStatus::DescriptorOnly);
        check!(
            devices
                .iter()
                .all(|entry| !entry.flash_ready && entry.capacity.bytes.is_none())
        );
        Ok(())
    }

    /// Reject controls and oversize inputs without producing an altered identity.
    ///
    /// # Errors
    /// Return an error for any filtered descriptor or selector that survived admission.
    #[test]
    fn descriptor_controls_and_oversize_are_not_displayed() -> Result<(), String> {
        check!(text::<126>(Some("bad\nserial")).is_none());
        check!(text::<126>(Some(&"a".repeat(127))).is_none());
        for selector in ["", "-x", "bad\nserial", "\u{e9}"] {
            check!(!serial_supported(selector));
        }
        Ok(())
    }

    /// Check exact little-endian counts, including the zero-length sentinel.
    ///
    /// # Errors
    /// Return an error for altered wire bytes or partial append on failure.
    #[test]
    fn descriptor_lengths_are_lossless() -> Result<(), String> {
        let mut bytes = Vec::new();
        field(&mut bytes, &[], 0)?;
        field(&mut bytes, b"ab", 2)?;
        check_eq!(
            field(&mut bytes, b"abc", 2),
            Err("Descriptor identity bound".to_owned())
        );
        check_eq!(bytes, [0, 0, 0, 0, 2, 0, 0, 0, b'a', b'b']);
        Ok(())
    }
}
