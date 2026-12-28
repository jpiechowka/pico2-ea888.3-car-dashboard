//! Accumulate short DWT segments while excluding cooperative suspension.
//!
//! # Examples
//!
//! ```
//! use dashboard_core::cycle_segments::CycleSegments;
//!
//! let mut work = CycleSegments::new(10, 20);
//! assert_eq!(work.pause(17), Ok(()), "first active interval");
//! assert_eq!(work.resume(200), Ok(()), "exclude suspension");
//! assert_eq!(work.pause(204), Ok(()), "second active interval");
//! assert_eq!(work.total(), 11, "suspension excluded");
//! ```

/// Rejected segment operation; all variants leave accumulation/state unchanged.
///
/// # Examples
///
/// ```
/// use dashboard_core::cycle_segments::{CycleError, CycleSegments};
///
/// let mut work = CycleSegments::new(1, 2);
/// assert_eq!(
///     work.pause(4),
///     Err(CycleError::TooLong),
///     "past the segment bound"
/// );
/// assert_eq!(work.total(), 0, "no rejected cycles");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CycleError {
    /// Pause requested without an active segment.
    Paused,
    /// Resume requested while a segment is already active.
    Running,
    /// Wrapping cycle difference exceeds the configured plausibility bound.
    TooLong,
    /// Accepted segment would overflow the accumulated `u64` count.
    Exhausted,
}
/// Checked cycle-segment accumulator; caller must independently bound wall time
/// to exclude a complete counter wrap and establish counter availability.
///
/// # Examples
///
/// ```
/// use dashboard_core::cycle_segments::CycleSegments;
///
/// let mut work = CycleSegments::new(u32::MAX, 2);
/// assert_eq!(work.pause(1), Ok(()), "wrapping counter");
/// assert_eq!(work.total(), 2, "one short wrap");
/// ```
#[derive(Debug)]
pub struct CycleSegments {
    /// Raw wrapping counter at segment start, or `None` during excluded suspension.
    start: Option<u32>,
    /// Sum of successfully paused segment cycles; current running segment excluded.
    total: u64,
    /// Inclusive maximum permitted cycle delta for any one segment.
    max_segment: u32,
}
impl CycleSegments {
    /// Returns a running accumulator at raw CYCCNT `start` with inclusive
    /// `max_segment` cycle bound; no frequency/elapsed-time validation is performed.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::cycle_segments::{CycleError, CycleSegments};
    ///
    /// let mut work = CycleSegments::new(20, 0);
    /// assert_eq!(
    ///     work.pause(21),
    ///     Err(CycleError::TooLong),
    ///     "positive interval rejected"
    /// );
    /// assert_eq!(work.pause(20), Ok(()), "zero-length boundary");
    /// ```
    #[inline]
    #[must_use = "the accumulator owns the running segment"]
    pub const fn new(
        start: u32,
        max_segment: u32,
    ) -> Self {
        Self {
            start: Some(start),
            total: 0,
            max_segment,
        }
    }

    /// Returns completed segment cycles, excluding the currently running segment.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::cycle_segments::CycleSegments;
    ///
    /// let mut work = CycleSegments::new(3, 10);
    /// assert_eq!(work.total(), 0, "first segment still running");
    /// assert_eq!(work.pause(13), Ok(()), "inclusive maximum");
    /// assert_eq!(work.total(), 10, "closed segment retained");
    /// ```
    #[inline]
    #[must_use = "reading completed cycles does not stop a segment"]
    pub const fn total(&self) -> u64 { self.total }

    /// Ends the running segment at raw `now` CYCCNT, accepting one wrapping
    /// subtraction. Returns success or paused/too-long/overflow error without
    /// mutation. Caller excludes full counter revolutions using a wall-time bound.
    ///
    /// # Errors
    ///
    /// Returns [`CycleError::Paused`] if stopped, [`CycleError::TooLong`] above the inclusive
    /// segment limit, or [`CycleError::Exhausted`] for a sum beyond `u64::MAX`.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::cycle_segments::{CycleError, CycleSegments};
    ///
    /// let mut work = CycleSegments::new(8, 4);
    /// assert_eq!(work.pause(12), Ok(()), "complete first interval");
    /// assert_eq!(work.pause(14), Err(CycleError::Paused), "already paused");
    /// assert_eq!(work.total(), 4, "no double counting");
    /// ```
    #[inline]
    pub fn pause(
        &mut self,
        now: u32,
    ) -> Result<(), CycleError> {
        let start = self.start.ok_or(CycleError::Paused)?;
        let elapsed = now.wrapping_sub(start);
        if elapsed > self.max_segment {
            return Err(CycleError::TooLong);
        }
        self.total = self
            .total
            .checked_add(u64::from(elapsed))
            .ok_or(CycleError::Exhausted)?;
        self.start = None;
        Ok(())
    }

    /// Starts a fresh segment at raw `now` CYCCNT, excluding suspension cycles.
    /// Returns success or `Running` if the previous segment was not paused.
    ///
    /// # Errors
    ///
    /// Returns [`CycleError::Running`] without moving the open segment's start.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::cycle_segments::{CycleError, CycleSegments};
    ///
    /// let mut work = CycleSegments::new(5, 6);
    /// assert_eq!(
    ///     work.resume(8),
    ///     Err(CycleError::Running),
    ///     "keep start while running"
    /// );
    /// assert_eq!(work.pause(10), Ok(()), "close original interval");
    /// assert_eq!(work.resume(12), Ok(()), "resume after suspension");
    /// assert_eq!(work.total(), 5, "only original interval counted");
    /// ```
    #[inline]
    pub const fn resume(
        &mut self,
        now: u32,
    ) -> Result<(), CycleError> {
        if self.start.is_some() {
            return Err(CycleError::Running);
        }
        self.start = Some(now);
        Ok(())
    }
}

/// Duplicating an active segment would count its cycles twice.
impl !Copy for CycleSegments {}

#[cfg(test)]
mod tests {
    //! Failure atomicity at the cycle counter's arithmetic boundary.
    use super::{CycleError, CycleSegments};

    /// Filling the very last cycle leaves no capacity for a second segment.
    ///
    /// # Panics
    /// Fails if a rejected pause closes or advances the running segment.
    #[test]
    fn exhausting_the_total_preserves_the_open_segment() {
        let mut work = CycleSegments::new(u32::MAX, 4);
        work.total = u64::MAX.strict_sub(1);
        assert_eq!(work.pause(0), Ok(()));
        assert_eq!(work.resume(2), Ok(()));
        assert_eq!(work.pause(3), Err(CycleError::Exhausted));
        assert_eq!(work.start, Some(2));
        assert_eq!(work.total(), u64::MAX);
        assert_eq!(work.resume(5), Err(CycleError::Running));
    }
}
