//! Core0 owns radio DMA, HCI and GATT. Only bounded status leaves this task.
use core::convert::Infallible;
use core::future;

use cyw43::bluetooth;
use dashboard_pico2::ble::session::Error;
use dashboard_pico2::ble::{link, runtime};
use dashboard_pico2::maintenance;
use embassy_rp::clocks;

use crate::profiling;
#[path = "intent.rs"]
pub mod intent;
#[path = "ble_error.rs"]
/// Compact host-runner error formatting preserving HCI/decode distinctions.
pub mod runner_error;

use core::cell::Cell;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use dashboard_pico2::ble::link::{LinkFault, LinkSnapshot, LinkState};
use dashboard_pico2::ble::runtime::{WriteMode, write_mode};
use dashboard_pico2::ble::session::{Command, Completion, Mode, QualifiedRead, Response, Session};
use dashboard_pico2::maintenance::{Command as MaintenanceCommand, Owner, Request};
use dashboard_pico2::view_config::{BleAddressKind, BleProfile, BleSettings};
use embassy_futures::join::join;
use embassy_futures::select::{Either, select};
use embassy_rp::gpio::{Level, Output};
use embassy_rp::peripherals::{DMA_CH1, PIN_23, PIN_24, PIN_25, PIN_29, PIO0};
use embassy_rp::{Peri, pac};
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_time::{Duration, Instant, Timer, with_timeout};
use static_cell::StaticCell;
use trouble_host::prelude::*;

/// CYW HCI command slots. Changing this changes the static controller layout.
const HOST_COMMANDS: usize = 5;
/// Maximum cached GATT services for a dashboard adapter connection.
const SERVICE_LIMIT: usize = 4;

/// Coherent status/epoch/transaction counters; no vehicle sample data crosses here.
static STATUS: Mutex<CriticalSectionRawMutex, Cell<LinkSnapshot>> = Mutex::new(Cell::new(LinkSnapshot {
    state: LinkState::Disabled,
    epoch: 0,
    completed_transactions: 0,
    lost_notifications: 0,
    last_latency_ms: None,
    fault: None,
}));
/// Wrapping completed-radio-boundary liveness sequence, also advancing when disabled.
pub(crate) static PROGRESS: AtomicU32 = AtomicU32::new(0);
/// Latched host/cleanup failure requiring independent watchdog recovery.
pub(crate) static FATAL: AtomicBool = AtomicBool::new(false);
/// Checked monotonic generation invalidating every session spanning flash parking.
static PARK_GENERATION: AtomicU32 = AtomicU32::new(0);
/// Signal the active connection attempt or session after publishing a park generation.
static PARK_CHANGED: intent::Notice = intent::Notice::new();
/// PIO/DMA initialization completed enough to require DMA1 self-chain admission.
static RADIO_STARTED: AtomicBool = AtomicBool::new(false);

/// Exclusive uninitialized Pico 2 W internal wireless tokens transferred to core0.
pub(crate) struct Resources {
    /// PIO0 owner taking SM0 and IRQ0 for CYW GSPI.
    pub pio: Peri<'static, PIO0>,
    /// DMA1 reserved for the radio, separate from display DMA0.
    pub dma: Peri<'static, DMA_CH1>,
    /// GP23 wireless enable, initially low.
    pub power: Peri<'static, PIN_23>,
    /// GP24 wireless data, not the non-W board VBUS input.
    pub data: Peri<'static, PIN_24>,
    /// GP25 SIO active-low wireless chip select.
    pub cs: Peri<'static, PIN_25>,
    /// GP29 wireless clock/shared VSYS pin; ADC cannot use it concurrently.
    pub clock: Peri<'static, PIN_29>,
}

/// Returns one coherent link snapshot without accessing hardware or sensor samples.
pub(crate) fn snapshot() -> LinkSnapshot { STATUS.lock(|cell| cell.get()) }

/// Updates `state` and optional `fault` coherently, clearing latency on faults.
/// Logs only changed state/fault pairs after releasing the lock; keeps epoch and
/// transaction/loss counters intact.
fn publish(
    state: LinkState,
    fault: Option<LinkFault>,
) {
    let changed = STATUS.lock(|cell| {
        let mut next = cell.get();
        let changed = next.state != state || next.fault != fault;
        next.state = state;
        next.fault = fault;
        if fault.is_some() {
            next.last_latency_ms = None;
        }
        cell.set(next);
        changed.then_some(next.epoch)
    });
    if let Some(epoch) = changed {
        link::log_transition(&profiling::LOGS, Instant::now().as_millis(), state, fault, epoch);
    }
}

/// Called only after CYW PIO commands returned, or before radio initialization.
///
/// GPIO25 is SIO-controlled CS. PIO owns GPIO24/29, never a flash DMA channel. Returns whether CS is
/// high and DMA1 idle with its expected self-chain setting after startup; caller must already be at a
/// completed bus boundary.
pub(crate) fn bus_idle() -> bool {
    pac::SIO.gpio_out(0).value().read() & (1 << 25) != 0
        && !pac::DMA.ch(1).ctrl_trig().read().busy()
        && (!RADIO_STARTED.load(Ordering::Relaxed) || pac::DMA.ch(1).ctrl_trig().read().chain_to() == 1)
}

/// Publishes radio progress, then parks/resumes the latest maintenance request.
///
/// `last_resume` suppresses repeats; each new request advances the checked park generation before
/// acknowledgement, invalidating live sessions even on rejected saves. Never cancel here; exhaustion
/// panics and IRQs stay available while parked.
///
/// # Panics
/// An exhausted park generation cannot safely invalidate another session.
async fn boundary(last_resume: &mut Option<Request>) {
    super::advance_owned(&PROGRESS);
    let Some(current) = super::maintenance::command() else {
        return;
    };
    let request = match current {
        MaintenanceCommand::Park(identity) | MaintenanceCommand::Resume(identity) => identity,
    };
    if *last_resume == Some(request) {
        return;
    }
    // Invalidate every session spanning the pause, including rejected saves.
    // CLIPPY-LOCAL D031 — Parking invalidates every earlier session.
    #[expect(
        clippy::expect_used,
        reason = "Generation reuse could authorize a stale session after parking."
    )]
    let generation = PARK_GENERATION
        .load(Ordering::Relaxed)
        .checked_add(1)
        .expect("radio park identity exhausted");
    PARK_GENERATION.store(generation, Ordering::Release);
    PARK_CHANGED.notify();
    while super::maintenance::command() == Some(MaintenanceCommand::Park(request)) {
        let timely = Instant::now()
            .as_millis()
            .checked_sub(request.started_ms())
            .is_some_and(|ms| ms <= maintenance::PREPARE_MS);
        if (bus_idle() && super::maintenance::interrupt_ready()) || !timely {
            super::maintenance::acknowledge(MaintenanceCommand::Park(request), Owner::Radio, timely);
        }
        Timer::after_millis(1).await;
    }
    *last_resume = Some(request);
    super::maintenance::acknowledge(MaintenanceCommand::Resume(request), Owner::Radio, bus_idle());
}

/// Waits until the current radio park generation differs from `generation`.
/// A wake alone cannot establish invalidation or completed restoration.
async fn wait_park(generation: u32) {
    PARK_CHANGED
        .wait(|| PARK_GENERATION.load(Ordering::Acquire) != generation)
        .await;
}

/// Participates in maintenance without starting a radio transfer. Never returns.
async fn disabled() -> ! {
    let mut last_resume = None;
    loop {
        boundary(&mut last_resume).await;
        Timer::after_millis(10).await;
    }
}

pub(crate) use self::owner::radio_task;
// CLIPPY-LOCAL D006 — Embassy emits two functions for this single owner.
#[expect(
    clippy::future_not_send,
    reason = "Core0 retains the CYW ioctl cell across bus operations"
)]
/// Local executor task and its generated allocation entrypoint.
pub mod owner {
    use super::{
        BleSettings,
        Level,
        LinkState,
        Ordering,
        Output,
        RADIO_STARTED,
        Resources,
        StaticCell,
        boundary,
        clocks,
        disabled,
        host,
        join,
        publish,
        runtime,
    };
    #[embassy_executor::task]
    /// Owns `resources` under immutable `settings` for the application lifetime.
    ///
    /// Disabled settings retain pins and join maintenance without initializing CYW; enabled settings join
    /// permanent bus/host owners. Never cancel DMA or the radio runner. Unsupported clock or allocation
    /// invariants panic for watchdog recovery.
    ///
    /// # Panics
    /// An unsupported radio clock or repeated state allocation prevents radio initialization.
    pub(crate) async fn radio_task(
        settings: BleSettings,
        resources: Resources,
    ) {
        /// One-time CYW protocol and ring state retained by the permanent bus runner.
        static STATE: StaticCell<cyw43::State> = StaticCell::new();
        let power = Output::new(resources.power, Level::Low);
        let cs = Output::new(resources.cs, Level::High);
        let mut last_resume = None;
        if !settings.enabled {
            // Retain disabled owners and still participate in flash coordination.
            let _pins = (power, cs);
            disabled().await;
        }
        publish(LinkState::Starting, None);
        let mut pio = embassy_rp::pio::Pio::new(resources.pio, crate::Irqs);
        // CLIPPY-LOCAL D032 — Only an admitted radio divider may initialize PIO.
        #[expect(
            clippy::expect_used,
            reason = "An unsupported divider must halt with the radio pins retained."
        )]
        let divider = runtime::pio_divider(clocks::clk_sys_freq()).expect("unsupported radio clock");
        // CLIPPY-LOCAL D033 — Radio status must show the actual GSPI frequency.
        #[expect(
            clippy::expect_used,
            reason = "A missing bus rate cannot be logged as successful radio initialization."
        )]
        let bus_hz = runtime::radio_bus_hz(clocks::clk_sys_freq()).expect("unsupported radio bus clock");
        crate::log_info!("BLE PIO divider {}; GSPI {} Hz", divider, bus_hz);
        let spi = cyw43_pio::PioSpi::new(
            &mut pio.common,
            pio.sm0,
            divider.into(),
            pio.irq0,
            cs,
            resources.data,
            resources.clock,
            embassy_rp::dma::Channel::new(resources.dma, crate::Irqs),
        );
        RADIO_STARTED.store(true, Ordering::Relaxed);
        let (_wifi, driver, _control, runner) = cyw43::new_with_bluetooth(
            STATE.init_with(cyw43::State::new),
            power,
            spi,
            cyw43::aligned_bytes!("../../../vendor/cyw43-firmware/43439A0.bin"),
            cyw43::aligned_bytes!("../../../vendor/cyw43-firmware/43439A0_btfw.bin"),
            cyw43::aligned_bytes!("../../../vendor/cyw43-firmware/nvram_rp2040.bin"),
        )
        .await;
        // Never cancel the radio runner. HCI errors leave it alive for safe park and
        // status reporting; only the hardware watchdog may reset a stalled DMA owner.
        join(
            runner.run_with_boundary(async || boundary(&mut last_resume).await),
            host(driver, settings),
        )
        .await;
    }
}

/// Builds the bounded pairing-capable host around `driver` using `settings`.
///
/// Runs connection policy alongside HCI; terminal lifecycle faults retain HCI for disconnect cleanup,
/// and stopped/stalled cleanup latches fatal recovery. Never returns normally or restarts a failed host
/// in place.
// CLIPPY-LOCAL D007 — Only the radio owner polls this operation.
#[expect(
    clippy::future_not_send,
    reason = "CYW Bluetooth driver retains the core0 ioctl cell"
)]
async fn host(
    driver: bluetooth::BtDriver<'static>,
    settings: BleSettings,
) {
    /// One connection, two channels and one volatile bond slot for the host.
    static RESOURCES: StaticCell<HostResources<DefaultPacketPool, 1, 2, 0, 1>> = StaticCell::new();
    let stack = trouble_host::new(
        ExternalController::<_, HOST_COMMANDS>::new(driver),
        RESOURCES.init_with(HostResources::new),
    )
    .set_io_capabilities(IoCapabilities::NoInputNoOutput)
    .build();
    let mut runner = stack.runner();
    let lifecycle = async {
        let fault = connections(&stack, settings).await;
        publish(LinkState::Fault, Some(fault));
        // Keep the HCI runner alive to complete queued cancellation/disconnect.
        // A stalled controller is not made healthy by continued CYW bus traffic.
        if with_timeout(Duration::from_secs(5), async {
            while !stack.connections_idle() {
                Timer::after_millis(5).await;
            }
        })
        .await
        .is_err()
        {
            crate::log_fault!("BLE controller cleanup stalled; watchdog recovery");
            FATAL.store(true, Ordering::Relaxed);
        }
        future::pending::<Infallible>().await
    };
    match select(runner.run(), lifecycle).await {
        Either::First(result) => crate::log_fault!("{}", runner_error::RunnerFault(&result)),
        Either::Second(never) => match never {},
    }
    publish(LinkState::Fault, Some(LinkFault::Transport));
    FATAL.store(true, Ordering::Relaxed);
    future::pending::<()>().await;
}

/// Returns the selected `settings` address converted from display order to HCI order.
fn peer_address(settings: BleSettings) -> Address {
    let mut address = settings.peer.address;
    address.reverse(); // Config/display order is opposite the HCI wire order.
    Address::new(
        match settings.peer.kind {
            BleAddressKind::Public => AddrKind::PUBLIC,
            BleAddressKind::RandomStatic => AddrKind::RANDOM,
        },
        BdAddr::new(address),
    )
}
/// Returns the bounded scan and connection policy restricted to `peers`.
fn connect_config(peers: &[Address; 1]) -> ConnectConfig<'_> {
    ConnectConfig {
        scan_config: ScanConfig {
            filter_accept_list: peers,
            interval: Duration::from_millis(100),
            window: Duration::from_millis(50),
            ..Default::default()
        },
        connect_params: RequestedConnParams {
            min_connection_interval: Duration::from_millis(15),
            max_connection_interval: Duration::from_millis(30),
            max_latency: 0,
            min_event_length: Duration::from_millis(0),
            max_event_length: Duration::from_millis(0),
            supervision_timeout: Duration::from_secs(4),
        },
    }
}
/// Returns synthetic mode only for the explicit test `profile`.
const fn session_mode(profile: BleProfile) -> Mode {
    match profile {
        BleProfile::TestPeer => Mode::SyntheticPeer,
        BleProfile::VlinkerMcPlus | BleProfile::ObdLinkCx => Mode::AdapterOnly,
    }
}
/// Runs selected-peer connection epochs on `stack` using `settings`, invalidating sessions on park and
/// requiring actual disconnect/idle before another attempt.
///
/// Returns a terminal fault when reconnect is disabled, cleanup fails or epoch space exhausts.
/// Automatic retries back off 1..10 seconds; they never qualify ECU measurements or persist volatile
/// bonds.
// CLIPPY-LOCAL D008 — Only the radio owner polls this operation.
#[expect(clippy::future_not_send, reason = "Peer selection borrows the core0 Trouble stack")]
async fn connections(
    stack: &Stack<'_, ExternalController<bluetooth::BtDriver<'static>, HOST_COMMANDS>, DefaultPacketPool>,
    settings: BleSettings,
) -> LinkFault {
    let peer = peer_address(settings);
    let peers = [peer];
    let connect = connect_config(&peers);
    let mode = session_mode(settings.profile);
    let mut session = Session::new(mode);
    let mut central = stack.central();
    let mut epoch = 0_u64;
    let mut backoff_ms = 1000;
    loop {
        let generation = PARK_GENERATION.load(Ordering::Relaxed);
        let Some(next_epoch) = epoch.checked_add(1) else {
            return LinkFault::Exhausted;
        };
        epoch = next_epoch;
        STATUS.lock(|cell| {
            let mut next = cell.get();
            next.epoch = epoch;
            cell.set(next);
        });
        publish(LinkState::Connecting, None);
        let result = select(
            wait_park(generation),
            with_timeout(
                Duration::from_millis(u64::from(settings.connect_timeout_ms)),
                central.connect(&connect),
            ),
        )
        .await;
        let fault = match result {
            Either::First(()) => None,
            Either::Second(Err(_)) => Some(LinkFault::Timeout),
            Either::Second(Ok(Err(_))) => Some(LinkFault::Transport),
            Either::Second(Ok(Ok(connection))) => {
                if connection.peer_address() != peer {
                    return LinkFault::Configuration;
                }
                let outcome = select(
                    wait_park(generation),
                    connected(stack, &connection, settings, &mut session, epoch, generation),
                )
                .await;
                if matches!(snapshot().state, LinkState::AdapterReady | LinkState::SyntheticReady) {
                    backoff_ms = 1000;
                }
                session.invalidate();
                connection.disconnect();
                // Drop all GATT work, then require actual HCI disconnect before a
                // new epoch. No transaction runs over an ambiguous old stream.
                if with_timeout(Duration::from_secs(5), async {
                    // The event task may already have consumed Disconnected.
                    // A disconnect request alone is not controller completion.
                    while !connection.is_disconnected() {
                        Timer::after_millis(5).await;
                    }
                })
                .await
                .is_err()
                {
                    return LinkFault::Transport;
                }
                let reason = connection.disconnect_reason().map(u8::from);
                let local_error = connection.local_disconnect_error().is_some();
                link::log_disconnect(&profiling::LOGS, Instant::now().as_millis(), epoch, reason, local_error);
                link::closed_fault(
                    PARK_GENERATION.load(Ordering::Relaxed) != generation,
                    match outcome {
                        Either::First(()) => None,
                        Either::Second(fault) => Some(fault),
                    },
                    reason,
                    local_error,
                )
            }
        };
        session.invalidate();
        // A canceled Create Connection can still complete successfully. Wait for
        // the host's quarantine/disconnect before admitting another attempt.
        if with_timeout(Duration::from_secs(5), async {
            while !stack.connections_idle() {
                Timer::after_millis(5).await;
            }
        })
        .await
        .is_err()
        {
            FATAL.store(true, Ordering::Relaxed);
            return LinkFault::Transport;
        }
        let Some(cause) = fault else {
            publish(LinkState::Maintenance, None);
            while super::maintenance::command().is_some() {
                Timer::after_millis(1).await;
            }
            continue;
        };
        if !settings.auto_reconnect {
            return cause;
        }
        publish(LinkState::Backoff, fault);
        Timer::after_millis(backoff_ms).await;
        backoff_ms = backoff_ms.strict_mul(2).min(10_000);
    }
}

/// Services `connection` on `stack` using `settings`, mutable parser `session`, current `epoch` and
/// flash `generation`.
///
/// CX requires encryption before discovery; event processing remains active during security/MTU/setup.
/// Returns the first terminal link fault and drops losing client work for caller-owned disconnect.
// CLIPPY-LOCAL D009 — Only the radio owner polls this operation.
#[expect(
    clippy::future_not_send,
    reason = "Security and GATT use the local connection manager"
)]
async fn connected(
    stack: &Stack<'_, ExternalController<bluetooth::BtDriver<'static>, HOST_COMMANDS>, DefaultPacketPool>,
    connection: &Connection<'_, DefaultPacketPool>,
    settings: BleSettings,
    session: &mut Session,
    epoch: u64,
    generation: u32,
) -> LinkFault {
    let service = async {
        if settings.profile == BleProfile::ObdLinkCx {
            publish(LinkState::Securing, None);
            connection
                .set_bondable(true)
                .map_err(|_security_error| LinkFault::Security)?;
            if !connection
                .security_level()
                .map_err(|_security_error| LinkFault::Security)?
                .encrypted()
            {
                connection
                    .request_security()
                    .map_err(|_security_error| LinkFault::Security)?;
            }
            with_timeout(Duration::from_millis(u64::from(settings.connect_timeout_ms)), async {
                loop {
                    if connection
                        .security_level()
                        .map_err(|_security_error| LinkFault::Security)?
                        .encrypted()
                    {
                        // The linked stack excludes legacy pairing. LE Secure
                        // Connections uses a 128-bit key; do not enable legacy.
                        return Ok(());
                    }
                    Timer::after_millis(5).await;
                }
            })
            .await
            .map_err(|_security_error| LinkFault::Security)??;
        }
        publish(LinkState::Discovering, None);
        let client = with_timeout(
            Duration::from_millis(u64::from(settings.connect_timeout_ms)),
            GattClient::<_, _, SERVICE_LIMIT>::new(stack, connection),
        )
        .await
        .map_err(|_timeout_error| LinkFault::Timeout)?
        .map_err(|_discovery_error| LinkFault::Discovery)?;
        match select(
            client.task(),
            serial(&client, connection, settings, session, epoch, generation),
        )
        .await
        {
            Either::First(_) => Err(LinkFault::Transport),
            Either::Second(result) => result,
        }
    };
    match select(connection_events(stack, connection), service).await {
        Either::First(fault) | Either::Second(Err(fault)) => fault,
        Either::Second(Ok(())) => LinkFault::Transport,
    }
}

/// Consumes `connection` events using `stack`, returning transport/security faults.
///
/// Stores successful bonds only in RAM; rejects user-interaction pairing and parameter requests outside
/// zero latency and <=50 ms maximum interval.
// CLIPPY-LOCAL D010 — Only the radio owner polls this operation.
#[expect(clippy::future_not_send, reason = "Event polling borrows local connection state")]
async fn connection_events(
    stack: &Stack<'_, ExternalController<bluetooth::BtDriver<'static>, HOST_COMMANDS>, DefaultPacketPool>,
    connection: &Connection<'_, DefaultPacketPool>,
) -> LinkFault {
    loop {
        match connection.next().await {
            ConnectionEvent::Disconnected { reason: _ } => return LinkFault::Transport,
            ConnectionEvent::PairingFailed(_)
            | ConnectionEvent::BondLost
            | ConnectionEvent::PassKeyInput
            | ConnectionEvent::PassKeyConfirm(_)
            | ConnectionEvent::PassKeyDisplay(_)
            | ConnectionEvent::OobRequest => return LinkFault::Security,
            ConnectionEvent::PairingComplete {
                bond: Some(bond),
                security_level: _,
            } => {
                if stack.add_bond_information(bond).is_err() {
                    return LinkFault::Security;
                }
            }
            ConnectionEvent::RequestConnectionParams(request) => {
                // Preserve the latency budget instead of accepting arbitrary
                // long peripheral latency. Rejected peers may disconnect.
                let response = if request.params().is_valid()
                    && request.params().max_latency == 0
                    && request.params().max_connection_interval <= Duration::from_millis(50)
                {
                    request.accept(None, stack).await
                } else {
                    request.reject(stack).await
                };
                if response.is_err() {
                    return LinkFault::Transport;
                }
            }
            ConnectionEvent::ConnectionParamsUpdated {
                conn_interval,
                peripheral_latency,
                supervision_timeout: _,
            } => {
                crate::log_info!(
                    "BLE interval {} us, latency {}",
                    conn_interval.as_micros(),
                    peripheral_latency
                );
            }
            ConnectionEvent::PairingComplete {
                bond: None,
                security_level: _,
            }
            | ConnectionEvent::PhyUpdated { tx_phy: _, rx_phy: _ }
            | ConnectionEvent::SubratingParamsUpdated {
                subrate_factor: _,
                peripheral_latency: _,
                continuation_number: _,
                supervision_timeout: _,
            }
            | ConnectionEvent::DataLengthUpdated {
                max_tx_octets: _,
                max_tx_time: _,
                max_rx_octets: _,
                max_rx_time: _,
            }
            | ConnectionEvent::FrameSpaceUpdated {
                frame_space: _,
                initiator: _,
                phys: _,
                spacing_types: _,
            }
            | ConnectionEvent::ConnectionRateChanged {
                conn_interval: _,
                subrate_factor: _,
                peripheral_latency: _,
                continuation_number: _,
                supervision_timeout: _,
            }
            | ConnectionEvent::Encrypted {
                security_level: _,
                bond: _,
            } => {}
        }
    }
}

/// Returns service, RX-notify and TX-write UUIDs for `profile`; `TestPeer` uses a
/// distinct private 128-bit namespace and cannot select a real adapter service.
const fn uuids(profile: BleProfile) -> (Uuid, Uuid, Uuid) {
    match profile {
        BleProfile::VlinkerMcPlus => {
            (
                Uuid::new_short(0x18F0),
                Uuid::new_short(0x2AF0),
                Uuid::new_short(0x2AF1),
            )
        }
        BleProfile::ObdLinkCx => {
            (
                Uuid::new_short(0xFFF0),
                Uuid::new_short(0xFFF1),
                Uuid::new_short(0xFFF2),
            )
        }
        BleProfile::TestPeer => {
            // Private test UUIDs, LE byte order. Never match a real ELM service.
            let mut uuid = [
                0x01, 0x00, 0xC8, 0x0E, 0x88, 0xEA, 0x52, 0xA8, 0x2F, 0x43, 0xC2, 0xAE, 0x00, 0x00, 0x88, 0xEA,
            ];
            let service = Uuid::new_long(uuid);
            uuid[12] = 1;
            let rx = Uuid::new_long(uuid);
            uuid[12] = 2;
            (service, rx, Uuid::new_long(uuid))
        }
    }
}

/// Discovers one profile service through `client` on `connection`, validates properties from
/// `settings`, then runs `session` under `epoch`/`generation`.
///
/// Returns discovery/security/protocol/transport failure; normal operation loops forever. MC+/CX send
/// initialization and periodic identity only; `TestPeer` reads synthetic PID5 without publishing
/// vehicle channels. Notifications are subscribed only after the exact profile's RX/TX properties pass
/// admission.
///
/// # Errors
/// Returns discovery, security, timeout, transport or protocol failures, including loss and stale generations.
// CLIPPY-LOCAL D011 — Only the radio owner polls this operation.
#[expect(clippy::future_not_send, reason = "Discovery borrows the local GATT cache")]
async fn serial<'stack>(
    client: &GattClient<
        'stack,
        ExternalController<bluetooth::BtDriver<'static>, HOST_COMMANDS>,
        DefaultPacketPool,
        SERVICE_LIMIT,
    >,
    connection: &Connection<'stack, DefaultPacketPool>,
    settings: BleSettings,
    session: &mut Session,
    epoch: u64,
    generation: u32,
) -> Result<(), LinkFault> {
    let (service, rx_uuid, tx_uuid) = uuids(settings.profile);
    let discovery = async {
        let services = client
            .services_by_uuid(&service)
            .await
            .map_err(|_discovery_error| LinkFault::Discovery)?;
        let Ok(singleton) = <&[_; 1]>::try_from(services.as_slice()) else {
            return Err(LinkFault::Discovery);
        };
        let rx = client
            .characteristic_by_uuid::<[u8]>(&singleton[0], &rx_uuid)
            .await
            .map_err(|_discovery_error| LinkFault::Discovery)?;
        let tx = client
            .characteristic_by_uuid::<[u8]>(&singleton[0], &tx_uuid)
            .await
            .map_err(|_discovery_error| LinkFault::Discovery)?;
        let mode = write_mode(
            settings.profile,
            rx.props.any(&[CharacteristicProp::Notify]),
            tx.props.any(&[CharacteristicProp::Write]),
            tx.props.any(&[CharacteristicProp::WriteWithoutResponse]),
        )
        .ok_or(LinkFault::Discovery)?;
        let listener = client
            .subscribe(&rx, false)
            .await
            .map_err(|_discovery_error| LinkFault::Discovery)?;
        Ok((tx, listener, mode))
    };
    let (tx, listener, mode) = with_timeout(Duration::from_millis(u64::from(settings.connect_timeout_ms)), discovery)
        .await
        .map_err(|_timeout_error| LinkFault::Timeout)??;
    session
        .connect(epoch, Instant::now().as_millis())
        .map_err(LinkFault::Protocol)?;
    let mut serial = Serial {
        client,
        connection,
        tx,
        mode,
        listener,
        settings,
        session,
        epoch,
        generation,
        sequence: 0,
    };
    publish(LinkState::Identifying, None);
    while let Some(init) = serial.session.next_initialization() {
        serial.transact(Command::Initialize(init)).await?;
        serial.gap(u64::from(settings.poll_gap_ms)).await?;
    }
    serial.transact(Command::Identity).await?;
    let synthetic = settings.profile == BleProfile::TestPeer;
    publish(
        if synthetic {
            LinkState::SyntheticReady
        } else {
            LinkState::AdapterReady
        },
        None,
    );
    loop {
        serial
            .gap(if synthetic {
                u64::from(settings.poll_gap_ms).max(100)
            } else {
                2000
            })
            .await?;
        let command = if synthetic {
            Command::Read(QualifiedRead::synthetic_obd(5).map_err(LinkFault::Protocol)?)
        } else {
            Command::Identity
        };
        serial.transact(command).await?;
    }
}

/// One connected ELM/test-peer stream with generation, sequence and parser admission.
struct Serial<'client, 'stack> {
    /// Borrowed live GATT client whose runner is concurrently polled.
    client: &'client GattClient<
        'stack,
        ExternalController<bluetooth::BtDriver<'static>, HOST_COMMANDS>,
        DefaultPacketPool,
        SERVICE_LIMIT,
    >,
    /// Connection checked before each transaction/chunk/notification acceptance.
    connection: &'client Connection<'stack, DefaultPacketPool>,
    /// Profile-qualified write characteristic; never restored from saved handles.
    tx: Characteristic<[u8]>,
    /// Profile-admitted ATT write request or command mode.
    mode: WriteMode,
    /// Bounded RX notification subscription with explicit lost-message reporting.
    listener: NotificationListener<'client, 244>,
    /// Immutable profile/deadline/poll-gap configuration for this connection.
    settings: BleSettings,
    /// Exclusive transaction parser; invalidated before connection replacement.
    session: &'client mut Session,
    /// Checked connection identity attached to every parser notification.
    epoch: u64,
    /// Flash-park generation captured when this stream was created.
    generation: u32,
    /// Checked per-stream notification sequence; exhaustion fails closed.
    sequence: u64,
}
impl Serial<'_, '_> {
    /// Returns success only for the current park generation, connected bearer
    /// and (for CX) retained encryption; otherwise returns Transport/Security.
    ///
    /// # Errors
    /// Rejects changed park generations or missing required encryption.
    fn admission(&self) -> Result<(), LinkFault> {
        if PARK_GENERATION.load(Ordering::Relaxed) != self.generation {
            return Err(LinkFault::Transport);
        }
        if !self.connection.is_connected() {
            return Err(LinkFault::Transport);
        }
        if self.settings.profile == BleProfile::ObdLinkCx
            && !self
                .connection
                .security_level()
                .map_err(|_security_error| LinkFault::Security)?
                .encrypted()
        {
            return Err(LinkFault::Security);
        }
        Ok(())
    }

    /// Admits `notification`, accounting reported queue losses and checked
    /// sequence before feeding the parser. Returns a matched completion, None for
    /// an incomplete response, or generation/security/loss/protocol failure.
    ///
    /// # Errors
    /// Reports admission, notification loss, sequence exhaustion or parser failures.
    fn receive(
        &mut self,
        notification: Result<Notification<244>, u64>,
    ) -> Result<Option<Completion>, LinkFault> {
        self.admission()?;
        let packet = notification.map_err(|count| {
            STATUS.lock(|cell| {
                let mut next = cell.get();
                next.lost_notifications = next.lost_notifications.saturating_add(count);
                cell.set(next);
            });
            LinkFault::NotificationLoss
        })?;
        self.sequence = self.sequence.checked_add(1).ok_or(LinkFault::Exhausted)?;
        self.session
            .notify(self.epoch, self.sequence, packet.as_ref(), Instant::now().as_millis())
            .map_err(LinkFault::Protocol)
    }

    /// Waits `ms` milliseconds while consuming notifications through admission.
    /// Returns success at deadline or first receive fault; does not open another
    /// transaction, and yields after each notification to bound cooperative work.
    ///
    /// # Errors
    /// Rejects deadline overflow, admission failure, notification loss or an unsolicited completion.
    // CLIPPY-LOCAL D012 — Only the radio owner polls this operation.
    #[expect(
        clippy::future_not_send,
        reason = "Idle notification checks retain the core0 listener"
    )]
    async fn gap(
        &mut self,
        ms: u64,
    ) -> Result<(), LinkFault> {
        let deadline = Instant::now()
            .checked_add(Duration::from_millis(ms))
            .ok_or(LinkFault::Clock)?;
        loop {
            match select(Timer::at(deadline), self.listener.next_checked()).await {
                Either::First(()) => return Ok(()),
                Either::Second(notification) => {
                    if self.receive(notification)?.is_some() {
                        return Err(LinkFault::Protocol(Error::Unexpected));
                    }
                }
            }
            embassy_futures::yield_now().await;
        }
    }

    /// Executes allowed `command` after checking at most four queued notifications.
    /// Sends <=20-byte chunks under one response deadline, then awaits the exact
    /// parser completion. Returns admission/loss/transport/protocol/timeout faults;
    /// partial writes cannot be retried on this stream, so caller disconnects it.
    ///
    /// # Errors
    /// Reports admission, loss, timeout, transport and parser errors without retrying a partial write.
    // CLIPPY-LOCAL D013 — Only the radio owner polls this operation.
    #[expect(
        clippy::future_not_send,
        reason = "The transaction owns a listener tied to the local GATT client"
    )]
    async fn transact(
        &mut self,
        command: Command,
    ) -> Result<(), LinkFault> {
        self.admission()?;
        // Reject queued unsolicited responses before opening a new transaction.
        // Inspect at most the four queued notifications, then fail closed on more.
        for index in 0_u8..=4 {
            match select(self.listener.next_checked(), future::ready(())).await {
                Either::First(notification) => {
                    if index == 4 {
                        return Err(LinkFault::NotificationLoss);
                    }
                    if self.receive(notification)?.is_some() {
                        return Err(LinkFault::Protocol(Error::Unexpected));
                    }
                }
                Either::Second(()) => break,
            }
        }
        let transmission = self
            .session
            .begin(
                command,
                Instant::now().as_millis(),
                u64::from(self.settings.response_timeout_ms),
            )
            .map_err(LinkFault::Protocol)?;
        let timeout = Duration::from_millis(u64::from(self.settings.response_timeout_ms));
        let operation = async {
            // 20-byte chunks work at the mandatory 23-byte ATT MTU. A CR is sent
            // only in the final chunk. MC+ command-only peers have no ATT ACK;
            // completion still requires the exact ELM response and final prompt.
            for chunk in transmission.bytes.chunks(20) {
                self.admission()?;
                match self.mode {
                    WriteMode::Request => self.client.write_characteristic(&self.tx, chunk).await,
                    WriteMode::Command => self.client.write_characteristic_without_response(&self.tx, chunk).await,
                }
                .map_err(|_transport_error| LinkFault::Transport)?;
            }
            self.admission()?;
            self.session
                .sent(transmission.token, Instant::now().as_millis())
                .map_err(LinkFault::Protocol)?;
            loop {
                let notification = self.listener.next_checked().await;
                if let Some(done) = self.receive(notification)? {
                    completed(&done)?;
                    return Ok(());
                }
            }
        };
        with_timeout(timeout, operation)
            .await
            .map_err(|_timeout_error| LinkFault::Timeout)?
    }
}

/// Validates `done` response class and records checked transaction count/latency.
///
/// Returns protocol, exhausted-counter or clock-conversion failure without publishing sensor values.
/// Session completion guarantees ordered millisecond times.
///
/// # Errors
/// Rejects the wrong response class, counter exhaustion or unrepresentable latency.
fn completed(done: &Completion) -> Result<(), LinkFault> {
    if !matches!(
        done.response,
        Response::Ok | Response::Identity(_) | Response::Diagnostic(_)
    ) {
        return Err(LinkFault::Protocol(Error::Reply));
    }
    STATUS.lock(|cell| {
        let mut next = cell.get();
        next.completed_transactions = next.completed_transactions.checked_add(1).ok_or(LinkFault::Exhausted)?;
        next.last_latency_ms = Some(
            u32::try_from(done.completed_ms.checked_sub(done.started_ms).ok_or(LinkFault::Clock)?)
                .map_err(|_clock_error| LinkFault::Clock)?,
        );
        cell.set(next);
        Ok(())
    })
}
