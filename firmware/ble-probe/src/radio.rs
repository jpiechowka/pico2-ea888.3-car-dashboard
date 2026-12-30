//! Core0 retains CYW bus ownership even if the host or an inspection fails.
use core::cell::Cell;
use core::future::{pending, poll_fn};
use core::ops::ControlFlow;
use core::pin::{Pin, pin};
use core::sync::atomic::{AtomicBool, Ordering};
use core::task::{Context, Poll};

use bt_hci::cmd::info::ReadBdAddr;
use bt_hci::param::{FilterDuplicates, Status};
use cyw43::bluetooth::BtDriver;
use dashboard_core::ble::runtime::{pio_divider, radio_bus_hz};
use dashboard_core::discovery::{
    Action,
    ConnectionFailureContext,
    Event,
    FailureReason,
    FailureStage,
    InspectionFailure,
    InspectionItem,
    LinkInfo,
    Peer,
    ProbeError,
    RadioPhase,
    Service,
    Uuid as ProbeUuid,
};
use embassy_futures::join::join;
use embassy_futures::select::{Either, select};
use embassy_rp::Peri;
use embassy_rp::clocks::clk_sys_freq;
use embassy_rp::gpio::{Level, Output};
use embassy_rp::peripherals::{DMA_CH1, PIN_23, PIN_24, PIN_25, PIN_29, PIO0};
use embassy_time::{Duration, Instant, Timer, with_timeout};
use heapless::Vec;
use static_cell::StaticCell;
use trouble_host::prelude::*;

use crate::errors::failure_reason;
use crate::inventory::{InventoryClient, ServiceRecord};
use crate::session::latch_completion;
use crate::{bridge, maintenance};
/// CYW HCI slots shared by inventory and identity. Queue depth is a RAM budget.
pub(crate) const HOST_COMMANDS: usize = 5;
/// Cached services per selected peer. Keep aligned with the inventory limit.
pub(crate) const SERVICE_LIMIT: usize = 24;

/// True only inside a completed CYW transaction boundary, including parked time.
static BUS_IDLE: AtomicBool = AtomicBool::new(false);
/// Returns whether the retained bus owner is at its quiescent maintenance hook;
/// callers still require the shared hardware/IRQ checks before flash mutation.
pub(crate) fn bus_idle() -> bool { BUS_IDLE.load(Ordering::SeqCst) }
/// Uninitialized core0 tokens for the Pico 2 W internal wireless bus.
pub(crate) struct Resources {
    /// PIO0 token; this owner takes SM0 and IRQ0.
    pub pio: Peri<'static, PIO0>,
    /// DMA1 reserved for radio bus transfers, distinct from display DMA0.
    pub dma: Peri<'static, DMA_CH1>,
    /// GP23 wireless enable, initially driven low.
    pub power: Peri<'static, PIN_23>,
    /// GP24 bidirectional wireless data, never a non-W VBUS input.
    pub data: Peri<'static, PIN_24>,
    /// GP25 active-low wireless chip select, initially high.
    pub cs: Peri<'static, PIN_25>,
    /// GP29 wireless clock/shared VSYS pin; no concurrent ADC use.
    pub clock: Peri<'static, PIN_29>,
}
// Keep the radio poll path separate from executor/metrics frames. Borrowing the
// pinned owner avoids constructing or moving its large future at this boundary.
#[inline(never)]
/// Polls already-pinned `future` with `cx` and returns its unchanged Poll.
/// The non-inlined boundary preserves named stack admission without moving or
/// materializing another large radio owner future.
pub(crate) fn poll_owner<F>(
    future: Pin<&mut F>,
    cx: &mut Context<'_>,
) -> Poll<F::Output>
where
    F: Future,
{
    future.poll(cx)
}
use crate::reports::Reports;
/// Logs and reliably queues `phase`/`error` under `revision`; queue backpressure
/// may suspend publication but does not itself change the hardware operation.
pub(crate) async fn state(
    revision: u32,
    phase: RadioPhase,
    error: ProbeError,
) {
    let stage = match phase {
        RadioPhase::Starting => "starting",
        RadioPhase::Scanning => "scanning",
        RadioPhase::Paused => "paused",
        RadioPhase::Stopping => "stopping",
        RadioPhase::Connecting => "connecting",
        RadioPhase::Discovering => "discovering",
        RadioPhase::Disconnecting => "disconnecting",
        RadioPhase::Fault => "fault",
    };
    if error == ProbeError::None {
        probe_log!(info,
            "probe.radio phase={} revision={} at_ms={}",
            stage,
            revision,
            Instant::now().as_millis()
        );
    } else {
        probe_log!(warn,
            "probe.radio phase={} revision={} error={} at_ms={}",
            stage,
            revision,
            error_label(error),
            Instant::now().as_millis()
        );
    }
    bridge::emit_event(Event::State { revision, phase, error }).await;
}
/// Waits until the UI operation no longer has `revision`, checking every 10 ms.
/// This is generation cancellation evidence, not a radio cleanup acknowledgement.
pub(crate) async fn changed(revision: u32) {
    while bridge::request().revision == revision {
        Timer::after_millis(10).await;
    }
}
/// Never returns: latches fatal radio state for `error`, publishes it, then waits forever.
/// Clears ready and preserves the outer CYW owner until independent watchdog reset.
pub(crate) async fn fault(error: ProbeError) -> ! {
    latch_fault();
    state(bridge::request().revision, RadioPhase::Fault, error).await;
    pending().await
}
/// Latches fatal radio visibility before reliable publication can wait for queue capacity.
/// The caller must retain the operation/resource owners and enter the terminal fault path.
pub(crate) fn latch_fault() { bridge::latch_radio_fault(); }
// CLIPPY-LOCAL P010 — The bus and host share one executor.
#[expect(
    clippy::future_not_send,
    reason = "The core0 bus runner retains CYW ioctl state across DMA waits"
)]
/// Consumes core0 radio `resources`, initializes CYW and joins the permanent bus
/// runner with host work. Never returns/cancels DMA; fatal host outcomes retain
/// this bus owner.
///
/// Boundary hooks publish progress and park only after completed
/// PIO/DMA transactions. Invalid clock admission waits for watchdog recovery.
///
/// # Panics
/// Starting twice would attempt to initialize the same static CYW state or host pool.
pub(crate) async fn run(resources: Resources) -> ! {
    /// One-time CYW protocol/ring state, retained with the permanent runner.
    static RADIO: StaticCell<cyw43::State> = StaticCell::new();
    let power = Output::new(resources.power, Level::Low);
    let cs = Output::new(resources.cs, Level::High);
    let mut pio = embassy_rp::pio::Pio::new(resources.pio, crate::Irqs);
    let system_hz = clk_sys_freq();
    let (Some(divider), Some(bus_hz)) = (pio_divider(system_hz), radio_bus_hz(system_hz)) else {
        fault(ProbeError::Transport).await;
    };
    probe_log!(info, "Probe BLE PIO divider {}; GSPI {} Hz", divider, bus_hz);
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
    // Neither initialization nor the DMA-owning runner may be canceled.
    let (_wifi, driver, _control, runner) = cyw43::new_with_bluetooth(
        RADIO.init_with(cyw43::State::new),
        power,
        spi,
        cyw43::aligned_bytes!("../../vendor/cyw43-firmware/43439A0.bin"),
        cyw43::aligned_bytes!("../../vendor/cyw43-firmware/43439A0_btfw.bin"),
        cyw43::aligned_bytes!("../../vendor/cyw43-firmware/nvram_rp2040.bin"),
    )
    .await;
    let mut maintenance_request = None;
    let bus = pin!(runner.run_with_boundary(async || {
        bridge::progress(&bridge::RADIO_PROGRESS);
        BUS_IDLE.store(true, Ordering::SeqCst);
        maintenance::radio_boundary(&mut maintenance_request).await;
        BUS_IDLE.store(false, Ordering::SeqCst);
    }));
    let protocol = pin!(host(driver));
    // Both owners diverge. Neither may be dropped to recover the other.
    join(bus, protocol).await.0
}
// CLIPPY-LOCAL P011 — The bus and host share one executor.
#[expect(
    clippy::future_not_send,
    reason = "The core0 host owns a Bluetooth driver with Cell state"
)]
/// Never returns: builds the bounded no-pairing host around `driver` and runs operation
/// supervision forever.
///
/// A stopped HCI runner records active inspection failure
/// and incomplete cleanup before fatal recovery; no automatic host restart.
async fn host(driver: BtDriver<'static>) -> ! {
    /// Single host resource pool with one connection and two L2CAP channels.
    static RESOURCES: StaticCell<HostResources<DefaultPacketPool, 1, 2>> = StaticCell::new();
    /// Permanent stack/controller owner, initialized once in its final residence.
    ///
    /// The noncancelable host never returns; borrowed runners and operations cannot
    /// outlive or reconstruct it. This replaces stack storage in the host future.
    static STACK: StaticCell<Stack<'static, ExternalController<BtDriver<'static>, HOST_COMMANDS>, DefaultPacketPool>> =
        StaticCell::new();
    let stack: &'static Stack<'static, ExternalController<BtDriver<'static>, HOST_COMMANDS>, DefaultPacketPool> = STACK
        .init_with(|| {
            trouble_host::new(
                ExternalController::<_, HOST_COMMANDS>::new(driver),
                RESOURCES.init_with(HostResources::new),
            )
            .build()
        });
    let reports = Reports::new();
    let mut runner = stack.runner();
    let active_inspection = Cell::new(None);
    let outcome = {
        // Keep one runner owner across the latch and race; cleanup follows this scope.
        let running = pin!(runner.run_with_handler(&reports));
        let hci = pin!(latch_completion(running, latch_fault));
        let work = pin!(operations(stack, &reports, &active_inspection));
        select(hci, work).await
    };
    match outcome {
        Either::First(result) => {
            probe_log!(warn, "Probe HCI runner stopped: {:?}", result);
            if let Some(revision) = active_inspection.get() {
                let reason = result.err().map_or(FailureReason::Disconnected, failure_reason);
                failed(revision, InspectionFailure::new(FailureStage::ClientTask, reason)).await;
                // A stopped host cannot acknowledge controller cleanup.
                bridge::emit_event(Event::InspectionEnd {
                    revision,
                    at_ms: Instant::now().as_millis(),
                    cleanup_complete: false,
                    disconnect_reason: None,
                })
                .await;
            }
            fault(ProbeError::Transport).await
        }
        Either::Second(never) => never,
    }
}
// CLIPPY-LOCAL P012 — The bus and host share one executor.
#[expect(
    clippy::future_not_send,
    reason = "Scanning retains the core0 host with RefCell metrics"
)]
/// Never returns: runs latest explicit UI operations on `stack`, setting `reports` only during
/// an acknowledged scan and tracking `active_inspection` for host-failure evidence.
///
/// Startup requires `ReadBdAddr` within ten seconds; scan start/stop and cleanup
/// have deadlines. Inspections run once per generation and never auto-retry.
async fn operations(
    stack: &Stack<'_, ExternalController<BtDriver<'static>, HOST_COMMANDS>, DefaultPacketPool>,
    reports: &Reports,
    active_inspection: &Cell<Option<u32>>,
) -> ! {
    // command() waits for initialized state and proves HCI response flow.
    let initialized = with_timeout(Duration::from_secs(10), pin!(stack.command(ReadBdAddr::new()))).await;
    match initialized {
        Ok(Ok(_)) => bridge::RADIO_READY.store(true, Ordering::Release),
        _ => fault(ProbeError::Transport).await,
    }
    let mut central = stack.central();
    loop {
        let request = bridge::request();
        match request.action {
            Action::Scan(false) => {
                state(request.revision, RadioPhase::Paused, ProbeError::None).await;
                changed(request.revision).await;
            }
            Action::Scan(true) => {
                let config = ScanConfig {
                    active: true,
                    phys: PhySet::M1,
                    interval: Duration::from_millis(100),
                    window: Duration::from_millis(50),
                    timeout: Duration::from_secs(0),
                    filter_duplicates: FilterDuplicates::Disabled,
                    filter_accept_list: &[],
                };
                let mut scanner = Scanner::new(&mut central);
                // A canceled start cannot expose a stop-ack handle. Fail closed
                // if start fails; a successful start always receives stop().await.
                let started = with_timeout(Duration::from_secs(3), pin!(scanner.scan(&config))).await;
                let Ok(Ok(session)) = started else {
                    fault(ProbeError::Scan).await;
                };
                reports.set_revision(Some(request.revision));
                state(request.revision, RadioPhase::Scanning, ProbeError::None).await;
                changed(request.revision).await;
                reports.set_revision(None);
                state(bridge::request().revision, RadioPhase::Stopping, ProbeError::None).await;
                let stopped = with_timeout(Duration::from_secs(5), pin!(session.stop())).await;
                if stopped.is_err() {
                    fault(ProbeError::Cleanup).await;
                }
            }
            Action::Inspect(peer) | Action::Collect(peer) => {
                if matches!(request.action, Action::Collect(_)) && crate::tool_kind() != crate::ToolKind::NgmCollector {
                    state(request.revision, RadioPhase::Paused, ProbeError::Transport).await;
                    changed(request.revision).await;
                    continue;
                }
                let Some(lease) = bridge::OPERATION_GATE.connection() else {
                    // A previously admitted journal mutation may span several
                    // page/restoration cycles. Re-read generation before retry.
                    Timer::after_millis(5).await;
                    continue;
                };
                active_inspection.set(Some(request.revision));
                let mut inspection = pin!(crate::inspect_selected_peer(
                    stack,
                    &mut central,
                    request,
                    peer,
                    active_inspection,
                ));
                // Retain the same pinned owner, with a bounded poll-call boundary.
                poll_fn(|cx| poll_owner(inspection.as_mut(), cx)).await;
                drop(lease);
                // Successful, canceled and failed inspections never auto-retry.
                changed(request.revision).await;
            }
        }
    }
}
/// Logs bounded `failure` context and reliably publishes it under `revision`;
/// retained partial inventory is left intact and no retry/security escalation occurs.
pub(crate) async fn failed(
    revision: u32,
    failure: InspectionFailure,
) {
    probe_log!(warn,
        "probe.failure revision={} stage={} reason={} code={:?} range={:?} last_accepted={:?} elapsed_ms={:?}",
        revision,
        failure.stage.label(),
        failure.reason.label(),
        failure.reason.code(),
        failure.range,
        failure.last_accepted,
        failure.elapsed_ms
    );
    bridge::emit_event(Event::Failure { revision, failure }).await;
}
/// Returns currently retained local failure and controller disconnect reason from
/// `connection`; absence stays unavailable and no new HCI/ATT request is issued.
pub(crate) fn connection_context(connection: &Connection<'_, DefaultPacketPool>) -> ConnectionFailureContext {
    ConnectionFailureContext {
        local_error: connection
            .local_disconnect_error()
            .map(|error| failure_reason::<()>(BleHostError::BleHost(error))),
        disconnect_reason: connection.disconnect_reason().map(Status::into_inner),
    }
}
/// Returns selected `peer` in the controller's little-endian address representation,
/// preserving its public/random type. No address is recovered from names or saved handles.
pub(crate) fn selected_address(peer: Peer) -> Address {
    let mut address = peer.address;
    address.reverse();
    Address::new(
        if peer.random {
            AddrKind::RANDOM
        } else {
            AddrKind::PUBLIC
        },
        BdAddr::new(address),
    )
}

/// Returns the common bounded connection timing/scan policy restricted to `peers`.
/// Caller retains the address slice through connection completion or cancellation.
pub(crate) fn selected_config(peers: &[Address]) -> ConnectConfig<'_> {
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
            supervision_timeout: Duration::from_secs(4),
            min_event_length: Duration::from_secs(0),
            max_event_length: Duration::from_secs(0),
        },
    }
}
/// Returns a static bounded stage label for `error` without formatting payload data.
const fn error_label(error: ProbeError) -> &'static str {
    match error {
        ProbeError::None => "none",
        ProbeError::Scan => "scan",
        ProbeError::Connect => "connect",
        ProbeError::Timeout => "timeout",
        ProbeError::Discovery => "discovery",
        ProbeError::Capacity => "capacity",
        ProbeError::Disconnected => "disconnected",
        ProbeError::Cleanup => "cleanup",
        ProbeError::Transport => "transport",
        ProbeError::InvalidPeer => "invalid-peer",
    }
}
/// Returns elapsed milliseconds since monotonic `started`, saturated to `u32::MAX`.
pub(crate) fn elapsed_ms(started: Instant) -> u32 {
    u32::try_from(Instant::now().duration_since(started).as_millis()).unwrap_or(u32::MAX)
}
/// Awaits `future` for three seconds and returns its value or mapped failure
/// carrying `stage` and elapsed milliseconds.
///
/// # Errors
/// Host errors retain their reason. Timeout drops the supplied future.
/// A pinned borrow leaves its owner for the caller's enclosing scope to release.
/// The inspection must drop that owner and clean up the bearer before another request.
pub(crate) async fn att<T, E>(
    stage: FailureStage,
    future: impl Future<Output = Result<T, BleHostError<E>>>,
) -> Result<T, InspectionFailure> {
    let started = Instant::now();
    let result = with_timeout(Duration::from_secs(3), future)
        .await
        .map_or(Err(FailureReason::Timeout), |outcome| outcome.map_err(failure_reason));
    result.map_err(|reason| {
        let mut failure = InspectionFailure::new(stage, reason);
        failure.elapsed_ms = Some(elapsed_ms(started));
        failure
    })
}

// CLIPPY-LOCAL P013 — The bus and host share one executor.
#[expect(
    clippy::future_not_send,
    reason = "Link queries borrow the core0 connection manager state"
)]
/// Publishes local `connection` parameters under `revision`, retaining supplied
/// `connected_at_ms`/`connect_elapsed_ms`.
///
/// `mtu_ready` controls whether ATT MTU is
/// available; timing fields saturate to u32 microseconds and issue no radio request.
pub(crate) async fn link_info(
    connection: &Connection<'_, DefaultPacketPool>,
    revision: u32,
    connected_at_ms: u64,
    connect_elapsed_ms: u32,
    mtu_ready: bool,
) {
    let params = connection.params();
    bridge::emit_event(Event::Item {
        revision,
        item: InspectionItem::Link(LinkInfo {
            connected_at_ms,
            connect_elapsed_ms,
            interval_us: u32::try_from(params.conn_interval.as_micros()).unwrap_or(u32::MAX),
            latency: params.peripheral_latency,
            supervision_timeout_us: u32::try_from(params.supervision_timeout.as_micros()).unwrap_or(u32::MAX),
            att_mtu: mtu_ready.then(|| connection.att_mtu()),
        }),
    })
    .await;
}
// CLIPPY-LOCAL P014 — The bus and host share one executor.
#[expect(
    clippy::future_not_send,
    reason = "Event polling retains the core0 host with RefCell metrics"
)]
/// Consumes events from `connection`, rejects parameter-change requests through
/// `stack`, and returns the first disconnect or event-operation failure.
///
/// Runs
/// during MTU startup as well as inventory; does not request pairing.
pub(crate) async fn connection_events(
    stack: &Stack<'_, ExternalController<BtDriver<'static>, HOST_COMMANDS>, DefaultPacketPool>,
    connection: &Connection<'_, DefaultPacketPool>,
) -> InspectionFailure {
    loop {
        match connection.next().await {
            ConnectionEvent::Disconnected { reason } => {
                return InspectionFailure::new(
                    FailureStage::ConnectionEvents,
                    FailureReason::DisconnectCode(reason.into_inner()),
                );
            }
            ConnectionEvent::RequestConnectionParams(request) => {
                if let Err(error) = att(FailureStage::ConnectionEvents, pin!(request.reject(stack))).await {
                    return error;
                }
            }
            // Passive controller reports do not ask for a response. Keep the
            // match exhaustive so new request variants require a policy decision.
            ConnectionEvent::PhyUpdated { tx_phy: _, rx_phy: _ }
            | ConnectionEvent::ConnectionParamsUpdated {
                conn_interval: _,
                peripheral_latency: _,
                supervision_timeout: _,
            }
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
            } => {}
        }
    }
}

impl ServiceRecord for ServiceHandle {
    /// Returns copied inclusive service bounds and validated UUID; unsupported
    /// UUID bytes return `InvalidValue` without a new ATT operation.
    fn snapshot(&self) -> Result<Service, FailureReason> {
        let range = self.handle_range();
        let uuid = ProbeUuid::from_wire(self.uuid().as_raw()).ok_or(FailureReason::InvalidValue)?;
        Ok(Service {
            start: *range.start(),
            end: *range.end(),
            uuid,
        })
    }
}
impl InventoryClient
    for &GattClient<'_, ExternalController<BtDriver<'static>, HOST_COMMANDS>, DefaultPacketPool, SERVICE_LIMIT>
{
    /// Locked-client service handle retaining bounded range/UUID metadata.
    type Service = ServiceHandle;

    // CLIPPY-LOCAL P015 — The bus and host share one executor.
    #[expect(
        clippy::future_not_send,
        reason = "Discovery borrows the core0 GATT client service cache"
    )]
    /// Discovers directly into `output`, clearing it on first poll. Returns unit
    /// after complete discovery or a mapped host failure; failed/canceled output
    /// may retain an unpublished prefix. Inventory publishes only after success.
    async fn services(
        self,
        output: &mut Vec<ServiceHandle, 24>,
    ) -> Result<(), FailureReason> {
        GattClient::services_into(self, output).await.map_err(failure_reason)
    }

    // CLIPPY-LOCAL P016 — The bus and host share one executor.
    #[expect(
        clippy::future_not_send,
        reason = "Type reads borrow the core0 GATT client service cache"
    )]
    /// Enumerates `uuid` in inclusive `start`..=`end` through the locked client,
    /// invoking `callback` on ordered validated tuples. Returns callback-break
    /// Some or normal None, preserving exact bounded host failure classification.
    async fn read_by_type(
        self,
        start: u16,
        end: u16,
        uuid: &Uuid,
        callback: impl FnMut(u16, &[u8]) -> ControlFlow<()>,
    ) -> Result<Option<()>, FailureReason> {
        GattClient::read_by_type(self, start, end, uuid, callback)
            .await
            .map_err(failure_reason)
    }

    // CLIPPY-LOCAL P017 — The bus and host share one executor.
    #[expect(
        clippy::future_not_send,
        reason = "Handle enumeration borrows the core0 GATT client service cache"
    )]
    /// Enumerates inclusive `start`..=`end`, invoking `callback` for each
    /// validated handle/UUID. Returns Some on callback break, None at normal end,
    /// or a mapped host error; accepted callback prefixes are not rolled back.
    async fn find_information(
        self,
        start: u16,
        end: u16,
        callback: impl FnMut(u16, Uuid) -> ControlFlow<()>,
    ) -> Result<Option<()>, FailureReason> {
        GattClient::find_information(self, start, end, callback)
            .await
            .map_err(failure_reason)
    }

    // CLIPPY-LOCAL P018 — The bus and host share one executor.
    #[expect(
        clippy::future_not_send,
        reason = "Attribute reads borrow the core0 GATT client service cache"
    )]
    /// Reads `handle` into `bytes`; returns copied count no greater than its
    /// capacity or mapped host failure. Locked-client blobs preserve bounded copies.
    async fn read_handle(
        self,
        handle: u16,
        bytes: &mut [u8],
    ) -> Result<usize, FailureReason> {
        GattClient::read_handle(self, handle, bytes)
            .await
            .map_err(failure_reason)
    }
}
