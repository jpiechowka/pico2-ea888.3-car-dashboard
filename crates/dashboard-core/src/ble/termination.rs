//! HCI terminal reason classification without inventing missing success evidence.
//!
//! Controller termination evidence shared by both firmware paths and exports.
//! Bluetooth Core Vol 1, Part F: 0x13 remote user, 0x16 local host, 0x22 LL timeout.

/// Normal reason only. This never excuses unfinished work or a local ingress fault.
///
/// Missing, reserved and other reasons (including 0x00) cannot establish clean teardown.
/// Returns true only when optional HCI `reason` is remote-user 0x13 or local-host 0x16.
///
/// # Examples
///
/// ```
/// use dashboard_core::ble::termination::normal_reason;
/// assert!(normal_reason(Some(0x16)), "local host termination");
/// assert!(!normal_reason(None), "unknown is not normal");
/// ```
#[must_use = "Check the termination reason independently of local failures."]
#[inline]
pub const fn normal_reason(reason: Option<u8>) -> bool { matches!(reason, Some(0x13 | 0x16)) }

/// Returns a diagnostic label for raw HCI `reason`; unmapped values retain the generic
/// unrecognized label and must not be inferred to mean success.
///
/// # Examples
///
/// ```
/// use dashboard_core::ble::termination::reason_label;
/// assert_eq!(
///     reason_label(0x22),
///     "LL response timeout",
///     "link-layer timeout"
/// );
/// ```
#[must_use = "Use the label with the original controller code."]
#[inline]
pub const fn reason_label(reason: u8) -> &'static str {
    match reason {
        0x08 => "Connection timeout",
        0x13 => "Remote user termination",
        0x14 => "Remote low resources",
        0x15 => "Remote power off",
        0x16 => "Local host termination",
        0x22 => "LL response timeout",
        0x3D => "MIC failure",
        _ => "Other / unrecognized reason",
    }
}
