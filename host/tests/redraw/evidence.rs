//! Preserve floor-scaled RGB channel values in optional evidence images.
use super::checks::Checked as _;

/// Return red, green and blue bytes for a big-endian RGB565 word `value`.
///
/// # Errors
/// Returns an error if channel normalization is not representable.
pub(crate) fn rgb888(value: u16) -> Result<[u8; 3], String> {
    let scale = |component: u16, maximum: u16| {
        u8::try_from(component.checked_mul(255).checked()?.checked_div(maximum).checked()?).checked()
    };
    Ok([
        scale(value >> 11_u8, 31)?,
        scale((value >> 5_u8) & 63, 63)?,
        scale(value & 31, 31)?,
    ])
}
