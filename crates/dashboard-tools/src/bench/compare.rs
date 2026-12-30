//! Strict policy-2 comparisons on a single operator-identified runner.
use core::fmt::Write as _;
use std::ffi::OsString;
use std::path::Path;

use super::{BUILD, Capture, Estimate, Identity, LEGACY, NATIVE, OPTIONAL, PRODUCER, USAGE, event, output, records};

/// Return true when archive `name` belongs to the workload or the selected `native` or legacy producer.
///
/// Changing the supervisor or adding a workload helper invalidates an otherwise matched pair. See
/// [`workload_and_supervisor_are_part_of_identity`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/bench/tests.rs).
fn bound(
    name: &str,
    native: bool,
) -> bool {
    name.starts_with("host/benches/")
        || BUILD.contains(&name)
        || LEGACY.contains(&name)
        || OPTIONAL.contains(&name)
        || (native
            && (NATIVE.contains(&name)
                || name.starts_with("crates/dashboard-runner/")
                || name.starts_with("crates/dashboard-tools/src/bench/")))
}

/// Return the Cargo options from `identity` up to the Criterion separator.
///
/// Changing the supervisor or adding a workload helper invalidates an otherwise matched pair. See
/// [`workload_and_supervisor_are_part_of_identity`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/bench/tests.rs).
///
/// # Errors
/// Reject missing producer sources, unknown capture policies, blank operators or commands without a separator.
fn cargo_options(identity: &Identity) -> Result<&[String], String> {
    if identity.capture_policy != 2 || identity.runner_id.trim().is_empty() {
        return Err("comparison requires policy 2 and a controlled runner identity".into());
    }
    let required = match identity.capture_tool.as_deref() {
        None => LEGACY.as_slice(),
        Some(PRODUCER) if identity.rustc_path.as_ref().is_some_and(|path| !path.is_empty()) => NATIVE.as_slice(),
        Some(_) => return Err("unknown or incomplete benchmark producer identity".into()),
    };
    if required
        .iter()
        .chain(&BUILD)
        .any(|&name| !identity.sha256.contains_key(name))
    {
        return Err("capture runner or build sources are missing".into());
    }
    let end = identity
        .command
        .iter()
        .position(|word| word == "--")
        .ok_or("missing benchmark command separator")?;
    identity
        .command
        .get(..end)
        .ok_or_else(|| "invalid benchmark command".into())
}

/// Return the sorted set of changed controlled source names for `before` and `after`.
///
/// Changing the supervisor or adding a workload helper invalidates an otherwise matched pair. See
/// [`workload_and_supervisor_are_part_of_identity`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/bench/tests.rs).
///
/// # Errors
/// Reject mismatched host, operator, compiler, configuration, workload coverage and Cargo feature identity.
pub(super) fn changed<'capture>(
    before: &'capture Capture,
    after: &'capture Capture,
) -> Result<Vec<&'capture str>, String> {
    let old = &before.identity;
    let new = &after.identity;
    if cargo_options(old)? != cargo_options(new)? {
        return Err("Cargo build options differ".into());
    }
    for (field, matches) in [
        ("capture_tool", old.capture_tool == new.capture_tool),
        ("runner_id", old.runner_id == new.runner_id),
        ("host", old.host == new.host),
        ("processor", old.processor == new.processor),
        ("rustc", old.rustc == new.rustc),
        ("environment", old.environment == new.environment),
        ("cargo_config", old.cargo_config == new.cargo_config),
    ] {
        if !matches {
            return Err(format!("comparison identity mismatch: {field}"));
        }
    }
    if before.records.keys().ne(after.records.keys()) {
        return Err("measurement coverage differs".into());
    }
    let mut changes: Vec<_> = old
        .sha256
        .keys()
        .chain(new.sha256.keys())
        .map(String::as_str)
        .filter(|&name| bound(name, old.capture_tool.is_some()) && old.sha256.get(name) != new.sha256.get(name))
        .collect();
    changes.sort_unstable();
    changes.dedup();
    Ok(changes)
}

/// Return percent change and gate verdict for `old` versus `new` under percentage `budget`.
///
/// A confidence interval overlapping the budget still requires review when its median exceeds the limit. See
/// [`controlled_gate_decisions`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/bench/tests.rs).
///
/// # Errors
/// Reject nonpositive or nonfinite budgets, or a nonfinite ratio or confidence cutoff.
pub(super) fn decision(
    old: Estimate,
    new: Estimate,
    budget: f64,
) -> Result<(f64, &'static str), String> {
    let limit = records::positive(budget)?;
    let change = (new.point / old.point - 1.0_f64) * 100.0_f64;
    let cutoff = old.upper * (1.0_f64 + limit / 100.0_f64);
    if !change.is_finite() || !cutoff.is_finite() {
        return Err("comparison arithmetic overflow".into());
    }
    let verdict = if new.lower > cutoff {
        "regression"
    } else if change > limit {
        "review"
    } else {
        "pass"
    };
    Ok((change, verdict))
}

/// Return the Markdown table and whether all `before` and `after` intervals pass `budget` percent.
///
/// A confidence interval overlapping the budget still requires review when its median exceeds the limit. See
/// [`controlled_gate_decisions`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/bench/tests.rs).
///
/// # Errors
/// Reject changes to workload inputs, malformed comparison data or formatting errors.
pub(super) fn compare(
    before: &Capture,
    after: &Capture,
    budget: f64,
) -> Result<(String, bool), String> {
    if !changed(before, after)?.is_empty() {
        return Err("fixture or capture source changed; review workload semantics separately".into());
    }
    let mut text = "| Fixture | Before ns | After ns | Change | Result |\n|---|---:|---:|---:|---|".to_owned();
    let mut passed = true;
    for (name, &old) in &before.records {
        let new = *after.records.get(name).ok_or("missing benchmark record")?;
        let (change, verdict) = decision(old, new, budget)?;
        passed &= verdict == "pass";
        write!(
            text,
            "\n| {name} | {:.3} | {:.3} | {change:+.2}% | {verdict} |",
            old.point, new.point
        )
        .map_err(|error| error.to_string())?;
    }
    Ok((text, passed))
}

/// Compare two directories named in `args` with an explicit positive budget and return the gate result.
///
/// The strict command rejects the historical orientation exception. See
/// [`comparison_command_routes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/bench/tests.rs).
///
/// # Errors
/// Reject malformed arguments, incompatible captures or a review/regression under the requested gate.
pub(super) fn run(args: &[OsString]) -> Result<(), String> {
    let mut words = args.iter();
    let mut directories = Vec::new();
    let mut budget = None;
    let mut gate = false;
    while let Some(word) = words.next() {
        if word == "--gate" && !gate {
            gate = true;
        } else if !word.as_encoded_bytes().starts_with(b"-") {
            directories.push(Path::new(word));
        } else {
            let value = if word == "--budget-percent" {
                words.next().and_then(|next| next.to_str())
            } else {
                word.to_str().and_then(|text| text.strip_prefix("--budget-percent="))
            };
            if budget.is_some() {
                return Err(USAGE.into());
            }
            budget = Some(records::positive(
                value
                    .ok_or(USAGE)?
                    .parse()
                    .map_err(|error| format!("invalid budget: {error}"))?,
            )?);
        }
    }
    let [base, candidate]: [&Path; 2] = directories.try_into().map_err(|_paths| USAGE)?;
    let limit = budget.ok_or(USAGE)?;
    event(
        "bench",
        "verify",
        format_args!("policy=2 budget_percent={limit} gate={gate}"),
    )?;
    let before = records::load(base).map_err(|error| format!("baseline: {error}"))?;
    let after = records::load(candidate).map_err(|error| format!("candidate: {error}"))?;
    let (table, passed) = compare(&before, &after, limit)?;
    output(table.as_bytes())?;
    event(
        "bench",
        "compare",
        format_args!("fixtures={} passed={passed} gate={gate}", before.records.len()),
    )?;
    if gate && !passed {
        return Err("benchmark review or regression requires attention".into());
    }
    Ok(())
}
