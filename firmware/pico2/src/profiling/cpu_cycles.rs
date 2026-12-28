//! Per-core DWT observations with a shared configured frequency, not clock calibration.
use core::ptr::{read_volatile, without_provenance, without_provenance_mut, write_volatile};
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// Configured system clock in hertz, shared by both cores' interval arithmetic.
static CPU_FREQ_HZ: AtomicU32 = AtomicU32::new(150_000_000);
/// Boot-time enable/progress result for cores 0 and 1; not continuous monitoring.
static AVAILABLE: [AtomicBool; 2] = [AtomicBool::new(false), AtomicBool::new(false)];

/// Whether this core's initialization observed an enabled, advancing counter.
/// Returns `false` for `core` outside 0..=1 or before successful initialization.
pub fn available(core: usize) -> bool { AVAILABLE.get(core).is_some_and(|value| value.load(Ordering::Acquire)) }

/// Enables this core's DWT cycle counter, stores configured `freq_hz`, and checks
/// progress across 64 NOPs without resetting CYCCNT. Panics when `freq_hz` is zero.
/// Call on each core; a later debugger change is not detected by this boot check.
pub fn init(freq_hz: u32) {
    assert!(freq_hz > 0, "configured CPU clock must be nonzero");
    CPU_FREQ_HZ.store(freq_hz, Ordering::Relaxed);

    // Core-local, aligned 32-bit MMIO outside Rust allocations. Preserve the
    // locked cortex-m sequence and all unrelated control bits.
    /// Debug exception control, including TRCENA at bit 24.
    const DEMCR: *mut u32 = without_provenance_mut(0xE000_EDFC);
    /// CoreSight DWT software-lock access register.
    const DWT_LAR: *mut u32 = without_provenance_mut(0xE000_1FB0);
    /// DWT feature/enable control. NOCYCCNT must remain clear.
    const DWT_CTRL: *mut u32 = without_provenance_mut(0xE000_1000);
    // SAFETY: boot holds exclusive access to this core's aligned DEMCR.
    let demcr = unsafe { read_volatile(DEMCR) };
    // SAFETY: same privileged register, enabling only TRCENA before DWT access.
    unsafe { write_volatile(DEMCR, demcr | (1 << 24)) };
    // SAFETY: the aligned write-only DWT lock receives only the CoreSight key.
    unsafe { write_volatile(DWT_LAR, 0xC5AC_CE55) };
    // SAFETY: the core's trace unit is enabled and DWT_CTRL is word aligned.
    let control = unsafe { read_volatile(DWT_CTRL) };
    // SAFETY: only CYCCNTENA changes. The count itself is never reset.
    unsafe { write_volatile(DWT_CTRL, control | 1) };
    cortex_m::asm::dsb();
    cortex_m::asm::isb();
    let start = read();
    for _ in 0..64 {
        cortex_m::asm::nop();
    }
    let end = read();
    // SAFETY: recheck the same core-local registers after the barrier and probe.
    let enabled_control = unsafe { read_volatile(DWT_CTRL) };
    // SAFETY: still on the same core with privileged read access to DEMCR.
    let enabled_trace = unsafe { read_volatile(DEMCR) };
    let valid = dashboard_core::cpu_math::cycle_counter_available(enabled_control, enabled_trace, start, end);
    if let Ok(core) = usize::try_from(embassy_rp::pac::SIO.cpuid().read())
        && let Some(value) = AVAILABLE.get(core)
    {
        value.store(valid, Ordering::Release);
    }
}

#[inline]
/// Returns this core's wrapping raw CYCCNT sample; callers must separately check
/// availability and elapsed-time bounds before interpreting a difference.
pub fn read() -> u32 {
    // SAFETY: this is a read of the aligned, core-local 32-bit cycle counter.
    // MMIO does not point into any Rust allocation.
    unsafe { read_volatile(without_provenance(0xE000_1004)) }
}

#[inline]
/// Returns accepted cycles between raw `start` and `end` samples over
/// `elapsed_us` microseconds, or `None` when shared frequency/time/wrap checks fail.
pub fn elapsed(
    start: u32,
    end: u32,
    elapsed_us: u64,
) -> Option<u64> {
    dashboard_core::cpu_math::checked_segment(CPU_FREQ_HZ.load(Ordering::Relaxed), start, end, elapsed_us)
}

/// Calculate instrumented work in tenths-of-percent (0–1000 → 0.0%–100.0%).
///
/// Returns 10× the percentage so callers can display one decimal place
/// without floating-point math (e.g. 163 → "16.3%").
///
/// `cycles_used`: DWT cycles consumed by work during the measurement window.
/// `elapsed_us`: duration of the measurement window in microseconds
///               (Core 1 publishes after at least one second).
/// Returns `None` for invalid/unavailable arithmetic instead of a valid zero;
/// this instrumented fraction includes IRQ cycles and is not whole-core utilization.
pub fn calc_util_percent(
    cycles_used: u64,
    elapsed_us: u64,
) -> Option<u32> {
    dashboard_core::cpu_math::checked_utilization(CPU_FREQ_HZ.load(Ordering::Relaxed), cycles_used, elapsed_us)
}
