//! Offline negative controls against real linked ELFs. Mutations touch detached
//! host memory only. They are never emitted as files or passed to the target.

use std::ffi::OsString;
use std::path::Path;

use super::elf::{LOAD, Section, Symbol};
use super::lockout::{VECTOR_OFFSET, bodies};
use super::{Elf, check_flash_lockout, geometry};
use crate::event;

/// Expected action syntax. Every positive and optional negative must parse as an ELF.
const USAGE: &str = "usage: dashboard-tools image --test-flash-lockout ELF... [--rejected OLD_ELF...]";

/// Return the unique mutable symbol in `elf` previously resolved by `name`.
///
/// Changing a single byte at either end of a reviewed function must prevent admission. See
/// [`reviewed_lockout_tuples`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests/lockout.rs).
///
/// # Errors
/// Fail if the fixture no longer contains the requested symbol.
fn symbol_mut<'image>(
    elf: &'image mut Elf,
    name: &str,
) -> Result<&'image mut Symbol, String> {
    elf.symbols
        .iter_mut()
        .find(|symbol| symbol.name == name)
        .ok_or_else(|| "fixture symbol disappeared".into())
}

/// Borrow `size` loaded bytes from `elf` at virtual `address` in `section`.
/// Return the writable, file-backed region of the test copy.
///
/// Moving an intact SRAM helper or truncating its load backing must invalidate the fixture. See
/// [`reviewed_lockout_tuples`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests/lockout.rs).
///
/// # Errors
/// Reject arithmetic overflow, memory outside the section or incomplete file backing.
fn storage<'image>(
    elf: &'image mut Elf,
    section: &Section,
    address: u32,
    size: u32,
) -> Result<&'image mut [u8], String> {
    let delta = address.checked_sub(section.address).ok_or("fixture precedes section")?;
    if delta.checked_add(size).is_none_or(|end| end > section.size) {
        return Err("fixture exceeds section".into());
    }
    let file = section.offset.checked_add(delta).ok_or("fixture file offset")?;
    let start = usize::try_from(file).map_err(|error| error.to_string())?;
    let length = usize::try_from(size).map_err(|error| error.to_string())?;
    elf.data
        .get_mut(start..)
        .and_then(|tail| tail.get_mut(..length))
        .ok_or_else(|| "fixture missing file backing".into())
}

/// Run `change` on a private copy of `elf` and require the modified `label` case to fail.
/// Return success only for a constructed and rejected mutation.
///
/// Changing a single byte at either end of a reviewed function must prevent admission. See
/// [`reviewed_lockout_tuples`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests/lockout.rs).
///
/// # Errors
/// Report fixture construction errors separately from an unexpected acceptance.
fn reject<Change>(
    elf: &Elf,
    label: &str,
    change: Change,
) -> Result<(), String>
where
    Change: FnOnce(&mut Elf) -> Result<(), String>,
{
    let mut bad = elf.clone();
    change(&mut bad).map_err(|error| format!("construct {label} control: {error}"))?;
    if check_flash_lockout(&bad).is_ok() {
        return Err(format!("lockout accepted modified {label}"));
    }
    Ok(())
}

/// Flip one byte at `offset` in the protected `body` of a detached copy of `elf`.
/// Return success when the modified helper is rejected.
///
/// Changing a single byte at either end of a reviewed function must prevent admission. See
/// [`reviewed_lockout_tuples`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests/lockout.rs).
///
/// # Errors
/// Reject out-of-range controls or an accepted instruction change.
fn flip(
    elf: &Elf,
    body: &Symbol,
    offset: u32,
) -> Result<(), String> {
    let section = elf.section(".data")?;
    reject(elf, "instruction or literal", |bad| {
        let bytes = storage(bad, section, body.value & !1, body.size)?;
        let position = usize::try_from(offset).map_err(|error| error.to_string())?;
        *bytes.get_mut(position).ok_or("fixture byte outside helper")? ^= 1;
        Ok(())
    })
}

/// Check all four functions in `elf` for name, location, state, length and byte changes.
/// Return success when each individual mutation fails admission.
///
/// Changing a single byte at either end of a reviewed function must prevent admission. See
/// [`reviewed_lockout_tuples`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests/lockout.rs).
///
/// # Errors
/// Fail on an unusable fixture or any accepted change, including the last byte.
fn body_controls(elf: &Elf) -> Result<(), String> {
    let functions = bodies(elf)?;
    let [wrapper, fifo, jedec, write] = functions;
    for body in functions {
        let name = body.name.as_str();
        reject(elf, "missing helper", |bad| {
            bad.symbols.retain(|symbol| symbol.name != name);
            Ok(())
        })?;
        reject(elf, "ambiguous helper", |bad| {
            let mut duplicate = body.clone();
            if name != "SIO_IRQ_FIFO" {
                duplicate.name.insert_str(0, "extra_");
            }
            bad.symbols.push(duplicate);
            Ok(())
        })?;
        for address in [0x1000_0101, body.value & !1] {
            reject(elf, "helper address or Thumb bit", |bad| {
                symbol_mut(bad, name)?.value = address;
                Ok(())
            })?;
        }
        let larger = body.size.checked_add(2).ok_or("fixture size overflow")?;
        let excessive = elf
            .section(".data")?
            .size
            .checked_add(1)
            .ok_or("fixture extent overflow")?;
        for size in [larger, excessive] {
            reject(elf, "helper size", |bad| {
                symbol_mut(bad, name)?.size = size;
                Ok(())
            })?;
        }
        flip(elf, body, 0)?;
        flip(elf, body, body.size.checked_sub(1).ok_or("empty protected body")?)?;
    }
    flip(elf, wrapper, wrapper.size.checked_sub(2).ok_or("short wrapper")?)?;
    if fifo.size == 128 {
        for (body, offsets) in [
            (fifo, &[112, 116, 120, 124][..]),
            (jedec, &[352, 356, 360, 364, 368][..]),
            (write, &[272, 276, 280][..]),
        ] {
            for &offset in offsets {
                flip(elf, body, offset)?;
            }
        }
    }
    Ok(())
}

/// Move the complete pause helper to a different aligned address within the copied data of `elf`.
/// Return success when the original branch no longer reaches the helper and validation fails.
///
/// Moving an intact SRAM helper or truncating its load backing must invalidate the fixture. See
/// [`reviewed_lockout_tuples`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests/lockout.rs).
///
/// # Errors
/// Reject a fixture that cannot contain the change, or acceptance of the displaced target.
fn displaced(elf: &Elf) -> Result<(), String> {
    let [_, fifo, _, _] = bodies(elf)?;
    let section = elf.section(".data")?;
    let moved = section
        .address
        .checked_add(section.size)
        .and_then(|end| end.checked_sub(fifo.size))
        .ok_or("fixture moved FIFO")?
        & !1;
    reject(elf, "pause target", |bad| {
        storage(bad, section, moved, fifo.size)?.copy_from_slice(elf.function_bytes(&fifo.name)?);
        symbol_mut(bad, &fifo.name)?.value = moved | 1;
        Ok(())
    })
}

/// Corrupt the complete initialized LOAD mapping for `elf` without executing any bytes.
/// Return success only when the mapping mutations are rejected.
///
/// Moving an intact SRAM helper or truncating its load backing must invalidate the fixture. See
/// [`reviewed_lockout_tuples`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests/lockout.rs).
///
/// # Errors
/// Reject missing fixture metadata or an accepted copy, backing or capacity error.
fn copy_controls(elf: &Elf) -> Result<(), String> {
    let section = elf.section(".data")?;
    let index = elf
        .segments
        .iter()
        .position(|segment| {
            segment.kind == LOAD
                && section
                    .address
                    .checked_sub(segment.virtual_address)
                    .and_then(|delta| segment.offset.checked_add(delta))
                    == Some(section.offset)
        })
        .ok_or("fixture missing initialized LOAD")?;
    let original = *elf.segments.get(index).ok_or("fixture LOAD index")?;
    reject(elf, "missing LOAD", |bad| {
        bad.segments.clear();
        Ok(())
    })?;
    reject(elf, "ambiguous LOAD", |bad| {
        bad.segments.push(original);
        Ok(())
    })?;
    let mut short = original;
    short.file_size = section.size.checked_sub(1).ok_or("fixture empty section")?;
    let mut small = original;
    small.memory_size = original.file_size.checked_sub(1).ok_or("fixture empty LOAD")?;
    let mut moved = original;
    moved.physical = original.physical.checked_add(4).ok_or("fixture LOAD overflow")?;
    for changed in [short, small, moved] {
        reject(elf, "LOAD extent or source", |bad| {
            *bad.segments.get_mut(index).ok_or("fixture LOAD index")? = changed;
            Ok(())
        })?;
    }
    // Leave all four bodies intact while removing backing for the remainder of .data.
    let mut end = section.address;
    for body in bodies(elf)? {
        end = end.max(
            (body.value & !1)
                .checked_add(body.size)
                .ok_or("fixture body overflow")?,
        );
    }
    let limit = end
        .checked_sub(section.address)
        .and_then(|size| section.offset.checked_add(size))
        .ok_or("fixture file limit")?;
    reject(elf, "truncated LOAD backing", |bad| {
        bad.data
            .truncate(usize::try_from(limit).map_err(|error| error.to_string())?);
        Ok(())
    })
}

/// Exercise section, settings, copy, vector and stack metadata controls on `elf`.
/// Return success after verifying rejection of each malformed fixture.
///
/// Moving an intact SRAM helper or truncating its load backing must invalidate the fixture. See
/// [`reviewed_lockout_tuples`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests/lockout.rs).
///
/// # Errors
/// Fail on fixture errors, missed mutations or an unrelated stack rejection.
fn layout_controls(elf: &Elf) -> Result<(), String> {
    for name in ["__sdata", "__edata", "__sidata", "__settings_start", "__settings_end"] {
        reject(elf, name, |bad| {
            let symbol = symbol_mut(bad, name)?;
            symbol.value = symbol.value.checked_add(4).ok_or("fixture symbol overflow")?;
            Ok(())
        })?;
    }
    let vector = elf.section(".vector_table")?;
    reject(elf, "IRQ25 vector", |bad| {
        let address = vector
            .address
            .checked_add(u32::try_from(VECTOR_OFFSET).map_err(|error| error.to_string())?)
            .ok_or("fixture vector overflow")?;
        storage(bad, vector, address, 4)?.copy_from_slice(&0x1000_0101_u32.to_le_bytes());
        Ok(())
    })?;
    let [_, _, jedec, _] = bodies(elf)?;
    reject(elf, "helper section", |bad| {
        symbol_mut(bad, &jedec.name)?.index = vector.index;
        Ok(())
    })?;
    let section = elf.section(".data")?;
    for (kind, flags) in [(8, section.flags), (section.kind, 3)] {
        reject(elf, "section type or permissions", |bad| {
            let target = bad.sections.get_mut(section.index).ok_or("fixture section index")?;
            target.kind = kind;
            target.flags = flags;
            Ok(())
        })?;
    }
    displaced(elf)?;
    copy_controls(elf)?;
    let mut bad = elf.clone();
    symbol_mut(&mut bad, "_stack_start")?.value = 0;
    match geometry(&bad) {
        Err(error) if error == "unexpected core 0 stack top" => Ok(()),
        Err(error) => Err(format!("unrelated stack rejection: {error}")),
        Ok(_usage) => Err("accepted incorrect core 0 stack top".into()),
    }
}

/// Read the four complete instruction bodies in `elf` and the wrapper branch displacement.
/// Return borrowed bytes in tuple order and the unsigned displacement in bytes.
///
/// Both donor directions must reject mixed wrapper and FIFO pairs without changing either source ELF. See
/// [`reviewed_lockout_tuples`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests/lockout.rs).
///
/// # Errors
/// Reject missing bodies, invalid section extents and reversed branch targets.
fn instructions(elf: &Elf) -> Result<([&[u8]; 4], u32), String> {
    let [wrapper, fifo, jedec, write] = bodies(elf)?;
    let delta = fifo
        .value
        .checked_sub(wrapper.value)
        .ok_or("fixture helper before wrapper")?;
    Ok((
        [
            elf.function_bytes(&wrapper.name)?,
            elf.function_bytes(&fifo.name)?,
            elf.function_bytes(&jedec.name)?,
            elf.function_bytes(&write.name)?,
        ],
        delta,
    ))
}

/// Repack `parts` consecutively into a detached `elf` starting at its existing wrapper.
/// The verified `delta` in bytes travels with that wrapper even if its length changes.
///
/// Both donor directions must reject mixed wrapper and FIFO pairs without changing either source ELF. See
/// [`reviewed_lockout_tuples`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests/lockout.rs).
///
/// Return success after copying the bodies and updating their symbol entries.
///
/// # Errors
/// Reject overlapping or oversized copies and any changed byte after repacking.
fn repack(
    elf: &Elf,
    parts: [&[u8]; 4],
    delta: u32,
) -> Result<Elf, String> {
    let section = elf.section(".data")?;
    let functions = bodies(elf)?;
    let [wrapper, _, _, _] = functions;
    let base = wrapper.value & !1;
    let mut address = base;
    let mut result = elf.clone();
    for (index, (body, bytes)) in functions.into_iter().zip(parts).enumerate() {
        if index == 1 {
            let target = base.checked_add(delta).ok_or("fixture target overflow")?;
            if target < address {
                return Err("mixed fixture overlaps wrapper".into());
            }
            address = target;
        }
        let size = u32::try_from(bytes.len()).map_err(|error| error.to_string())?;
        storage(&mut result, section, address, size)?.copy_from_slice(bytes);
        let owner = symbol_mut(&mut result, &body.name)?;
        owner.value = address | 1;
        owner.size = size;
        address = address.checked_add(size).ok_or("fixture body overflow")?;
    }
    if instructions(&result)? != (parts, delta) {
        return Err("mixed fixture corrupted an instruction body".into());
    }
    Ok(result)
}

/// Replace one body at a time in `recipient` with that of a validated `donor`.
/// Return success when each unreviewed combination is rejected.
///
/// Both donor directions must reject mixed wrapper and FIFO pairs without changing either source ELF. See
/// [`reviewed_lockout_tuples`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests/lockout.rs).
///
/// # Errors
/// Fail on malformed fixtures, rejection of identical bytes or acceptance of a changed tuple.
fn mixed(
    recipient: &Elf,
    donor: &Elf,
) -> Result<(), String> {
    let (original, prior) = instructions(recipient)?;
    let (other, alternate) = instructions(donor)?;
    for (index, bytes) in other.into_iter().enumerate() {
        let mut parts = original;
        *parts.get_mut(index).ok_or("fixture body index")? = bytes;
        let delta = if index == 0 { alternate } else { prior };
        let candidate = repack(recipient, parts, delta)?;
        if parts == original {
            check_flash_lockout(&candidate)?;
            continue;
        }
        if check_flash_lockout(&candidate).is_ok() {
            return Err(format!("accepted mixed helper tuple at position {index}"));
        }
    }
    Ok(())
}

/// Run the lockout regression suite on positive ELF paths in `args` and optional
/// historical negatives following `--rejected`. Read at most two original ELFs at once.
///
/// Both donor directions must reject mixed wrapper and FIFO pairs without changing either source ELF. See
/// [`reviewed_lockout_tuples`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/image/tests/lockout.rs).
///
/// Return success after checking every image and both directions of each positive pair.
///
/// # Errors
/// Reject invalid options, inaccessible inputs, bad controls and missed mutations.
pub(crate) fn exercise(args: &[OsString]) -> Result<(), String> {
    let mut groups = args.split(|arg| arg == "--rejected");
    let positive = groups.next().filter(|paths| !paths.is_empty()).ok_or(USAGE)?;
    let negative = groups.next();
    if groups.next().is_some() || negative.is_some_and(<[OsString]>::is_empty) || args.iter().any(|arg| arg.is_empty())
    {
        return Err(USAGE.into());
    }
    for (index, path) in positive.iter().enumerate() {
        let elf = Elf::read(Path::new(path))?;
        check_flash_lockout(&elf)?;
        let (usage, headroom) = geometry(&elf)?;
        body_controls(&elf)?;
        layout_controls(&elf)?;
        let earlier = positive.get(..index).ok_or("fixture selection index")?;
        for source in earlier {
            let donor = Elf::read(Path::new(source))?;
            check_flash_lockout(&donor)?;
            mixed(&elf, &donor)?;
            mixed(&donor, &elf)?;
        }
        event(
            "image",
            "mutations",
            format_args!(
                "fixture_index={index} static_bytes={usage} headroom_bytes={headroom} body_and_layout_checks=passed \
                 donor_pairs={}",
                earlier.len()
            ),
        )?;
    }
    let rejected = negative.unwrap_or_default();
    for path in rejected {
        let elf = Elf::read(Path::new(path))?;
        if check_flash_lockout(&elf).is_ok() {
            return Err("accepted historical unsafe helper tuple".into());
        }
    }
    event(
        "image",
        "mutations",
        format_args!(
            "verified positive_images={} historical_negatives={}",
            positive.len(),
            rejected.len()
        ),
    )
}
