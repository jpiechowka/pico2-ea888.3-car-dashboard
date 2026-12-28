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
//! Dashboard BLE runner failures preserve numeric hardware/decode detail in real bounded log messages.
/// Production formatter compiled without the hardware task itself.
#[path = "../../firmware/pico2/src/tasks/ble_error.rs"]
pub mod ble_error;

#[cfg(test)]
mod tests {
    //! Render runner exits and all controller status bytes into bounded sinks.
    use core::fmt::Write as _;

    use dashboard_core::logging::Message;
    use trouble_host::{BleHostError, Error};

    use super::ble_error;

    /// Returns `error` formatted as a host-runner failure in the production bounded
    /// message.
    ///
    /// # Panics
    /// Fails if formatting the hardware or decoder diagnostic fails.
    fn render(error: Error) -> Message {
        let result: Result<(), BleHostError<()>> = Err(BleHostError::BleHost(error));
        let mut message = Message::new();
        assert_eq!(
            write!(message, "{}", ble_error::RunnerFault(&result)),
            Ok(()),
            "HCI report must fit"
        );
        message
    }
    /// Normal runner exit and a controller failure retain distinct diagnostic text.
    ///
    /// # Panics
    /// Fails on a lost controller value, an unexpected encoding or a swallowed writer error.
    #[test]
    fn stopped_runner_retains_the_original_result_and_propagates_sink_failure() {
        for (result, expected) in [
            (Ok(()), "BLE HCI stopped: Ok(())"),
            (
                Err(BleHostError::Controller(17_u8)),
                "BLE HCI stopped: Err(Controller(17))",
            ),
        ] {
            let fault = ble_error::RunnerFault(&result);
            assert_eq!(format!("{fault}"), expected, "runner exit detail");
            let mut short = heapless::String::<17>::new();
            assert!(write!(short, "{fault}").is_err(), "short sink reported success");
        }
    }

    /// Every controller hardware byte remains complete and visible despite the real dashboard log capacity.
    ///
    /// # Panics
    /// Fails if a vendor status loses hexadecimal digits or is truncated.
    #[test]
    fn every_hardware_vendor_code_survives_the_real_dashboard_log_buffer() {
        for code in 0..=255 {
            let message = render(Error::HardwareError(code));
            assert!(!message.truncated(), "{:?}", message.as_str());
            assert!(message.as_str().contains(&format!("0x{code:02X}")));
        }
    }
    /// Both HCI decode subtypes survive bounded formatting without collapsing to an undifferentiated runner failure.
    ///
    /// # Panics
    /// Fails if bounded rendering loses the decoder error subtype.
    #[test]
    fn hci_decode_subtype_survives_the_real_dashboard_log_buffer() {
        for error in [
            bt_hci::FromHciBytesError::InvalidSize,
            bt_hci::FromHciBytesError::InvalidValue,
        ] {
            let message = render(Error::HciDecode(error));
            assert!(!message.truncated(), "{:?}", message.as_str());
            assert!(message.as_str().contains(&format!("{error:?}")));
        }
    }
}
