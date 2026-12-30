//! Collect software observations from one strictly decoded RTT capture, preserving usable partial reports.
use core::array::from_fn;
use std::ffi::OsString;
use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, ErrorKind, Write as _};
use std::path::Path;

use serde::Serialize;
use tempfile::NamedTempFile;

use self::groups::{Collector, Diagnostic, Frame};
use crate::{event, output};

mod groups;
mod histogram;
#[cfg(test)]
mod tests;

/// Supported positional input and mandatory named JSON output.
const USAGE: &str = "usage: dashboard-tools telemetry CAPTURE --output JSON";
/// Scope statement retained in exported JSON for existing consumers.
const SCOPE: &str = "Software observations only. Split captures at reboot; no physical FPS or ECU qualification.";

/// Only accepted groups enter the two result arrays. Errors retain input order.
#[derive(Serialize)]
struct Report {
    /// Validated frame windows in capture order.
    frames: Vec<Frame>,
    /// Validated diagnostic snapshots in capture order.
    diagnostics: Vec<Diagnostic>,
    /// Rejected rows or groups and their one-based locations.
    errors: Vec<Rejection>,
    /// Header sequence gaps, including observed but unaccepted groups.
    missing_or_incomplete: Counts,
    /// Required limitation on interpreting the observations.
    scope: &'static str,
}

/// Independent counts for the two interleaved streams.
#[derive(Default, Serialize)]
struct Counts {
    /// Number of frame windows.
    frames: u64,
    /// Number of diagnostic snapshots.
    diagnostics: u64,
}

/// A reportable failure that does not prevent subsequent groups from being read.
#[derive(Serialize)]
struct Rejection {
    /// One-based line number or absent for end-of-capture findings.
    line: Option<usize>,
    /// Validation rule without private row content.
    reason: String,
}

/// Return the accepted groups, errors and gap counts in UTF-8 `reader`, accepting CR, LF and CRLF.
///
/// Real producer output must decode and round-trip through the report encoder. See
/// [`actual_rust_producer_and_encoder_roundtrip`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/telemetry/tests.rs).
///
/// # Errors
/// Reject invalid UTF-8, I/O failures or line number overflow without publishing the partial read.
fn parse<Source>(reader: Source) -> Result<Report, String>
where
    Source: BufRead,
{
    let mut collector = Collector::default();
    let mut number = 0_usize;
    for physical in reader.lines() {
        let text = physical.map_err(|error| format!("read UTF-8 capture after line {number}: {error}"))?;
        for line in text.split('\r') {
            number = number.checked_add(1).ok_or("telemetry line count overflow")?;
            collector.line(number, line);
        }
    }
    collector.finish()
}

/// Return the native input and output paths selected by `args` without resolving relative components.
///
/// A report cannot overwrite its capture, and invalid UTF-8 leaves the previous report intact. See
/// [`command_roundtrip_and_publication_guards`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/telemetry/tests.rs).
///
/// # Errors
/// Reject absent, empty, repeated or unknown arguments before opening either file.
fn paths(args: &[OsString]) -> Result<(&Path, &Path), String> {
    let mut words = args.iter();
    let (capture, destination) = match from_fn(|_| words.next()) {
        [Some(input), Some(flag), Some(target), None] if flag == "--output" => (Path::new(input), Path::new(target)),
        [Some(flag), Some(target), Some(input), None] if flag == "--output" => (Path::new(input), Path::new(target)),
        [Some(left), Some(right), None, None] => {
            if let Some(target) = right.to_str().and_then(|word| word.strip_prefix("--output=")) {
                (Path::new(left), Path::new(target))
            } else if let Some(target) = left.to_str().and_then(|word| word.strip_prefix("--output=")) {
                (Path::new(right), Path::new(target))
            } else {
                return Err(USAGE.into());
            }
        }
        _ => return Err(USAGE.into()),
    };
    if capture.as_os_str().is_empty()
        || destination.as_os_str().is_empty()
        || capture.as_os_str().as_encoded_bytes().starts_with(b"-")
        || destination == Path::new("--output")
    {
        return Err(USAGE.into());
    }
    Ok((capture, destination))
}

/// Open the regular `capture` only after ensuring that `destination` cannot overwrite the same path.
/// Return its open input handle.
///
/// A report cannot overwrite its capture, and invalid UTF-8 leaves the previous report intact. See
/// [`command_roundtrip_and_publication_guards`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/telemetry/tests.rs).
///
/// # Errors
/// Refuse unreadable input, nonregular files, linked or read-only output, and aliased paths.
/// The caller controls the directories and must keep them stable throughout publication.
fn open(
    capture: &Path,
    destination: &Path,
) -> Result<File, String> {
    let input = capture
        .canonicalize()
        .map_err(|error| format!("resolve capture: {error}"))?;
    if !input
        .metadata()
        .map_err(|error| format!("inspect capture: {error}"))?
        .is_file()
    {
        return Err("capture must be a regular file".into());
    }
    match destination.symlink_metadata() {
        Ok(meta) => {
            if !meta.is_file() || meta.permissions().readonly() {
                return Err("telemetry output must be a writable regular file".into());
            }
            if destination
                .canonicalize()
                .map_err(|error| format!("resolve output: {error}"))?
                == input
            {
                return Err("output must not overwrite capture".into());
            }
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(format!("inspect telemetry output: {error}")),
    }
    let file = File::open(input).map_err(|error| format!("open capture: {error}"))?;
    if !file
        .metadata()
        .map_err(|error| format!("inspect opened capture: {error}"))?
        .is_file()
    {
        return Err("opened capture must be a regular file".into());
    }
    Ok(file)
}

/// Publish `report` at `destination` only after a complete pretty-printed JSON document has been synced.
///
/// A report cannot overwrite its capture, and invalid UTF-8 leaves the previous report intact. See
/// [`command_roundtrip_and_publication_guards`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/telemetry/tests.rs).
///
/// # Errors
/// Return output creation, serialization, write, sync or replacement errors. The previous report
/// is retained until the final rename. Directory metadata is not synced.
fn publish(
    destination: &Path,
    report: &Report,
) -> Result<(), String> {
    let parent = destination
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut temporary = NamedTempFile::new_in(parent).map_err(|error| format!("stage telemetry: {error}"))?;
    {
        let mut writer = BufWriter::new(temporary.as_file_mut());
        serde_json::to_writer_pretty(&mut writer, report).map_err(|error| format!("encode telemetry: {error}"))?;
        writer
            .write_all(b"\n")
            .and_then(|()| writer.flush())
            .map_err(|error| format!("flush telemetry: {error}"))?;
    }
    temporary
        .as_file()
        .sync_all()
        .map_err(|error| format!("sync telemetry: {error}"))?;
    drop(
        temporary
            .persist(destination)
            .map_err(|error| format!("publish telemetry: {}", error.error))?,
    );
    Ok(())
}

/// Collect a single capture according to `args` and return success only for a report without errors.
///
/// A report cannot overwrite its capture, and invalid UTF-8 leaves the previous report intact. See
/// [`command_roundtrip_and_publication_guards`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/telemetry/tests.rs).
///
/// # Errors
/// Report argument, file and logging failures. Invalid groups still produce JSON with the accepted
/// groups and all rejections. A nonzero exit after publication preserves this diagnostic output.
pub(crate) fn run(args: &[OsString]) -> Result<(), String> {
    if args.iter().eq(["--help"]) || args.iter().eq(["-h"]) {
        return output(USAGE.as_bytes());
    }
    let (capture, destination) = paths(args)?;
    let file = open(capture, destination)?;
    event("telemetry", "read", format_args!("encoding=UTF-8 versions=1,2"))?;
    let report = parse(BufReader::new(file))?;
    let counts = &report.missing_or_incomplete;
    event(
        "telemetry",
        "validate",
        format_args!(
            "frames={} diagnostics={} errors={} missing_frames={} missing_diagnostics={}",
            report.frames.len(),
            report.diagnostics.len(),
            report.errors.len(),
            counts.frames,
            counts.diagnostics
        ),
    )?;
    publish(destination, &report)?;
    if let Some(first) = report.errors.first() {
        let line = first.line.map_or_else(|| "EOF".to_owned(), |number| number.to_string());
        return Err(format!(
            "published JSON with {} errors, first at {line}: {}",
            report.errors.len(),
            first.reason
        ));
    }
    event(
        "telemetry",
        "complete",
        format_args!("published validated software telemetry"),
    )
}
