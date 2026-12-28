//! Per-core DWT observations with a shared configured frequency, not clock calibration.
//!
//! # Examples
//!
//! ```
//! use dashboard_pico2::cpu_cycles::{calc_util_percent, elapsed};
//! let cycles = elapsed(100, 100, 1000);
//! assert_eq!(
//!     cycles.and_then(|count| calc_util_percent(count, 1000)),
//!     Some(0_u32),
//!     "idle window"
//! );
//! assert_eq!(elapsed(0, 0, 2_000_001), None, "interval too long");
//! ```
use core::ptr::{read_volatile, without_provenance, without_provenance_mut, write_volatile};
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use cortex_m::asm;
use dashboard_core::cpu_math::{checked_segment, checked_utilization, cycle_counter_available};
use embassy_rp::pac::SIO;

/// Configured system clock in hertz, shared by both cores' interval arithmetic.
static CPU_FREQ_HZ: AtomicU32 = AtomicU32::new(150_000_000);
/// Boot-time enable/progress result for cores 0 and 1; not continuous monitoring.
static AVAILABLE: [AtomicBool; 2] = [AtomicBool::new(false), AtomicBool::new(false)];

/// Report whether initialization on the specified core observed an advancing counter.
/// Returns `false` for `core` outside 0..=1 or before successful initialization.
///
/// # Examples
///
/// ```
/// use dashboard_pico2::cpu_cycles::available;
/// assert!(!available(2), "only cores zero and one publish counters");
/// ```
#[inline]
#[must_use = "Check the boot observation before interpreting cycle samples."]
pub fn available(core: usize) -> bool { AVAILABLE.get(core).is_some_and(|value| value.load(Ordering::Acquire)) }

/// Enable this core's DWT counter and store the configured system clock `freq_hz` in hertz.
///
/// Call once on each core at privileged startup with the same HAL frequency.
/// Each core preserves its count, checks progress across 64 NOPs and publishes
/// its own result for [`available`]. A debugger can later invalidate the check.
/// See the [RP2350 M33 register definitions](https://github.com/raspberrypi/pico-sdk/blob/master/src/rp2350/hardware_regs/include/hardware/regs/m33.h).
///
/// # Panics
/// Panic before any register access if `freq_hz` is zero.
///
/// # Examples
///
/// Requires privileged core 0 startup just after HAL initialization and an accessible advancing DWT.
///
/// ```no_run
/// use dashboard_pico2::cpu_cycles::{available, init};
/// use embassy_rp::clocks::clk_sys_freq;
/// let enabled = {
///     init(clk_sys_freq());
///     available(0)
/// };
/// assert!(enabled, "core zero observed counter progress");
/// ```
#[inline]
pub fn init(freq_hz: u32) {
    /// Debug exception control, including TRCENA at bit 24.
    const DEMCR: *mut u32 = without_provenance_mut(0xE000_EDFC);
    /// `CoreSight` software-lock access address used by the locked `cortex-m` driver.
    const DWT_LAR: *mut u32 = without_provenance_mut(0xE000_1FB0);
    /// DWT feature/enable control. NOCYCCNT must remain clear.
    const DWT_CTRL: *mut u32 = without_provenance_mut(0xE000_1000);
    assert!(freq_hz > 0, "configured CPU clock must be nonzero");
    CPU_FREQ_HZ.store(freq_hz, Ordering::Relaxed);

    // SAFETY: privileged boot owns the aligned core-local DEMCR outside Rust allocations.
    let demcr = unsafe { read_volatile(DEMCR) };
    // SAFETY: same privileged register, enabling only TRCENA before DWT access.
    unsafe {
        write_volatile(DEMCR, demcr | (1_u32 << 24_u32));
    }
    // SAFETY: use the same aligned, write-only lock address and key as cortex-m
    // DWT::unlock. Do not assume a lock was present or that counting started.
    unsafe {
        write_volatile(DWT_LAR, 0xC5AC_CE55);
    }
    // SAFETY: the core's trace unit is enabled and DWT_CTRL is word aligned.
    let control = unsafe { read_volatile(DWT_CTRL) };
    // SAFETY: only CYCCNTENA changes. The count itself is never reset.
    unsafe {
        write_volatile(DWT_CTRL, control | 1);
    }
    asm::dsb();
    asm::isb();
    let start = read();
    for _ in 0_u8..64 {
        asm::nop();
    }
    let end = read();
    // SAFETY: recheck the same core-local registers after the barrier and probe.
    let enabled_control = unsafe { read_volatile(DWT_CTRL) };
    // SAFETY: still on the same core with privileged read access to DEMCR.
    let enabled_trace = unsafe { read_volatile(DEMCR) };
    let valid = cycle_counter_available(enabled_control, enabled_trace, start, end);
    if let Ok(core) = usize::try_from(SIO.cpuid().read())
        && let Some(value) = AVAILABLE.get(core)
    {
        value.store(valid, Ordering::Release);
    }
}

/// Return this core's raw 32-bit wrapping `CYCCNT` sample.
///
/// Read only from privileged code on the initialized core. Check [`available`]
/// and the elapsed wall-time bound before interpreting a difference.
///
/// # Examples
///
/// Requires privileged execution on initialized core 0 with active DWT and timer, without a debugger pause.
///
/// ```no_run
/// use dashboard_pico2::cpu_cycles::{available, elapsed, read};
/// use embassy_time::Instant;
/// assert!(available(0), "counter was enabled on core zero");
/// let started = Instant::now();
/// let first = read();
/// let last = read();
/// let cycles = elapsed(first, last, started.elapsed().as_micros());
/// assert!(
///     matches!(cycles, Some(count) if count > 0),
///     "counter advanced within its sampling window"
/// );
/// ```
#[inline]
#[must_use = "Use the raw sample only for a bounded interval."]
pub fn read() -> u32 {
    // SAFETY: this is a read of the aligned, core-local 32-bit cycle counter.
    // MMIO does not point into any Rust allocation.
    unsafe { read_volatile(without_provenance(0xE000_1004)) }
}

/// Return the wrapping cycle count from `start` to `end` over `elapsed_us` wall microseconds.
///
/// Return `None` above two seconds or two seconds of configured cycles.
/// Use same-core samples after successful initialization. Counter resets and
/// availability are not checked here. The supported clocks exclude a whole wrap
/// within this interval.
///
/// # Examples
///
/// ```
/// use dashboard_pico2::cpu_cycles::elapsed;
/// assert_eq!(elapsed(u32::MAX, 1, 1), Some(2_u64), "one wrap");
/// assert_eq!(elapsed(1, 1, 2_000_001), None, "two-second limit exceeded");
/// ```
#[inline]
#[must_use = "A rejected segment invalidates the measurement window."]
pub fn elapsed(
    start: u32,
    end: u32,
    elapsed_us: u64,
) -> Option<u64> {
    checked_segment(CPU_FREQ_HZ.load(Ordering::Relaxed), start, end, elapsed_us)
}

/// Return instrumented work in tenths of a percent, clamped to 0 through 1000.
///
/// `cycles_used` includes interrupts counted during the instrumented segments.
/// `elapsed_us` is the matching wall-time window in microseconds. Return `None`
/// on overflow or when fewer than one cycle is expected. This fraction does
/// not measure whole-core activity.
///
/// # Examples
///
/// ```
/// use dashboard_pico2::cpu_cycles::calc_util_percent;
/// assert_eq!(calc_util_percent(0, 1_000_000), Some(0_u32), "zero work");
/// assert_eq!(calc_util_percent(10, 0), None, "zero-length observation");
/// ```
#[inline]
#[must_use = "Distinguish unavailable work from a valid zero."]
pub fn calc_util_percent(
    cycles_used: u64,
    elapsed_us: u64,
) -> Option<u32> {
    checked_utilization(CPU_FREQ_HZ.load(Ordering::Relaxed), cycles_used, elapsed_us)
}
