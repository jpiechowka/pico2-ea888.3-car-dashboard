// Included once by each explicit binary. Keeping owners in the binary optimization
// unit preserves the reviewed binary-only LLVM policy without applying it to HAL
// dependencies. Core0 owns hardware; core1 owns catalogue/rendering. Only the
// collector entrypoint permits a separately confirmed, finite ECU read sequence.

/// Bounded cross-core messages and atomic progress/fault observations.
pub mod bridge;
/// Affine storage reply-envelope exchange with core1.
pub mod capture_reply;
/// Lossless stage-aware mapping of host/controller failures.
pub mod errors;
/// Bounded standard-service GATT enumeration and allowed reads.
///
pub mod inventory;
/// One flash operation per finite watchdog/owner barrier.
pub mod maintenance;
/// Coherent polling-work, stack sample and transfer-count observations.
///
pub mod metrics;
/// Retained CYW/PIO/DMA and host connection/scan lifecycle.
pub mod radio;
/// Bounded HCI advertisement decoding and raw-report preservation.
pub mod reports;
/// Cancellation ordering and terminal connection evidence publication.
pub mod session;
/// Atomic fault-priority RGB policy with protected recovery.
///
pub mod status;
/// Sole core0 journal owner and read-only USB service.
pub mod storage;
/// Core1 live/saved catalogue state and affine rendering.
pub mod ui;
/// Read-only CDC export with bounded packets and session checks.
///
pub mod usb;
/// Non-wrapping bus-generation fence excluding stale endpoint work.
pub mod usb_session;
include!(concat!(env!("OUT_DIR"), "/probe_identity.rs"));
/// Permanent measured owner-task wrappers and independent supervision.
pub mod tasks;

/// Immutable image-selected behavior and labels, fixed before owners start.
pub mod tool;
use dashboard_core::display::FrameBuffer;
use dashboard_core::health::reset::BootEvidence;
use dashboard_pico2::clock_profile::{REQUESTED_SPI_HZ, clock_config};
use dashboard_pico2::flash_guard::{CheckedFlash, Region};
use dashboard_pico2::memory::core0_stack_bounds;
use dashboard_pico2::recovery_watchdog::RecoveryWatchdog;
use embassy_executor::{Executor, SpawnError, SpawnToken, Spawner};
use embassy_rp::clocks::clk_sys_freq;
use embassy_rp::config::Config;
use embassy_rp::multicore::{Stack, spawn_core1};
use embassy_rp::spi::{Config as SpiConfig, Spi};
use embassy_rp::usb::InterruptHandler as UsbInterrupt;
use embassy_rp::{Peri, binary_info, bind_interrupts, dma, i2c, peripherals, pio};
use static_cell::StaticCell;

pub(crate) use self::tool::{ToolKind, tool_kind};

bind_interrupts!(
/// Core0 display/radio DMA, I2C, PIO radio and USB controller interrupt bindings.
pub struct Irqs {
    DMA_IRQ_0 => dma::InterruptHandler<peripherals::DMA_CH0>, dma::InterruptHandler<peripherals::DMA_CH1>;
    I2C0_IRQ => i2c::InterruptHandler<peripherals::I2C0>;
    PIO0_IRQ_0 => pio::InterruptHandler<peripherals::PIO0>;
    USBCTRL_IRQ => UsbInterrupt<peripherals::USB>;
});

// Each object is taken once before core1 starts; channel ownership is affine.
#[unsafe(no_mangle)]
/// First fixed RGB565 frame; boot constructs its only mutable reference once.
static mut BLE_PROBE_FRAMEBUFFER_0: FrameBuffer = FrameBuffer::new();
#[unsafe(no_mangle)]
/// Second fixed RGB565 frame circulating exclusively through FREE/READY.
static mut BLE_PROBE_FRAMEBUFFER_1: FrameBuffer = FrameBuffer::new();
#[unsafe(no_mangle)]
/// Dedicated aligned 32 KiB core1 stack, borrowed once before core launch.
static mut BLE_PROBE_CORE1_STACK: Stack<0x8000> = Stack::new();
/// One-time core1 thread-mode executor residence.
static CORE1_EXECUTOR: StaticCell<Executor> = StaticCell::new();

/// Submits the unique owner `task` on its local `spawner` without any cross-core handoff.
///
/// # Panics
/// A busy task slot means a second owner was requested at startup. Never continue in that state.
pub(crate) fn spawn_owner<S>(
    spawner: Spawner,
    task: Result<SpawnToken<S>, SpawnError>,
) {
    let started = match task {
        Ok(token) => {
            spawner.spawn(token);
            true
        }
        Err(SpawnError::Busy) => false,
    };
    assert!(started, "probe owner task already started");
}

/// Initializes board clocks/watchdog, qualifies capture flash, transfers both
/// framebuffers and boot evidence to core1, then uses `spawner` for each permanent
/// core0 owner.
///
/// The binary's constant policy selects the tool; identity requires
/// its build feature, checked before hardware access. Returns after owners spawn.
/// Qualification failure leaves capture storage unavailable and latched red.
/// Never pairs or issues an automatic inspection request.
///
/// # Panics
/// Repeated initialization, an unavailable kind or broken ownership invariants
/// prevent startup. Already started owners may have acquired their resources.
fn run(spawner: Spawner) {
    assert!(
        tool_kind() == ToolKind::StandardProbe
            || (tool_kind() == ToolKind::NgmIdentity && cfg!(feature = "ngm-identity"))
            || (tool_kind() == ToolKind::NgmCollector && cfg!(feature = "ngm-collector")),
        "image features do not support this tool"
    );
    let mut config = Config::default();
    config.clocks = clock_config();
    let peripherals = embassy_rp::init(config);
    let watchdog = RecoveryWatchdog::start(peripherals.WATCHDOG);
    let boot = watchdog.boot_evidence();
    if boot.watchdog_fault() {
        bridge::STATUS.record(status::Fault::Watchdog);
    }
    let mut flash = CheckedFlash::new(peripherals.FLASH, Region::Captures);
    if let Err(error) = flash.qualify() {
        bridge::STATUS.record(status::Fault::Storage);
        probe_log!(warn, "probe.capture unavailable: {:?}", error);
    }
    probe_log!(info,
        "Probe boot: CPU={} SPI request={} reset={} tool={=str} inspect={=str}",
        clk_sys_freq(),
        REQUESTED_SPI_HZ,
        watchdog.reset_label(),
        tool_kind().title(),
        tool_kind().inspect_label()
    );
    start_ui(peripherals.CORE1, boot);
    assert!(
        tasks::SUPERVISOR
            .try_send(tasks::SupervisorResources {
                watchdog,
                red: peripherals.PIN_26,
                green: peripherals.PIN_27,
                blue: peripherals.PIN_28,
            })
            .is_ok(),
        "supervisor resources already published"
    );
    spawn_owner(spawner, tasks::probe_supervisor_task());
    spawn_owner(
        spawner,
        tasks::probe_inputs_task(
            peripherals.PIN_12,
            peripherals.PIN_13,
            peripherals.PIN_14,
            peripherals.PIN_15,
        ),
    );
    spawn_owner(spawner, storage::probe_storage_task(flash));
    usb::start(spawner, peripherals.USB);
    let mut i2c_config = i2c::Config::default();
    i2c_config.frequency = 400_000;
    spawn_owner(
        spawner,
        tasks::probe_encoder_task(i2c::I2c::new_async(
            peripherals.I2C0,
            peripherals.PIN_5,
            peripherals.PIN_4,
            Irqs,
            i2c_config,
        )),
    );
    let mut spi_config = SpiConfig::default();
    spi_config.frequency = REQUESTED_SPI_HZ;
    let spi = Spi::new_txonly(
        peripherals.SPI0,
        peripherals.PIN_18,
        peripherals.PIN_19,
        peripherals.DMA_CH0,
        Irqs,
        spi_config,
    );
    spawn_owner(
        spawner,
        tasks::probe_display_task(spi, peripherals.PIN_16, peripherals.PIN_17, peripherals.PIN_20),
    );
    spawn_owner(
        spawner,
        tasks::probe_radio_task(radio::Resources {
            pio: peripherals.PIO0,
            dma: peripherals.DMA_CH1,
            power: peripherals.PIN_23,
            data: peripherals.PIN_24,
            cs: peripherals.PIN_25,
            clock: peripherals.PIN_29,
        }),
    );
}

/// Publishes both framebuffers and immutable `boot` evidence before starting the UI on `core1`.
/// The exclusive core token is taken at boot and cannot be reused for a second launch.
///
/// # Panics
/// A preoccupied frame or boot queue violates one-time initialization.
fn start_ui(
    core1: Peri<'static, peripherals::CORE1>,
    boot: BootEvidence,
) {
    let frame0_ptr = &raw mut BLE_PROBE_FRAMEBUFFER_0;
    // SAFETY: startup runs once before core1 starts. The first buffer subsequently
    // moves only through FREE and READY; no other references are created here.
    let frame0 = unsafe { &mut *frame0_ptr };
    let frame1_ptr = &raw mut BLE_PROBE_FRAMEBUFFER_1;
    // SAFETY: the second independently allocated buffer follows the same one-time
    // handoff. No display or renderer can access it before queue publication.
    let frame1 = unsafe { &mut *frame1_ptr };
    let stack_ptr = &raw mut BLE_PROBE_CORE1_STACK;
    // SAFETY: core1 has not started yet. Only spawn_core1 receives this stack
    // after its address and size have been sampled; startup never borrows it again.
    let stack = unsafe { &mut *stack_ptr };
    // As in core0_stack_bounds, require the exact 32-bit target pointer width.
    metrics::init(
        core0_stack_bounds(),
        u32::from_le_bytes(stack.mem.as_ptr().addr().to_le_bytes()),
        u32::from_le_bytes(stack.mem.len().to_le_bytes()),
    );
    assert!(bridge::FREE.try_send(frame0).is_ok(), "startup queue full for frame0");
    assert!(bridge::FREE.try_send(frame1).is_ok(), "startup queue full for frame1");
    assert!(bridge::BOOT.try_send(boot).is_ok(), "startup queue full for boot");
    spawn_core1(core1, stack, probe_core1);
}

#[inline(never)]
/// Never returns. Runs the UI on core1 with peripheral and flash owners on core0.
///
/// # Panics
/// Repeated executor or task initialization violates the single-owner contract.
fn probe_core1() -> ! {
    CORE1_EXECUTOR.init(Executor::new()).run(|spawner| {
        spawn_owner(spawner, tasks::probe_ui_task());
    })
}
