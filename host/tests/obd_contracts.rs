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
//! Read-only diagnostic wire grammar and generic OBD scaling; no exact-ECU qualification is inferred.

/// Shared assertions and checked extraction retain the caller and observed error.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;

#[cfg(test)]
mod tests {
    //! Compare read service bytes and capability flags with independent wire fixtures.
    use dashboard_host_validation::diagnostics::obd::{Capabilities, DecodeError, Decoded, Support, decode};
    use dashboard_host_validation::diagnostics::request::{Reply, ReplyError, Request};
    use dashboard_host_validation::samples::Quantity;

    use super::checks::{Checked as _, check, check_eq};

    /// Request frames use read services; replies require exact service/identifier and bounded positive/negative
    /// grammar.
    ///
    /// # Errors
    /// Returns an error on an unexpected service byte or mismatch in request correlation.
    #[test]
    fn requests_only_expose_read_services_and_match_exact_response_identifiers() -> Result<(), String> {
        check_eq!(
            Request::Obd(5).frame(0x7E0).checked()?.data(),
            &[2, 1, 5, 0, 0, 0, 0, 0]
        );
        check_eq!(
            Request::ReadDid(0xF190).frame(0x7E0).checked()?.data(),
            &[3, 0x22, 0xF1, 0x90, 0, 0, 0, 0]
        );
        check_eq!(
            Request::ReadDid(0xF190).reply(&[0x62, 0x00]),
            Err(ReplyError::Length),
            "truncated DID takes precedence over mismatched high byte"
        );
        for (request, positive) in [
            (Request::Obd(5), vec![0x41, 5, 70]),
            (Request::ReadDid(0xF190), vec![0x62, 0xF1, 0x90, 1, 2]),
        ] {
            check!(matches!(request.reply(&positive), Ok(Reply::Positive(_))));
            check_eq!(request.reply(&[0x7F, request.service(), 0x78]), Ok(Reply::Pending));
            check_eq!(
                request.reply(&[0x7F, request.service(), 0x31]),
                Ok(Reply::Negative(&[0x7F, request.service(), 0x31]))
            );
            check_eq!(request.reply(&[]), Err(ReplyError::Length));
            check!(request.reply(&[0x7F, request.service()]).is_err());
            check!(request.reply(&[0x7F, request.service(), 0x78, 0]).is_err());
            check_eq!(request.reply(&[0x7F, 0x2E, 0x78]), Err(ReplyError::Service));
            let mut bad = positive;
            *bad.get_mut(1).checked()? ^= 1;
            check_eq!(request.reply(&bad), Err(ReplyError::Identifier));
        }
        Ok(())
    }

    /// Every support bit maps to its PID, with page chaining, responder/epoch binding and immutable admitted pages.
    ///
    /// # Errors
    /// Returns an error on an incorrectly mapped capability bit at any supported page offset.
    #[test]
    fn every_capability_bit_including_page_edges_maps_to_the_correct_pid() -> Result<(), String> {
        for base in [0, 0x20, 0x40] {
            for offset in 1..=32_u8 {
                let mut caps = Capabilities::new(0x7E8, 3).checked()?;
                if base >= 0x20 {
                    caps.record_page(0x7E8, 3, 0, 1).checked()?;
                }
                if base >= 0x40 {
                    caps.record_page(0x7E8, 3, 0x20, 1).checked()?;
                }
                caps.record_page(0x7E8, 3, base, 1_u32 << (32 - offset)).checked()?;
                for check in 1..=32_u8 {
                    check_eq!(
                        caps.supported(base + check),
                        if check == offset {
                            Support::Supported
                        } else {
                            Support::Unsupported
                        }
                    );
                }
            }
        }
        let mut caps = Capabilities::new(0x7E8, 3).checked()?;
        check_eq!(caps.supported(0x5C), Support::Unknown);
        let before = caps;
        check!(caps.record_page(0x7E9, 3, 0, u32::MAX).is_err());
        check!(caps.record_page(0x7E8, 2, 0, u32::MAX).is_err());
        check_eq!(caps, before);
        check!(caps.record_page(0x7E8, 3, 0x40, u32::MAX).is_err());
        caps.record_page(0x7E8, 3, 0, 0).checked()?;
        check_eq!(caps.supported(0x5C), Support::Unsupported);
        check!(
            caps.record_page(0x7E8, 3, 0, u32::MAX).is_err(),
            "capability changes need a new epoch"
        );
        check!(caps.record_page(0x7E8, 3, 1, 0).is_err());
        check!(Capabilities::new(0x7E0, 1).is_err());
        Ok(())
    }

    /// Exhausts temperature bytes and voltage words, checks exact widths, and rejects unqualified PIDs.
    ///
    /// # Errors
    /// Returns an error on a temperature or voltage outside the reference scaling tolerance.
    #[test]
    fn generic_temperature_and_module_voltage_scaling_cover_every_raw_value() -> Result<(), String> {
        for pid in [5, 0x0F, 0x5C] {
            for byte in 0..=255_u8 {
                let expected = f32::from(byte) - 40.0;
                let Decoded::Quantity(actual) = decode(pid, &[byte]).checked()? else {
                    return Err(format!("expected temperature for PID {pid:#04X}, byte {byte}"));
                };
                check_eq!(actual.value().to_bits(), expected.to_bits());
                check!(matches!(
                    (pid, actual),
                    (5, Quantity::CoolantC(_)) | (0x0F, Quantity::IntakeC(_)) | (0x5C, Quantity::EngineOilC(_))
                ));
            }
        }
        for raw in 0..=u16::MAX {
            check_eq!(
                decode(0x42, &raw.to_be_bytes()).checked()?,
                Decoded::Quantity(Quantity::ModuleVolts(f32::from(raw) / 1000.0))
            );
        }
        check_eq!(
            decode(0x42, &[0x36, 0xB0]).checked()?,
            Decoded::Quantity(Quantity::ModuleVolts(14.0))
        );
        for (pid, width) in [(5, 1), (0x0F, 1), (0x5C, 1), (0x42, 2), (0, 4), (0x20, 4), (0x40, 4)] {
            for size in 0..=7 {
                check_eq!(decode(pid, [0; 7].get(..size).checked()?).is_ok(), size == width);
            }
        }
        check_eq!(
            decode(0, &[0x80, 0, 0, 1]),
            Ok(Decoded::Supported {
                base: 0,
                bits: 0x8000_0001
            })
        );
        for pid in [0x0B, 0x24, 0x34, 0x44, 0x3C, 0x78, 0xFF] {
            check_eq!(decode(pid, &[0; 4]), Err(DecodeError::UnqualifiedPid));
        }
        Ok(())
    }
}
