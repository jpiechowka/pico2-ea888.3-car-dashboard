//! Extrema start empty: zero is a measurement, not an initialization value.
//!
//! # Examples
//!
//! ```
//! use dashboard_core::extrema::Extrema;
//! let mut range = Extrema::new();
//! range.record(-2.0);
//! range.record(3.0);
//! range.record(f32::NAN);
//! assert_eq!(
//!     (range.min(), range.max()),
//!     (Some(-2.0), Some(3.0)),
//!     "invalid data cannot extend the range"
//! );
//! ```

/// Returns whether canonical `value` is finite with magnitude <=1,000,000,
/// keeping shared sums/formatting bounded; this is not a physical sensor range.
///
/// A measurement of 1,000,001 is rejected without disturbing the earlier negative extrema.
/// See [`accepted_measurement_updates_current_history_and_extrema_together`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/measurement_state.rs).
pub(crate) fn valid_sample(value: f32) -> bool { value.is_finite() && value.abs() <= 1_000_000.0 }

/// Accepted lifetime numeric range; empty until the first valid sample.
///
/// # Examples
///
/// ```
/// use dashboard_core::extrema::Extrema;
/// let mut range = Extrema::new();
/// range.record(-3.0);
/// assert_eq!(
///     (range.min(), range.max()),
///     (Some(-3.0), Some(-3.0)),
///     "first value seeds both ends"
/// );
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Extrema {
    /// Inclusive canonical `(minimum, maximum)`, absent before valid data/reset.
    range: Option<(f32, f32)>,
}

impl Extrema {
    /// Returns empty extrema without inventing a zero measurement.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::extrema::Extrema;
    /// let empty = Extrema::new();
    /// assert_eq!(
    ///     (empty.min(), empty.max()),
    ///     (None, None),
    ///     "empty before admission"
    /// );
    /// ```
    #[inline]
    #[must_use = "Record measurements in the initialized range"]
    pub const fn new() -> Self { Self { range: None } }

    /// Returns the accepted minimum, or `None` when empty.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::extrema::Extrema;
    /// let mut range = Extrema::new();
    /// assert_eq!(range.min(), None, "no lower endpoint");
    /// range.record(3.0);
    /// range.record(2.0);
    /// assert_eq!(range.min(), Some(2.0), "positive minimum");
    /// ```
    #[inline]
    #[must_use = "Handle an uninitialized minimum"]
    pub fn min(&self) -> Option<f32> { self.range.map(|(min, _)| min) }

    /// Returns the accepted maximum, or `None` when empty.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::extrema::Extrema;
    /// let mut range = Extrema::new();
    /// assert_eq!(range.max(), None, "no upper endpoint");
    /// range.record(-5.0);
    /// range.record(-1.0);
    /// assert_eq!(range.max(), Some(-1.0), "negative maximum");
    /// ```
    #[inline]
    #[must_use = "Handle an uninitialized maximum"]
    pub fn max(&self) -> Option<f32> { self.range.map(|(_, max)| max) }

    /// Returns whether valid `value` strictly exceeds an existing maximum;
    /// the first sample and invalid values never count as new-peak events.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::extrema::Extrema;
    /// let mut range = Extrema::new();
    /// assert!(!range.would_raise(1.0), "first value is not a new peak");
    /// range.record(1.0);
    /// assert!(range.would_raise(2.0), "strict extension");
    /// assert_eq!(range.max(), Some(1.0), "query leaves state unchanged");
    /// ```
    #[inline]
    #[must_use = "Check whether the existing maximum would rise"]
    pub fn would_raise(
        &self,
        value: f32,
    ) -> bool {
        valid_sample(value) && self.range.is_some_and(|(_, max)| value > max)
    }

    /// Returns whether valid `value` strictly extends either existing bound;
    /// empty extrema and equality do not produce peak events.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::extrema::Extrema;
    /// let mut range = Extrema::new();
    /// range.record(4.0);
    /// assert!(range.would_extend(3.0), "lower value");
    /// assert!(!range.would_extend(4.0), "equal endpoint");
    /// assert!(!range.would_extend(f32::INFINITY), "nonfinite input");
    /// ```
    #[inline]
    #[must_use = "Check whether the existing range would change"]
    pub fn would_extend(
        &self,
        value: f32,
    ) -> bool {
        valid_sample(value) && self.range.is_some_and(|(min, max)| value < min || value > max)
    }

    /// Extends both bounds with canonical `value` when valid; invalid input is
    /// ignored and the first valid sample initializes both bounds identically.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::extrema::Extrema;
    /// let mut range = Extrema::new();
    /// range.record(1_000_000.0);
    /// range.record(1_000_001.0);
    /// assert_eq!(
    ///     range.max(),
    ///     Some(1_000_000.0),
    ///     "inclusive representation bound"
    /// );
    /// ```
    #[inline]
    pub fn record(
        &mut self,
        value: f32,
    ) {
        if valid_sample(value) {
            self.range = Some(
                self.range
                    .map_or((value, value), |(min, max)| (min.min(value), max.max(value))),
            );
        }
    }

    /// Clears old extrema and initializes both to `value` if valid; invalid
    /// input leaves the range empty rather than retaining previous measurements.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::extrema::Extrema;
    /// let mut range = Extrema::new();
    /// range.record(7.0);
    /// range.reset_to(0.0);
    /// assert_eq!(
    ///     (range.min(), range.max()),
    ///     (Some(0.0), Some(0.0)),
    ///     "reset to valid zero"
    /// );
    /// range.reset_to(f32::NAN);
    /// assert_eq!(range.min(), None, "invalid reset empties the range");
    /// ```
    #[inline]
    pub fn reset_to(
        &mut self,
        value: f32,
    ) {
        self.range = None;
        self.record(value);
    }
}
