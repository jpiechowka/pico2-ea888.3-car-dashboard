//! Synthetic capture and corruption regressions alongside the real host producer.
use core::time::Duration;
use std::fs;
use std::path::Path;
use std::process::Command;

use dashboard_runner::{Options, run_bounded};
use serde_json::Value;
use tempfile::tempdir;

use super::{Report, parse, run};
use crate::checks::{Checked as _, check, check_eq};

/// Return a synthetic histogram row with one constant value or no samples.
/// `kind`, `sequence` and `key` identify the stream, group and metric. `samples` is the accepted count.
fn metric(
    kind: u8,
    sequence: u64,
    key: u64,
    samples: u32,
) -> String {
    let bounds = if samples == 0 {
        "0,0,0,0,0,0,0,0"
    } else {
        "10,10,10,10,10,10,10,10"
    };
    format!("METRIC1,{kind},{sequence},{key},{samples},0,0,{bounds}")
}

/// Return a FRAME1 group with `sequence`, `start` in microseconds and `frames` complete one-pixel transfers.
/// Fixture windows last 30 seconds, saturating at the maximum timestamp.
fn frame(
    sequence: u64,
    start: u64,
    frames: u32,
) -> Vec<String> {
    let end = start.saturating_add(30_000_000);
    let bytes = u64::from(frames).saturating_mul(2);
    let mut group = vec![
        format!("FRAME1,{sequence},{start},{end},{frames},{bytes},0,0"),
        format!("INPUT1,{sequence},0,0,0,0,0,0,0"),
    ];
    for key in 0_u64..9 {
        let count = if sequence == 1 && matches!(key, 0 | 8) {
            frames.saturating_sub(1)
        } else {
            frames
        };
        group.push(metric(0, sequence, key, count));
    }
    group.push(format!("END1,0,{sequence}"));
    group
}

/// Return a snapshot at `at` milliseconds with the supplied `sequence` and one reply per PID.
fn diagnostic(
    sequence: u64,
    at: u64,
) -> Vec<String> {
    let published = at.saturating_add(1);
    let mut group = vec![format!("DIAG1,{sequence},2024,1,{at},{published}")];
    for pid in [0_u64, 32, 64, 5, 15, 66, 92] {
        group.push(format!("PID1,{sequence},{pid},1,1,1,0,0,0,0,0"));
        group.push(metric(1, sequence, pid, 1));
    }
    group.push(format!("END1,1,{sequence}"));
    group
}

/// Return the full result for `rows` as one LF-delimited capture.
///
/// # Errors
/// Return I/O or internal parser errors.
fn collect(rows: &[String]) -> Result<Report, String> { parse(rows.join("\n").as_bytes()) }

/// Return the JSON representation of a fully accepted capture from `rows`.
///
/// # Errors
/// Return unexpected rejections or JSON errors.
fn accepted(rows: &[String]) -> Result<Value, String> {
    let result = collect(rows)?;
    check!(result.errors.is_empty(), "expected clean report");
    serde_json::to_value(result).checked()
}

/// Check that `rows` admit no usable telemetry and produce at least one error.
///
/// # Errors
/// Return parser or comparison errors.
fn rejected(rows: &[String]) -> Result<(), String> {
    let result = collect(rows)?;
    check!(!result.errors.is_empty(), "missing rejection");
    check!(
        result.frames.is_empty() && result.diagnostics.is_empty(),
        "accepted invalid group"
    );
    Ok(())
}

/// Reject captures containing only unrelated trace output.
///
/// # Errors
/// Return the unexpected parse outcome.
#[test]
fn unrecognized_input() -> Result<(), String> {
    let result = parse(b"unrecognized or empty".as_slice())?;
    check!(result.frames.is_empty() && result.diagnostics.is_empty());
    check_eq!(result.errors.len(), 1_usize);
    Ok(())
}

/// Round-trip the actual Rust owner and its production encoder in the host workspace.
///
/// # Errors
/// Return a supervised build failure, bad JSON field, unexpected rejection or wrong producer observation.
#[test]
fn actual_rust_producer_and_encoder_roundtrip() -> Result<(), String> {
    let host = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../host");
    let result = run_bounded(
        Command::new("cargo")
            .current_dir(host)
            .env_remove("CARGO_TARGET_DIR")
            .args(["run", "--locked", "--quiet", "--example", "telemetry_fixture"]),
        Options {
            timeout: Duration::from_secs(300),
            ..Options::default()
        },
    )
    .checked()?;
    check!(result.status.success(), "producer invocation failed");
    let report = parse(result.stdout.as_slice())?;
    check!(report.errors.is_empty(), "producer rejected");
    check_eq!(report.frames.len(), 2_usize);
    check_eq!(report.diagnostics.len(), 1_usize);
    let json = serde_json::to_value(report).checked()?;
    for (pointer, value) in [
        ("/frames/0/frames", 1_u64),
        ("/frames/1/frames", 0),
        ("/frames/0/metrics/3/max", 10),
        ("/frames/0/record_version", 2),
        ("/diagnostics/0/metrics/0/max", 2),
        ("/diagnostics/0/pids/0/0", 1),
        ("/diagnostics/0/pids/0/1", 1),
        ("/diagnostics/0/pids/0/2", 1),
    ] {
        check_eq!(json.pointer(pointer).and_then(Value::as_u64), Some(value));
    }
    check_eq!(json.pointer("/frames/0/active_cycles"), Some(&Value::Null));
    Ok(())
}

/// FRAME2 permits `na` only for active cycles, with known FRAME1 zero kept distinct.
///
/// # Errors
/// Return an unexpected version, cycle, timing or acceptance result.
#[test]
fn unavailable_cycles_preserve_timing_and_version() -> Result<(), String> {
    let mut rows = frame(1, 0, 1);
    let legacy = accepted(&rows)?;
    check_eq!(legacy.pointer("/frames/0/active_cycles").checked()?, &0_u64);
    check_eq!(legacy.pointer("/frames/0/record_version").checked()?, &1_u64);
    let header = "FRAME2,1,0,30000000,1,2,na,0";
    header.clone_into(rows.first_mut().checked()?);
    let result = accepted(&rows)?;
    check_eq!(result.pointer("/frames/0/frames").checked()?, &1_u64);
    check_eq!(result.pointer("/frames/0/record_version").checked()?, &2_u64);
    check_eq!(result.pointer("/frames/0/metrics/3/max").checked()?, &10_u64);
    check_eq!(result.pointer("/frames/0/active_cycles"), Some(&Value::Null));
    for index in [1_usize, 2, 3, 4, 5, 7] {
        let mut fields: Vec<_> = header.split(',').collect();
        *fields.get_mut(index).checked()? = "na";
        *rows.first_mut().checked()? = fields.join(",");
        rejected(&rows)?;
    }
    *rows.first_mut().checked()? = header.replace("FRAME2", "FRAME1");
    rejected(&rows)?;
    let mut idle = frame(1, 0, 0);
    *idle.first_mut().checked()? = "FRAME2,1,0,30000000,0,0,na,0".into();
    rejected(&idle)
}

/// A lost or duplicated row invalidates its group. An end replay cannot revoke an already accepted result.
///
/// # Errors
/// Return unexpected group acceptance, loss accounting or replay behavior.
#[test]
fn every_missing_or_duplicated_row_and_replayed_group() -> Result<(), String> {
    for group in [frame(1, 0, 1), diagnostic(1, 1)] {
        for (index, row) in group.iter().enumerate() {
            let mut absent = group.clone();
            check_eq!(absent.remove(index), *row);
            rejected(&absent)?;
            let mut repeated = group.clone();
            repeated.insert(index, row.clone());
            if row.starts_with("END1") {
                let result = collect(&repeated)?;
                check_eq!(result.errors.len(), 1_usize);
                check_eq!(result.frames.len().saturating_add(result.diagnostics.len()), 1_usize);
            } else {
                rejected(&repeated)?;
            }
        }
    }
    let mut foreign = frame(1, 0, 1);
    *foreign.get_mut(2).checked()? = metric(0, 99, 0, 1);
    rejected(&foreign)?;
    let replayed = collect(&[frame(1, 0, 1), frame(1, 0, 1)].concat())?;
    check_eq!(replayed.frames.len(), 1_usize);
    check!(!replayed.errors.is_empty());
    let mut truncated = frame(1, 0, 1);
    check_eq!(truncated.pop().checked()?, "END1,0,1");
    truncated.extend(frame(3, 60_000_000, 1));
    check_eq!(collect(&truncated)?.missing_or_incomplete.frames, 2_u64);
    Ok(())
}

/// Interleave prefixed capture lines and verify independent frame and PID units and empty windows.
///
/// # Errors
/// Return unexpected rejection, shifted frame/diagnostic rows or loss of empty statistics.
#[test]
fn complete_interleaved_groups_and_empty_window() -> Result<(), String> {
    let mut lines = vec!["irrelevant log".into(), "xFRAME1,4".into(), "_DIAG1,3".into()];
    let mut frames = frame(1, 0, 1).into_iter();
    for row in diagnostic(1, 1) {
        if let Some(window) = frames.next() {
            lines.push(format!("0.000 INFO {window}"));
        }
        lines.push(row);
    }
    check!(frames.next().is_none());
    lines.extend(frame(2, 30_000_000, 0));
    let value = accepted(&lines)?;
    check_eq!(value.get("frames").and_then(Value::as_array).checked()?.len(), 2_usize);
    check_eq!(
        value.get("diagnostics").and_then(Value::as_array).checked()?.len(),
        1_usize
    );
    check_eq!(value.pointer("/frames/1/metrics/0/p99"), Some(&Value::Null));
    check_eq!(
        value.pointer("/frames/0/metrics/6/unit").and_then(Value::as_str),
        Some("us")
    );
    check_eq!(
        value.pointer("/diagnostics/0/metrics/0/unit").and_then(Value::as_str),
        Some("ms")
    );
    for ending in ["\r", "\r\n"] {
        let parsed = parse(lines.join(ending).as_bytes())?;
        check_eq!(serde_json::to_value(parsed).checked()?, value);
    }
    Ok(())
}

/// Broken identities poison both open groups while later independent data remains usable.
///
/// # Errors
/// Return missing corruption diagnostics, wrong line numbers or unexpected state transitions.
#[test]
fn ambiguous_corruption_and_eof_order() -> Result<(), String> {
    let mut windows = frame(1, 0, 1).into_iter();
    let mut snapshots = diagnostic(1, 1).into_iter();
    let mut rows = vec![snapshots.next().checked()?, windows.next().checked()?];
    let unfinished = collect(&rows)?;
    check_eq!(
        unfinished.errors.first().checked()?.reason,
        "incomplete diagnostics group 1 at EOF"
    );
    check_eq!(
        unfinished.errors.get(1).checked()?.reason,
        "incomplete frames group 1 at EOF"
    );
    check_eq!(unfinished.errors.last().checked()?.line, None);
    rows.push("END1,2,1".into());
    rows.extend(windows);
    rows.extend(snapshots);
    rows.extend(diagnostic(2, 2));
    let result = collect(&rows)?;
    check_eq!(result.errors.len(), 3_usize);
    check_eq!(result.errors.first().checked()?.line, Some(3_usize));
    check_eq!(result.errors.first().checked()?.reason, "unknown group kind");
    check_eq!(result.frames.len(), 0_usize);
    check_eq!(result.diagnostics.len(), 1_usize);
    check_eq!(result.missing_or_incomplete.diagnostics, 1_u64);
    Ok(())
}

/// The first completion can follow idle or lost windows. An established predecessor persists across gaps.
///
/// # Errors
/// Return unexpected interval counts, rejected captures or incorrect loss accounting.
#[test]
fn first_completion_after_idle_or_lost_windows() -> Result<(), String> {
    let mut second = frame(2, 30_000_000, 1);
    *second.get_mut(2).checked()? = metric(0, 2, 0, 0);
    *second.get_mut(10).checked()? = metric(0, 2, 8, 0);
    check!(collect(&second)?.errors.is_empty());
    check!(collect(&frame(2, 30_000_000, 1))?.errors.is_empty());
    let mut idle = frame(1, 0, 0);
    idle.extend_from_slice(&second);
    check!(collect(&idle)?.errors.is_empty());
    idle.extend(frame(3, 60_000_000, 1));
    check!(collect(&idle)?.errors.is_empty());
    let known = collect(&[frame(1, 0, 1), second].concat())?;
    check_eq!(known.frames.len(), 1_usize);
    check_eq!(
        known.errors.first().checked()?.reason,
        "missing or fabricated preceding frame interval"
    );
    let mut trailing = [frame(1, 0, 1), frame(2, 30_000_000, 1)].concat();
    check_eq!(trailing.pop().checked()?, "END1,0,2");
    check_eq!(collect(&trailing)?.missing_or_incomplete.frames, 1_u64);
    Ok(())
}

/// Verify calibrated growth and the frozen bins of an exhausted diagnostic histogram.
///
/// # Errors
/// Return an unexpected count, integrity result or cumulative snapshot rejection.
#[test]
fn cumulative_growth_and_saturated_histogram_freeze() -> Result<(), String> {
    let mut second = diagnostic(2, 2);
    *second.get_mut(1).checked()? = "PID1,2,0,2,2,2,0,0,0,0,0".into();
    *second.get_mut(2).checked()? = "METRIC1,1,2,0,2,0,0,10,20,10,10,20,20,20,20".into();
    check!(collect(&[diagnostic(1, 1), second].concat())?.errors.is_empty());
    let maximum = u32::MAX;
    let mut initial = diagnostic(1, 1);
    let mut exhausted = diagnostic(2, 2);
    for (sequence, rows, lost) in [(1_u64, &mut initial, 0_u32), (2, &mut exhausted, 1)] {
        *rows.get_mut(1).checked()? = format!("PID1,{sequence},0,{maximum},{maximum},{maximum},0,0,0,0,0");
        *rows.get_mut(2).checked()? = format!("METRIC1,1,{sequence},0,{maximum},0,{lost},10,10,10,10,10,10,10,10");
    }
    let mut valid = initial.clone();
    valid.extend_from_slice(&exhausted);
    check!(collect(&valid)?.errors.is_empty());
    *exhausted.get_mut(2).checked()? = format!("METRIC1,1,2,0,{maximum},0,1,20,20,20,20,20,20,20,20");
    initial.extend(exhausted);
    check_eq!(collect(&initial)?.diagnostics.len(), 1_usize);
    let mut early = diagnostic(1, 1);
    *early.get_mut(2).checked()? = "METRIC1,1,1,0,1,0,1,10,10,10,10,10,10,10,10".into();
    rejected(&early)
}

/// Reject invalid ECU IDs, impossible counters, contractions and replies without samples.
///
/// # Errors
/// Return an unexpected admission or error count.
#[test]
fn impossible_diagnostic_states() -> Result<(), String> {
    for (index, replacement) in [
        (0_usize, "DIAG1,1,0,0,1,2"),
        (0, "DIAG1,1,2024,1,9,2"),
        (1, "PID1,1,0,1,0,1,0,0,0,0,0"),
        (1, "PID1,1,0,1,2,1,0,0,0,0,0"),
        (1, "PID1,1,0,1,1,1,1,0,0,0,0"),
        (1, "PID1,1,0,1,1,1,0,0,0,0,1"),
        (1, "PID1,1,0,4294967296,1,1,0,0,0,0,0"),
        (1, "PID1,1,8,1,1,1,0,0,0,0,0"),
        (2, "METRIC1,1,1,0,1,0,0,0,10,0,0,10,10,10,10"),
        (2, "METRIC1,1,1,0,0,0,0,0,0,0,0,0,0,0,0"),
    ] {
        let mut rows = diagnostic(1, 1);
        replacement.clone_into(rows.get_mut(index).checked()?);
        rejected(&rows)?;
    }
    let mut changed = diagnostic(1, 1);
    changed.extend(
        diagnostic(2, 2)
            .into_iter()
            .map(|line| line.replace(",10,10,10,10,10,10,10,10", ",20,20,20,20,20,20,20,20")),
    );
    check_eq!(collect(&changed)?.diagnostics.len(), 1_usize);
    Ok(())
}

/// Check independently malformed records, invalid numbers and corruption of nearest-rank bounds.
///
/// # Errors
/// Return an unexpected admission or missing diagnostic.
#[test]
fn bad_numbers_clocks_counts_quantiles_and_unknown_rows() -> Result<(), String> {
    for (index, replacement) in [
        (0_usize, "FRAME1,1,0,29999999,1,2,0,0"),
        (1, "INPUT1,1,-1,0,0,0,0,0,0"),
        (0, "FRAME1,1,0,30000000,1,3,0,0"),
        (0, "FRAME1,1,0,30000000,1,153602,0,0"),
        (3, "METRIC1,0,1,1,2,0,0,10,10,11,10,10,10,10,10"),
        (3, "METRIC1,0,1,11,1,0,0,10,10,10,10,10,10,10,10"),
        (3, "METRIC1,0,1,1,1,0,0,32,32,32,32,32,32,32,32"),
        (3, "METRIC1,0,1,1,1,1,0,10,10,10,10,10,10,10,10"),
        (2, "METRIC1,0,1,0,0,0,0,0,0,0,0,0,0,0,1"),
    ] {
        let mut rows = frame(1, 0, 1);
        replacement.clone_into(rows.get_mut(index).checked()?);
        rejected(&rows)?;
    }
    for value in [
        "nan",
        "1.0",
        "18446744073709551616",
        "+1",
        "1e3",
        "000000000000000000001",
        &"9".repeat(5000),
    ] {
        let mut rows = frame(1, 0, 1);
        *rows.first_mut().checked()? = format!("FRAME1,{value},0,30000000,1,2,0,0");
        rejected(&rows)?;
    }
    Ok(())
}

/// Counters and clocks must not regress, even after skipped sequences.
///
/// # Errors
/// Return incorrect retained groups or sequence gaps.
#[test]
fn resets_regressions_and_gaps() -> Result<(), String> {
    let mut first = frame(1, 0, 1);
    *first.get_mut(1).checked()? = "INPUT1,1,3,0,0,0,0,0,0".into();
    first.extend(frame(2, 30_000_000, 1));
    let reset = collect(&first)?;
    check_eq!(reset.frames.len(), 1_usize);
    check_eq!(reset.errors.first().checked()?.reason, "input counters regressed");
    let regressed = collect(&[diagnostic(2, 10), diagnostic(3, 5)].concat())?;
    check_eq!(regressed.diagnostics.len(), 1_usize);
    check!(!regressed.errors.is_empty());
    let gaps = collect(&[frame(1, 0, 1), frame(3, 60_000_000, 1), diagnostic(4, 1)].concat())?;
    check!(gaps.errors.is_empty());
    check_eq!(gaps.missing_or_incomplete.frames, 1_u64);
    check_eq!(gaps.missing_or_incomplete.diagnostics, 3_u64);
    for start in [29_999_999_u64, 30_000_001] {
        let gap = collect(&[frame(1, 0, 1), frame(2, start, 1)].concat())?;
        check_eq!(gap.frames.len(), 1_usize);
        check_eq!(gap.errors.len(), 1_usize);
    }
    Ok(())
}

/// The collector publishes structured partial results on row errors, preserving captures and prior output
/// on fatal UTF-8, alias and argument errors.
///
/// # Errors
/// Return a fixture, filesystem, JSON or contract failure.
#[test]
fn command_roundtrip_and_publication_guards() -> Result<(), String> {
    let directory = tempdir().checked()?;
    let capture = directory.path().join("capture.txt");
    let report = directory.path().join("report.json");
    let args = [
        capture.as_os_str().to_owned(),
        "--output".into(),
        report.as_os_str().to_owned(),
    ];
    let original = frame(1, 0, 1).join("\n");
    fs::write(&capture, &original).checked()?;
    run(&args)?;
    let valid: Value = serde_json::from_slice(&fs::read(&report).checked()?).checked()?;
    check_eq!(valid, accepted(&frame(1, 0, 1))?);
    check!(
        run(&[
            capture.as_os_str().to_owned(),
            "--output".into(),
            capture.as_os_str().to_owned()
        ])
        .is_err()
    );
    check_eq!(fs::read_to_string(&capture).checked()?, original);
    let partial = format!("{original}\nDIAG1,2,2024,1,3,4\nMETRIC1,private-row");
    fs::write(&capture, &partial).checked()?;
    check!(run(&args).is_err());
    let evidence = fs::read_to_string(&report).checked()?;
    check!(!evidence.contains("private-row"));
    let result: Value = serde_json::from_str(&evidence).checked()?;
    check_eq!(result.pointer("/frames/0/frames").checked()?, &1_u64);
    check_eq!(result.pointer("/missing_or_incomplete/diagnostics").checked()?, &2_u64);
    check_eq!(result.pointer("/errors/0/line").checked()?, &14_u64);
    check_eq!(result.pointer("/errors/1/line"), Some(&Value::Null));
    fs::write(&capture, [0xFF_u8]).checked()?;
    check!(run(&args).is_err());
    check_eq!(fs::read_to_string(&report).checked()?, evidence);
    check!(run(&[]).is_err());
    check!(run(&["unknown".into(), "--output".into()]).is_err());
    Ok(())
}

/// Check full-width bins and exact completion-rate rounding, including values above binary64's integer precision.
///
/// # Errors
/// Return an unexpected overflow, rate or bin mismatch.
#[test]
fn largest_frame_bins_and_exact_rate_rounding() -> Result<(), String> {
    let mut group = frame(1, 0, 1);
    let low = 0xF800_0000_0000_0000_u64;
    let high = u64::MAX;
    *group.get_mut(3).checked()? = format!("METRIC1,0,1,1,1,0,0,{high},{high},{low},{high},{low},{high},{low},{high}");
    for (duration, bits) in [
        (30_000_000_u64, 0x3FA1_1111_1111_1111_u64),
        (0x0020_0000_0000_0001, 0x3DDE_847F_FFFF_FFFF),
        (18_014_398_509_482_239, 0x3DCE_847F_FFFF_FF86),
        (u64::MAX, 0x3D2E_8480_0000_0000),
    ] {
        *group.first_mut().checked()? = format!("FRAME2,1,0,{duration},1,2,na,0");
        let report = accepted(&group)?;
        check_eq!(report.pointer("/frames/0/metrics/1/p99/upper").checked()?, &high);
        let rate = report
            .pointer("/frames/0/accepted_completion_rate_hz")
            .and_then(Value::as_f64)
            .checked()?;
        check_eq!(rate.to_bits(), bits);
    }
    Ok(())
}

/// Verify compact overflow identity, persistence, independent saturation and rejections after exhaustion.
///
/// # Errors
/// Return incorrect quantiles, unexpected counter admission or loss of frozen observations.
#[test]
fn diagnostic_overflow_and_independent_saturation() -> Result<(), String> {
    let mut rows = diagnostic(1, 1);
    let high = u64::MAX;
    let valid = format!("METRIC1,1,1,0,1,1,0,8192,8192,8192,{high},8192,{high},8192,{high}");
    rows.get_mut(2).checked()?.clone_from(&valid);
    let report = accepted(&rows)?;
    check_eq!(
        report.pointer("/diagnostics/0/metrics/0/p50/lower").checked()?,
        &8192_u64
    );
    check_eq!(report.pointer("/diagnostics/0/metrics/0/p50/upper").checked()?, &high);
    for altered in [
        valid.replace(",1,1,0,8192", ",1,0,0,8192"),
        valid.replace("8192,", "8191,"),
    ] {
        *rows.get_mut(2).checked()? = altered;
        rejected(&rows)?;
    }
    let maximum = u32::MAX;
    *rows.get_mut(1).checked()? = format!("PID1,1,0,{maximum},{maximum},{maximum},7,0,0,0,0");
    *rows.get_mut(2).checked()? = format!("METRIC1,1,1,0,{maximum},0,6,10,10,10,10,10,10,10,10");
    rejected(&rows)?;
    *rows.get_mut(2).checked()? = format!("METRIC1,1,1,0,{maximum},0,8,10,10,10,10,10,10,10,10");
    check!(collect(&rows)?.errors.is_empty());
    Ok(())
}
