//! Affine USB directory/payload exchanges with the single journal owner.
//! These waits have no USB deadline or session cancellation: the requester must
//! reacquire its lease before checking the bus generation or awaiting endpoints.

use dashboard_core::discovery::{capture_store as journal, capture_ui as ui};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel;

/// Four independent journal results in slot order; no capture decoding is implied.
#[repr(transparent)]
pub(crate) struct Directory(
    /// Physical slots in ascending order, each independently loadable or failed.
    pub(crate) [Result<Option<journal::StoredCapture>, ui::UiError>; 4],
);

/// The USB task owns one byte array with its load result. Keeping them
/// together prevents a detached length or CRC from describing another lease.
/// The queue moves only the exclusive reference, including on failure.
pub(crate) struct Payload {
    /// Opaque bytes, usable only within the returned successful prefix.
    pub(crate) bytes: [u8; journal::PAYLOAD_MAX],
    /// Latest read disposition. A failed transfer invalidates all prior bytes.
    pub(crate) result: Result<journal::StoredCapture, ui::UiError>,
}

impl Payload {
    /// Return an unopened lease with no readable payload.
    pub(crate) const fn new() -> Self {
        Self {
            bytes: [0; journal::PAYLOAD_MAX],
            result: Err(ui::UiError::Storage),
        }
    }

    /// Return a verified envelope and nonempty prefix for the requested `slot`.
    ///
    /// # Errors
    /// Forward storage errors. Reject stale or inconsistent metadata before
    /// exposing bytes to the USB endpoint, even when the tail contains an old capture.
    pub(crate) fn prefix(
        &self,
        slot: u8,
    ) -> Result<(journal::StoredCapture, &[u8]), ui::UiError> {
        let meta = self.result?;
        if slot >= journal::SLOT_COUNT || meta.slot != slot || meta.generation == 0 || meta.length == 0 {
            return Err(ui::UiError::Corrupt);
        }
        let count = usize::try_from(meta.length).map_err(|_| ui::UiError::Corrupt)?;
        let bytes = self.bytes.get(..count).ok_or(ui::UiError::Corrupt)?;
        Ok((meta, bytes))
    }
}

/// Read-only USB journal requests; no erase/program operation exists here.
pub(crate) enum UsbRequest {
    /// Fill and return this exclusively owned four-slot directory allocation.
    List(
        /// USB-owned snapshot lease; returned after every slot's result is refreshed.
        &'static mut Directory,
    ),
    /// Load an integrity-checked raw payload into the USB-owned allocation.
    Get {
        /// Logical slot index checked by the journal.
        slot: u8,
        /// Exclusive destination lease returned on both success and failure.
        buffer: &'static mut Payload,
    },
}

/// USB result releasing storage ownership before endpoint transmission.
pub(crate) enum UsbReply {
    /// Same directory lease, containing metadata/empty/error for each logical slot.
    Listed(
        /// Original allocation, released by storage before any endpoint wait.
        &'static mut Directory,
    ),
    /// Loaded metadata/result paired with the returned affine byte allocation.
    Loaded(
        /// Original USB allocation, returned on both success and failure.
        &'static mut Payload,
    ),
}

/// Capacity-one read-only USB request queue, shared with the sole storage task.
pub(crate) static USB_REQUEST: Channel<CriticalSectionRawMutex, UsbRequest, 1> = Channel::new();
/// Capacity-one response queue returning each lease before any host wait.
pub(crate) static USB_REPLY: Channel<CriticalSectionRawMutex, UsbReply, 1> = Channel::new();

/// Refreshes `directory` through the journal owner and restores its exclusive lease.
/// Panics if the lease is absent or a mismatched reply violates the sole-requester
/// contract. Must not be cancelled, including during USB reset: no session guard
/// or deadline wraps this exchange. Once returned, storage is free to process UI
/// requests while the caller holds the snapshot through any endpoint waits.
pub(crate) async fn list(directory: &mut Option<&'static mut Directory>) {
    USB_REQUEST
        .send(UsbRequest::List(directory.take().expect("USB directory lease")))
        .await;
    let UsbReply::Listed(returned) = USB_REPLY.receive().await else {
        panic!("USB list reply")
    };
    *directory = Some(returned);
}
