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
//! Exact bridge framing and bounded ISO-TP reassembly; software fixtures do not qualify a physical bridge or ECU.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[cfg(test)]
mod tests {
    //! Drive the production state transitions with synthetic input and compare each observation.
    use core::ops::ControlFlow::{Break, Continue};

    use dashboard_host_validation::diagnostics::isotp::{IsoError, IsoTpRx, RxEvent};
    use dashboard_host_validation::diagnostics::longan::{BridgeError, Rx12};
    use dashboard_host_validation::diagnostics::{CanFrame, FrameError};

    use super::checks::{Checked as _, check, check_eq};

    /// Returns a standard 0x7E8 data frame carrying `bytes`; rejects more than eight
    /// bytes. Its explicit DLC is independent of unqualified RX12 records.
    ///
    /// # Errors
    /// Reports a payload larger than eight bytes.
    fn frame(bytes: &[u8]) -> Result<CanFrame, String> { CanFrame::new(0x7E8, bytes).checked() }

    /// Returns success if every record split needs an explicit boundary and receive loss discards partial
    /// bytes until the next confirmed epoch.
    ///
    /// # Errors
    /// The parser admitted unsynchronized bytes or reused a prefix after loss.
    #[test]
    fn longan_requires_boundary_and_never_guesses_after_an_error() -> Result<(), String> {
        let bytes = [0, 0, 7, 0xE8, 3, 0x41, 5, 0x46, 0, 0, 0, 0];
        for split in 0..=bytes.len() {
            let mut rx = Rx12::new();
            check_eq!(rx.push(0), Err(BridgeError::Unsynchronized));
            let epoch = rx.confirm_boundary().checked()?;
            let mut records = Vec::new();
            for chunk in [bytes.get(..split).checked()?, bytes.get(split..).checked()?] {
                for byte in chunk {
                    if let Some(record) = rx.push(*byte).checked()? {
                        records.push(record);
                    }
                }
            }
            check_eq!(records.len(), 1);
            check_eq!(records.first().checked()?.id(), 0x7E8);
            check_eq!(records.first().checked()?.data(), &bytes[4..]);
            check_eq!(records.first().checked()?.epoch(), epoch);
            rx.fault();
            for byte in bytes {
                check_eq!(rx.push(byte), Err(BridgeError::Unsynchronized));
            }
            check!(rx.confirm_boundary().checked()? > epoch);
        }
        for cut in 0..12 {
            let mut rx = Rx12::new();
            check_eq!(rx.confirm_boundary(), Ok(1), "first qualified epoch");
            for byte in bytes.get(..cut).checked()? {
                check_eq!(rx.push(*byte), Ok(None));
            }
            rx.fault();
            check_eq!(rx.epoch(), 2, "fault fences off the first epoch");
            check_eq!(rx.confirm_boundary(), Ok(3), "new epoch after requalification");
            for (i, byte) in bytes.into_iter().enumerate() {
                check_eq!(rx.push(byte).checked()?.is_some(), i == 11);
            }
        }
        Ok(())
    }

    /// Returns success if known-DLC CAN, 14-byte TX and 12-byte raw RX remain distinct and invalid IDs
    /// break synchronization.
    ///
    /// # Errors
    /// Invalid CAN dimensions were accepted, or a malformed raw record preserved synchronization.
    #[test]
    fn raw_record_and_tx_widths_are_distinct_and_invalid_ids_desynchronize() -> Result<(), String> {
        check_eq!(CanFrame::new(0x800, &[0]), Err(FrameError::Identifier));
        check_eq!(CanFrame::new(0x7E8, &[0; 9]), Err(FrameError::Length));
        let request = CanFrame::new(0x7E0, &[2, 1, 5, 0, 0, 0, 0, 0]).checked()?;
        check_eq!(
            request.longan_tx().checked()?,
            [0, 0, 7, 0xE0, 0, 0, 2, 1, 5, 0, 0, 0, 0, 0]
        );
        check_eq!(
            CanFrame::new(0x7E0, &[2, 1, 5]).checked()?.longan_tx(),
            Err(FrameError::Length)
        );
        let mut rx = Rx12::new();
        check_eq!(rx.confirm_boundary(), Ok(1), "first qualified epoch");
        for _ in 0_i32..11_i32 {
            check_eq!(rx.push(0xFF), Ok(None));
        }
        check_eq!(rx.push(0xFF), Err(BridgeError::Identifier));
        check_eq!(rx.push(0), Err(BridgeError::Unsynchronized));
        Ok(())
    }

    /// Returns success if single frames obey PCI and DLC checks, ignore foreign sources and epochs, admit
    /// exact expiry and reject reversed time.
    ///
    /// # Errors
    /// An invalid frame reached completion or the receiver rejected a valid boundary time.
    #[test]
    fn single_frame_checks_dlc_pci_epoch_source_and_deadline() -> Result<(), String> {
        let mut rx = IsoTpRx::new();
        rx.begin(0x7E8, 1, 10, 100).checked()?;
        check_eq!(
            rx.on_frame(&CanFrame::new(0x7E9, &[3, 0x41, 5, 70]).checked()?, 1, 11),
            Ok(Continue(RxEvent::Ignored))
        );
        check_eq!(
            rx.on_frame(&frame(&[3, 0x41, 5, 70])?, 2, 11),
            Ok(Continue(RxEvent::Ignored))
        );
        let Break(payload) = rx
            .on_frame(&frame(&[3, 0x41, 5, 70, 0xAA, 0xBB, 0, 0])?, 1, 100)
            .checked()?
        else {
            return Err(format!("expected Break(payload) at {}:{}", file!(), line!()));
        };
        check_eq!(payload.as_slice(), &[0x41, 5, 70]);
        for data in [&[0][..], &[8, 0, 0, 0, 0, 0, 0, 0], &[3, 0x41, 5], &[0x30, 0, 0]] {
            rx.begin(0x7E8, 1, 10, 100).checked()?;
            check!(rx.on_frame(&frame(data)?, 1, 11).is_err());
            check!(!rx.active());
        }
        rx.begin(0x7E8, 1, 10, 100).checked()?;
        check_eq!(rx.on_frame(&frame(&[3, 0x41, 5, 70])?, 1, 101), Err(IsoError::Timeout));
        rx.begin(0x7E8, 1, 10, 100).checked()?;
        check_eq!(rx.on_frame(&frame(&[3, 0x41, 5, 70])?, 1, 9), Err(IsoError::Clock));
        Ok(())
    }

    /// Returns success if segmented replies require acknowledged flow control after each four-frame block
    /// and wrap four-bit sequence numbers.
    ///
    /// # Errors
    /// Flow-control pacing, sequence wrap or the reconstructed payload diverged.
    #[test]
    fn segmented_reply_requires_flow_control_and_handles_sequence_wrap_and_blocks() -> Result<(), String> {
        let payload: Vec<u8> = (0..200).collect();
        let mut rx = IsoTpRx::new();
        rx.begin(0x7E8, 7, 0, 1000).checked()?;
        let first = frame(&[0x10, 200, 0, 1, 2, 3, 4, 5])?;
        check_eq!(
            rx.on_frame(&first, 7, 0),
            Ok(Continue(RxEvent::FlowControl([0x30, 4, 5, 0, 0, 0, 0, 0])))
        );
        rx.flow_control_sent(1).checked()?;
        for (index, chunk) in payload.get(6..).checked()?.chunks(7).enumerate() {
            let mut data = vec![0x20 | (u8::try_from(index.strict_add(1)).checked()? & 15)];
            data.extend_from_slice(chunk);
            let now = 2_u64.strict_add(u64::try_from(index).checked()?.strict_mul(5));
            let event = rx.on_frame(&frame(&data)?, 7, now).checked()?;
            if index == 27 {
                let Break(actual) = event else {
                    return Err(format!("expected Break(actual) at {}:{}", file!(), line!()));
                };
                check_eq!(actual.as_slice(), payload);
            } else if index.strict_add(1).is_multiple_of(4) {
                check!(matches!(event, Continue(RxEvent::FlowControl(_))));
                rx.flow_control_sent(now).checked()?;
            } else {
                check_eq!(event, Continue(RxEvent::Pending));
            }
        }
        check!(!rx.active());
        Ok(())
    }

    /// Returns success if duplicate, out-of-order or truncated frames, missing flow-control acknowledgments
    /// and timeouts abort reassembly.
    ///
    /// # Errors
    /// Malformed segment order, missing flow control or a timeout left the receiver active.
    #[test]
    fn multi_frame_aborts_on_duplicate_sequence_missing_fc_truncation_and_timeouts() -> Result<(), String> {
        for bad in [
            &[0x20, 6, 7, 8, 9][..],
            &[0x22, 6, 7, 8, 9],
            &[0x21, 6],
            &[0x10, 10, 0, 1, 2, 3, 4, 5],
        ] {
            let mut rx = IsoTpRx::new();
            rx.begin(0x7E8, 1, 0, 1000).checked()?;
            check!(
                matches!(
                    rx.on_frame(&frame(&[0x10, 10, 0, 1, 2, 3, 4, 5])?, 1, 0).checked()?,
                    Continue(RxEvent::FlowControl(_))
                ),
                "first frame needs CTS"
            );
            rx.flow_control_sent(0).checked()?;
            check!(rx.on_frame(&frame(bad)?, 1, 1).is_err());
            check!(!rx.active());
        }
        let mut rx = IsoTpRx::new();
        rx.begin(0x7E8, 1, 0, 1000).checked()?;
        check!(
            matches!(
                rx.on_frame(&frame(&[0x10, 10, 0, 1, 2, 3, 4, 5])?, 1, 0).checked()?,
                Continue(RxEvent::FlowControl(_))
            ),
            "first frame needs CTS"
        );
        check_eq!(
            rx.on_frame(&frame(&[0x21, 6, 7, 8, 9])?, 1, 1),
            Err(IsoError::FlowControl)
        );
        rx.begin(0x7E8, 1, 0, 1000).checked()?;
        check!(
            matches!(
                rx.on_frame(&frame(&[0x10, 10, 0, 1, 2, 3, 4, 5])?, 1, 0).checked()?,
                Continue(RxEvent::FlowControl(_))
            ),
            "first frame needs CTS"
        );
        rx.flow_control_sent(0).checked()?;
        check_eq!(rx.poll_timeout(1001), Err(IsoError::Timeout));
        check!(!rx.active());
        Ok(())
    }

    /// Returns success if `N_Cr` allows consecutive-frame delays through 1000 ms and rejects 1001 ms.
    ///
    /// # Errors
    /// The consecutive-frame deadline rejected a legal delay or accepted a late frame.
    #[test]
    fn transport_n_cr_allows_legal_delays_and_expires_after_one_second() -> Result<(), String> {
        for now in [150, 1000, 1001] {
            let mut rx = IsoTpRx::new();
            rx.begin(0x7E8, 1, 0, 5000).checked()?;
            check!(
                matches!(
                    rx.on_frame(&frame(&[0x10, 10, 0, 1, 2, 3, 4, 5])?, 1, 0).checked()?,
                    Continue(RxEvent::FlowControl(_))
                ),
                "first frame needs CTS"
            );
            rx.flow_control_sent(0).checked()?;
            let result = rx.on_frame(&frame(&[0x21, 6, 7, 8, 9])?, 1, now);
            if now <= 1000 {
                check!(matches!(result, Ok(Break(_))), "legal N_Cr delay {now}");
            } else {
                check_eq!(result, Err(IsoError::Timeout));
            }
        }
        Ok(())
    }

    /// Returns success if invalid or busy starts preserve state, oversize replies trigger overflow flow
    /// control and maximum deadlines remain valid.
    ///
    /// # Errors
    /// An invalid start changed active state or an oversized reply missed overflow signaling.
    #[test]
    fn oversized_reply_gets_overflow_flow_control_and_invalid_begin_is_atomic() -> Result<(), String> {
        let mut rx = IsoTpRx::new();
        check_eq!(rx.begin(0x800, 1, 0, 1), Err(IsoError::Identifier));
        check_eq!(rx.begin(0x7E8, 1, 2, 1), Err(IsoError::Clock));
        rx.begin(0x7E8, 1, 0, 1000).checked()?;
        check_eq!(rx.begin(0x7E8, 2, 0, 1000), Err(IsoError::Busy));
        check_eq!(
            rx.on_frame(&frame(&[0x11, 1, 0, 0, 0, 0, 0, 0])?, 1, 0),
            Ok(Continue(RxEvent::Overflow([0x32, 0, 0, 0, 0, 0, 0, 0])))
        );
        check!(!rx.active());
        rx.begin(0x7E8, 2, u64::MAX - 1, u64::MAX).checked()?;
        check!(
            matches!(rx.on_frame(&frame(&[1, 0x41])?, 2, u64::MAX).checked()?, Break(payload) if payload.as_slice() == [0x41])
        );
        Ok(())
    }

    /// Returns success if all payloads from 1 through 256 bytes survive padding, flow control and sequence
    /// wrap within fixed receiver and event sizes.
    ///
    /// # Errors
    /// The fixed receiver budget, sequence progression or padded payload round trip failed.
    #[test]
    fn every_supported_payload_length_roundtrips_with_padding_and_all_sequence_values() -> Result<(), String> {
        check!(size_of::<IsoTpRx>() <= 336);
        check!(size_of::<RxEvent>() <= 280);
        for length in 1_usize..=256 {
            let expected: Vec<u8> = (0_u8..=u8::MAX)
                .take(length)
                .map(|index| index.wrapping_mul(19).wrapping_add(23))
                .collect();
            let mut rx = IsoTpRx::new();
            rx.begin(0x7E8, 1, 0, 10000).checked()?;
            if length <= 7 {
                let mut bytes = [0xAA; 8];
                bytes[0] = u8::try_from(length).checked()?;
                bytes.get_mut(1..=length).checked()?.copy_from_slice(&expected);
                let event = rx.on_frame(&frame(&bytes)?, 1, 0).checked()?;
                check!(size_of_val(&event) <= 280, "owned event includes the payload");
                let Break(actual) = event else {
                    return Err(format!("expected Break(actual) at {}:{}", file!(), line!()));
                };
                check_eq!(actual.as_slice(), expected);
            } else {
                let mut first = [0; 8];
                let [high, low] = u16::try_from(length).checked()?.to_be_bytes();
                first[0] = 0x10 | high;
                first[1] = low;
                first[2..].copy_from_slice(expected.get(..6).checked()?);
                check!(matches!(
                    rx.on_frame(&frame(&first)?, 1, 0),
                    Ok(Continue(RxEvent::FlowControl(_)))
                ));
                rx.flow_control_sent(0).checked()?;
                let mut seen = 6_usize;
                for (index, chunk) in expected.get(6..).checked()?.chunks(7).enumerate() {
                    let mut bytes = [0xAA; 8];
                    bytes[0] = 0x20 | (u8::try_from(index.strict_add(1)).checked()? & 15);
                    bytes.get_mut(1..=chunk.len()).checked()?.copy_from_slice(chunk);
                    seen = seen.strict_add(chunk.len());
                    let now = u64::try_from(index.strict_add(1)).checked()?.strict_mul(5);
                    match rx.on_frame(&frame(&bytes)?, 1, now).checked()? {
                        Break(actual) => {
                            check_eq!(seen, length);
                            check_eq!(actual.as_slice(), expected);
                        }
                        Continue(RxEvent::FlowControl(_)) => {
                            rx.flow_control_sent(now).checked()?;
                            check!(seen < length);
                        }
                        Continue(RxEvent::Pending) => {
                            check!(seen < length);
                        }
                        other @ Continue(_) => return Err(format!("unexpected {other:?}")),
                    }
                }
            }
            check!(!rx.active());
        }
        Ok(())
    }
}
