//! Explicit BOOTSEL information reads; no persistent programming or reboot.
//!
//! Raw grammar follows [picotool 2.3.1](https://github.com/raspberrypi/picotool/blob/2.3.1/main.cpp),
//! with conservative local chip/security/partition admission rather than free-form diagnostic interpretation.
use alloc::collections::BTreeMap;
use core::str::from_utf8;
use core::time::Duration;
use std::path::Path;

use dashboard_helper_protocol::{
    BootselFacts,
    DeviceInspection,
    DeviceStatus,
    DeviceSummary,
    SessionId,
    Sha256,
    Text,
    serial_supported,
};

use super::artifacts::converter;
use super::build_input::identity;
use super::devices::descriptor_only;
use super::diagnostics::summary;
use super::process::{ProcessContext, with_probe_deadline};
/// Return borrowed nonempty lines from LF or CRLF terminated `raw` bytes.
///
/// # Errors
/// Reject input above 65,536 bytes, including bare carriage returns.
/// Rejects malformed text, more than 128 nonempty lines or any line above 1024 bytes; no lossy sanitization is used.
///
/// 128 nonempty lines fit and 129 fail. See
/// [`exact_separate_identity_and_capacity_observation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/device_inspection.rs).
fn lines(raw: &[u8]) -> Result<Vec<&str>, String> {
    if raw.len() > 0x0001_0000 {
        return Err("Information output bound".into());
    }
    let text = from_utf8(raw).map_err(|_invalid| "Invalid information UTF-8")?;
    let mut records = Vec::new();
    for line in text.lines().filter(|line| !line.is_empty()) {
        if line.chars().any(char::is_control) {
            return Err("Information control character".into());
        }
        if records.len() >= 128 || line.len() > 1024 {
            return Err("Information line bound".into());
        }
        records.push(line);
    }
    Ok(records)
}
/// Returns whether `value` is exactly `width` lowercase hexadecimal ASCII bytes; uppercase and prefixes fail.
///
/// One uppercase chip-ID digit rejects the observation. See
/// [`duplicates_missing_security_and_partitions_fail`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/device_inspection.rs).
fn hex(
    value: &str,
    width: usize,
) -> bool {
    value.len() == width
        && value
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}
/// Return the unique, allowlisted fields of one `info` group.
///
/// # Errors
/// Reject multiple devices, a malformed line, missing header or unsupported output.
///
/// A repeated chip identifier fails even with identical contents. See
/// [`duplicates_missing_security_and_partitions_fail`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/device_inspection.rs).
fn information(info: &[u8]) -> Result<BTreeMap<&str, &str>, String> {
    let mut fields = BTreeMap::new();
    let mut header = false;
    for line in lines(info)? {
        if line == "Device Information" {
            if header {
                return Err("Multiple device groups".into());
            }
            header = true;
            continue;
        }
        if !header {
            return Err("Unexpected information group or warning".into());
        }
        let (label, contents) = line
            .trim_matches(' ')
            .split_once(':')
            .ok_or("Malformed information field")?;
        let key = label.trim_end_matches(' ');
        let value = contents.trim_matches(' ');
        if !matches!(
            key,
            "type"
                | "revision"
                | "package"
                | "chipid"
                | "flash devinfo"
                | "current cpu"
                | "available cpus"
                | "default cpu"
                | "secure boot"
                | "debug enable"
                | "secure debug enable"
                | "boot_random"
                | "boot type"
                | "last booted partition"
                | "explicit buy pending"
                | "other slot/partition erased"
                | "OTP version applied"
                | "diagnostic source"
                | "last boot diagnostics"
                | "reboot param 0"
                | "reboot param 1"
                | "rom gitrev"
                | "flash size"
        ) {
            return Err("Unsupported information field or warning".into());
        }
        if value.is_empty() || fields.insert(key, value).is_some() || fields.len() > 32 {
            return Err("Duplicate or empty information field".into());
        }
    }
    Ok(fields)
}

/// Return the ordered, secure-ARM-capable unpartitioned family list from `raw`.
///
/// # Errors
/// Reject a partition table, unexpected permissions, unknown, repeated or out-of-order families.
///
/// Repeating the secure ARM family rejects the partition report. See
/// [`duplicates_missing_security_and_partitions_fail`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/device_inspection.rs).
fn permissions(raw: &[u8]) -> Result<&str, String> {
    let partition = lines(raw)?;
    let &["there is no partition table", row] = partition.as_slice() else {
        return Err("Partition state is present or unavailable".into());
    };
    let families = row
        .strip_prefix("un-partitioned_space :  S(rw) NSBOOT(rw) NS(rw), uf2 { ")
        .and_then(|text| text.strip_suffix(" }"))
        .ok_or("Unsupported unpartitioned permissions")?;
    let allowed = [
        "absolute",
        "rp2040",
        "rp2350-arm-s",
        "rp2350-arm-ns",
        "rp2350-riscv",
        "data",
    ];
    let mut previous = None;
    let mut secure = false;
    for family in families.split(", ") {
        let index = allowed
            .iter()
            .position(|candidate| *candidate == family)
            .ok_or("Unknown UF2 family")?;
        if previous.is_some_and(|prior| prior >= index) {
            return Err("Duplicate or reordered UF2 families".into());
        }
        previous = Some(index);
        secure |= family == "rp2350-arm-s";
    }
    if !secure {
        return Err("Secure ARM UF2 family unavailable".into());
    }
    Ok(families)
}

/// Return a tool-reported KiB `estimate` as bytes. Absence means unknown capacity.
///
/// # Errors
/// Reject missing units, non-decimal digits, overflow, zero or more than 16 MiB.
///
/// 4096K becomes 4 MiB while absent estimates stay unavailable. See
/// [`exact_separate_identity_and_capacity_observation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/device_inspection.rs).
fn estimate_bytes(estimate: Option<&&str>) -> Result<Option<u64>, String> {
    Ok(match estimate {
        None => None,
        Some(value) => {
            let number = value.strip_suffix('K').ok_or("Flash size estimate unavailable")?;
            if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err("Invalid flash estimate".into());
            }
            let size = number
                .parse::<u64>()
                .map_err(|_overflow| "Flash estimate overflow")?
                .checked_mul(1024)
                .ok_or("Flash estimate overflow")?;
            if size == 0 || size > 16 * 1024 * 1024 {
                return Err("Flash estimate unsupported".into());
            }
            Some(size)
        }
    })
}

/// Return conservative BOOTSEL facts from raw `info` and `partition` output.
///
/// A zero security flag and both debug flags are required. The optional size
/// is evidence from the tool and never establishes physical capacity.
///
/// # Errors
/// Reject malformed reports, unsupported platform, identity or security,
/// missing secure ARM permission and out-of-range estimates.
///
/// Equivalent LF and CRLF reports retain identical chip and size evidence. See
/// [`exact_separate_identity_and_capacity_observation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/device_inspection.rs).
pub(super) fn parse(
    info: &[u8],
    partition: &[u8],
) -> Result<BootselFacts, String> {
    let fields = information(info)?;
    let field = |key| {
        fields
            .get(key)
            .copied()
            .ok_or_else(|| format!("Missing device field: {key}"))
    };
    if field("type")? != "RP2350" || !matches!(field("revision")?, "A2" | "A3" | "A4") {
        return Err("Unsupported chip model or revision".into());
    }
    let chip = field("chipid")?;
    if !chip.strip_prefix("0x").is_some_and(|digits| hex(digits, 16)) {
        return Err("Invalid chip identity".into());
    }
    let random = field("boot_random")?;
    if random.len() != 35 || random.split(':').count() != 4 || !random.split(':').all(|part| hex(part, 8)) {
        return Err("Invalid boot observation".into());
    }
    if !matches!(field("available cpus")?, "ARM" | "ARM, RISC-V")
        || field("secure boot")? != "0"
        || field("debug enable")? != "1"
        || field("secure debug enable")? != "1"
    {
        return Err("Unsupported security or CPU policy".into());
    }
    let devinfo = field("flash devinfo")?;
    if !devinfo.strip_prefix("0x").is_some_and(|digits| hex(digits, 4)) {
        return Err("Invalid flash configuration observation".into());
    }
    let families = permissions(partition)?;
    let estimate = estimate_bytes(fields.get("flash size"))?;
    Ok(BootselFacts {
        revision: Text::new(field("revision")?).map_err(|error| error.to_string())?,
        chip_id: Text::new(chip).map_err(|error| error.to_string())?,
        boot_random: Text::new(random).map_err(|error| error.to_string())?,
        available_cpus: Text::new(field("available cpus")?).map_err(|error| error.to_string())?,
        secure_boot: false,
        debug_enabled: true,
        secure_debug_enabled: true,
        unpartitioned_families: Text::new(families).map_err(|error| error.to_string())?,
        flash_size_estimate: estimate,
    })
}
/// Returns success only when a fresh `process` scan in `repo`/`session` is complete, every descriptor is selectable,
/// and exactly one matches the `selected` digest and serial.
///
/// # Errors
/// Return an error for a missing, incomplete, ambiguous or changed observation.
///
/// An expired scan rejects the selected descriptor without a child launch. See
/// [`expired_scan_cannot_confirm_a_descriptor`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/device_inspection.rs).
fn same_descriptor(
    process: &mut ProcessContext,
    repo: &Path,
    session: &SessionId,
    selected: &DeviceSummary,
) -> Result<(), String> {
    let scan = super::devices::scan(process, repo, session.clone());
    if !scan.complete
        || scan
            .devices
            .iter()
            .any(|entry| entry.status != DeviceStatus::DescriptorOnly)
    {
        return Err("Descriptor snapshot incomplete or ambiguous".into());
    }
    let matches = scan
        .devices
        .iter()
        .filter(|entry| entry.descriptor_sha256 == selected.descriptor_sha256 && entry.serial == selected.serial)
        .count();
    if matches != 1 {
        return Err("Selected descriptor changed or disappeared".into());
    }
    Ok(())
}
/// Returns an inspection of explicit `selected` device for `session`, using pinned tooling under `repo` and owned
/// `process`.
///
/// A 30-second shared probe budget covers before/after descriptor scans and separate information/partition
/// reads. Failures return bounded incomplete reports; success hashes admitted facts but leaves capacity and flash
/// readiness unverified. It does not establish continuous attachment, board model, physical flash size or running
/// firmware.
///
/// Ambiguous descriptor status stops inspection before any USB access. See
/// [`admission_binds_complete_project_session_options_and_inspection`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/flash.rs).
pub(super) fn inspect(
    process: &mut ProcessContext,
    repo: &Path,
    session: &SessionId,
    selected: &DeviceSummary,
) -> DeviceInspection {
    let mut report = DeviceInspection {
        session_id: session.clone(),
        device_id: selected.device_id.clone(),
        descriptor_sha256: selected.descriptor_sha256.clone(),
        complete: false,
        facts: None,
        information_sha256: None,
        reason: summary("Device inspection incomplete"),
        capacity: descriptor_only(),
        flash_ready: false,
    };
    let result = with_probe_deadline(Duration::from_secs(30), || -> Result<BootselFacts, String> {
        if selected.status != DeviceStatus::DescriptorOnly {
            return Err("Descriptor is not uniquely selectable".into());
        }
        let serial = selected.serial.as_ref().ok_or("Missing device serial")?.as_str();
        if !serial_supported(serial) {
            return Err("Unsupported serial syntax".into());
        }
        same_descriptor(process, repo, session, selected)?;
        let tool = converter(process, repo)?;
        let information = process.run(
            tool.path(),
            &[
                "info", "-d", "--debug", "--vid", "0x2e8a", "--pid", "0x000f", "--ser", serial,
            ],
            repo,
        )?;
        if information.code != Some(0_i32) || !information.raw_stderr.is_empty() {
            return Err("Descriptor visible but picotool information unavailable".into());
        }
        let partitions = process.run(
            tool.path(),
            &[
                "partition",
                "info",
                "--vid",
                "0x2e8a",
                "--pid",
                "0x000f",
                "--ser",
                serial,
            ],
            repo,
        )?;
        if partitions.code != Some(0_i32) || !partitions.raw_stderr.is_empty() {
            return Err("Partition information unavailable".into());
        }
        let facts = parse(&information.raw_stdout, &partitions.raw_stdout)?;
        same_descriptor(process, repo, session, selected)?;
        Ok(facts)
    });
    match result.and_then(|facts| {
        let digest = information_digest(&facts)?;
        Ok((facts, digest))
    }) {
        Ok((facts, digest)) => {
            report.information_sha256 = Some(digest);
            report.facts = Some(facts);
            report.complete = true;
            report.reason = summary(
                "Information snapshot matched before/after descriptors; capacity unverified. No continuous attachment \
                 or hardware qualification claimed",
            );
        }
        Err(reason) => report.reason = summary(&reason),
    }
    report
}
/// Return the digest of the canonical JSON encoding of the selected `facts`.
///
/// # Errors
/// Return serialization or digest construction failures without publishing a receipt.
///
/// Changing only the last boot observation digit invalidates prior consent. See
/// [`admission_binds_complete_project_session_options_and_inspection`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/flash.rs).
pub(super) fn information_digest(facts: &BootselFacts) -> Result<Sha256, String> {
    let bytes = serde_json::to_vec(facts).map_err(|error| error.to_string())?;
    identity(&bytes)
}

#[cfg(test)]
mod tests {
    //! Strict information/partition parsing fixtures; tests perform no USB operations.
    #[cfg(windows)]
    use super::{Duration, ProcessContext, SessionId, same_descriptor, with_probe_deadline};
    use super::{lines, parse};
    use crate::fixture_checks::{Checked as _, check, check_eq};
    /// Return success if the deadline stops the descriptor check before any child or USB operation.
    ///
    /// # Errors
    /// Report invalid synthetic identity, incorrect failure or missing deadline evidence.
    #[cfg(windows)]
    #[test]
    fn expired_scan_cannot_confirm_a_descriptor() -> Result<(), String> {
        use std::env::current_dir;

        use dashboard_helper_protocol::{DeviceId, DeviceStatus, DeviceSummary, Sha256, Text};

        use super::super::process::FailureKind;
        use super::descriptor_only;

        let selected = DeviceSummary {
            device_id: DeviceId::new("3".repeat(32)).checked()?,
            descriptor_sha256: Sha256::new("4".repeat(64)).checked()?,
            vid: 0x2E8A,
            pid: 0x000F,
            serial: Some(Text::new("ABC123").checked()?),
            product: None,
            status: DeviceStatus::DescriptorOnly,
            reason: Text::new("fixture").checked()?,
            capacity: descriptor_only(),
            flash_ready: false,
        };
        let session = SessionId::new("1".repeat(32)).checked()?;
        let mut process = ProcessContext::default();
        let repo = current_dir().checked()?;
        let result = with_probe_deadline(Duration::ZERO, || {
            same_descriptor(&mut process, &repo, &session, &selected)
        });
        check_eq!(result, Err("Descriptor snapshot incomplete or ambiguous".to_owned()));
        check_eq!(process.last_failure(), Some(FailureKind::Deadline));
        Ok(())
    }

    /// Complete supported information group with a separately interpreted flash-size estimate.
    const INFO: &str = "Device Information\n type: RP2350\n revision: A3\n chipid: 0x0123456789abcdef\n flash \
                        devinfo: 0x1234\n available cpus: ARM, RISC-V\n secure boot: 0\n debug enable: 1\n secure \
                        debug enable: 1\n boot_random: 00000001:00000002:00000003:00000004\n flash size: 4096K\n";
    /// Exact admitted unpartitioned permission/family observation.
    const PART: &str = "there is no partition table\nun-partitioned_space :  S(rw) NSBOOT(rw) NS(rw), uf2 { \
                        rp2350-arm-s, rp2350-arm-ns }\n";
    #[test]
    /// A stray carriage return in even an optional field can erase terminal evidence.
    ///
    /// # Errors
    /// Return an error for acceptance or a different rejection cause.
    fn reject_stray_carriage_return_in_optional_field() -> Result<(), String> {
        let bad = format!("{INFO} package: QFN\rwarning\n");
        check_eq!(
            parse(bad.as_bytes(), PART.as_bytes()),
            Err("Information control character".to_owned()),
            "embedded CR is not a record separator"
        );
        Ok(())
    }

    #[test]
    /// Chip identity and content-derived capacity estimate remain distinct parsed facts.
    ///
    /// # Errors
    /// Return missing facts, estimate drift or a rejected valid line ending.
    fn exact_separate_identity_and_capacity_observation() -> Result<(), String> {
        let facts = parse(INFO.as_bytes(), PART.as_bytes()).checked()?;
        check_eq!(facts.chip_id.as_str(), "0x0123456789abcdef");
        check_eq!(facts.flash_size_estimate, Some(4 * 1024 * 1024));
        check_eq!(
            parse(
                INFO.replace('\n', "\r\n").as_bytes(),
                PART.replace('\n', "\r\n").as_bytes()
            ),
            Ok(facts)
        );
        check_eq!(
            parse(INFO.replace(" flash size: 4096K\n", "").as_bytes(), PART.as_bytes())
                .checked()?
                .flash_size_estimate,
            None
        );
        check!(lines(&b"x\n".repeat(128)).is_ok());
        check_eq!(lines(&b"x\n".repeat(129)), Err("Information line bound".to_owned()));
        Ok(())
    }

    /// Reject changes to selected identity, privilege, partition policy and overflow.
    #[test]
    /// # Errors
    /// Return an error for the first incorrect device rejection.
    fn duplicates_missing_security_and_partitions_fail() -> Result<(), String> {
        for (bad, reason) in [
            (INFO.replace(" revision: A3\n", ""), "Missing device field: revision"),
            (
                INFO.replace("secure boot: 0", "secure boot: 1"),
                "Unsupported security or CPU policy",
            ),
            (
                format!("{INFO} chipid: 0x0123456789abcdef\n"),
                "Duplicate or empty information field",
            ),
            (
                INFO.replace("RP2350", "RP2350(64k)"),
                "Unsupported chip model or revision",
            ),
            (
                INFO.replace("0x0123456789abcdef", "0x0123456789abcdeF"),
                "Invalid chip identity",
            ),
            (
                INFO.replace("4096K", "18446744073709551615K"),
                "Flash estimate overflow",
            ),
            (INFO.replace("4096K", "16385K"), "Flash estimate unsupported"),
        ] {
            check_eq!(
                parse(bad.as_bytes(), PART.as_bytes()),
                Err(reason.to_owned()),
                "reject changed facts"
            );
        }
        for (part, reason) in [
            (
                PART.replace("there is no partition table", "the partition table is empty"),
                "Partition state is present or unavailable",
            ),
            (PART.replace("NS(rw)", "NS(r)"), "Unsupported unpartitioned permissions"),
            (PART.replace("rp2350-arm-s, ", ""), "Secure ARM UF2 family unavailable"),
            (
                PART.replace("rp2350-arm-ns", "rp2350-arm-s"),
                "Duplicate or reordered UF2 families",
            ),
        ] {
            check_eq!(
                parse(INFO.as_bytes(), part.as_bytes()),
                Err(reason.to_owned()),
                "reject partition changes"
            );
        }
        Ok(())
    }
}
