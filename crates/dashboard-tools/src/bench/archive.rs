//! Check archive members without extracting untrusted names, modes or embedded links.
use alloc::collections::BTreeMap;
use std::io::{Cursor, Read as _, Write as _};
use std::path::Path;

use dashboard_provenance::{ENTRY_LIMIT, FILE_LIMIT, TOTAL_LIMIT};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use super::{BENCH, read, relative, selected};
use crate::{files, sha};

/// Return SHA-256 identities for the exact bytes in `sources`.
///
/// The source archive survives repeated restores of the raw Criterion files. See
/// [`fresh_samples_and_repeat_restore`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/bench/tests.rs).
pub(crate) fn hashes(sources: &BTreeMap<String, Vec<u8>>) -> BTreeMap<String, String> {
    sources.iter().map(|(name, bytes)| (name.clone(), sha(bytes))).collect()
}

/// Write `sources` to a new ZIP under `directory`, then return the archive verification result against `expected`.
///
/// The source archive survives repeated restores of the raw Criterion files. See
/// [`fresh_samples_and_repeat_restore`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/bench/tests.rs).
///
/// # Errors
/// Return path, ZIP, I/O, extent or content mismatch errors. The source archive may remain after failure.
pub(super) fn save(
    directory: &Path,
    sources: &BTreeMap<String, Vec<u8>>,
    expected: &BTreeMap<String, String>,
) -> Result<(), String> {
    if !expected.contains_key(BENCH) {
        return Err("missing benchmark source".into());
    }
    save_checked(directory, sources, expected)
}

/// Return success after rereading the new ZIP in `directory` against `expected` identities for all `sources`.
///
/// The source archive survives repeated restores of the raw Criterion files. See
/// [`fresh_samples_and_repeat_restore`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/bench/tests.rs).
///
/// # Errors
/// Return serialization, write, size or content mismatch errors. Failed evidence is retained.
pub(crate) fn save_checked(
    directory: &Path,
    sources: &BTreeMap<String, Vec<u8>>,
    expected: &BTreeMap<String, String>,
) -> Result<(), String> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    for (name, bytes) in sources {
        relative(name)?;
        writer
            .start_file(name, options)
            .map_err(|error| format!("start archived source: {error}"))?;
        writer
            .write_all(bytes)
            .map_err(|error| format!("compress source: {error}"))?;
    }
    let archive = writer
        .finish()
        .map_err(|error| format!("finalize source archive: {error}"))?
        .into_inner();
    files::create(&directory.join("source.zip"), &archive)?;
    verify_members(directory, expected).map(drop)
}

/// Validate the ZIP under `directory` against `expected`, returning only the three orientation fixture sources if
/// present.
///
/// Matching local and central ZIP headers still fail if the computed CRC differs. See
/// [`malformed_archive_or_metadata`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/bench/tests.rs).
///
/// # Errors
/// Reject missing, duplicate, linked, encrypted, overlapping, malformed, oversized or altered entries.
/// Reading one extra byte forces the decoder to finish its CRC check even when the declared size is exact.
pub(super) fn verify(
    directory: &Path,
    expected: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, Vec<u8>>, String> {
    if !expected.contains_key(BENCH) || expected.len() > ENTRY_LIMIT {
        return Err("invalid benchmark source inventory".into());
    }
    verify_members(directory, expected)
}

/// Reopen the ZIP in `directory` and verify all `expected` members.
/// Return only orientation fixtures used by the controlled historical comparison.
///
/// Matching local and central ZIP headers still fail if the computed CRC differs. See
/// [`malformed_archive_or_metadata`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/bench/tests.rs).
///
/// # Errors
/// Return invalid inventory, archive, extent, CRC or digest failures.
fn verify_members(
    directory: &Path,
    expected: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, Vec<u8>>, String> {
    if expected.is_empty() || expected.len() > ENTRY_LIMIT {
        return Err("archive source count outside limit".into());
    }
    let bytes = read(directory, "source.zip")?;
    let mut archive = ZipArchive::new(Cursor::new(bytes)).map_err(|error| format!("open source ZIP: {error}"))?;
    if archive.len() != expected.len() || archive.has_duplicate_names() {
        return Err("missing or duplicate benchmark ZIP entries".into());
    }
    archive
        .validate_header_consistency()
        .map_err(|error| format!("invalid ZIP headers: {error}"))?;
    let mut retained = BTreeMap::new();
    let mut checked = BTreeMap::new();
    let mut total = 0_u64;
    for index in 0..archive.len() {
        let member = archive
            .by_index(index)
            .map_err(|error| format!("read ZIP member {index}: {error}"))?;
        let name = member
            .name()
            .map_err(|error| format!("invalid ZIP name {index}: {error}"))?
            .into_owned();
        relative(&name)?;
        let size = member.size();
        if !member.is_file() || member.encrypted() || size > FILE_LIMIT {
            return Err(format!("invalid benchmark ZIP member {index}"));
        }
        total = total
            .checked_add(size)
            .filter(|&value| value <= TOTAL_LIMIT)
            .ok_or("source archive exceeds byte limit")?;
        let mut data = Vec::new();
        let consumed = member
            .take(size.saturating_add(1))
            .read_to_end(&mut data)
            .map_err(|error| format!("decode ZIP member {index}: {error}"))?;
        if u64::try_from(consumed) != Ok(size) || checked.insert(name.clone(), sha(&data)).is_some() {
            return Err("duplicate name or inconsistent benchmark ZIP size".into());
        }
        if selected::FILES.contains(&name.as_str()) && retained.insert(name, data).is_some() {
            return Err("duplicate selected fixture".into());
        }
    }
    if checked != *expected {
        return Err("source provenance mismatch".into());
    }
    Ok(retained)
}
