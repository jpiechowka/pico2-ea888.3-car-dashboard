#![feature(
    marked_unchecked_type_aliases,
    multiple_supertrait_upcastable,
    must_not_suspend,
    non_exhaustive_omitted_patterns_lint,
    strict_provenance_lints,
    supertrait_item_shadowing,
    unqualified_local_imports
)]
#![cfg_attr(doc, feature(rustdoc_missing_doc_code_examples))]
#![cfg_attr(doc, deny(rustdoc::missing_doc_code_examples))]
#![doc(test(attr(deny(warnings))))]
#![deny(clippy::print_stderr, clippy::print_stdout, unsafe_code)]
//! Probe failure taxonomy against the locked host dependency, preserving codes without private payload bytes.
#[path = "../../firmware/ble-probe/src/errors.rs"]
pub mod errors;

#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[cfg(test)]
mod tests {
    //! Check every ATT, controller and hardware status byte and classify representative host failures.
    use bt_hci::FromHciBytesError;
    use bt_hci::param::Status;
    use dashboard_core::discovery::{FailureReason, ReadResult};
    use trouble_host::advertise::AdvertisementDataError;
    use trouble_host::att::{Att, AttErrorCode};
    use trouble_host::l2cap::LeCreditConnResultCode;
    use trouble_host::{BleHostError, Error};

    use super::checks::{Checked as _, check, check_eq};
    use super::errors;

    /// Returns production bounded classification for host-stack `error`; controller
    /// I/O errors are exercised separately because they use the outer error variant.
    fn classify(error: Error) -> FailureReason { errors::failure_reason(BleHostError::<()>::BleHost(error)) }

    /// Every ATT error byte remains the exact remote code rather than a generic local failure.
    ///
    /// # Errors
    /// Returns an error for a remote ATT error code changed by classification.
    #[test]
    fn all_att_bytes_preserve_the_remote_code() -> Result<(), String> {
        for code in u8::MIN..=u8::MAX {
            check_eq!(classify(Error::Att(AttErrorCode::new(code))), FailureReason::Att(code));
        }
        Ok(())
    }

    /// Security errors remain protected, database invalidation is terminal, and other denials remain unavailable.
    ///
    /// # Errors
    /// Returns an error for a protected, invalidated or unavailable ATT value classified in the wrong family.
    #[test]
    fn only_authentication_authorization_and_encryption_errors_mark_values_protected() -> Result<(), String> {
        for code in u8::MIN..=u8::MAX {
            let expected = match code {
                0x05 | 0x08 | 0x0C | 0x0F => ReadResult::Protected,
                0x12 => ReadResult::Error,
                _ => ReadResult::Unavailable,
            };
            check_eq!(
                errors::device_info_att_result(AttErrorCode::new(code)),
                expected,
                "ATT {code:02x}"
            );
        }
        Ok(())
    }

    /// HCI success remains success and all nonzero controller statuses retain their exact error code.
    ///
    /// # Errors
    /// Returns an error for a rejected success, accepted HCI failure or altered controller code.
    #[test]
    fn all_nonzero_hci_statuses_preserve_the_controller_code() -> Result<(), String> {
        check!(Status::SUCCESS.to_result().is_ok());
        for code in 1..=u8::MAX {
            let error = Status::new(code).to_result().err().checked()?;
            check_eq!(classify(Error::Hci(error)), FailureReason::Hci(code));
        }
        Ok(())
    }

    /// Hardware Error event bytes retain their distinct family and complete vendor code, including zero.
    ///
    /// # Errors
    /// Returns an error if classification changes the original hardware error code or its family.
    #[test]
    fn all_hardware_error_bytes_preserve_the_vendor_code() -> Result<(), String> {
        for code in u8::MIN..=u8::MAX {
            check_eq!(classify(Error::HardwareError(code)), FailureReason::Hardware(code));
        }
        Ok(())
    }

    /// Controller I/O, HCI byte decoding and ATT codec failures keep separate actionable classifications.
    ///
    /// # Errors
    /// Returns an error for accepted malformed ATT bytes or a merged controller, HCI or ATT error family.
    #[test]
    fn controller_io_and_decode_failures_remain_distinct() -> Result<(), String> {
        check_eq!(
            errors::failure_reason(BleHostError::Controller(())),
            FailureReason::Controller
        );
        for error in [FromHciBytesError::InvalidSize, FromHciBytesError::InvalidValue] {
            check_eq!(classify(Error::HciDecode(error)), FailureReason::HciDecode);
        }
        // Public ATT decoding supplies both variants of Trouble's private codec type.
        for packet in [&[][..], &[0x09, 1, 0][..]] {
            let error = Att::decode(packet).err().checked()?;
            check_eq!(classify(Error::CodecError(error)), FailureReason::Codec);
        }
        Ok(())
    }

    /// Lifecycle/resource/availability errors preserve stable action families across the locked host-stack variants.
    ///
    /// # Errors
    /// Returns an error for a changed host lifecycle, resource or availability classification.
    #[test]
    fn host_lifecycle_capacity_and_availability_families_remain_actionable() -> Result<(), String> {
        for (error, expected) in [
            (Error::Timeout, FailureReason::Timeout),
            (Error::Disconnected, FailureReason::Disconnected),
            (Error::ChannelClosed, FailureReason::Disconnected),
            (Error::InsufficientSpace, FailureReason::Capacity),
            (Error::OutOfMemory, FailureReason::Capacity),
            (Error::ConnectionLimitReached, FailureReason::Capacity),
            (Error::GattSubscriberLimitReached, FailureReason::Capacity),
            (Error::NoChannelAvailable, FailureReason::Capacity),
            (Error::UnexpectedGattResponse, FailureReason::UnexpectedResponse),
            (Error::InvalidState, FailureReason::InvalidState),
            (Error::NotFound, FailureReason::NotFound),
            (Error::NotSupported, FailureReason::Unsupported),
            (Error::ExtendedAdvertisingNotSupported, FailureReason::Unsupported),
            (Error::Busy, FailureReason::Busy),
            (Error::NoPermits, FailureReason::Busy),
            (Error::AlreadyInUse, FailureReason::Busy),
            (Error::Other, FailureReason::Other),
        ] {
            let label = format!("{error:?}");
            check_eq!(classify(error), expected, "{label}");
        }
        Ok(())
    }

    /// Malformed payload variants retain only the invalid-value classification, deliberately excluding embedded/private
    /// bytes.
    ///
    /// # Errors
    /// Returns an error for a private payload failure mapped outside the invalid-value family.
    #[test]
    fn invalid_payload_variants_discard_private_bytes_but_retain_failure_family() -> Result<(), String> {
        for error in [
            Error::InvalidValue,
            Error::InvalidUuidLength(3),
            Error::UnexpectedDataLength { expected: 5, actual: 4 },
            Error::CannotConstructGattValue([0xA5; 16]),
            Error::MalformedCharacteristicDeclaration { expected: 5, actual: 2 },
            Error::InvalidCharacteristicDeclarationData,
            Error::FailedToFinalize {
                expected: 23,
                actual: 22,
            },
            Error::Advertisement(AdvertisementDataError::TooLong),
            Error::InvalidChannelId,
            Error::ConfigFilterAcceptListIsEmpty,
        ] {
            let label = format!("{error:?}");
            check_eq!(classify(error), FailureReason::InvalidValue, "{label}");
        }
        Ok(())
    }

    /// L2CAP connection refusals remain host errors and cannot be misrepresented as protected ATT read values.
    ///
    /// # Errors
    /// Returns an error for a connection refusal mapped outside the generic host error family.
    #[test]
    fn l2cap_refusals_remain_host_errors_without_becoming_protected_att_values() -> Result<(), String> {
        for code in [
            LeCreditConnResultCode::SpsmNotSupported,
            LeCreditConnResultCode::NoResources,
            LeCreditConnResultCode::InsufficientAuthentication,
            LeCreditConnResultCode::InsufficientAuthorization,
            LeCreditConnResultCode::EncryptionKeyTooShort,
            LeCreditConnResultCode::InsufficientEncryption,
            LeCreditConnResultCode::InvalidSourceId,
            LeCreditConnResultCode::ScidAlreadyAllocated,
            LeCreditConnResultCode::UnacceptableParameters,
        ] {
            check_eq!(classify(Error::L2capConnectError(code)), FailureReason::Other);
        }
        Ok(())
    }
}
