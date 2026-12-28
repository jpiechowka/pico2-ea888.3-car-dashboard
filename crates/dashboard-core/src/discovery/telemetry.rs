//! Read-only display observations, independent of scan/inspection state.
use crate::diagnostic_values::valid_memory;
use crate::display::telemetry::FrameRate;

/// Current hardware observations rendered beside frozen capture evidence; defaults are unavailable.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::ProbeDiagnostics;
///
/// let live = ProbeDiagnostics::default();
/// assert_eq!(live.work, [None, None], "no poll windows yet");
/// assert_eq!(live.ram, None, "no RAM observation yet");
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ProbeDiagnostics {
    /// Successful software-transfer rates, not panel scanout or synthetic render speed.
    pub fps: Option<FrameRate>,
    /// Application poll work, in tenths of a percent, not whole-core utilization.
    pub work: [Option<u16>; 2],
    /// Static allocation within the linked main RAM arena, including core1 stack.
    pub ram: Option<MemoryUse>,
    /// Maximum depth seen at task-poll boundaries, not full stack high water.
    pub stacks: [Option<MemoryUse>; 2],
}

/// Byte occupancy within a bounded measured/linked memory region.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::MemoryUse;
///
/// let empty = MemoryUse {
///     used: 0,
///     total: 0x8000,
/// };
/// assert!(empty.valid(), "a sampled empty stack has a known capacity");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemoryUse {
    /// Occupied/sampled depth in bytes; meaningful only when `valid` accepts the pair.
    pub used: u32,
    /// Region capacity in bytes; valid range is 1..=524288.
    pub total: u32,
}
impl MemoryUse {
    /// Returns whether `self` has nonzero capacity at most 512 KiB and usage no greater
    /// than capacity. This checks representation only, not the measurement's provenance.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::MemoryUse;
    ///
    /// let sample = MemoryUse {
    ///     used: 0x8001,
    ///     total: 0x8000,
    /// };
    /// assert!(!sample.valid(), "out of range before KiB rounding");
    /// ```
    #[inline]
    #[must_use = "reject invalid byte pairs before rounding for display"]
    pub const fn valid(self) -> bool { valid_memory(self.used, self.total) }
}
