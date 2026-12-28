//! Read frozen hexadecimal captures without converting them through a newer encoder.
use core::str::from_utf8;

use super::checks::{Checked as _, check_eq};

/// Returns the original bytes decoded from whitespace-separated hex in legacy capture `text`.
///
/// # Errors
/// Rejects unmatched nibbles, invalid characters and non-UTF-8 byte pairs.
pub(crate) fn decode_fixture(text: &str) -> Result<Vec<u8>, String> {
    let digits: String = text.split_whitespace().collect();
    digits
        .as_bytes()
        .chunks(2)
        .map(|pair| {
            check_eq!(pair.len(), 2);
            u8::from_str_radix(from_utf8(pair).checked()?, 16).checked()
        })
        .collect()
}
