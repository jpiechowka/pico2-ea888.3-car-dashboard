//! Decode non-allocated LLVM frame metadata and charge all associated task bodies.
//! The measured sizes alone cannot establish call depth or hardware high-water marks.
use alloc::collections::{BTreeMap, BTreeSet};

use crate::image::Elf;

/// Return one canonical unsigned 32-bit LEB128 from `input`, consuming its bytes.
///
/// The largest 32-bit value is valid, but an overflowing or incomplete final group must fail. See
/// [`boundaries`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/frames.rs).
///
/// # Errors
/// Truncation, overflow, redundant zero groups and missing terminators fail without retry.
fn size(input: &mut &[u8]) -> Result<u32, String> {
    let mut value = 0_u32;
    for shift in [0_u32, 7, 14, 21, 28] {
        let (&byte, rest) = input.split_first().ok_or("truncated stack size")?;
        *input = rest;
        let part = byte & 127;
        if shift == 28 && part > 15 {
            return Err("stack size overflow".into());
        }
        value |= u32::from(part) << shift;
        if byte < 128 {
            if shift != 0 && part == 0 {
                return Err("noncanonical stack size".into());
            }
            return Ok(value);
        }
    }
    Err("unterminated stack size".into())
}

/// Return a unique-address table decoded from `input`.
///
/// Two names for one address share a charge only when their stack sizes agree. See
/// [`aliases`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/frames.rs).
///
/// # Errors
/// Reject empty, partial or contradictory metadata. Equal-size aliases share one charge.
fn decode(mut input: &[u8]) -> Result<BTreeMap<u32, u32>, String> {
    let mut frames = BTreeMap::new();
    if input.is_empty() {
        return Err("missing stack metadata".into());
    }
    while !input.is_empty() {
        let (&address, rest) = input.split_first_chunk().ok_or("truncated stack function address")?;
        input = rest;
        let key = u32::from_le_bytes(address) & !1;
        let bytes = size(&mut input)?;
        if frames.insert(key, bytes).is_some_and(|old| old != bytes) {
            return Err("conflicting stack sizes".into());
        }
    }
    Ok(frames)
}

/// Return the only `.stack_sizes` table in `elf`. Match physical file ranges, including RAM initializers.
///
/// Executor frames must come from nonloaded metadata and a unique named poll. See
/// [`actual_frame_table`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/probe/stack.rs).
///
/// # Errors
/// Reject absent, allocated, malformed, or loadable metadata before charging stack frames.
pub(crate) fn read(elf: &Elf) -> Result<BTreeMap<u32, u32>, String> {
    let section = elf.section(".stack_sizes")?;
    if section.kind != 1 || section.flags & 2 != 0 {
        return Err("expected non-allocated stack metadata".into());
    }
    let end = section
        .offset
        .checked_add(section.size)
        .ok_or("stack extent overflow")?;
    for segment in &elf.segments {
        if segment.kind == 1
            && segment.file_size > 0
            && segment.offset < end
            && segment
                .offset
                .checked_add(segment.file_size)
                .is_none_or(|stop| stop > section.offset)
        {
            return Err("stack metadata overlaps LOAD".into());
        }
    }
    decode(elf.section_bytes(".stack_sizes")?)
}

/// Return the sum of `sizes` for distinct function `addresses` in bytes. Use this for resident shims and children.
///
/// Two names for one address share a charge only when their stack sizes agree. See
/// [`aliases`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/frames.rs).
///
/// # Errors
/// Unknown addresses or a total above the 32-bit evidence format reject the image.
pub(crate) fn charge(
    sizes: &BTreeMap<u32, u32>,
    addresses: &BTreeSet<u32>,
) -> Result<u32, String> {
    addresses.iter().try_fold(0_u32, |total, address| {
        total
            .checked_add(
                *sizes
                    .get(address)
                    .ok_or_else(|| format!("missing frame at {address:#x}"))?,
            )
            .ok_or_else(|| "frame sum overflow".into())
    })
}

/// Return the total charge of all functions in `elf` associated with a unique Embassy task `token` using `sizes`.
/// Exclude write-in-place initialization from the task poll. Count outlined closures and shims.
///
/// Executor frames must come from nonloaded metadata and a unique named poll. See
/// [`actual_frame_table`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/probe/stack.rs).
///
/// # Errors
/// Fail on absent or ambiguous polls, incomplete frames or arithmetic overflow.
pub(crate) fn task(
    elf: &Elf,
    sizes: &BTreeMap<u32, u32>,
    token: &str,
) -> Result<u32, String> {
    let mut matches = BTreeSet::new();
    let mut poll = false;
    for symbol in elf.functions().filter(|symbol| symbol.name.contains(token)) {
        if symbol.name.contains("TaskStorage") && symbol.name.contains("4poll") {
            if poll {
                return Err(format!("ambiguous task poll {token}"));
            }
            poll = true;
        }
        if !symbol.name.contains("write_in_place") {
            let _new = matches.insert(symbol.value & !1);
        }
    }
    if !poll || matches.is_empty() {
        return Err(format!("missing task poll {token}"));
    }
    charge(sizes, &matches).map_err(|error| format!("{token}: {error}"))
}

#[cfg(test)]
mod tests {
    //! Metadata regression cases.
    use super::{charge, decode};
    use crate::checks::{Checked as _, check, check_eq};
    /// Both Thumb aliases share one charge. A conflicting alias or aggregate overflow fails.
    ///
    /// # Errors
    /// Return any mismatch against the hand-authored metadata records.
    #[test]
    fn aliases() -> Result<(), String> {
        let mut bytes = vec![0, 1, 0, 0, 128, 1, 1, 1, 0, 0, 128, 1];
        let mut table = decode(&bytes)?;
        check_eq!(table.len(), 1_usize);
        check_eq!(table.get(&256), Some(&128_u32));
        *bytes.last_mut().checked()? = 2;
        check!(decode(&bytes).is_err());
        check!(table.insert(512, u32::MAX).is_none());
        check!(charge(&table, &[256, 512].into()).is_err());
        check!(charge(&table, &[1024].into()).is_err());
        Ok(())
    }
    /// Reject truncated addresses, excessive LEB lengths, noncanonical and overflowing sizes.
    ///
    /// # Errors
    /// Return a fixture mismatch for any accepted malformed table or rejected endpoint.
    #[test]
    fn boundaries() -> Result<(), String> {
        for data in [
            &[][..],
            &[0],
            &[0, 0, 0],
            &[0, 0, 0, 0],
            &[0, 0, 0, 0, 128],
            &[0, 0, 0, 0, 128, 0],
            &[0, 0, 0, 0, 255, 255, 255, 255, 16],
            &[0, 0, 0, 0, 128, 128, 128, 128, 128, 0],
        ] {
            check!(decode(data).is_err());
        }
        check_eq!(decode(&[0, 0, 0, 0, 255, 255, 255, 255, 15])?.get(&0), Some(&u32::MAX));
        check_eq!(decode(&[0, 0, 0, 0, 0])?.get(&0), Some(&0_u32));
        Ok(())
    }
}
