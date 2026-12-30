//! Single core0 journal owner. Byte leases are returned even after failed I/O.
use core::pin::pin;
use core::sync::atomic::Ordering;

use dashboard_core::discovery::names::SavedIdentity;
use dashboard_core::discovery::{capture, capture_store as journal, capture_ui as ui, saved_page_count};
use dashboard_core::maintenance::Request;
use dashboard_pico2::flash_guard::{CheckedFlash, Error as FlashError, WriteConditions};
use embassy_futures::select::{Either, select};
use embassy_futures::yield_now;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel;
use static_cell::StaticCell;

use crate::status::Fault;
use crate::{bridge, capture_reply, maintenance, metrics, radio};

#[path = "capture_admission.rs"]
/// Full capture checks above the opaque journal.
///
pub mod admission;

pub(crate) use crate::capture_reply::Reply as UiReply;
/// Explicit local UI journal operations; only Save/Reset can mutate persistent bytes.
pub(crate) enum UiOperation {
    /// Inspect four slot states and decode supported saved identities.
    List,
    /// Load and fully decode one selected supported capture.
    Load(
        /// Logical slot index 0..4; the journal rejects other indices.
        u8,
    ),
    /// Store an already frozen payload only if both physical copies remain empty.
    Save {
        /// Logical slot index, checked again by journal admission.
        slot: u8,
        /// Initialized prefix of the supplied byte lease; oversized lengths reject.
        length: u16,
    },
    /// A separately confirmed replacement. The journal must still reject unknown formats.
    Replace {
        /// Zero-based destination, rechecked before either copy can change.
        slot: u8,
        /// Initialized prefix of the exclusive byte lease.
        length: u16,
    },
    /// Explicit local destructive reset of both copies in a slot.
    Reset(
        /// Logical slot selected by the UI's separate Reset confirmation.
        u8,
    ),
}
/// Owned UI request with an optional affine payload allocation.
pub(crate) struct UiRequest {
    /// Capture UI request identity echoed even on failure.
    pub id: ui::RequestId,
    /// Frozen operation selected before storage admission.
    pub operation: UiOperation,
    /// Exclusive UI buffer; returned through the response on every ordinary path.
    pub buffer: Option<&'static mut [u8; journal::PAYLOAD_MAX]>,
}
/// Read-only USB queue protocol, shared with native ownership regressions.
#[path = "usb_storage.rs"]
pub mod exchange;
pub(crate) use self::exchange::{Directory, Payload, USB_REPLY, USB_REQUEST, UsbReply, UsbRequest, list as usb_list};
/// Capacity-one local UI operation queue.
pub(crate) static UI_REQUEST: Channel<CriticalSectionRawMutex, UiRequest, 1> = Channel::new();
/// Affine result envelope exchange; storage waits until core1 returns the record.
pub(crate) static UI_REPLY: capture_reply::Mailbox = capture_reply::Mailbox::new();
/// Single payload allocation exclusively circulated between UI and storage.
static UI_BYTES: StaticCell<[u8; journal::PAYLOAD_MAX]> = StaticCell::new();
/// Returns the zeroed UI payload lease once.
///
/// # Panics
/// Repeated initialization violates the single UI owner contract.
pub(crate) fn ui_buffer() -> &'static mut [u8; journal::PAYLOAD_MAX] {
    UI_BYTES.init_with(|| [0; journal::PAYLOAD_MAX])
}

/// Sole journal backend; no concurrent owner may interleave inspection and mutation.
struct Storage {
    /// Capture-only checked physical flash handle.
    flash: CheckedFlash,
}
#[derive(Debug)]
/// Hardware admission failure or mutation barrier/operation failure.
enum Error {
    /// Direct read or qualification failure from the checked handle.
    Flash(
        /// Original flash guard error.
        FlashError,
    ),
    /// One erase/page operation failed before or during its maintenance ticket.
    Maintenance(
        /// Original barrier or nested flash failure.
        maintenance::Error<FlashError>,
    ),
}
impl journal::Storage for Storage {
    /// Physical flash or owner/deadline failure retained by the journal.
    type Error = Error;

    /// Reads physical `offset` into `bytes`, then yields. Returns the checked flash
    /// result; the synchronous copy ends before yielding and never spans an await.
    async fn read(
        &mut self,
        offset: u32,
        bytes: &mut [u8],
    ) -> Result<(), Error> {
        let result = self.flash.read(offset, bytes).map_err(Error::Flash);
        yield_now().await;
        result
    }

    /// Erases one sector at physical `offset` under its own maintenance ticket.
    /// Returns checked mutation/barrier failure; never cancel during restoration.
    async fn erase_sector(
        &mut self,
        offset: u32,
    ) -> Result<(), Error> {
        maintenance::run(|request| self.flash.erase(offset, conditions(request)))
            .await
            .map_err(Error::Maintenance)
    }

    /// Programs one SRAM page of `bytes` at physical `offset` under its own maintenance ticket.
    /// Returns checked mutation/barrier failure and resumes owners between pages.
    async fn program_page(
        &mut self,
        offset: u32,
        bytes: &[u8; 256],
    ) -> Result<(), Error> {
        maintenance::run(|request| self.flash.program(offset, bytes, conditions(request)))
            .await
            .map_err(Error::Maintenance)
    }
}
/// Returns current write permission for `request` plus display/radio quiescence;
/// the flash handle independently rechecks physical peripheral and SRAM bounds.
fn conditions(request: Request) -> WriteConditions {
    WriteConditions {
        maintenance_valid: maintenance::writing(request),
        display_idle: !bridge::DISPLAY_ACTIVE.load(Ordering::SeqCst),
        radio_idle: radio::bus_idle(),
    }
}
/// Returns the UI classification of journal `error`, latching Storage except for
/// expected Empty. Logs detailed hardware/barrier failures without payload bytes.
fn error(error: &journal::Error<Error>) -> ui::UiError {
    if !matches!(*error, journal::Error::Empty) {
        bridge::STATUS.record(Fault::Storage);
    }
    match *error {
        journal::Error::Empty => ui::UiError::Empty,
        journal::Error::UnsupportedSchema(_) => ui::UiError::Unsupported,
        journal::Error::Corrupt | journal::Error::AmbiguousGeneration | journal::Error::VerifyFailed => {
            ui::UiError::Corrupt
        }
        journal::Error::Storage(Error::Flash(cause)) => {
            probe_log!(warn, "probe.capture flash {:?}", cause);
            ui::UiError::Storage
        }
        journal::Error::Storage(Error::Maintenance(maintenance::Error::Drain)) => {
            probe_log!(warn, "probe.capture display drain deadline");
            ui::UiError::Storage
        }
        journal::Error::Storage(Error::Maintenance(maintenance::Error::Gate(reason))) => {
            probe_log!(warn, "probe.capture maintenance gate {=str}", reason.label());
            ui::UiError::Storage
        }
        journal::Error::Storage(Error::Maintenance(maintenance::Error::Operation(reason))) => {
            probe_log!(warn, "probe.capture maintenance write {:?}", reason);
            ui::UiError::Storage
        }
        journal::Error::InvalidSlot
        | journal::Error::InvalidLength
        | journal::Error::BufferTooSmall
        | journal::Error::GenerationExhausted => ui::UiError::Storage,
    }
}
/// Returns the UI classification of admission `cause`, preserving version/corrupt/
/// changed distinctions and publishing only actual capture fault categories.
fn admission_error(cause: admission::Error<Error>) -> ui::UiError {
    let error = match cause {
        admission::Error::Journal(failure) => error(&failure),
        admission::Error::Unsupported => ui::UiError::Unsupported,
        admission::Error::Corrupt => ui::UiError::Corrupt,
        admission::Error::Changed => ui::UiError::Changed,
    };
    bridge::STATUS.capture_error(error);
    error
}
/// Fills `slots` in index order using exclusive `storage`, independently retaining
/// each slot's metadata/error.
///
/// Reads opaque journal integrity, not capture bodies;
/// supported old copies remain readable beside unsupported/damaged siblings.
async fn listing(
    storage: &mut Storage,
    slots: &mut Directory,
) {
    for (slot, out) in (0_u8..).zip(&mut slots.0) {
        *out = match journal::inspect_slot(storage, slot).await {
            Ok(info) => {
                // An intact old copy stays readable. Unknown or damaged copies
                // without one must be explicitly reset locally before save.
                info.selected().map_or_else(
                    || {
                        if info
                            .copies()
                            .iter()
                            .any(|copy| matches!(*copy, Err(journal::CopyIssue::UnsupportedSchema(_))))
                        {
                            Err(ui::UiError::Unsupported)
                        } else if info.copies().iter().any(|copy| *copy != Err(journal::CopyIssue::Empty)) {
                            Err(ui::UiError::Corrupt)
                        } else {
                            Ok(None)
                        }
                    },
                    |selected| Ok(Some(selected)),
                )
            }
            Err(failure) => Err(error(&failure)),
        };
        if let Err(failure) = *out {
            bridge::STATUS.capture_error(failure);
        }
    }
}
/// Fills `listing` using `storage`, reusable `bytes`, and `decoder`.
///
/// Each label requires full capture decoding; failed entries clear their identity
/// and become unavailable/corrupt/unsupported without discarding other slots.
/// Returns success after all four entries have been populated.
///
/// # Errors
/// Returns a storage failure if the mailbox is not a full directory reply.
async fn ui_listing(
    storage: &mut Storage,
    decoder: &mut capture::Decoder,
    bytes: &mut [u8; journal::PAYLOAD_MAX],
    listing: &mut ui::Completion,
) -> Result<(), ui::UiError> {
    for slot in 0..journal::SLOT_COUNT {
        let entry = listing.listing_mut(usize::from(slot)).ok_or(ui::UiError::Storage)?;
        let (out, identity) = (&mut entry.0, &mut entry.1);
        *identity = None;
        *out = match admission::directory_entry(storage, decoder, slot, bytes).await {
            Ok((state, saved_identity)) => {
                *identity = saved_identity;
                state
            }
            Err(failure) => {
                match admission_error(failure) {
                    ui::UiError::Corrupt => ui::Slot::Corrupt,
                    ui::UiError::Unsupported => ui::Slot::Unsupported,
                    ui::UiError::NoPeer
                    | ui::UiError::Busy
                    | ui::UiError::Empty
                    | ui::UiError::Storage
                    | ui::UiError::Unavailable
                    | ui::UiError::Timeout
                    | ui::UiError::ConfirmationExpired
                    | ui::UiError::Changed
                    | ui::UiError::Clock
                    | ui::UiError::Exhausted => ui::Slot::Unavailable,
                }
            }
        };
        if matches!(
            *out,
            ui::Slot::Corrupt
                | ui::Slot::Unsupported
                | ui::Slot::Unavailable
                | ui::Slot::SavedBlocked { generation: _ }
        ) {
            bridge::STATUS.record(Fault::Storage);
        }
    }
    Ok(())
}
#[embassy_executor::task]
/// Owns `flash` indefinitely and serializes UI/USB requests.
///
/// Returns every byte lease on ordinary errors and awaits UI envelope return before accepting work.
/// Never cancel: a request may be in a flash mutation, restoration or affine reply
/// exchange. This task cannot send BLE traffic or flash outside the capture region.
pub(crate) async fn probe_storage_task(flash: CheckedFlash) {
    let serve = async move || -> ! {
        /// Sole parsing metadata workspace; borrowed views prevent concurrent reuse.
        /// Static placement avoids moving metadata with the storage task's future.
        static DECODER: StaticCell<capture::Decoder> = StaticCell::new();
        /// Single response envelope filled in place to avoid large future copies.
        static REPLY: StaticCell<UiReply> = StaticCell::new();
        let mut storage = Storage { flash };
        let decoder = DECODER.init_with(capture::Decoder::new);
        let mut reply = REPLY.init_with(UiReply::new);
        loop {
            match select(UI_REQUEST.receive(), USB_REQUEST.receive()).await {
                Either::First(request) => {
                    handle_ui(&mut storage, decoder, request, reply).await;
                    reply = UI_REPLY.publish(reply).await;
                }
                Either::Second(UsbRequest::List(slots)) => {
                    // Fill the USB-owned allocation directly. Returning its lease
                    // releases storage before the host can stall endpoint sends.
                    listing(&mut storage, slots).await;
                    USB_REPLY.send(UsbReply::Listed(slots)).await;
                }
                Either::Second(UsbRequest::Get { slot, buffer }) => {
                    buffer.result = journal::load_slot(&mut storage, slot, &mut buffer.bytes)
                        .await
                        .map_err(|failure| error(&failure));
                    USB_REPLY.send(UsbReply::Loaded(buffer)).await;
                }
            }
        }
    };
    metrics::measure(0, pin!(serve())).await;
}
/// Executes owned `request` against `storage` with reusable `decoder`, filling
/// `reply` in place. The incoming lease always moves into the reply; errors set a
/// failure completion and latch status.
///
/// No response publication occurs until the operation/restoration ends.
/// Save/Reset hold the exclusive operation gate across admission and restoration;
/// a live connection returns Busy with the original byte lease and no mutation.
/// List/Load only read flash and do not take the mutation gate.
///
/// # Panics
/// A buffer left in the previous reply violates exclusive lease ownership.
async fn handle_ui(
    storage: &mut Storage,
    decoder: &mut capture::Decoder,
    request: UiRequest,
    reply: &mut UiReply,
) {
    assert!(reply.buffer.is_none(), "previous UI lease still held");
    reply.id = request.id;
    reply.completion = ui::Completion::failed(ui::UiError::Storage);
    reply.buffer = request.buffer;
    reply.length = 0;
    // UI eligibility is advisory: a newer Inspect can race a queued mutation.
    // Keep this lease across every page, readback and maintenance restoration.
    let _mutation = if matches!(
        request.operation,
        UiOperation::Save { slot: _, length: _ } | UiOperation::Replace { slot: _, length: _ } | UiOperation::Reset(_)
    ) {
        let Some(lease) = bridge::OPERATION_GATE.mutation() else {
            reply.completion = ui::Completion::failed(ui::UiError::Busy);
            return;
        };
        Some(lease)
    } else {
        None
    };
    let result = match request.operation {
        UiOperation::List => {
            match reply.buffer.as_deref_mut() {
                None => Err(ui::UiError::Storage),
                Some(bytes) => {
                    // Fill the final reply in place; the existing affine byte
                    // lease visits each slot without another payload allocation.
                    reply.completion = ui::Completion::listed([ui::Slot::Unavailable; 4], [None; 4]);
                    ui_listing(storage, decoder, bytes, &mut reply.completion).await
                }
            }
        }
        UiOperation::Load(slot) => {
            match reply.buffer.as_deref_mut() {
                None => Err(ui::UiError::Storage),
                Some(bytes) => {
                    admission::load(storage, slot, bytes)
                        .await
                        .map_err(admission_error)
                        .and_then(|meta| {
                            let length = usize::try_from(meta.length).map_err(|_overflow| ui::UiError::Corrupt)?;
                            let prefix = bytes.get(..length).ok_or(ui::UiError::Corrupt)?;
                            reply.length = length;
                            match decoder.decode(prefix) {
                                Ok(view) => {
                                    reply.completion = ui::Completion::loaded(saved_page_count(&view));
                                    Ok(())
                                }
                                Err(capture::CaptureError::Version) => Err(ui::UiError::Unsupported),
                                Err(_) => Err(ui::UiError::Corrupt),
                            }
                        })
                }
            }
        }
        UiOperation::Save { slot, length: used } | UiOperation::Replace { slot, length: used } => {
            let overwrite = matches!(request.operation, UiOperation::Replace { slot: _, length: _ });
            if let Some(bytes) = reply
                .buffer
                .as_deref()
                .and_then(|buffer| buffer.get(..usize::from(used)))
            {
                admission::save(storage, decoder, slot, bytes, overwrite)
                    .await
                    .map_err(admission_error)
                    .and_then(|meta| {
                        // Derive from the same admitted bytes whose journal
                        // write and readback succeeded, never the live peer.
                        let view = decoder.decode(bytes).map_err(|_malformed| ui::UiError::Corrupt)?;
                        reply.completion = ui::Completion::saved(meta.generation, SavedIdentity::from_capture(&view));
                        Ok(())
                    })
            } else {
                Err(ui::UiError::Storage)
            }
        }

        UiOperation::Reset(slot) => {
            journal::reset_slot(storage, slot)
                .await
                .map(|()| reply.completion = ui::Completion::reset())
                .map_err(|failure| error(&failure))
        }
    };
    if let Err(error) = result {
        bridge::STATUS.capture_error(error);
        reply.completion = ui::Completion::failed(error);
    }
}
