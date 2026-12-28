//! Track maximum sampled stack use. Deeper unsampled frames are invisible.
//!
//! # Examples
//!
//! ```
//! use dashboard_core::stack_samples::StackSamples;
//!
//! let mut samples = StackSamples::new(100, 200);
//! let used = samples.as_mut().and_then(|stack| stack.observe(160));
//! assert_eq!(used, Some(40), "bytes below the empty stack pointer");
//! ```

/// Maximum observed usage of one downward-growing reserved stack range.
///
/// # Examples
///
/// ```
/// use dashboard_core::stack_samples::StackSamples;
///
/// let mut samples = StackSamples::new(1024, 2048);
/// let used = samples.as_mut().and_then(|stack| stack.observe(2048));
/// assert_eq!(used, Some(0), "observed empty stack");
/// ```
#[derive(Debug)]
pub struct StackSamples {
    /// Lowest accepted SP address, inclusive.
    bottom: u32,
    /// Empty-stack SP address, inclusive; greater than bottom.
    top: u32,
    /// Greatest `top - sp` among accepted samples, in bytes.
    observed_used: u32,
}
impl StackSamples {
    /// Returns an initially unused stack sampler for address range `bottom`
    /// through `top` inclusive, or `None` unless bottom < top. Does not inspect
    /// memory, alignment or linker ownership of either address.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::stack_samples::StackSamples;
    ///
    /// assert!(StackSamples::new(10, 10).is_none(), "empty interval");
    /// assert!(StackSamples::new(0, u32::MAX).is_some(), "ordered bounds");
    /// ```
    #[inline]
    #[must_use = "invalid stack bounds cannot be sampled"]
    pub const fn new(
        bottom: u32,
        top: u32,
    ) -> Option<Self> {
        if bottom < top {
            Some(Self {
                bottom,
                top,
                observed_used: 0,
            })
        } else {
            None
        }
    }

    /// Samples raw stack pointer `sp`; returns the updated lifetime maximum byte
    /// usage, or `None` outside the reserved range without altering history.
    /// A valid zero means sampled empty-stack usage, not absence of measurement.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::stack_samples::StackSamples;
    ///
    /// let mut samples = StackSamples::new(100, 200);
    /// let mut observe = |sp| samples.as_mut()?.observe(sp);
    /// assert_eq!(observe(150), Some(50), "initial depth");
    /// assert_eq!(observe(99), None, "outside the stack");
    /// assert_eq!(observe(190), Some(50), "preserve the recorded maximum");
    /// ```
    #[inline]
    pub fn observe(
        &mut self,
        sp: u32,
    ) -> Option<u32> {
        if !(self.bottom..=self.top).contains(&sp) {
            return None;
        }
        self.observed_used = self.observed_used.max(self.top.checked_sub(sp)?);
        Some(self.observed_used)
    }
}

/// Separate copies would lose the maximum observed use for this core.
impl !Copy for StackSamples {}
