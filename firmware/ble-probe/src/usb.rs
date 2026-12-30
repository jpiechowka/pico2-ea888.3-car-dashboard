//! Read-only CDC transport. USB never sends radio requests or holds a flash lease
//! while waiting for the host. Endpoint SRAM copies finish before each await.
use core::fmt::Write as _;
use core::future::poll_fn;
use core::pin::{Pin, pin};
use core::task::{Context, Poll};

use dashboard_core::discovery::capture_ui::UiError;
use dashboard_core::discovery::capture_wire::{
    FrameHeader,
    FrameKind,
    FrameStatus,
    HEADER_BYTES,
    Request,
    RequestParser,
    WireError,
    list_payload,
};
use embassy_executor::Spawner;
use embassy_rp::Peri;
use embassy_rp::otp::get_chipid;
use embassy_rp::peripherals::USB;
use embassy_rp::usb::Driver;
use embassy_time::{Duration, Timer, with_timeout};
use embassy_usb::class::cdc_acm::{CdcAcmClass, State};
use embassy_usb::driver::EndpointError;
use embassy_usb::{Builder, Config, Handler, UsbDevice};
use static_cell::StaticCell;

use crate::bridge::STATUS;
use crate::usb_session::{Epoch, Session};
use crate::{metrics, storage};
/// Non-wrapping USB configuration fence for the sole capture-task waiter.
static SESSION: Session = Session::new();
/// Core0 USB callbacks invalidating sessions synchronously on bus changes.
struct Events;
impl Handler for Events {
    /// Invalidates the prior epoch on bus reset before further endpoint polling.
    fn reset(&mut self) { SESSION.change(false); }

    /// Advances the epoch and sets `configured`; false also invalidates old I/O.
    fn configured(
        &mut self,
        configured: bool,
    ) {
        SESSION.change(configured);
    }

    /// Invalidates the session when `enabled` becomes false; enable alone does
    /// not claim a configured endpoint session.
    fn enabled(
        &mut self,
        enabled: bool,
    ) {
        if !enabled {
            SESSION.change(false);
        }
    }
}
/// Consumes USB `peripheral` once and uses `spawner` to start device/CDC owners.
///
/// Builds bounded descriptor/control storage and optional OTP chip-ID serial.
/// Declares a 500 mA USB configuration request, not measured current.
///
/// # Panics
/// Repeated static initialization, insufficient USB descriptor space or a busy task slot.
pub(crate) fn start(
    spawner: Spawner,
    peripheral: Peri<'static, USB>,
) {
    /// One-time CDC control/endpoint state.
    static STATE: StaticCell<State<'static>> = StaticCell::new();
    /// Bounded USB configuration descriptor workspace.
    static CONFIG: StaticCell<[u8; 256]> = StaticCell::new();
    /// Bounded USB BOS descriptor workspace.
    static BOS: StaticCell<[u8; 256]> = StaticCell::new();
    /// No Microsoft OS descriptor payload is supplied.
    static MSOS: StaticCell<[u8; 0]> = StaticCell::new();
    /// Endpoint-zero control-transfer buffer, one full-speed 64-byte packet.
    static CONTROL: StaticCell<[u8; 64]> = StaticCell::new();
    /// Sole static handler publishing session-generation transitions.
    static EVENTS: StaticCell<Events> = StaticCell::new();
    /// Optional 16-character hexadecimal chip-ID serial storage.
    static SERIAL: StaticCell<heapless::String<16>> = StaticCell::new();
    /// In-place device object avoids a large startup task-argument copy.
    static DEVICE: StaticCell<UsbDevice<'static, Driver<'static, USB>>> = StaticCell::new();
    /// In-place CDC object transferred by exclusive reference to its task.
    static CDC: StaticCell<CdcAcmClass<'static, Driver<'static, USB>>> = StaticCell::new();
    let serial_buffer = SERIAL.init_with(heapless::String::new);
    let serial = get_chipid().ok().and_then(|id| {
        // Share the bounded formatter without changing the 16-digit chip-ID representation.
        write!(serial_buffer.as_mut_view(), "{id:016X}").ok()?;
        Some(serial_buffer.as_str())
    });
    let mut config = Config::new(0x2E8A, 0x0009);
    config.manufacturer = Some("Pico dashboard project");
    config.product = Some(crate::tool_kind().usb_product());
    config.serial_number = serial;
    // Request the USB 2 full-speed configuration budget; not a measurement.
    config.max_power = 500;
    config.max_packet_size_0 = 64;
    let mut builder = Builder::new(
        Driver::new(peripheral, crate::Irqs),
        config,
        CONFIG.init_with(|| [0; 256]),
        BOS.init_with(|| [0; 256]),
        MSOS.init([]),
        CONTROL.init_with(|| [0; 64]),
    );
    builder.handler(EVENTS.init(Events));
    // Transfer exclusive references to the task owners. Moving these large
    // structs through task constructors duplicates them on the boot stack.
    let cdc = CDC.init_with(|| CdcAcmClass::new(&mut builder, STATE.init(State::new()), 64));
    let device = DEVICE.init_with(|| builder.build());
    crate::spawn_owner(spawner, device_owner::probe_usb_device_task(device));
    crate::spawn_owner(spawner, capture_owner::probe_usb_capture_task(cdc));
}
// CLIPPY-LOCAL P005 — USB handlers and endpoint waits stay on one executor.
#[expect(
    clippy::future_not_send,
    reason = "The core0 USB device owns handler trait objects without Send"
)]
/// Owns USB handlers on the core0 executor.
mod device_owner {
    use super::{Driver, USB, UsbDevice, metrics, pin};

    #[embassy_executor::task]
    /// Runs exclusive `device` protocol/handler service forever with core0 work
    /// instrumentation; USB session callbacks remain on this same cooperative core.
    pub(super) async fn probe_usb_device_task(device: &'static mut UsbDevice<'static, Driver<'static, USB>>) {
        metrics::measure(0, pin!(device.run())).await;
    }
}
// CLIPPY-LOCAL P006 — USB handlers and endpoint waits stay on one executor.
#[expect(
    clippy::future_not_send,
    reason = "The core0 CDC task owns a RefCell-backed waker"
)]
/// Owns the CDC class and its outstanding endpoint waits.
mod capture_owner {
    use super::{
        CdcAcmClass, Driver, Duration, EndpointError, RequestParser, SESSION, STATUS, StaticCell, Timer, USB,
        metrics, pin, respond, same_session, storage, with_timeout,
    };

    #[embassy_executor::task]
    /// Owns `cdc` and its affine export/directory buffers indefinitely.
    ///
    /// Parses bounded read-only requests per USB epoch; read inactivity resets parser after five seconds.
    /// Failed transmission waits for a fresh bus generation before any new response,
    /// preventing stale DPRAM bytes from being appended to a later session.
    pub(super) async fn probe_usb_capture_task(cdc: &'static mut CdcAcmClass<'static, Driver<'static, USB>>) {
        /// USB-only 8192-byte lease, separate from the UI capture allocation.
        static BYTES: StaticCell<storage::Payload> = StaticCell::new();
        /// USB-owned snapshot lease; storage borrows it only for a directory refresh.
        static DIRECTORY: StaticCell<storage::Directory> = StaticCell::new();
        let mut bytes = Some(BYTES.init_with(storage::Payload::new));
        let mut directory = Some(DIRECTORY.init_with(|| storage::Directory([Ok(None); 4])));
        let mut serve = async move || -> ! {
            let mut parser = RequestParser::new();
            let mut packet = [0; 64];
            loop {
                cdc.wait_connection().await;
                let Some(epoch) = SESSION.current() else {
                    Timer::after_millis(20).await;
                    continue;
                };
                parser.reset();
                while same_session(epoch) {
                    let count = match with_timeout(
                        Duration::from_secs(5),
                        SESSION.guard(epoch, cdc.read_packet(&mut packet)),
                    )
                    .await
                    {
                        Ok(Ok(Ok(length))) => length,
                        Ok(Ok(Err(EndpointError::BufferOverflow))) => {
                            STATUS.usb_failed(same_session(epoch));
                            break;
                        }
                        Ok(_) => break,
                        Err(_) => {
                            parser.reset();
                            continue;
                        }
                    };
                    if !same_session(epoch) {
                        break;
                    }
                    let mut failed = false;
                    let Some(received) = packet.get(..count) else {
                        STATUS.usb_failed(same_session(epoch));
                        break;
                    };
                    for &byte in received {
                        if let Some(request) = parser.feed(byte)
                            && respond(cdc, epoch, request, &mut bytes, &mut directory).await.is_err()
                        {
                            STATUS.usb_failed(same_session(epoch));
                            failed = true;
                            break;
                        }
                    }
                    if failed {
                        break;
                    }
                }
                // A timed-out IN packet may remain in USB DPRAM. A fresh bus reset /
                // configuration clears it; never append a new response to old bytes.
                SESSION.changed(epoch).await;
            }
        };
        metrics::measure(0, pin!(serve())).await;
    }
}
/// Returns whether `epoch` still names the configured unexhausted USB session.
fn same_session(epoch: Epoch) -> bool { SESSION.matches(epoch) }
/// Returns the wire status for UI `error`; detailed hardware reasons collapse
/// to `StorageError` and are never exposed as payload contents.
const fn status(error: UiError) -> FrameStatus {
    match error {
        UiError::Empty => FrameStatus::Empty,
        UiError::Corrupt => FrameStatus::Corrupt,
        UiError::Unsupported => FrameStatus::Unsupported,
        UiError::Busy => FrameStatus::Busy,
        UiError::NoPeer
        | UiError::Storage
        | UiError::Unavailable
        | UiError::Timeout
        | UiError::ConfirmationExpired
        | UiError::Changed
        | UiError::Clock
        | UiError::Exhausted => FrameStatus::StorageError,
    }
}
// CLIPPY-LOCAL P007 — USB handlers and endpoint waits stay on one executor.
#[expect(
    clippy::future_not_send,
    reason = "Replies borrow the core0 CDC class and its local waker"
)]
/// Returns success after sending the response to `request` and its end marker on `cdc` in `epoch`. Only the
/// read-only storage owner receives the `bytes` and `directory` leases.
///
/// Always reacquires the lease before transmission. Never
/// cancel while waiting for storage, or the single affine exchange would be lost.
///
/// # Errors
/// Wire encoding, endpoint or session failure abandons the current USB epoch.
///
/// # Panics
/// A missing byte or directory lease or mismatched reply violates the sole-requester contract.
async fn respond(
    cdc: &mut CdcAcmClass<'static, Driver<'static, USB>>,
    epoch: Epoch,
    request: Result<Request, WireError>,
    bytes: &mut Option<&'static mut storage::Payload>,
    directory: &mut Option<&'static mut storage::Directory>,
) -> Result<(), ()> {
    match request {
        Err(_) => {
            STATUS.usb_failed(same_session(epoch));
            frame(cdc, epoch, FrameKind::Error, FrameStatus::InvalidRequest, None, 0, &[]).await?;
        }
        Ok(Request::List) => {
            storage::usb_list(directory).await;
            // Reacquire before any endpoint wait so reset/timeout cannot lose the
            // directory, and storage remains free while USB holds this snapshot.
            let slots = directory.as_deref().ok_or(())?;
            for (slot, entry) in (0_u8..).zip(&slots.0) {
                match *entry {
                    Ok(Some(meta)) => {
                        frame(
                            cdc,
                            epoch,
                            FrameKind::ListEntry,
                            FrameStatus::Ok,
                            Some(slot),
                            meta.generation,
                            &list_payload(meta.length, meta.payload_crc).map_err(|_invalid| ())?,
                        )
                        .await?;
                    }
                    Ok(None) => {
                        frame(cdc, epoch, FrameKind::ListEntry, FrameStatus::Empty, Some(slot), 0, &[]).await?;
                    }
                    Err(failure) => {
                        frame(cdc, epoch, FrameKind::ListEntry, status(failure), Some(slot), 0, &[]).await?;
                    }
                }
            }
        }
        Ok(Request::Get(slot)) => {
            assert!(bytes.is_some(), "USB byte lease");
            if let Some(lease) = bytes.take() {
                storage::USB_REQUEST
                    .send(storage::UsbRequest::Get { slot, buffer: lease })
                    .await;
                if let storage::UsbReply::Loaded(buffer) = storage::USB_REPLY.receive().await {
                    *bytes = Some(buffer);
                }
            }
            assert!(bytes.is_some(), "USB get reply");
            // The storage owner has already released the buffer and journal.
            let returned = bytes.as_deref().ok_or(())?;
            match returned.prefix(slot) {
                Ok((meta, payload)) => {
                    frame(
                        cdc,
                        epoch,
                        FrameKind::Capture,
                        FrameStatus::Ok,
                        Some(slot),
                        meta.generation,
                        payload,
                    )
                    .await?;
                }
                Err(failure) => frame(cdc, epoch, FrameKind::Error, status(failure), Some(slot), 0, &[]).await?,
            }
        }
    }
    frame(cdc, epoch, FrameKind::End, FrameStatus::Ok, None, 0, &[]).await
}
// CLIPPY-LOCAL P008 — USB handlers and endpoint waits stay on one executor.
#[expect(
    clippy::future_not_send,
    reason = "Frame writes retain the core0 CDC class across packets"
)]
/// Returns success after sending `kind`, `status`, `slot`, `generation` and `payload` as one frame on `cdc`
/// for `epoch`.
///
/// Exact-64-byte nonempty payloads end with a zero-length packet.
/// Header bytes are encoded directly into the array retained through its packet await.
///
/// # Errors
/// Invalid metadata or transport failure aborts the frame. Earlier packets may have reached the host.
async fn frame(
    cdc: &mut CdcAcmClass<'static, Driver<'static, USB>>,
    epoch: Epoch,
    kind: FrameKind,
    status: FrameStatus,
    slot: Option<u8>,
    generation: u64,
    payload: &[u8],
) -> Result<(), ()> {
    let mut header = [0; HEADER_BYTES];
    FrameHeader::new(kind, status, slot, generation, payload)
        .map_err(|_invalid| ())?
        .encode_into(&mut header)
        .map_err(|_invalid| ())?;
    packet(cdc, epoch, &header).await?;
    for part in payload.chunks(64) {
        packet(cdc, epoch, part).await?;
    }
    if !payload.is_empty() && payload.len().is_multiple_of(64) {
        packet(cdc, epoch, &[]).await?;
    }
    Ok(())
}
// CLIPPY-LOCAL P009 — USB handlers and endpoint waits stay on one executor.
#[expect(
    clippy::future_not_send,
    reason = "Packet submission waits on the CDC class local waker"
)]
/// Returns success when `cdc` accepts one packet from `bytes` under `epoch` in a race with a two-second
/// timeout.
///
/// The locked endpoint waits before its synchronous copy and retains no DMA borrow.
///
/// # Errors
/// Timeout, session change or endpoint failure may leave DPRAM data until a USB reset.
async fn packet(
    cdc: &mut CdcAcmClass<'static, Driver<'static, USB>>,
    epoch: Epoch,
    bytes: &[u8],
) -> Result<(), ()> {
    if !same_session(epoch) {
        return Err(());
    }
    // Locked RP driver awaits only before its synchronous SRAM copy. Cancelling
    // this wait cannot retain a borrowed application buffer or DMA descriptor.
    let mut sending = pin!(with_timeout(
        Duration::from_secs(2),
        SESSION.guard(epoch, cdc.write_packet(bytes))
    ));
    match poll_fn(|cx| poll_packet(sending.as_mut(), cx)).await {
        Ok(Ok(Ok(()))) => Ok(()),
        _ => Err(()),
    }
}

/// Polls the original pinned packet `sending` with `cx`, returning its unchanged readiness/output.
///
/// This one statically dispatched future type shares the endpoint/session/deadline poll body
/// across packet callers. The owner remains in packet: no move, allocation, extra queue or
/// timeout/session reordering occurs, and dropping packet drops the same guarded wait.
#[inline(never)]
fn poll_packet<F>(
    sending: Pin<&mut F>,
    cx: &mut Context<'_>,
) -> Poll<F::Output>
where
    F: Future,
{
    sending.poll(cx)
}
