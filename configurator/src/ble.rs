//! Browser address presentation only. Validation and stored bytes are shared.
//!
//! # Examples
//!
//! ```
//! use dashboard_configurator::ble::{format_address, parse_address};
//! let display = parse_address("c1:02:03:04:05:06").map(format_address);
//! assert_eq!(
//!     display.as_deref(),
//!     Some("C1:02:03:04:05:06"),
//!     "preserve displayed byte order"
//! );
//! ```
/// Returns six address bytes in displayed order from exact `XX:XX:XX:XX:XX:XX`
/// `text`, accepting either hex case.
///
/// Returns `None` for wrong length/separators,
/// non-ASCII digits or whitespace. This syntax check does not qualify a peer.
///
/// # Examples
///
/// ```
/// use dashboard_configurator::ble::parse_address;
///
/// assert_eq!(
///     parse_address("Af:00:01:02:03:04"),
///     Some([0xAF, 0, 1, 2, 3, 4]),
///     "mixed case"
/// );
/// assert_eq!(parse_address("+F:00:01:02:03:04"), None, "no signed pairs");
/// ```
#[inline]
#[must_use = "Inspect the address before editing peer settings."]
pub fn parse_address(text: &str) -> Option<[u8; 6]> {
    if text.len() != 17 {
        return None;
    }
    let mut pairs = text.split(':');
    let mut address = [0_u8; 6];
    for byte in &mut address {
        let pair = pairs.next()?;
        if pair.len() != 2 || !pair.bytes().all(|digit| digit.is_ascii_hexdigit()) {
            return None;
        }
        *byte = u8::from_str_radix(pair, 16).ok()?;
    }
    Some(address)
}
/// Returns uppercase colon-separated hexadecimal for `address` in its stored order.
///
/// # Examples
///
/// ```
/// use dashboard_configurator::ble::format_address;
/// assert_eq!(
///     format_address([0, 1, 2, 3, 0xA1, 0xFF]),
///     "00:01:02:03:A1:FF",
///     "two digits per byte"
/// );
/// ```
#[inline]
#[must_use = "Use the formatted address for display."]
pub fn format_address(address: [u8; 6]) -> String {
    format!(
        "{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
        address[0], address[1], address[2], address[3], address[4], address[5]
    )
}
