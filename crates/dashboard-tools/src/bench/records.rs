//! Decode Criterion samples and independently reproduce the median time per iteration.
use alloc::collections::BTreeMap;
use std::fs;
use std::path::Path;

use dashboard_provenance::ENTRY_LIMIT;
use serde::Deserialize;

use super::{Capture, Estimate, Identity, Index, RAW, archive, read, relative};
use crate::{evidence, files};

/// Metadata columns consumed by the timing gate. Other evidence remains in the original file.
#[derive(Deserialize)]
struct Metadata {
    /// Runner and workload identity.
    #[serde(flatten)]
    identity: Identity,
    /// Median and count for every admitted fixture.
    #[serde(flatten)]
    index: Index,
}

/// Matched arrays of raw Criterion observations.
#[derive(Deserialize)]
struct Samples {
    /// Positive iteration count for each observation.
    iters: Vec<f64>,
    /// Positive elapsed nanoseconds for each observation.
    times: Vec<f64>,
}

/// Point estimate and uncertainty from the Criterion estimates file.
#[derive(Deserialize)]
struct Estimates {
    /// Median in nanoseconds per iteration.
    median: Median,
}

/// Criterion median with its bootstrap interval.
#[derive(Deserialize)]
struct Median {
    /// Median duration in nanoseconds per iteration.
    point_estimate: f64,
    /// Required 95 percent interval.
    confidence_interval: Interval,
}

/// Bootstrap confidence bounds in the owning estimate's units.
#[derive(Deserialize)]
struct Interval {
    /// Confidence fraction, exactly 0.95.
    confidence_level: f64,
    /// Positive inclusive lower limit.
    lower_bound: f64,
    /// Positive inclusive upper limit.
    upper_bound: f64,
}

/// Return the finite positive `value` from a measurement, ratio or explicit budget.
///
/// Reconstructed sample medians, declared counts and metadata must agree even after an individual file changes.
/// See
/// [`raw_integrity_and_counts`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/bench/tests.rs).
///
/// # Errors
/// Reject zero, negative and nonfinite numbers.
pub(super) fn positive(value: f64) -> Result<f64, String> {
    if value.is_finite() && value > 0.0 {
        Ok(value)
    } else {
        Err("expected finite positive measurement".into())
    }
}

/// Return the median nanoseconds per iteration and count derived independently from `samples`.
///
/// Reconstructed sample medians, declared counts and metadata must agree even after an individual file changes.
/// See
/// [`raw_integrity_and_counts`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/bench/tests.rs).
///
/// # Errors
/// Reject mismatched lengths, fewer than 30 observations and invalid, zero or overflowing numeric inputs.
fn derive(samples: Samples) -> Result<(f64, usize), String> {
    let count = samples.iters.len();
    if count < 30 || count != samples.times.len() {
        return Err("incomplete raw samples".into());
    }
    let mut times = Vec::with_capacity(count);
    for (elapsed, iterations) in samples.times.into_iter().zip(samples.iters) {
        times.push(positive(positive(elapsed)? / positive(iterations)?)?);
    }
    times.sort_unstable_by(f64::total_cmp);
    let middle = count.checked_div(2).ok_or("invalid sample count")?;
    let right = *times.get(middle).ok_or("missing middle observation")?;
    let median = if count.is_multiple_of(2) {
        let left = *times.get(middle.saturating_sub(1)).ok_or("missing lower observation")?;
        left.midpoint(right)
    } else {
        right
    };
    Ok((positive(median)?, count))
}

/// Return the verified median interval and raw count from the four `files` in Criterion order.
///
/// Reconstructed sample medians, declared counts and metadata must agree even after an individual file changes.
/// See
/// [`raw_integrity_and_counts`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/bench/tests.rs).
///
/// # Errors
/// Reject invalid JSON, malformed samples, disagreement with the raw median or bad confidence bounds.
fn validate(files: &[Vec<u8>; 4]) -> Result<(Estimate, usize), String> {
    let [benchmark, encoded, sample, tukey] = files.each_ref();
    for raw in [benchmark, tukey] {
        evidence::parse(raw, "raw measurement").map(drop)?;
    }
    let observations = evidence::parse(sample, "raw samples")?;
    if !observations.is_object() {
        return Err("expected sample object".into());
    }
    let samples = serde_json::from_value(observations).map_err(|_shape| "invalid samples")?;
    let (observed, count) = derive(samples)?;
    let document = evidence::parse(encoded, "raw estimates")?;
    if !document
        .get("median")
        .and_then(|item| item.get("confidence_interval"))
        .is_some_and(serde_json::Value::is_object)
    {
        return Err("invalid median estimate".into());
    }
    let estimates: Estimates = serde_json::from_value(document).map_err(|_shape| "invalid estimates")?;
    let point = positive(estimates.median.point_estimate)?;
    if (point - observed).abs() > 1e-12_f64 * point.max(observed) {
        return Err("median disagrees with raw samples".into());
    }
    let interval = estimates.median.confidence_interval;
    let lower = positive(interval.lower_bound)?;
    let upper = positive(interval.upper_bound)?;
    if !(lower..=upper).contains(&point) || interval.confidence_level.to_bits() != 0.95_f64.to_bits() {
        return Err("invalid median or confidence interval".into());
    }
    Ok((Estimate { point, lower, upper }, count))
}

/// Read the four required files from `name` below `root`, returning the verified estimate and count.
/// If `publish` is set, create the new raw measurement directory and copy only these verified bytes.
///
/// Reconstructed sample medians, declared counts and metadata must agree even after an individual file changes.
/// See
/// [`raw_integrity_and_counts`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/bench/tests.rs).
///
/// # Errors
/// Return path, JSON, sample or I/O errors. Partial destinations are retained for diagnosis.
pub(super) fn measurement(
    root: &Path,
    name: &str,
    publish: Option<&Path>,
) -> Result<(Estimate, usize), String> {
    relative(name)?;
    let [benchmark, estimates, sample, tukey] = RAW.map(|file| read(root, &format!("{name}/{file}")));
    let raw = [benchmark?, estimates?, sample?, tukey?];
    let observation = validate(&raw)?;
    if let Some(directory) = publish {
        if directory
            .try_exists()
            .map_err(|error| format!("measurement directory: {error}"))?
        {
            return Err("refusing to reuse a measurement directory".into());
        }
        fs::create_dir_all(directory).map_err(|error| format!("create measurement directory: {error}"))?;
        for (file, bytes) in RAW.into_iter().zip(raw) {
            files::create(&directory.join(file), &bytes)?;
        }
    }
    Ok(observation)
}

/// Validate the entire source archive, metadata and raw index in `directory`, returning a verified capture.
///
/// Reconstructed sample medians, declared counts and metadata must agree even after an individual file changes.
/// See
/// [`raw_integrity_and_counts`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/bench/tests.rs).
///
/// # Errors
/// Reject missing or inconsistent metadata, archive or measurement files, counts or median estimates.
pub(super) fn load(directory: &Path) -> Result<Capture, String> {
    let document = evidence::parse(&read(directory, "metadata.json")?, "benchmark metadata")?;
    let metadata: Metadata = serde_json::from_value(document).map_err(|_shape| "invalid benchmark metadata")?;
    let selected = archive::verify(directory, &metadata.identity.sha256)?;
    let Index {
        median_ns,
        sample_counts,
    } = metadata.index;
    if median_ns.is_empty() || median_ns.len() > ENTRY_LIMIT || median_ns.keys().ne(sample_counts.keys()) {
        return Err("incomplete measurement index".into());
    }
    let mut records = BTreeMap::new();
    for (name, median) in median_ns {
        let (estimate, count) = measurement(directory, &name, None)?;
        if sample_counts.get(&name) != Some(&count) || positive(median)?.to_bits() != estimate.point.to_bits() {
            return Err("sample count or median mismatch".into());
        }
        if records.insert(name, estimate).is_some() {
            return Err("duplicate measurement".into());
        }
    }
    Ok(Capture {
        identity: metadata.identity,
        records,
        selected,
    })
}
