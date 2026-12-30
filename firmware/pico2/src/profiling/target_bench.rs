//! Opt-in boot experiment. No DMA/panel operations or watchdog feeding.
use core::hint::black_box;
use core::ptr::{read_volatile, without_provenance};
use core::sync::atomic::Ordering;

use cortex_m::asm;
use cortex_m::peripheral::DWT;
use cortex_m::register::control;
use dashboard_pico2::display::FrameBuffer;
use dashboard_pico2::display::framebuffer::FRAME_BYTES;
use dashboard_pico2::microbench::workload::{Fixture, Kernel};
use dashboard_pico2::microbench::{
    self,
    Budget,
    Counter,
    Error,
    ITERATIONS,
    Measurement,
    Timebase,
    TimerPort,
    TimerSource,
};
use embassy_rp::pac::timer::regs;
use embassy_rp::pac::timer::vals::ClkSys;
use embassy_rp::{clocks, pac};
use embassy_time::Instant;

use crate::tasks::{maintenance, recovery};

/// Timer0 register boundary for the temporary benchmark debug-pause guard.
struct HardwareTimer;
impl TimerPort for HardwareTimer {
    /// Returns live Timer0 tick/source/debug-pause metadata without changing the timebase.
    fn read(&self) -> Timebase {
        let tick = pac::TICKS.timer0_ctrl().read();
        Timebase {
            paused: pac::TIMER0.pause().read().pause(),
            source: match pac::TIMER0.source().read().clk_sys() {
                ClkSys::TICK => TimerSource::Tick,
                ClkSys::CLK_SYS => TimerSource::System,
            },
            tick_enabled: tick.enable(),
            tick_running: tick.running(),
            tick_cycles: pac::TICKS.timer0_cycles().read().0,
            reference_hz: clocks::clk_ref_freq(),
            debug_pause: pac::TIMER0.dbgpause().read().0,
        }
    }

    /// Writes Timer0 debug-pause `value` and completes peripheral ordering before return.
    fn write_debug_pause(
        &mut self,
        value: u32,
    ) {
        pac::TIMER0.dbgpause().write_value(regs::Dbgpause(value));
        asm::dsb();
    }
}

/// Returns secure core0 `DWT_CTRL` and DEMCR register snapshots without stealing
/// a singleton or resetting/disabling the shared counter.
fn controls() -> (u32, u32) {
    // SAFETY: privileged Secure core0 reads aligned Armv8-M DWT_CTRL and
    // DEMCR MMIO words outside Rust allocations. Neither read resets the counter.
    let control = unsafe { read_volatile(without_provenance(0xE000_1000)) };
    // SAFETY: DEMCR is the second aligned, read-only observation described above.
    let demcr = unsafe { read_volatile(without_provenance(0xE000_EDFC)) };
    (control, demcr)
}
/// Returns controls, wall microseconds then DWT cycles sampled in start order.
fn start() -> Counter {
    let (control, demcr) = controls();
    let wall_us = Instant::now().as_micros();
    let cycles = DWT::cycle_count();
    Counter {
        wall_us,
        cycles,
        control,
        demcr,
    }
}
/// Returns DWT cycles, wall microseconds then controls sampled in end order,
/// bounding the work interval conservatively against wall time.
fn end() -> Counter {
    let cycles = DWT::cycle_count();
    let wall_us = Instant::now().as_micros();
    let (control, demcr) = controls();
    Counter {
        wall_us,
        cycles,
        control,
        demcr,
    }
}
/// Returns success only on privileged interruptible core0 with an active
/// unpaused 1 MHz watchdog tick and at least five seconds remaining.
///
/// # Errors
/// Returns Context or Watchdog without feeding or altering watchdog state.
fn context() -> Result<(), Error> {
    if pac::SIO.cpuid().read() != 0 || !maintenance::interrupt_ready() || !control::read().npriv().is_privileged() {
        return Err(Error::Context);
    }
    let wd = pac::WATCHDOG.ctrl().read();
    let tick = pac::TICKS.watchdog_ctrl().read();
    if !wd.enable()
        || wd.time() < 5_000_000
        || wd.pause_dbg0()
        || wd.pause_dbg1()
        || wd.pause_jtag()
        || !tick.enable()
        || !tick.running()
        || Some(pac::TICKS.watchdog_cycles().read().0) != clocks::clk_ref_freq().checked_div(1_000_000)
    {
        return Err(Error::Watchdog);
    }
    Ok(())
}

#[derive(Clone, Copy)]
/// One finite kernel result retained until timer restoration and deferred logging.
struct Sample {
    /// Kernel identity fixing input workload and expected checksum.
    kind: Kernel,
    /// Start-order raw counter/time/control snapshot.
    before: Counter,
    /// End-order raw counter/time/control snapshot.
    after: Counter,
    /// Observed output checksum, compared with the kernel fixture contract.
    checksum: u32,
    /// Zero on accepted sample, otherwise the shared benchmark Error discriminant.
    status: u8,
}

// Retain a named symbol for optimized-code review of every finite iteration.
#[inline(never)]
/// Runs `kind` for exactly ITERATIONS using mutable `fixture` and `frame`,
/// retaining optimizer-visible effects and completing CPU writes with DSB.
fn batch(
    fixture: &mut Fixture,
    kind: Kernel,
    frame: &mut FrameBuffer,
) {
    for _ in 0..ITERATIONS {
        black_box(&mut *fixture).run(black_box(kind), black_box(&mut *frame));
    }
    // Include outstanding CPU memory writes, never a peripheral transfer.
    asm::dsb();
}

/// Returns the benchmark status byte fixed by the shared `error` discriminant.
// CLIPPY-LOCAL D014 — The serialized code is the enum discriminant.
#[expect(
    clippy::as_conversions,
    reason = "The shared benchmark Error has repr(u8) and the wire status is u8"
)]
const fn status_code(error: Error) -> u8 { error as u8 }

/// Runs all kernels on `frame` under the admitted `timer` and `cpu` frequency in hertz.
/// Retains partial results in `samples` for logging only after timer restoration.
///
/// # Errors
/// Returns the first context, timing, budget or workload rejection.
fn measure(
    timer: &HardwareTimer,
    frame: &mut FrameBuffer,
    cpu: u32,
    samples: &mut [Option<Sample>; Kernel::ALL.len()],
) -> Result<(), Error> {
    let mut budget = Budget::new(Instant::now().as_micros());
    let calibration = start();
    let mut remaining = 1024_u32;
    while remaining != 0 {
        remaining = black_box(remaining).saturating_sub(1);
        asm::nop();
    }
    let mut previous_end = Measurement::check(calibration, end(), cpu)?.end_us;
    let timebase = timer.read();
    for (slot, kind) in samples.iter_mut().zip(Kernel::ALL) {
        frame.fill(0);
        let mut fixture = Fixture::new();
        context()?;
        budget.admit(Instant::now().as_micros(), ITERATIONS)?;
        let before = start();
        batch(&mut fixture, kind, frame);
        let after = end();
        let checksum = fixture.checksum(kind, frame)?;
        let status = (|| {
            // Each checked interval must also follow its predecessor,
            // including the initial counter-progress observation.
            let interval = Measurement::check(before, after, cpu)?;
            if interval.start_us < previous_end {
                return Err(Error::Clock);
            }
            previous_end = interval.end_us;
            if checksum != kind.expected_checksum() {
                return Err(Error::Checksum);
            }
            if timer.read() != timebase {
                return Err(Error::Timebase);
            }
            context()?;
            budget.finish(Instant::now().as_micros())
        })();
        *slot = Some(Sample {
            kind,
            before,
            after,
            checksum,
            status: status.err().map_or(0, status_code),
        });
        status?;
    }
    Ok(())
}

/// Mutates exclusively borrowed SRAM `frame` with finite benchmark kernels and emits results only after
/// timing/debug-pause restoration.
///
/// Rejects debug builds, bad address/alignment, absent clock/voltage metadata or invalid
/// counter/timebase/ watchdog evidence; retains partial sample diagnostics. Never feeds watchdog, uses
/// DMA, or increments production display completion/sample counters.
pub(crate) fn run(frame: &mut FrameBuffer) {
    let mut samples = [None; Kernel::ALL.len()];
    let address = frame.as_ptr().addr();
    let cpu = clocks::clk_sys_freq();
    let observed_spi = crate::get_actual_spi_freq(clocks::clk_peri_freq());
    let observed_voltage = crate::vreg_setting_mv();
    let watchdog_before = pac::WATCHDOG.ctrl().read().time();
    let pause_before = pac::TIMER0.dbgpause().read().0;
    let core1_before = recovery::ACQUISITION_PROGRESS.load(Ordering::Relaxed);
    let (dwt, demcr) = controls();
    let result = (|| {
        context()?;
        // Missing divider metadata rejects the run, never becoming a 0-Hz
        // successful record or silently using the requested SPI frequency.
        if observed_spi.is_none() {
            return Err(Error::Frequency);
        }
        if observed_voltage.is_none() {
            return Err(Error::Context);
        }
        if cfg!(debug_assertions)
            || address < 0x2000_0000
            || !address.is_multiple_of(4)
            || address.checked_add(FRAME_BYTES).is_none_or(|end| end > 0x2008_0000)
        {
            return Err(Error::Context);
        }
        microbench::with_running_timer(&mut HardwareTimer, |timer| measure(timer, frame, cpu, &mut samples))
    })();
    // All formatting/RTT is after timing and restoration. No benchmark result
    // enters the production sensor model, frame pipeline or completion count.
    report_build(cpu, observed_spi, observed_voltage);
    report_environment(address, core1_before, pause_before, watchdog_before, dwt, demcr);
    report_samples(&samples, result);
}

/// Emits the build identity and actual clock record after timer restoration.
///
/// `cpu` and `observed_spi` are hertz. An unavailable SPI rate or regulator setting
/// `observed_voltage` in millivolts omits the clock record, preserving the rejection.
fn report_build(
    cpu: u32,
    observed_spi: Option<u32>,
    observed_voltage: Option<u32>,
) {
    // CLIPPY-LOCAL L001 — Defmt guards the module path before indexing.
    #[cfg_attr(
        filter_pico2_info,
        expect(
            clippy::missing_asserts_for_indexing,
            reason = "The generated defmt path check first bounds the prefix"
        )
    )]
    {
        defmt::info!(
            "BENCHBUILD1,{},{},{},{},{},{}",
            env!("BENCH_COMPILER"),
            env!("BENCH_PROFILE"),
            env!("BENCH_OPT_LEVEL"),
            env!("BENCH_DEBUG"),
            env!("BENCH_TARGET"),
            env!("BENCH_FEATURES")
        );
    }
    if let (Some(spi_hz), Some(vreg_mv)) = (observed_spi, observed_voltage) {
        // CLIPPY-LOCAL L002 — Defmt guards the module path before indexing.
        #[cfg_attr(
            filter_pico2_info,
            expect(
                clippy::missing_asserts_for_indexing,
                reason = "The generated defmt path check first bounds the prefix"
            )
        )]
        {
            defmt::info!(
                "BENCHCLOCK1,{},{},{},{},{},{}",
                cpu,
                clocks::clk_peri_freq(),
                clocks::clk_ref_freq(),
                vreg_mv,
                crate::display_spi_config().frequency,
                spi_hz
            );
        }
    }
}

/// Logs the frame `address` and pre-run core1 progress `core1_before` with the live counter.
///
/// `pause_before` is the saved timer pause register. `watchdog_before` is remaining watchdog ticks.
/// `dwt` and `demcr` are the raw control snapshots taken before the workload.
fn report_environment(
    address: usize,
    core1_before: u32,
    pause_before: u32,
    watchdog_before: u32,
    dwt: u32,
    demcr: u32,
) {
    // CLIPPY-LOCAL L003 — Defmt guards the module path before indexing.
    #[cfg_attr(
        filter_pico2_info,
        expect(
            clippy::missing_asserts_for_indexing,
            reason = "The generated defmt path check first bounds the prefix"
        )
    )]
    {
        defmt::info!(
            "BENCHENV1,{},{},{},{},{},{},{},{}",
            u32::from_le_bytes(address.to_le_bytes()),
            core1_before,
            recovery::ACQUISITION_PROGRESS.load(Ordering::Relaxed),
            pause_before,
            pac::TIMER0.dbgpause().read().0,
            watchdog_before,
            dwt,
            demcr
        );
    }
    // CLIPPY-LOCAL L004 — Defmt guards the module path before indexing.
    #[cfg_attr(
        filter_pico2_info,
        expect(
            clippy::missing_asserts_for_indexing,
            reason = "The generated defmt path check first bounds the prefix"
        )
    )]
    {
        defmt::info!(
            "BENCHXIP1,{},{},{},{}",
            pac::XIP_CTRL.ctrl().read().0,
            pac::QMI.mem(0).timing().read().0,
            pac::QMI.mem(0).rfmt().read().0,
            pac::QMI.mem(0).rcmd().read().0
        );
    }
}

/// Emits populated `samples` in kernel order, then the suite `result` status and actual sample count.
/// Rejected runs preserve each sample produced before the rejection.
fn report_samples(
    samples: &[Option<Sample>],
    result: Result<(), Error>,
) {
    for sample in samples.iter().flatten() {
        // CLIPPY-LOCAL D015 — Kernel identity is the shared wire discriminant.
        #[expect(
            clippy::as_conversions,
            reason = "The benchmark Kernel has repr(u8) and is serialized as one byte"
        )]
        let kernel_id = sample.kind as u8;
        // CLIPPY-LOCAL L005 — Defmt guards the module path before indexing.
        #[cfg_attr(
            filter_pico2_info,
            expect(
                clippy::missing_asserts_for_indexing,
                reason = "The generated defmt path check first bounds the prefix"
            )
        )]
        {
            defmt::info!(
                "BENCH1,{},{},{},{},{},{},{}",
                kernel_id,
                ITERATIONS,
                sample.before.wall_us,
                sample.after.wall_us,
                sample.after.cycles.wrapping_sub(sample.before.cycles),
                sample.checksum,
                sample.status
            );
        }
    }
    // CLIPPY-LOCAL L006 — Defmt guards the module path before indexing.
    #[cfg_attr(
        filter_pico2_info,
        expect(
            clippy::missing_asserts_for_indexing,
            reason = "The generated defmt path check first bounds the prefix"
        )
    )]
    {
        defmt::info!(
            "BENCHEND1,{},{}",
            result.err().map_or(0, status_code),
            u32::from_le_bytes(samples.iter().flatten().count().to_le_bytes())
        );
    }
}
