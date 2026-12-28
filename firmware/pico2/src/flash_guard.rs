//! Shared RP2350 flash preconditions. Callers own park/resume and region policy.
//!
//! Retain sole peripheral ownership and the
//! maintenance barrier until each synchronous ROM operation returns. The HAL
//! parks core1 before taking its critical section; an outer critical section can
//! deadlock that handshake. ROM stalls are bounded only by the armed watchdog.
//! See the [RP2350 flash API](https://datasheets.raspberrypi.com/rp2350/rp2350-datasheet.pdf)
//! and [Pico 2 W flash hardware](https://datasheets.raspberrypi.com/picow/pico-2-w-datasheet.pdf).
//!
//! # Examples
//!
//! This diagnostic requires privileged core 0 thread mode with interrupts enabled.
//! The observations alone never grant permission to erase or program.
//!
//! ```no_run
//! use dashboard_pico2::flash_guard::{core1_ready, interrupt_ready};
//! assert!(interrupt_ready(), "interrupts unmasked");
//! assert!(
//!     !core1_ready(),
//!     "core 0 cannot acknowledge on behalf of core 1"
//! );
//! ```
use core::fmt;

use cortex_m::peripheral::NVIC;
use dashboard_core::discovery::capture_store::FLASH_OFFSET as CAPTURE_START;
use dashboard_core::settings::region::BASE as SETTINGS_START;
use embassy_rp::flash::{Blocking, Error as FlashError, Flash};
use embassy_rp::pac::otp_data::regs::FlashDevinfo;
use embassy_rp::pac::pads::vals::VoltageSelect;
use embassy_rp::peripherals::FLASH;
use embassy_rp::{Peri, pac, rom_data};

#[derive(Clone, Copy, Debug)]
/// Rejected precondition or underlying HAL failure; rejection does not authorize retry without rechecking.
///
/// # Examples
///
/// This conversion requires the RP2350 HAL and preserves its wrong-core failure.
///
/// ```no_run
/// use dashboard_pico2::flash_guard::Error;
/// use embassy_rp::flash::Error as FlashError;
/// assert!(
///     matches!(
///         Error::from(FlashError::InvalidCore),
///         Error::Hardware(FlashError::InvalidCore)
///     ),
///     "retain the HAL cause"
/// );
/// ```
pub enum Error {
    /// Unoptimized builds have no qualified RAM flash-operation artifact.
    DebugBuild,
    /// Wrong core, masked interrupts, exception context, or inactive watchdog.
    Context,
    /// Unsupported QSPI mux, voltage, chip-select, or boot-configured capacity.
    Configuration,
    /// Direct QMI/streaming is active or the reserved range lacks identity mapping.
    Mapping,
    /// JEDEC response differs from the qualified EF/40/16 chip identity.
    Identity(
        /// Wire order: manufacturer, memory type, capacity. The HAL discards
        /// the command byte before packing these three bytes into a u32.
        [u8; 3],
    ),
    /// Boot qualification has not completed successfully.
    Unqualified,
    /// A participating peripheral, DMA channel, or owner is not quiescent.
    Busy,
    /// Empty, overflowing, out-of-region, or improperly aligned operation.
    Range,
    /// Program page is not wholly inside the admitted SRAM range.
    RamBuffer,
    /// Caller did not supply a currently valid maintenance permission.
    Permit,
    /// HAL rejected or failed the flash operation.
    Hardware(
        /// Original HAL failure, retained without reinterpretation.
        FlashError,
    ),
}
// Keep the diagnostic spelling and both payloads without the derive's
// unreachable formatter and its generated module-path indexing. Use the
// supported writer API, never the macro's private tag or data encoders.
impl defmt::Format for Error {
    /// Writes one flash error to `fmt`, preserving JEDEC byte order or the HAL cause.
    /// No flash access, allocation or second attempt occurs during formatting.
    ///
    /// See the [defmt formatter contract](https://defmt.ferrous-systems.com/format).
    #[inline]
    fn format(
        &self,
        fmt: defmt::Formatter<'_>,
    ) {
        match *self {
            Self::DebugBuild => defmt::write!(fmt, "DebugBuild"),
            Self::Context => defmt::write!(fmt, "Context"),
            Self::Configuration => defmt::write!(fmt, "Configuration"),
            Self::Mapping => defmt::write!(fmt, "Mapping"),
            Self::Identity(bytes) => defmt::write!(fmt, "Identity({=?})", bytes),
            Self::Unqualified => defmt::write!(fmt, "Unqualified"),
            Self::Busy => defmt::write!(fmt, "Busy"),
            Self::Range => defmt::write!(fmt, "Range"),
            Self::RamBuffer => defmt::write!(fmt, "RamBuffer"),
            Self::Permit => defmt::write!(fmt, "Permit"),
            Self::Hardware(cause) => defmt::write!(fmt, "Hardware({=?})", cause),
        }
    }
}

impl From<FlashError> for Error {
    /// Returns `error` wrapped as a hardware failure without changing its cause.
    #[inline]
    fn from(error: FlashError) -> Self { Self::Hardware(error) }
}

#[derive(Clone, Copy, Debug)]
/// Immutable write partition within the conservative first 2 MiB of flash.
///
/// # Examples
///
/// At probe boot, settings offsets are outside the capture partition. Requires the RP2350 singleton.
///
/// ```no_run
/// use dashboard_pico2::flash_guard::{CheckedFlash, Error, Region};
/// use dashboard_pico2::settings::region::BASE;
/// use embassy_rp::config::Config;
/// use embassy_rp::init;
/// let board = init(Config::default());
/// let mut flash = CheckedFlash::new(board.FLASH, Region::Captures);
///
/// assert!(
///     matches!(flash.read(BASE, &mut [0_u8]), Err(Error::Range)),
///     "settings are outside the probe journal"
/// );
/// ```
pub enum Region {
    /// Final two 4 KiB sectors used by the dashboard preferences journal.
    Settings,
    /// Probe-only 96 KiB capture journal immediately before settings.
    Captures,
}
impl Region {
    /// Returns this partition's physical byte offsets as a half-open `(start, end)`.
    const fn bounds(self) -> (u32, u32) {
        match self {
            Self::Settings => (SETTINGS_START, 0x0020_0000),
            Self::Captures => (CAPTURE_START, SETTINGS_START),
        }
    }

    /// Returns whether nonempty `length` bytes starting at physical `offset` fit
    /// wholly in this region; conversion and end-address overflow reject the range.
    fn admits(
        self,
        offset: u32,
        length: usize,
    ) -> bool {
        let (start, end) = self.bounds();
        length != 0
            && offset >= start
            && u32::try_from(length)
                .ok()
                .and_then(|len| offset.checked_add(len))
                .is_some_and(|limit| limit <= end)
    }
}

/// Returns whether the current core is in thread mode with PRIMASK/FAULTMASK
/// clear and BASEPRI zero, so HAL lockout acknowledgements can run.
///
/// # Examples
///
/// Requires privileged ARM thread mode with all interrupt masks clear, before maintenance.
///
/// ```no_run
/// use dashboard_pico2::flash_guard::interrupt_ready;
/// assert!(
///     interrupt_ready(),
///     "lockout requires interruptible thread mode"
/// );
/// ```
#[must_use = "Keep interrupts available for the multicore pause handshake."]
#[inline]
pub fn interrupt_ready() -> bool {
    use cortex_m::peripheral::SCB;
    use cortex_m::peripheral::scb::VectActive;
    use cortex_m::register::{basepri, faultmask, primask};
    SCB::vect_active() == VectActive::ThreadMode
        && primask::read().is_active()
        && faultmask::read().is_active()
        && basepri::read() == 0
}
/// Returns whether core1 can receive the secure FIFO lockout IRQ now.
/// This does not park the core or establish ownership of any peripheral.
///
/// # Examples
///
/// Requires execution on RP2350 core 0, which cannot certify the peer IRQ.
///
/// ```no_run
/// use dashboard_pico2::flash_guard::core1_ready;
/// assert!(!core1_ready(), "only core1 can provide this observation");
/// ```
#[must_use = "Core 1 must be able to acknowledge the pause request."]
#[inline]
pub fn core1_ready() -> bool {
    pac::SIO.cpuid().read() == 1 && interrupt_ready() && NVIC::is_enabled(pac::Interrupt::SIO_IRQ_FIFO)
}
/// Returns whether I2C0 reports no bus/master activity, empty TX, and no RX data.
/// A future completing with an error alone is insufficient evidence of this state.
///
/// # Examples
///
/// On the board, require the input owner to finish its transaction and drain RX before parking.
///
/// ```no_run
/// use dashboard_pico2::flash_guard::i2c_idle;
/// assert!(
///     i2c_idle(),
///     "wait for an idle I2C controller with empty FIFOs"
/// );
/// ```
#[must_use = "Do not enter flash maintenance while the bus is active."]
#[inline]
pub fn i2c_idle() -> bool {
    let status = pac::I2C0.ic_status().read();
    !status.activity() && !status.mst_activity() && status.tfe() && !status.rfne()
}

/// Caller-owned barrier observations rechecked alongside live hardware state.
///
/// # Examples
///
/// Requires the RP2350 flash singleton before qualification. The owner rejects writes.
/// Neither a parked display nor a parked radio replaces the maintenance grant.
///
/// ```no_run
/// use dashboard_pico2::flash_guard::{CheckedFlash, Error, Region, WriteConditions};
/// use dashboard_pico2::settings::region::BASE;
/// use embassy_rp::config::Config;
/// use embassy_rp::init;
/// let board = init(Config::default());
/// let mut flash = CheckedFlash::new(board.FLASH, Region::Settings);
/// let conditions = WriteConditions {
///     maintenance_valid: false,
///     display_idle: true,
///     radio_idle: true,
/// };
/// assert!(
///     matches!(flash.erase(BASE, conditions), Err(Error::Unqualified)),
///     "reject before touching flash"
/// );
/// ```
#[derive(Debug)]
pub struct WriteConditions {
    /// Current request generation is admitted and still within its write deadline.
    pub maintenance_valid: bool,
    /// No display request or affine framebuffer transfer remains outstanding.
    pub display_idle: bool,
    /// Radio owner is parked between complete bus operations, or radio is absent.
    pub radio_idle: bool,
}
// Conditions are live observations, not a reusable grant. Each operation
// consumes the caller's snapshot and rechecks the physical preconditions.
impl !Copy for WriteConditions {}

/// Sole core0 flash handle with immutable partition and successful-qualification latch.
///
/// # Examples
///
/// Requires exclusive RP2350 initialization. An empty destination fails before the read.
///
/// ```no_run
/// use dashboard_pico2::flash_guard::{CheckedFlash, Error, Region};
/// use dashboard_pico2::settings::region::BASE;
/// use embassy_rp::config::Config;
/// use embassy_rp::init;
/// let board = init(Config::default());
/// let mut flash = CheckedFlash::new(board.FLASH, Region::Settings);
///
/// assert!(
///     matches!(flash.read(BASE, &mut []), Err(Error::Range)),
///     "zero-length read"
/// );
/// ```
pub struct CheckedFlash {
    /// Blocking HAL handle; its operations own the core1/XIP lockout sequence.
    flash: Flash<'static, FLASH, Blocking, 0x0020_0000>,
    /// Physical byte range admitted for every read and mutation.
    region: Region,
    /// Set only after successful JEDEC and mapping checks; false at construction.
    qualified: bool,
}
impl fmt::Debug for CheckedFlash {
    /// Return the formatting result for software metadata without touching QMI.
    ///
    /// # Errors
    /// Forward any error from the output sink `f`.
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("CheckedFlash")
            .field("region", &self.region)
            .field("qualified", &self.qualified)
            .finish_non_exhaustive()
    }
}
impl CheckedFlash {
    /// Consumes exclusive `peripheral` ownership and fixes `region`; returns an
    /// unqualified handle without probing, reading, erasing, or programming flash.
    ///
    /// # Examples
    ///
    /// Requires exclusive RP2350 startup. Constructing the handle does not qualify it.
    ///
    /// ```no_run
    /// use dashboard_pico2::flash_guard::{CheckedFlash, Error, Region};
    /// use dashboard_pico2::settings::region::BASE;
    /// use embassy_rp::config::Config;
    /// use embassy_rp::init;
    /// let board = init(Config::default());
    /// let mut flash = CheckedFlash::new(board.FLASH, Region::Settings);
    ///
    /// assert!(
    ///     matches!(flash.read(BASE, &mut [0_u8]), Err(Error::Unqualified)),
    ///     "not yet qualified"
    /// );
    /// ```
    #[must_use = "Retain the region-bound flash owner and qualify it before use."]
    #[inline]
    pub fn new(
        peripheral: Peri<'static, FLASH>,
        region: Region,
    ) -> Self {
        Self {
            flash: Flash::new_blocking(peripheral),
            region,
            qualified: false,
        }
    }

    /// Qualifies before core1/peripheral startup, with the watchdog armed.
    /// Returns the 24-bit JEDEC ID (`0x00EF_4016`) and latches admission on success.
    /// Rejects debug builds, context/configuration/mapping, DMA activity or another
    /// identity. Capacity metadata is configured state, not a physical measurement.
    /// The synchronous probe can fail-stop in SRAM until watchdog reset.
    ///
    /// # Errors
    /// Every failure clears prior qualification. Do not retry during live traffic.
    ///
    /// # Examples
    ///
    /// Requires stock board startup before core 1 or peripheral activity. The watchdog bounds a stalled probe.
    ///
    /// ```no_run
    /// use dashboard_pico2::flash_guard::{CheckedFlash, Error, Region};
    /// use dashboard_pico2::recovery_watchdog::RecoveryWatchdog;
    /// use dashboard_pico2::settings::region::BASE;
    /// use embassy_rp::config::Config;
    /// use embassy_rp::init;
    /// let board = init(Config::default());
    /// let mut flash = CheckedFlash::new(board.FLASH, Region::Settings);
    ///
    /// let _watchdog = RecoveryWatchdog::start(board.WATCHDOG);
    /// let qualification = flash.qualify();
    /// if let Ok(id) = qualification {
    ///     assert_eq!(id, 0x00EF_4016, "qualified JEDEC identity");
    /// }
    /// assert_eq!(
    ///     qualification.is_err(),
    ///     matches!(flash.read(BASE, &mut [0_u8]), Err(Error::Unqualified)),
    ///     "failed qualification revokes read admission"
    /// );
    /// ```
    #[inline]
    pub fn qualify(&mut self) -> Result<u32, Error> {
        // A failed second qualification must revoke the earlier admission.
        self.qualified = false;
        if cfg!(debug_assertions) {
            return Err(Error::DebugBuild);
        }
        Self::context()?;
        Self::configuration()?;
        self.mapping()?;
        if !pac::WATCHDOG.ctrl().read().enable() || !pac::TICKS.watchdog_ctrl().read().running() {
            return Err(Error::Context);
        }
        if (0..16).any(|n| pac::DMA.ch(n).ctrl_trig().read().busy()) {
            return Err(Error::Busy);
        }
        let id = self.flash.blocking_jedec_id()?;
        if id != 0x00EF_4016 {
            let [reserved, maker, kind, capacity] = id.to_be_bytes();
            if reserved != 0 {
                return Err(Error::Configuration);
            }
            return Err(Error::Identity([maker, kind, capacity]));
        }
        self.mapping()?;
        self.qualified = true;
        Ok(id)
    }

    /// Returns success only on core0 in interruptible thread mode.
    ///
    /// # Errors
    /// Reject core1, an exception or an interrupt mask that could block lockout.
    fn context() -> Result<(), Error> {
        if pac::SIO.cpuid().read() != 0 || !interrupt_ready() {
            return Err(Error::Context);
        }
        Ok(())
    }

    /// Returns success for the admitted 3.3 V QSPI mux and boot flash metadata;
    /// malformed ROM replies, configured CS1, and unsupported capacity reject it.
    ///
    /// # Errors
    /// Reject a changed QSPI configuration, unsupported ROM response or incompatible chip-select sizes.
    fn configuration() -> Result<(), Error> {
        if pac::PADS_QSPI.voltage_select().read().voltage_select() != VoltageSelect::_3V3
            || (2..8).any(|i| pac::IO_QSPI.gpio(i).ctrl().read().0 != 0)
        {
            return Err(Error::Configuration);
        }
        let mut words = [0_u32; 2];
        // Configured BOOTRAM metadata, not a measurement of flash capacity.
        // SAFETY: two aligned, writable u32 words live through this synchronous
        // ROM call. The length is in words and flag 8 requests FLASH_DEVINFO.
        let count = unsafe { rom_data::get_sys_info(words.as_mut_ptr(), words.len(), 8) };
        let [supported, device] = words;
        if count != 2_i32 || supported != 8 {
            return Err(Error::Configuration);
        }
        // The ROM supplies a word. FLASH_DEVINFO is the low halfword,
        // with CS0_SIZE in bits 11:8 and CS1_SIZE in bits 15:12.
        let [low, high, _, _] = device.to_le_bytes();
        let info = FlashDevinfo(u16::from_le_bytes([low, high]));
        if info.cs1_size().to_bits() != 0 || !(9..=12).contains(&info.cs0_size().to_bits()) {
            return Err(Error::Configuration);
        }
        Ok(())
    }

    /// Returns success only when direct/streaming access is inactive and both
    /// endpoints of this handle's region map to identical storage addresses.
    ///
    /// # Errors
    /// Reject a live direct or streaming path, a short or relocated mapping, or either failed ROM translation.
    fn mapping(&self) -> Result<(), Error> {
        let direct = pac::QMI.direct_csr().read();
        let map = pac::QMI.atrans(0).read();
        if direct.en()
            || direct.assert_cs0n()
            || direct.assert_cs1n()
            || direct.auto_cs0n()
            || direct.auto_cs1n()
            || !direct.txempty()
            || !direct.rxempty()
            || map.base() != 0
            || map.size() < 0x200
            || pac::XIP_CTRL.stream_ctr().read().0 != 0
        {
            return Err(Error::Mapping);
        }
        let (start, end) = self.region.bounds();
        // Both immutable regions are nonempty and bounded by the first 2 MiB.
        let first = 0x1000_0000_u32.strict_add(start);
        let last = 0x1000_0000_u32.strict_add(end.strict_sub(1));
        for address in [first, last] {
            // SAFETY: the boot owner or the maintenance barrier excludes
            // concurrent QMI remapping. The checked CS0 window covers both
            // endpoints. The ROM translates the address without reading data.
            let mapped = unsafe { rom_data::flash_runtime_to_storage_addr(address) };
            if u32::try_from(mapped) != Ok(address) {
                return Err(Error::Mapping);
            }
        }
        Ok(())
    }

    /// Returns success after rechecking qualification, core0 context and mapping,
    /// or the first rejected precondition, without touching payload bytes.
    ///
    /// # Errors
    /// Reject an unqualified handle, unsuitable execution context or changed XIP mapping.
    fn check_read(&self) -> Result<(), Error> {
        if !self.qualified {
            return Err(Error::Unqualified);
        }
        Self::context()?;
        self.mapping()
    }

    /// Returns success when `conditions` and all live bus and DMA observations admit
    /// mutation; it neither acquires the barrier nor cancels active operations.
    ///
    /// # Errors
    /// Reject failed read checks, expired permission, incompatible configuration or an active owner or peripheral.
    fn check_write(
        &self,
        conditions: WriteConditions,
    ) -> Result<(), Error> {
        self.check_read()?;
        if !conditions.maintenance_valid {
            return Err(Error::Permit);
        }
        Self::configuration()?;
        let spi = pac::SPI0.sr().read();
        if !conditions.owners_idle()
            || (0..16).any(|n| pac::DMA.ch(n).ctrl_trig().read().busy())
            || pac::DMA.ch(0).ctrl_trig().read().chain_to() != 0
            || spi.bsy()
            || !spi.tfe()
            || !i2c_idle()
            || pac::SIO.gpio_out(0).value().read() & (1_u32 << 17_u32) == 0
        {
            return Err(Error::Busy);
        }
        Ok(())
    }

    /// Copies flash at physical `offset` into nonempty `bytes` after region and
    /// read checks. Returns a range/precondition/HAL error; success fills the slice.
    ///
    /// # Errors
    /// Reject an empty or out-of-partition destination range before accessing flash. Propagate read checks and HAL
    /// errors.
    ///
    /// # Examples
    ///
    /// The settings partition cannot read past the final byte. Requires the RP2350 singleton.
    ///
    /// ```no_run
    /// use dashboard_pico2::flash_guard::{CheckedFlash, Error, Region};
    /// use dashboard_pico2::settings::region::BASE;
    /// use embassy_rp::config::Config;
    /// use embassy_rp::init;
    /// let board = init(Config::default());
    /// let mut flash = CheckedFlash::new(board.FLASH, Region::Settings);
    ///
    /// assert!(
    ///     matches!(flash.read(0x001F_FFFF, &mut [0_u8; 2]), Err(Error::Range)),
    ///     "read crosses the exclusive end"
    /// );
    /// assert!(
    ///     matches!(flash.read(BASE, &mut [0_u8]), Err(Error::Unqualified)),
    ///     "valid range still needs qualification"
    /// );
    /// ```
    // Keep this shared guard out of the adapters' call frames on Cortex-M33.
    #[inline(never)]
    pub fn read(
        &mut self,
        offset: u32,
        bytes: &mut [u8],
    ) -> Result<(), Error> {
        if !self.region.admits(offset, bytes.len()) {
            return Err(Error::Range);
        }
        self.check_read()?;
        self.flash.blocking_read(offset, bytes).map_err(Error::from)
    }

    /// Programs the 256-byte SRAM `bytes` page at aligned physical `offset` when
    /// `conditions` still admit mutation. Returns precondition/HAL errors; this
    /// does not erase, verify readback, or atomically commit a journal record.
    /// Retain the maintenance barrier throughout the synchronous ROM call.
    ///
    /// # Errors
    /// Reject a misaligned or out-of-range page, failed maintenance checks or a source outside lower SRAM.
    /// A HAL error cannot roll back programmed bits. Verify the journal separately.
    ///
    /// # Examples
    ///
    /// Requires the RP2350 singleton. The fresh handle rejects even an aligned page.
    ///
    /// ```no_run
    /// use dashboard_pico2::flash_guard::{CheckedFlash, Error, Region, WriteConditions};
    /// use dashboard_pico2::settings::region::BASE;
    /// use embassy_rp::config::Config;
    /// use embassy_rp::init;
    /// let board = init(Config::default());
    /// let mut flash = CheckedFlash::new(board.FLASH, Region::Settings);
    /// let conditions = WriteConditions {
    ///     maintenance_valid: false,
    ///     display_idle: false,
    ///     radio_idle: false,
    /// };
    ///
    /// assert!(
    ///     matches!(
    ///         flash.program(BASE, &[0xFF; 256], conditions),
    ///         Err(Error::Unqualified)
    ///     ),
    ///     "no page is programmed"
    /// );
    /// ```
    #[inline]
    pub fn program(
        &mut self,
        offset: u32,
        bytes: &[u8; 256],
        conditions: WriteConditions,
    ) -> Result<(), Error> {
        if !offset.is_multiple_of(256) || !self.region.admits(offset, bytes.len()) {
            return Err(Error::Range);
        }
        self.check_write(conditions)?;
        let start = bytes.as_ptr().addr();
        if !(0x2000_0000..0x2008_0000).contains(&start)
            || start.checked_add(bytes.len()).is_none_or(|end| end > 0x2008_0000)
        {
            return Err(Error::RamBuffer);
        }
        // The HAL rechecks the actual slice's complete SRAM extent and page geometry;
        // its dedicated path needs no partial-page scratch buffer.
        self.flash.blocking_write_ram(offset, bytes).map_err(Error::from)
    }

    /// Erases one 4096-byte sector at aligned physical `offset` when `conditions`
    /// admit mutation. Returns precondition/HAL errors; no readback is performed.
    /// Once ROM work starts, async cancellation cannot bound or undo the erase.
    ///
    /// # Errors
    /// Reject misaligned or out-of-range sectors, failed maintenance checks or a HAL error.
    /// A started erase has no rollback or automatic verification.
    ///
    /// # Examples
    ///
    /// Requires the RP2350 singleton. The range check rejects this unaligned address before erasing.
    ///
    /// ```no_run
    /// use dashboard_pico2::flash_guard::{CheckedFlash, Error, Region, WriteConditions};
    /// use dashboard_pico2::settings::region::BASE;
    /// use embassy_rp::config::Config;
    /// use embassy_rp::init;
    /// let board = init(Config::default());
    /// let mut flash = CheckedFlash::new(board.FLASH, Region::Settings);
    /// let conditions = WriteConditions {
    ///     maintenance_valid: false,
    ///     display_idle: false,
    ///     radio_idle: false,
    /// };
    ///
    /// assert!(
    ///     matches!(
    ///         flash.erase(BASE.strict_add(1), conditions),
    ///         Err(Error::Range)
    ///     ),
    ///     "never erase across sector boundaries"
    /// );
    /// ```
    // Let the utility fuse the erase path with the maintenance owner. An
    // extra out-of-line erase frame exceeds the probe's non-radio budget.
    #[inline]
    pub fn erase(
        &mut self,
        offset: u32,
        conditions: WriteConditions,
    ) -> Result<(), Error> {
        if !offset.is_multiple_of(4096) || !self.region.admits(offset, 4096) {
            return Err(Error::Range);
        }
        self.check_write(conditions)?;
        self.flash
            .blocking_erase(offset, offset.strict_add(4096))
            .map_err(Error::from)
    }
}

impl WriteConditions {
    /// Consume the one-shot snapshot and return whether both bus owners have parked.
    /// The caller checks permission first, then samples the physical peripherals separately.
    const fn owners_idle(self) -> bool { self.display_idle && self.radio_idle }
}
