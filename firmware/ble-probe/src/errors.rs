//! Bounded classifications used by the radio and exact-dependency host tests.
use dashboard_core::discovery::{FailureReason, ReadResult};
use trouble_host::att::AttErrorCode;
use trouble_host::{BleHostError, Error};

/// Returns the bounded classification of `error`, preserving ATT/HCI/hardware
/// numeric codes while deliberately omitting arbitrary controller-specific data.
///
/// Does not retry, request security, or decide whether cleanup was acknowledged.
pub(crate) fn failure_reason<E>(error: BleHostError<E>) -> FailureReason {
    match error {
        BleHostError::Controller(_) => FailureReason::Controller,
        BleHostError::BleHost(host_error) => {
            match host_error {
                Error::Timeout => FailureReason::Timeout,
                Error::Disconnected | Error::ChannelClosed => FailureReason::Disconnected,
                Error::InsufficientSpace
                | Error::OutOfMemory
                | Error::ConnectionLimitReached
                | Error::GattSubscriberLimitReached
                | Error::NoChannelAvailable => FailureReason::Capacity,
                Error::Att(code) => FailureReason::Att(code.to_u8()),
                Error::Hci(code) => FailureReason::Hci(code.into()),
                Error::HciDecode(_) => FailureReason::HciDecode,
                Error::HardwareError(code) => FailureReason::Hardware(code),
                Error::UnexpectedGattResponse => FailureReason::UnexpectedResponse,
                Error::CodecError(_) => FailureReason::Codec,
                Error::InvalidState => FailureReason::InvalidState,
                Error::NotFound => FailureReason::NotFound,
                Error::NotSupported | Error::ExtendedAdvertisingNotSupported => FailureReason::Unsupported,
                Error::Busy | Error::NoPermits | Error::AlreadyInUse => FailureReason::Busy,
                Error::InvalidValue
                | Error::InvalidUuidLength(_)
                | Error::UnexpectedDataLength { expected: _, actual: _ }
                | Error::CannotConstructGattValue(_)
                | Error::MalformedCharacteristicDeclaration { expected: _, actual: _ }
                | Error::InvalidCharacteristicDeclarationData
                | Error::FailedToFinalize { expected: _, actual: _ }
                | Error::Advertisement(_)
                | Error::InvalidChannelId
                | Error::ConfigFilterAcceptListIsEmpty => FailureReason::InvalidValue,
                Error::L2capConnectError(_) | Error::Other => FailureReason::Other,
            }
        }
    }
}
/// Classifies read `code` without retry or security escalation; callers retain its raw value.
/// Returns an error for an invalidated database.
///
/// Authentication, encryption, key-size and authorization failures remain protected. Other denials are unavailable.
///
/// Database invalidation follows [GATT 2.5.2](https://www.bluetooth.com/wp-content/uploads/Files/Specification/HTML/Core-61/out/en/host/generic-attribute-profile--gatt-.html).
pub(crate) fn device_info_att_result(code: AttErrorCode) -> ReadResult {
    if code == AttErrorCode::DATABASE_OUT_OF_SYNC {
        ReadResult::Error
    } else if matches!(
        code,
        AttErrorCode::INSUFFICIENT_AUTHENTICATION
            | AttErrorCode::INSUFFICIENT_ENCRYPTION
            | AttErrorCode::INSUFFICIENT_ENCRYPTION_KEY_SIZE
            | AttErrorCode::INSUFFICIENT_AUTHORISATION
    ) {
        ReadResult::Protected
    } else {
        ReadResult::Unavailable
    }
}
