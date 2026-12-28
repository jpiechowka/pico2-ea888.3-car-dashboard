//! RP2350-only boundary for the locked HAL's RP2040 WDSEL mask.
//!
//! # Examples
//!
//! Requires exclusive Pico 2 W startup and a live supervisor after the first feed.
//! The timer will reset the board if the supervisor stops.
//!
//! ```no_run
//! use dashboard_pico2::recovery_watchdog::RecoveryWatchdog;
//! use embassy_rp::config::Config;
//! let board = embassy_rp::init(Config::default());
//! let mut owner = RecoveryWatchdog::start(board.WATCHDOG);
//! let before = owner.boot_evidence();
//! owner.feed();
//! assert_eq!(
//!     owner.boot_evidence(),
//!     before,
//!     "feeding preserves boot evidence"
//! );
//! ```
use core::{array, fmt, mem};

use cortex_m::asm;
use dashboard_core::health::reset::{BootEvidence, RecoveryCause, ResetRecord, boot_type_from_sys_info};
use embassy_rp::clocks::clk_ref_freq;
use embassy_rp::pac::psm::regs::Wdsel;
use embassy_rp::peripherals::WATCHDOG;
use embassy_rp::rom_data::rom_table_lookup;
use embassy_rp::watchdog::Watchdog;
use embassy_rp::{Peri, pac};
use embassy_time::{Duration, Instant};

/// Exclusive core0 watchdog owner with boot evidence and a retained last-stage record.
///
/// # Examples
///
/// Requires a Pico 2 W boot context. This starts the watchdog and will reset the board without supervision.
///
/// ```no_run
/// use dashboard_pico2::recovery_watchdog::RecoveryWatchdog;
/// use embassy_rp::config::Config;
/// use embassy_rp::pac;
/// let board = embassy_rp::init(Config::default());
/// let reason = pac::WATCHDOG.reason().read().0;
/// let owner = RecoveryWatchdog::start(board.WATCHDOG);
/// assert_eq!(
///     owner.boot_evidence().raw_reason,
///     reason,
///     "pre-start evidence retained"
/// );
/// assert_eq!(
///     pac::PSM.wdsel().read().0,
///     0x01FF_FFF3,
///     "both oscillators excluded"
/// );
/// ```
pub struct RecoveryWatchdog {
    /// HAL timer handle; only `feed` is used after the corrected RP2350 start.
    watchdog: Watchdog,
    /// Immutable raw reset/ROM/scratch evidence captured before this boot writes it.
    boot: BootEvidence,
    /// This boot's last supervised stage/time or first recorded failure.
    current: ResetRecord,
}

impl fmt::Debug for RecoveryWatchdog {
    /// Return an owner summary without polling hardware or changing pin levels.
    ///
    /// # Errors
    /// Forward any error writing to `f`.
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("RecoveryWatchdog")
            .field("boot", &self.boot)
            .field("current", &self.current)
            .finish_non_exhaustive()
    }
}

impl RecoveryWatchdog {
    /// Consume `peripheral` and return the exclusive feeding owner on core 0.
    ///
    /// Capture the previous reset reason and scratch before starting the 15-second
    /// boot watchdog. Correct the RP2040 mask written by Embassy RP 0.10.0 before
    /// any suspension or core 1 launch. Read the ROM boot type before replacing the
    /// retained record. TIMER alone cannot distinguish expiry from a ROM reboot.
    ///
    /// # Panics
    ///
    /// Stop initialization if the reset mask, enabled or running state, debug
    /// pause flags or integral 1 MHz tick configuration fail readback.
    ///
    /// # Examples
    ///
    /// Requires exclusive Pico 2 W boot ownership. Starting the watchdog will reset an unsupervised board.
    ///
    /// ```no_run
    /// use dashboard_pico2::recovery_watchdog::RecoveryWatchdog;
    /// use embassy_rp::config::Config;
    /// use embassy_rp::pac;
    /// let board = embassy_rp::init(Config::default());
    /// let reason = pac::WATCHDOG.reason().read().0;
    /// let owner = RecoveryWatchdog::start(board.WATCHDOG);
    /// assert_eq!(
    ///     owner.boot_evidence().raw_reason,
    ///     reason,
    ///     "pre-start evidence retained"
    /// );
    /// assert_eq!(
    ///     pac::PSM.wdsel().read().0,
    ///     0x01FF_FFF3,
    ///     "both oscillators excluded"
    /// );
    /// ```
    #[must_use = "retain the watchdog owner for supervision"]
    #[inline]
    pub fn start(peripheral: Peri<'static, WATCHDOG>) -> Self {
        let mut watchdog = Watchdog::new(peripheral);
        let raw_reason = pac::WATCHDOG.reason().read().0;
        let scratch = array::from_fn(|index| watchdog.get_scratch(index));
        watchdog.pause_on_debug(false);
        watchdog.start(Duration::from_secs(15));
        // RP2350 PSM.WDSEL has bits 0..24; ROSC/XOSC are bits 2/3.
        // SDK-equivalent mask, corrected immediately after HAL start and before
        // any await, logging or core1 launch. Do not call HAL start/trigger_reset
        // again: both overwrite this register with the RP2040 mask in 0.10.0.
        let mut select = Wdsel(0x01FF_FFFF);
        select.set_rosc(false);
        select.set_xosc(false);
        pac::PSM.wdsel().write_value(select);
        assert_eq!(pac::PSM.wdsel().read().0, 0x01FF_FFF3, "RP2350 watchdog reset mask");
        let tick = pac::TICKS.watchdog_ctrl().read();
        assert!(tick.enable() && tick.running(), "watchdog tick is not running");
        let control = pac::WATCHDOG.ctrl().read();
        assert!(control.enable(), "watchdog is disabled");
        assert!(
            !control.pause_dbg0() && !control.pause_dbg1() && !control.pause_jtag(),
            "watchdog debug pause"
        );
        let reference_hz = clk_ref_freq();
        assert!(
            reference_hz >= 1_000_000 && reference_hz.is_multiple_of(1_000_000),
            "watchdog reference clock"
        );
        assert_eq!(
            pac::TICKS.watchdog_cycles().read().0,
            reference_hz.strict_div(1_000_000),
            "watchdog tick must be 1 MHz"
        );
        let boot = BootEvidence::capture(raw_reason, rom_boot_type(), scratch);
        let mut owner = Self {
            watchdog,
            boot,
            current: ResetRecord::booting(),
        };
        owner.persist_record();
        owner
    }

    /// Records the current boot-relative millisecond supervision observation and
    /// reloads a two-second deadline; the retained time is not a future reset time.
    ///
    /// # Examples
    ///
    /// Requires exclusive Pico 2 W boot ownership. Starting the watchdog will reset an unsupervised board.
    ///
    /// ```no_run
    /// use dashboard_pico2::recovery_watchdog::RecoveryWatchdog;
    /// use embassy_rp::config::Config;
    /// use embassy_rp::pac;
    /// let board = embassy_rp::init(Config::default());
    /// let reason = pac::WATCHDOG.reason().read().0;
    /// let mut owner = RecoveryWatchdog::start(board.WATCHDOG);
    /// assert_eq!(
    ///     owner.boot_evidence().raw_reason,
    ///     reason,
    ///     "pre-start evidence retained"
    /// );
    /// assert_eq!(
    ///     pac::PSM.wdsel().read().0,
    ///     0x01FF_FFF3,
    ///     "both oscillators excluded"
    /// );
    /// owner.feed();
    /// assert!(
    ///     pac::WATCHDOG.ctrl().read().time() <= 2_000_000,
    ///     "two seconds at 1 MHz"
    /// );
    /// assert_eq!(
    ///     owner.boot_evidence().raw_reason,
    ///     reason,
    ///     "feed preserves startup evidence"
    /// );
    /// ```
    #[inline]
    pub fn feed(&mut self) {
        let previous = self.current;
        self.current.supervised(Instant::now().as_millis());
        if self.current != previous {
            self.persist_record();
        }
        self.watchdog.feed(Duration::from_secs(2));
    }

    /// Returns the pre-start reset evidence without rereading mutable scratch state.
    ///
    /// # Examples
    ///
    /// Requires exclusive Pico 2 W boot ownership. Starting the watchdog will reset an unsupervised board.
    ///
    /// ```no_run
    /// use dashboard_pico2::recovery_watchdog::RecoveryWatchdog;
    /// use embassy_rp::config::Config;
    /// use embassy_rp::pac;
    /// let board = embassy_rp::init(Config::default());
    /// let reason = pac::WATCHDOG.reason().read().0;
    /// let owner = RecoveryWatchdog::start(board.WATCHDOG);
    /// assert_eq!(
    ///     RecoveryWatchdog::boot_evidence(&owner).raw_reason,
    ///     reason,
    ///     "pre-start evidence retained"
    /// );
    /// assert_eq!(
    ///     pac::PSM.wdsel().read().0,
    ///     0x01FF_FFF3,
    ///     "both oscillators excluded"
    /// );
    /// ```
    #[inline]
    #[must_use = "inspect the pre-start reset observations"]
    pub const fn boot_evidence(&self) -> BootEvidence { self.boot }

    /// Returns the conservative classification label derived from captured boot evidence.
    ///
    /// # Examples
    ///
    /// Requires exclusive Pico 2 W boot ownership. Starting the watchdog will reset an unsupervised board.
    ///
    /// ```no_run
    /// use dashboard_pico2::recovery_watchdog::RecoveryWatchdog;
    /// use embassy_rp::config::Config;
    /// use embassy_rp::pac;
    /// let board = embassy_rp::init(Config::default());
    /// let reason = pac::WATCHDOG.reason().read().0;
    /// let owner = RecoveryWatchdog::start(board.WATCHDOG);
    /// assert_eq!(
    ///     owner.boot_evidence().raw_reason,
    ///     reason,
    ///     "pre-start evidence retained"
    /// );
    /// assert_eq!(
    ///     pac::PSM.wdsel().read().0,
    ///     0x01FF_FFF3,
    ///     "both oscillators excluded"
    /// );
    /// assert_eq!(
    ///     RecoveryWatchdog::reset_label(&owner),
    ///     owner.boot_evidence().label(),
    ///     "classification uses the retained boot"
    /// );
    /// ```
    #[inline]
    #[must_use = "display the conservative boot classification"]
    pub const fn reset_label(&self) -> &'static str { self.boot_evidence().label() }

    /// Call before logging or pending forever, while this core0 owner can run.
    /// Records `cause` with the current boot-relative milliseconds, preserving an
    /// already latched failure; does not feed or trigger the watchdog.
    ///
    /// # Examples
    ///
    /// Requires exclusive Pico 2 W boot ownership. Starting the watchdog will reset an unsupervised board.
    ///
    /// ```no_run
    /// use dashboard_pico2::health::reset::{RecoveryCause, ResetRecord, ResetStage};
    /// use dashboard_pico2::recovery_watchdog::RecoveryWatchdog;
    /// use embassy_rp::config::Config;
    /// use embassy_rp::pac;
    /// let board = embassy_rp::init(Config::default());
    /// let reason = pac::WATCHDOG.reason().read().0;
    /// let mut owner = RecoveryWatchdog::start(board.WATCHDOG);
    /// assert_eq!(
    ///     owner.boot_evidence().raw_reason,
    ///     reason,
    ///     "pre-start evidence retained"
    /// );
    /// assert_eq!(
    ///     pac::PSM.wdsel().read().0,
    ///     0x01FF_FFF3,
    ///     "both oscillators excluded"
    /// );
    /// owner.record_failure(RecoveryCause::Input);
    /// owner.record_failure(RecoveryCause::Display);
    /// let retained = [
    ///     pac::WATCHDOG.scratch0().read(),
    ///     pac::WATCHDOG.scratch1().read(),
    ///     pac::WATCHDOG.scratch2().read(),
    ///     pac::WATCHDOG.scratch3().read(),
    /// ];
    /// assert_eq!(
    ///     ResetRecord::decode(retained).map(|record| record.stage),
    ///     Some(ResetStage::Failure(RecoveryCause::Input)),
    ///     "first failure wins"
    /// );
    /// assert_eq!(
    ///     owner.boot_evidence().raw_reason,
    ///     reason,
    ///     "failure preserves startup evidence"
    /// );
    /// ```
    #[inline]
    pub fn record_failure(
        &mut self,
        cause: RecoveryCause,
    ) {
        let previous = self.current;
        self.current.fail(cause, Instant::now().as_millis());
        if self.current != previous {
            self.persist_record();
        }
    }

    /// Writes invalidation, payload and commit to the owned scratch registers with
    /// peripheral ordering barriers. Must not race an RP2350 ROM reboot request.
    ///
    /// An interrupted scratch write must not become a valid retained record. The
    /// host checks this invariant in [`scratch_corruption_and_interrupted_publication_cannot_become_evidence`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/host/tests/reset_evidence.rs).
    fn persist_record(&mut self) {
        // Core0 startup/supervisor owns these writes. RP2350 ROM reboot uses
        // scratch2/3 as parameters and may invalidate this record; never call it
        // concurrently with this owner. The ROM consumes valid scratch4..7
        // vectors before launching us. We never write those vector registers.
        for (index, value) in self.current.scratch_writes() {
            // Order invalidation/payload/commit at the peripheral before a reset.
            asm::dmb();
            self.watchdog.set_scratch(index, value);
        }
        asm::dsb();
    }
}

/// Returns the boot-type byte from a validated secure-Arm ROM GS response, or
/// `None` if the entry/response is unavailable or malformed; performs no reboot.
///
/// A five-word reply must report support for flag 0x40. The host checks the
/// decoder with malformed lengths and flags in [`rom_reply_requires_exact_supported_shape_and_preserves_chained_flag`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/host/tests/reset_evidence.rs).
fn rom_boot_type() -> Option<u8> {
    // The locked HAL's function wrapper transmutes lookup results unchecked.
    // Check the secure-Arm GS entry before constructing its function pointer.
    let entry = rom_table_lookup(*b"GS", 0x0004);
    if entry == 0 || entry & 1 == 0 {
        return None;
    }
    let mut words = [0_u32; 5];
    // SAFETY: On this secure RP2350 Arm target the ROM's GS tag with flag
    // 0x0004 identifies get_sys_info. The non-null Thumb entry and C ABI
    // match the locked HAL declaration, with one 32-bit word per argument.
    let get_sys_info: unsafe extern "C" fn(*mut u32, usize, u32) -> i32 = unsafe { mem::transmute(entry) };
    // SAFETY: words is an aligned, exclusively writable five-word array
    // alive throughout this synchronous ROM call. Only BOOT_INFO is requested.
    let status = unsafe { get_sys_info(words.as_mut_ptr(), words.len(), 0x0040) };
    boot_type_from_sys_info(status, words)
}
