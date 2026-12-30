//! Validate inclusive nearest-rank bounds and cumulative diagnostic histograms.
use serde::Serialize;

/// First millisecond value represented by the single diagnostic overflow bucket.
const COMPACT_END: u64 = 8192;

/// One inclusive bin in the owning histogram's units.
#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
struct Quantile {
    /// Smallest value in the bin.
    lower: u64,
    /// Largest value in the bin.
    upper: u64,
}

/// Complete validated observations for one frame metric or diagnostic PID.
#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
pub(super) struct Histogram {
    /// Admitted samples through the producer's u32 limit.
    samples: u64,
    /// Admitted samples in the diagnostic overflow bucket.
    overflow: u64,
    /// Saturating rejections after sample exhaustion.
    rejected: u64,
    /// Exact minimum or absent without samples.
    min: Option<u64>,
    /// Exact maximum or absent without samples.
    max: Option<u64>,
    /// Median interval or absent without samples.
    p50: Option<Quantile>,
    /// Nearest-rank 95th percentile interval or absent without samples.
    p95: Option<Quantile>,
    /// Nearest-rank 99th percentile interval or absent without samples.
    p99: Option<Quantile>,
    /// Microseconds for frame windows or milliseconds for diagnostics.
    unit: &'static str,
}

/// Return the decoded histogram for the eleven numeric `fields` after the metric key.
/// A `compact` histogram uses the diagnostic millisecond overflow bucket.
///
/// The last admissible frame bucket must retain both of its exact endpoints. See
/// [`largest_frame_bins_and_exact_rate_rounding`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/telemetry/tests.rs).
///
/// # Errors
/// Reject impossible counts, altered empty statistics, invalid extrema or inconsistent quantile bins.
pub(super) fn distribution(
    fields: [u64; 11],
    compact: bool,
) -> Result<Histogram, &'static str> {
    let [
        samples,
        overflow,
        rejected,
        low,
        high,
        median_low,
        median_high,
        lower95,
        upper95,
        lower99,
        upper99,
    ] = fields;
    if samples > u64::from(u32::MAX) || overflow > samples || rejected > u64::from(u32::MAX) {
        return Err("invalid histogram counts");
    }
    if rejected != 0 && samples != u64::from(u32::MAX) {
        return Err("rejection before histogram exhaustion");
    }
    let mut result = Histogram {
        samples,
        overflow,
        rejected,
        min: None,
        max: None,
        p50: None,
        p95: None,
        p99: None,
        unit: if compact { "ms" } else { "us" },
    };
    if samples == 0 {
        if fields != [0; 11] {
            return Err("nonempty statistics with zero samples");
        }
        return Ok(result);
    }
    if low > high {
        return Err("minimum exceeds maximum");
    }
    if samples == 1 && low != high {
        return Err("one sample has different extrema");
    }
    let mut previous = None;
    for (percent, lower, upper) in [
        (50_u64, median_low, median_high),
        (95, lower95, upper95),
        (99, lower99, upper99),
    ] {
        let rank = samples.checked_mul(percent).ok_or("rank overflow")?.div_ceil(100);
        let bound = Quantile { lower, upper };
        if lower > upper || lower.max(low) > upper.min(high) {
            return Err("quantile outside observed range");
        }
        if let Some((prior, range)) = previous
            && prior == rank
            && range != bound
        {
            return Err("equal nearest ranks have different bins");
        }
        previous = Some((rank, bound));
        if rank == 1 && !(lower..=upper).contains(&low) {
            return Err("first rank excludes minimum");
        }
        if rank == samples && !(lower..=upper).contains(&high) {
            return Err("last rank excludes maximum");
        }
        validate_bin(bound, compact, rank > samples.saturating_sub(overflow))?;
    }
    if median_low > lower95 || lower95 > lower99 || median_high > upper95 || upper95 > upper99 {
        return Err("unordered quantiles");
    }
    if compact {
        if (overflow > 0) != (high >= COMPACT_END) {
            return Err("overflow disagrees with maximum");
        }
        if (overflow == samples) != (low >= COMPACT_END) {
            return Err("overflow disagrees with minimum");
        }
    }
    if !compact && (overflow != 0 || rejected != 0) {
        return Err("frame histogram cannot overflow or reject internally");
    }
    result.min = Some(low);
    result.max = Some(high);
    result.p50 = Some(Quantile {
        lower: median_low,
        upper: median_high,
    });
    result.p95 = Some(Quantile {
        lower: lower95,
        upper: upper95,
    });
    result.p99 = Some(Quantile {
        lower: lower99,
        upper: upper99,
    });
    Ok(result)
}

/// Verify that `bin` is an exact producer interval for `compact` mode and `overflow` rank membership.
/// Return success for a valid bound.
///
/// The last admissible frame bucket must retain both of its exact endpoints. See
/// [`largest_frame_bins_and_exact_rate_rounding`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/telemetry/tests.rs).
///
/// # Errors
/// Reject invalid alignment, width or compact overflow boundaries, including the last u64 interval.
fn validate_bin(
    bin: Quantile,
    compact: bool,
    overflow: bool,
) -> Result<(), &'static str> {
    if compact && overflow {
        if (bin.lower, bin.upper) != (COMPACT_END, u64::MAX) {
            return Err("invalid compact overflow bin");
        }
        return Ok(());
    }
    // Keep the five most significant bits. OR avoids wrapping a top bin ending at u64::MAX.
    let shift = bin.lower.checked_ilog2().unwrap_or_default().saturating_sub(4);
    let mask = 1_u64
        .checked_shl(shift)
        .ok_or("invalid quantile bin")?
        .saturating_sub(1);
    if bin.lower & mask != 0 || bin.upper != bin.lower | mask {
        return Err("invalid quantile bin");
    }
    if compact && bin.upper >= COMPACT_END {
        return Err("compact bin out of range");
    }
    Ok(())
}

impl Histogram {
    /// Return the admitted sample count, excluding any exhausted-histogram rejections.
    ///
    /// Compact overflow and saturated reply counters must remain consistent without wrapping. See
    /// [`diagnostic_overflow_and_independent_saturation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/telemetry/tests.rs).
    pub(super) const fn count(self) -> u64 { self.samples }

    /// Correlate this diagnostic histogram with the total terminal `replies`.
    /// `saturated` means at least one underlying outcome counter may hide further replies.
    /// Return success for compatible counts.
    ///
    /// Compact overflow and saturated reply counters must remain consistent without wrapping. See
    /// [`diagnostic_overflow_and_independent_saturation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/telemetry/tests.rs).
    ///
    /// # Errors
    /// Reject mismatched sample and exhausted-histogram rejection counts.
    pub(super) fn replies(
        self,
        replies: u64,
        saturated: bool,
    ) -> Result<(), &'static str> {
        if self.samples != replies.min(u64::from(u32::MAX)) {
            return Err("terminal reply and RTT counts disagree");
        }
        let minimum = replies.saturating_sub(u64::from(u32::MAX));
        if self.rejected < minimum {
            return Err("missing exhausted-histogram rejections");
        }
        if !saturated && self.rejected != minimum {
            return Err("unexpected histogram rejections");
        }
        Ok(())
    }

    /// Check lifetime histogram growth since `old` for the same PID.
    /// Return success for coherent monotone observations.
    ///
    /// Previously observed extrema cannot contract when a PID receives more samples. See
    /// [`cumulative_growth_and_saturated_histogram_freeze`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/telemetry/tests.rs).
    ///
    /// # Errors
    /// Reject regressed counts, impossible new overflows, contracted extrema or changes without samples.
    pub(super) fn growth(
        self,
        old: Self,
    ) -> Result<(), &'static str> {
        if self.samples < old.samples || self.overflow < old.overflow || self.rejected < old.rejected {
            return Err("RTT counts regressed");
        }
        if self.overflow.saturating_sub(old.overflow) > self.samples.saturating_sub(old.samples) {
            return Err("too many new overflow samples");
        }
        if old.samples > 0 && (self.min > old.min || self.max < old.max) {
            return Err("retained extrema contracted");
        }
        if self.samples == old.samples
            && self
                != (Self {
                    rejected: self.rejected,
                    ..old
                })
        {
            return Err("histogram changed without samples");
        }
        Ok(())
    }
}
