//! Small, owned failure evidence with a bounded rejected declaration prefix.
use super::{Characteristic, ProbeError, Uuid};

/// Local ingress failure and controller-confirmed termination are separate evidence.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::{ConnectionFailureContext, FailureReason};
/// let context = ConnectionFailureContext {
///     local_error: Some(FailureReason::Capacity),
///     disconnect_reason: Some(0x16),
/// };
/// assert_eq!(
///     context.local_error,
///     Some(FailureReason::Capacity),
///     "local failure despite normal termination"
/// );
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ConnectionFailureContext {
    /// First local ingress failure; separate from any later disconnect status.
    pub local_error: Option<FailureReason>,
    /// Raw controller HCI disconnect reason, or absent without terminal evidence.
    pub disconnect_reason: Option<u8>,
}

/// Operation whose failure was observed; a stage label alone does not establish causality.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::FailureStage;
/// assert_eq!(
///     FailureStage::Mtu.label(),
///     "MTU exchange",
///     "failed operation"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureStage {
    /// Link creation and selected-peer identity verification.
    Connect,
    /// ATT exchange-MTU procedure.
    Mtu,
    /// Primary-service enumeration.
    Services,
    /// Characteristic-declaration enumeration.
    Characteristics,
    /// Descriptor enumeration between characteristic boundaries.
    Descriptors,
    /// Allowlisted standard-information characteristic reads.
    DeviceInfo,
    /// Asynchronous connection events or termination evidence.
    ConnectionEvents,
    /// Concurrent ATT/GATT receive task.
    ClientTask,
    /// Whole-inspection deadline or outer lifecycle.
    Inspection,
}
impl FailureStage {
    /// Returns `self`'s diagnostic stage label for display/export.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::FailureStage;
    /// assert_eq!(
    ///     FailureStage::ClientTask.label(),
    ///     "GATT receive task",
    ///     "local task"
    /// );
    /// ```
    #[must_use = "Display the diagnostic classification."]
    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Connect => "connect",
            Self::Mtu => "MTU exchange",
            Self::Services => "primary services",
            Self::Characteristics => "characteristics",
            Self::Descriptors => "descriptors",
            Self::DeviceInfo => "standard information reads",
            Self::ConnectionEvents => "connection events",
            Self::ClientTask => "GATT receive task",
            Self::Inspection => "whole inspection",
        }
    }
}

/// Bounded local/protocol failure classification retaining raw codes where available.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::FailureReason;
/// let reason = FailureReason::Att(5);
/// assert_eq!(reason.code(), Some(5), "ATT code retained");
/// assert_ne!(reason, FailureReason::Hci(5), "different namespaces");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureReason {
    /// Controller transport I/O failed without a more specific raw code.
    Controller,
    /// HCI hardware-error event.
    Hardware(
        /// Raw controller hardware-error code.
        u8,
    ),
    /// The operation's deadline expired.
    Timeout,
    /// Connection ended without a retained raw reason.
    Disconnected,
    /// Connection ended with an HCI reason.
    DisconnectCode(
        /// Raw HCI disconnection reason.
        u8,
    ),
    /// A bounded buffer, queue or host resource could not admit more data.
    Capacity,
    /// Remote ATT error response.
    Att(
        /// Raw ATT error code.
        u8,
    ),
    /// HCI command/status failure.
    Hci(
        /// Raw HCI status code.
        u8,
    ),
    /// Controller event framing could not be decoded.
    HciDecode,
    /// ATT response did not match the pending operation.
    UnexpectedResponse,
    /// Decoded data violated the receiving API's value contract.
    InvalidValue,
    /// ATT payload encoding was malformed.
    Codec,
    /// Operation was incompatible with the host's current state.
    InvalidState,
    /// Required host resource was absent.
    NotFound,
    /// Host did not implement the requested operation.
    Unsupported,
    /// Host resource was already in use.
    Busy,
    /// Unclassified host error; no invented protocol code is attached.
    Other,
    /// Characteristic declaration was neither 5 nor 19 bytes long.
    DeclarationLength,
    /// Declaration handle violated service bounds or monotonic ordering.
    DeclarationOrder,
    /// Characteristic value handle did not follow its declaration within the service.
    ValueHandle,
    /// Connected address/type differed from the explicitly selected peer.
    PeerMismatch,
}
impl FailureReason {
    /// Returns `self`'s classification label; raw protocol codes remain separately available.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::FailureReason;
    /// assert_eq!(
    ///     FailureReason::Hci(8).label(),
    ///     "HCI status",
    ///     "code belongs to controller"
    /// );
    /// ```
    #[must_use = "Display the diagnostic classification."]
    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Controller => "controller I/O",
            Self::Hardware(_) => "controller hardware event",
            Self::Timeout => "deadline expired",
            Self::Disconnected => "disconnected",
            Self::DisconnectCode(_) => "disconnect HCI",
            Self::Capacity => "buffer / resource capacity",
            Self::Att(_) => "ATT error",
            Self::Hci(_) => "HCI status",
            Self::HciDecode => "HCI decode",
            Self::UnexpectedResponse => "unexpected ATT response",
            Self::InvalidValue => "invalid data",
            Self::Codec => "malformed ATT encoding",
            Self::InvalidState => "invalid host state",
            Self::NotFound => "host resource not found",
            Self::Unsupported => "unsupported host operation",
            Self::Busy => "host resource busy",
            Self::Other => "other host error",
            Self::DeclarationLength => "invalid declaration length",
            Self::DeclarationOrder => "invalid declaration order",
            Self::ValueHandle => "invalid value handle",
            Self::PeerMismatch => "connected peer mismatch",
        }
    }

    /// Returns `self`'s retained ATT/HCI/disconnect/hardware code, or `None` for local classifications.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::FailureReason;
    /// assert_eq!(
    ///     FailureReason::DisconnectCode(0).code(),
    ///     Some(0),
    ///     "observed zero"
    /// );
    /// assert_eq!(
    ///     FailureReason::Timeout.code(),
    ///     None,
    ///     "no invented protocol code"
    /// );
    /// ```
    #[must_use = "Inspect protocol codes independently of the local classification."]
    #[inline]
    pub const fn code(self) -> Option<u8> {
        match self {
            Self::Att(code) | Self::Hci(code) | Self::DisconnectCode(code) | Self::Hardware(code) => Some(code),
            Self::Controller
            | Self::Timeout
            | Self::Disconnected
            | Self::Capacity
            | Self::HciDecode
            | Self::UnexpectedResponse
            | Self::InvalidValue
            | Self::Codec
            | Self::InvalidState
            | Self::NotFound
            | Self::Unsupported
            | Self::Busy
            | Self::Other
            | Self::DeclarationLength
            | Self::DeclarationOrder
            | Self::ValueHandle
            | Self::PeerMismatch => None,
        }
    }

    /// Returns the coarse UI error for `self`; unmapped host/declaration failures become discovery errors.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::{FailureReason, ProbeError};
    /// assert_eq!(
    ///     FailureReason::PeerMismatch.error(),
    ///     ProbeError::InvalidPeer,
    ///     "wrong address or type"
    /// );
    /// ```
    #[must_use = "Use the mapped error for probe status."]
    #[inline]
    pub const fn error(self) -> ProbeError {
        match self {
            Self::Controller | Self::Hardware(_) => ProbeError::Transport,
            Self::Timeout => ProbeError::Timeout,
            Self::Disconnected | Self::DisconnectCode(_) => ProbeError::Disconnected,
            Self::Capacity => ProbeError::Capacity,
            Self::PeerMismatch => ProbeError::InvalidPeer,
            Self::Att(_)
            | Self::Hci(_)
            | Self::HciDecode
            | Self::UnexpectedResponse
            | Self::InvalidValue
            | Self::Codec
            | Self::InvalidState
            | Self::NotFound
            | Self::Unsupported
            | Self::Busy
            | Self::Other
            | Self::DeclarationLength
            | Self::DeclarationOrder
            | Self::ValueHandle => ProbeError::Discovery,
        }
    }
}

/// Rejected ATT declaration with its original length and bounded wire prefix.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::RejectedDeclaration;
/// let rejected = RejectedDeclaration::from_wire(2, &[0x02, 3]);
/// assert_eq!(rejected.handle(), 2, "declaration handle");
/// assert_eq!(rejected.value_handle(), None, "high byte missing");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RejectedDeclaration {
    /// Declaration attribute handle returned by the remote peer.
    handle: u16,
    /// Original wire length in bytes, saturated at `u16::MAX` for synthetic oversized input.
    length: u16,
    /// First 19 wire bytes, zero-padded beyond the retained prefix.
    prefix: [u8; 19],
}
impl RejectedDeclaration {
    /// Returns the reported declaration handle, even for an incomplete value handle.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::RejectedDeclaration;
    /// let rejected = RejectedDeclaration::from_wire(2, &[]);
    /// assert_eq!(
    ///     rejected.handle(),
    ///     2,
    ///     "attribute handle survives an empty value"
    /// );
    /// ```
    #[must_use = "Use the reported declaration handle for diagnosis."]
    #[inline]
    pub const fn handle(&self) -> u16 { self.handle }

    /// Returns rejected evidence for declaration `handle` and raw `bytes`, retaining
    /// the first 19 bytes. ATT lengths fit u16; longer synthetic lengths saturate.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::RejectedDeclaration;
    /// let rejected = RejectedDeclaration::from_wire(2, &[1; 20]);
    /// assert_eq!(rejected.bytes(), &[1; 19], "retained prefix");
    /// assert_eq!(rejected.length(), 20, "wire length");
    /// ```
    #[must_use = "Retain the declaration prefix for diagnosis."]
    #[inline]
    pub fn from_wire(
        handle: u16,
        bytes: &[u8],
    ) -> Self {
        let mut prefix = [0; 19];
        for (target, &byte) in prefix.iter_mut().zip(bytes) {
            *target = byte;
        }
        Self {
            handle,
            length: bytes.len().try_into().unwrap_or(u16::MAX),
            prefix,
        }
    }

    /// Returns `self`'s original wire length in bytes, possibly saturated at `u16::MAX`.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::RejectedDeclaration;
    /// let rejected = RejectedDeclaration::from_wire(3, &[]);
    /// assert_eq!(rejected.length(), 0, "empty declaration");
    /// ```
    #[must_use = "Check whether the stored prefix contains the entire declaration."]
    #[inline]
    pub const fn length(&self) -> u16 { self.length }

    /// Returns `self`'s retained prefix of `min(original length, 19)` bytes.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::RejectedDeclaration;
    /// let rejected = RejectedDeclaration::from_wire(7, &[2, 1]);
    /// assert_eq!(
    ///     rejected.bytes(),
    ///     &[2, 1],
    ///     "partial handle retains original bytes"
    /// );
    /// ```
    #[must_use = "Inspect the original declaration prefix."]
    #[inline]
    pub fn bytes(&self) -> &[u8] { self.prefix.get(..usize::from(self.length)).unwrap_or(&self.prefix) }

    /// Returns the little-endian value-handle candidate in `self`'s bytes 1..3,
    /// or `None` when fewer than three bytes were observed. Does not validate that handle.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::RejectedDeclaration;
    /// let short = RejectedDeclaration::from_wire(1, &[2, 4]);
    /// assert_eq!(short.value_handle(), None, "missing high byte");
    /// let full = RejectedDeclaration::from_wire(1, &[2, 4, 1]);
    /// assert_eq!(full.value_handle(), Some(0x0104), "little-endian handle");
    /// ```
    #[must_use = "Check whether a complete handle was present."]
    #[inline]
    pub fn value_handle(&self) -> Option<u16> {
        (self.length >= 3).then(|| u16::from_le_bytes([self.prefix[1], self.prefix[2]]))
    }

    /// Reconstructs evidence for `handle`, original byte `length` and retained `bytes`.
    /// Returns `None` unless the prefix has exactly `min(length, 19)` bytes;
    /// successful reconstruction preserves the original length without inventing tail data.
    ///
    /// An 18-byte prefix cannot represent a 20-byte declaration. See
    /// [`retained_declaration_requires_full_bounded_prefix`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/discovery/failure.rs).
    pub(crate) fn from_prefix(
        handle: u16,
        length: u16,
        bytes: &[u8],
    ) -> Option<Self> {
        if bytes.len() != usize::from(length).min(19) {
            return None;
        }
        let mut value = Self::from_wire(handle, bytes);
        value.length = length;
        Some(value)
    }
}

/// First operation failure with optional query, ordering and timing evidence.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::{FailureReason, FailureStage, InspectionFailure, ProbeError};
/// let failure = InspectionFailure::new(FailureStage::Connect, FailureReason::Controller);
/// assert_eq!(
///     failure.error(),
///     ProbeError::Connect,
///     "stage-specific presentation"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InspectionFailure {
    /// Operation stage where the failure was observed.
    pub stage: FailureStage,
    /// Local/protocol failure classification, including a raw code when known.
    pub reason: FailureReason,
    /// Application query range, NOT the handle from a remote ATT Error Response.
    pub range: Option<(u16, u16)>,
    /// Last accepted declaration/value in this service, NOT the failed request cursor.
    pub last_accepted: Option<(u16, u16)>,
    /// First tuple rejected by the application guard; absent for lower-layer errors.
    pub rejected: Option<RejectedDeclaration>,
    /// Operation duration in milliseconds, or unavailable when not measured.
    pub elapsed_ms: Option<u32>,
}
impl InspectionFailure {
    /// Returns failure evidence for `stage` and `reason` with no query, tuple or timing context.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::{FailureReason, FailureStage, InspectionFailure};
    /// let failure = InspectionFailure::new(FailureStage::Descriptors, FailureReason::Timeout);
    /// assert_eq!(failure.elapsed_ms, None, "duration unavailable");
    /// assert_eq!(failure.range, None, "no fabricated handle range");
    /// ```
    #[must_use = "Attach the failure to its inspection."]
    #[inline]
    pub const fn new(
        stage: FailureStage,
        reason: FailureReason,
    ) -> Self {
        Self {
            stage,
            reason,
            range: None,
            last_accepted: None,
            rejected: None,
            elapsed_ms: None,
        }
    }

    /// Returns `self`'s UI error. Timeout and peer mismatch retain their categories;
    /// other connect-stage failures become `Connect`, with remaining stages mapped by reason.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::{FailureReason, FailureStage, InspectionFailure, ProbeError};
    /// let failure = InspectionFailure::new(FailureStage::Connect, FailureReason::Timeout);
    /// assert_eq!(
    ///     failure.error(),
    ///     ProbeError::Timeout,
    ///     "timeout remains explicit"
    /// );
    /// ```
    #[must_use = "Use the mapped error for probe status."]
    #[inline]
    pub const fn error(self) -> ProbeError {
        if matches!(self.stage, FailureStage::Connect)
            && !matches!(self.reason, FailureReason::Timeout | FailureReason::PeerMismatch)
        {
            ProbeError::Connect
        } else {
            self.reason.error()
        }
    }
}

/// Validate a characteristic declaration returned by the real ATT client.
///
/// A later declaration must follow the previous value, within the selected service.
/// `start`/`end` are inclusive service handles; `previous_value` is the last accepted
/// value handle (zero before the first); `declaration` is this tuple's attribute handle.
/// `bytes` contains properties, little-endian value handle, and a 16- or 128-bit UUID.
/// Returns a characteristic only for 5/19-byte declarations strictly after `start`
/// and `previous_value`, before `end`, with a later value handle no greater than `end`.
///
/// # Errors
/// Returns the first length/order/value-handle violation without mutating inventory.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::{FailureReason, characteristic_from_wire};
/// let wire = [2, 3, 0, 0, 0x2A];
/// assert_eq!(
///     characteristic_from_wire(1, 3, 0, 2, &wire).map(|entry| entry.handle),
///     Ok(3),
///     "inclusive service end"
/// );
/// assert_eq!(
///     characteristic_from_wire(1, 3, 0, 2, &[2, 3]),
///     Err(FailureReason::DeclarationLength),
///     "short tuple"
/// );
/// ```
#[inline]
pub fn characteristic_from_wire(
    start: u16,
    end: u16,
    previous_value: u16,
    declaration: u16,
    bytes: &[u8],
) -> Result<Characteristic, FailureReason> {
    let Some((&[properties, low, high], uuid)) = bytes.split_first_chunk::<3>() else {
        return Err(FailureReason::DeclarationLength);
    };
    if !matches!(uuid.len(), 2 | 16) {
        return Err(FailureReason::DeclarationLength);
    }
    if start == 0 || end < start || declaration <= start || declaration <= previous_value || declaration >= end {
        return Err(FailureReason::DeclarationOrder);
    }
    let handle = u16::from_le_bytes([low, high]);
    if handle <= declaration || handle > end {
        return Err(FailureReason::ValueHandle);
    }
    Ok(Characteristic {
        service_start: start,
        declaration,
        handle,
        properties,
        uuid: Uuid::from_wire(uuid).ok_or(FailureReason::DeclarationLength)?,
    })
}

#[cfg(test)]
/// Retained declaration prefixes must agree with the reported wire length.
mod tests {
    use super::RejectedDeclaration;

    /// A reported 20-byte declaration needs its full 19-byte prefix.
    ///
    /// # Panics
    /// Fails if a short prefix is accepted or the original wire length is lost.
    #[test]
    fn retained_declaration_requires_full_bounded_prefix() {
        assert_eq!(RejectedDeclaration::from_prefix(2, 20, &[0; 18]), None);
        let retained = RejectedDeclaration::from_prefix(2, 20, &[0; 19]);
        assert_eq!(retained.as_ref().map(RejectedDeclaration::length), Some(20));
        assert_eq!(
            retained.as_ref().map(RejectedDeclaration::bytes),
            Some([0; 19].as_slice())
        );
    }
}
