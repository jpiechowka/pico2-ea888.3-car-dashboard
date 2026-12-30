//! Reproduce the archived October orientation review without adding exceptions to the normal timing gate.
use alloc::collections::BTreeMap;
use core::array::from_fn;
use std::ffi::OsString;
use std::path::Path;

use serde::Serialize;

use super::{Capture, USAGE, compare, event, records};

/// The only approved changed workloads in this historical comparison.
pub(super) const FILES: [&str; 3] = [
    "host/benches/config_perf.rs",
    "host/benches/rule_perf.rs",
    "host/benches/view_perf.rs",
];

/// One selected fixture with full original uncertainty.
#[derive(Serialize)]
struct Row<'capture> {
    /// Fixture directory identifier.
    workload: &'capture str,
    /// Baseline median in nanoseconds.
    before_ns: f64,
    /// Baseline lower and upper confidence limits in nanoseconds.
    before_ci95_ns: [f64; 2],
    /// Candidate median in nanoseconds.
    after_ns: f64,
    /// Candidate lower and upper confidence limits in nanoseconds.
    after_ci95_ns: [f64; 2],
    /// Median delta in percent.
    change_percent: f64,
    /// Whether the two inclusive median intervals overlap.
    median_ci_overlap: bool,
}

/// Non-gating historical review with the strict comparator's reason preserved.
#[derive(Serialize)]
struct HistoricalResult<'capture> {
    /// Original capture directory label.
    before: &'capture str,
    /// Migrated capture directory label.
    after: &'capture str,
    /// Strict comparison rejection.
    strict_comparator: &'static str,
    /// Historical explanation of the narrow exception.
    selected_fixture_review: &'static str,
    /// One review result per measurement.
    rows: Vec<Row<'capture>>,
}

/// Return LF-normalized historical UTF-8 bytes for `name` from `sources`.
///
/// An extra edit in the selected fixture invalidates the historical exception. See
/// [`selected_review_is_narrow`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/bench/tests.rs).
///
/// # Errors
/// Reject missing or undecodable archived fixture source.
fn text(
    sources: &BTreeMap<String, Vec<u8>>,
    name: &str,
) -> Result<String, String> {
    str::from_utf8(sources.get(name).ok_or("missing selected fixture source")?)
        .map(|code| code.replace("\r\n", "\n"))
        .map_err(|error| format!("fixture UTF-8: {error}"))
}

/// Return success when the selected changes between `before` and `after` match the dated review exactly.
///
/// An extra edit in the selected fixture invalidates the historical exception. See
/// [`selected_review_is_narrow`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/bench/tests.rs).
///
/// # Errors
/// Reject different fixture sets, runner, supervisor or build inputs, or an unapproved source change.
pub(super) fn admit(
    before: &Capture,
    after: &Capture,
) -> Result<(), String> {
    if compare::changed(before, after)? != FILES
        || before.identity.rustc_path.is_none()
        || before.identity.rustc_path != after.identity.rustc_path
        || before.identity.capture_tool.is_some()
    {
        return Err("selected comparison admission failed".into());
    }
    let [config, rules, view] = FILES;
    let candidate = text(&after.selected, view)?.replacen("    orientation(c);\n", "", 1);
    let body = candidate
        .split("\nfn orientation(c: &mut Criterion) {")
        .next()
        .ok_or("missing view body")?;
    if text(&before.selected, view)? != format!("{}\n", body.trim_end()) {
        return Err("selected view fixture body changed".into());
    }
    for name in [config, rules] {
        let mut code = text(&after.selected, name)?.replace("                orientation: None,\n", "");
        if name == config {
            code = code
                .replace(
                    "Last field is the orientation enum. Reseal an invalid variant so",
                    "Last field is the backlight_off bool. Reseal its invalid encoding so",
                )
                .replace("*late.last_mut().unwrap() = 0xFF;", "*late.last_mut().unwrap() = 2;");
        }
        if code != text(&before.selected, name)? {
            return Err(format!("selected source changed: {name}"));
        }
    }
    Ok(())
}

/// Return the final directory name of a historical result at `path`.
///
/// Historical output identifies both archive directories after their source differences pass review. See
/// [`comparison_command_routes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/bench/tests.rs).
///
/// # Errors
/// Reject unnamed or non-UTF8 paths to keep the archived JSON labels explicit.
fn label(path: &Path) -> Result<&str, String> {
    path.file_name()
        .and_then(|part| part.to_str())
        .ok_or_else(|| "missing capture name".into())
}

/// Send the review JSON for the two historical directories in `args` to `emit`, returning its status.
///
/// Historical output identifies both archive directories after their source differences pass review. See
/// [`comparison_command_routes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/bench/tests.rs).
///
/// # Errors
/// Return argument, capture validation, admission, arithmetic, JSON or output failures.
pub(super) fn run<Emit>(
    args: &[OsString],
    emit: Emit,
) -> Result<(), String>
where
    Emit: FnOnce(&[u8]) -> Result<(), String>,
{
    let mut words = args.iter();
    let [Some(base), Some(candidate), None] = from_fn(|_| words.next()) else {
        return Err(USAGE.into());
    };
    let before = records::load(Path::new(base))?;
    let after = records::load(Path::new(candidate))?;
    admit(&before, &after)?;
    let mut rows = Vec::new();
    for (name, old) in &before.records {
        let new = after.records.get(name).ok_or("missing selected candidate")?;
        let change_percent = (new.point / old.point - 1.0_f64) * 100.0_f64;
        if !change_percent.is_finite() {
            return Err("selected comparison arithmetic overflow".into());
        }
        rows.push(Row {
            workload: name,
            before_ns: old.point,
            before_ci95_ns: [old.lower, old.upper],
            after_ns: new.point,
            after_ci95_ns: [new.lower, new.upper],
            change_percent,
            median_ci_overlap: new.lower <= old.upper && old.lower <= new.upper,
        });
    }
    let review = HistoricalResult {
        before: label(Path::new(base))?,
        after: label(Path::new(candidate))?,
        strict_comparator: "fixture or capture source changed; review workload semantics separately",
        selected_fixture_review: "View benchmark body identical after removing unrelated new orientation group; other \
                                  fixture changes confined to unselected config/rule migrations",
        rows,
    };
    event(
        "bench",
        "historical",
        format_args!("orientation_review fixtures={} gate=false", review.rows.len()),
    )?;
    emit(&serde_json::to_vec_pretty(&review).map_err(|error| error.to_string())?)
}
