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
use std::ops::ControlFlow::{Break, Continue};

use dashboard_host_validation::diagnostics::CanFrame;
use dashboard_host_validation::diagnostics::isotp::{IsoError, IsoTpRx, RxEvent};
use dashboard_host_validation::diagnostics::longan::{BridgeError, Rx12};

/// Returns a standard 0x7E8 data frame carrying `bytes`; panics if more than eight
/// bytes are supplied. Its explicit DLC is independent of unqualified RX12 records.
fn frame(bytes: &[u8]) -> CanFrame { CanFrame::new(0x7E8, bytes).unwrap() }

/// Every record split requires an explicit boundary, and receive loss discards partial bytes until a new epoch is
/// confirmed.
#[test]
fn longan_requires_boundary_and_never_guesses_after_an_error() {
    let bytes = [0, 0, 7, 0xE8, 3, 0x41, 5, 0x46, 0, 0, 0, 0];
    for split in 0..=bytes.len() {
        let mut rx = Rx12::new();
        assert_eq!(rx.push(0), Err(BridgeError::Unsynchronized));
        let epoch = rx.confirm_boundary().unwrap();
        let mut records = Vec::new();
        for chunk in [&bytes[..split], &bytes[split..]] {
            for byte in chunk {
                if let Some(record) = rx.push(*byte).unwrap() {
                    records.push(record);
                }
            }
        }
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].id(), 0x7E8);
        assert_eq!(records[0].data(), &bytes[4..]);
        assert_eq!(records[0].epoch(), epoch);
        rx.fault();
        for byte in bytes {
            assert_eq!(rx.push(byte), Err(BridgeError::Unsynchronized));
        }
        assert!(rx.confirm_boundary().unwrap() > epoch);
    }
    for cut in 0..12 {
        let mut rx = Rx12::new();
        assert_eq!(rx.confirm_boundary(), Ok(1), "first qualified epoch");
        for byte in &bytes[..cut] {
            assert_eq!(rx.push(*byte), Ok(None));
        }
        rx.fault();
        assert_eq!(rx.epoch(), 2, "fault fences off the first epoch");
        assert_eq!(rx.confirm_boundary(), Ok(3), "new epoch after requalification");
        for (i, byte) in bytes.into_iter().enumerate() {
            assert_eq!(rx.push(byte).unwrap().is_some(), i == 11);
        }
    }
}

/// Known-DLC CAN, 14-byte TX and 12-byte raw RX remain distinct; invalid identifiers remove RX synchronization.
#[test]
fn raw_record_and_tx_widths_are_distinct_and_invalid_ids_desynchronize() {
    assert!(CanFrame::new(0x800, &[0]).is_err());
    assert!(CanFrame::new(0x7E8, &[0; 9]).is_err());
    let request = CanFrame::new(0x7E0, &[2, 1, 5, 0, 0, 0, 0, 0]).unwrap();
    assert_eq!(
        request.longan_tx().unwrap(),
        [0, 0, 7, 0xE0, 0, 0, 2, 1, 5, 0, 0, 0, 0, 0]
    );
    assert!(CanFrame::new(0x7E0, &[2, 1, 5]).unwrap().longan_tx().is_err());
    let mut rx = Rx12::new();
    assert_eq!(rx.confirm_boundary(), Ok(1), "first qualified epoch");
    for _ in 0..11 {
        assert_eq!(rx.push(0xFF), Ok(None));
    }
    assert_eq!(rx.push(0xFF), Err(BridgeError::Identifier));
    assert_eq!(rx.push(0), Err(BridgeError::Unsynchronized));
}

/// Single frames enforce PCI/DLC, ignore foreign source/epoch, admit the exact deadline and reject clock reversal.
#[test]
fn single_frame_checks_dlc_pci_epoch_source_and_deadline() {
    let mut rx = IsoTpRx::new();
    rx.begin(0x7E8, 1, 10, 100).unwrap();
    assert_eq!(
        rx.on_frame(&CanFrame::new(0x7E9, &[3, 0x41, 5, 70]).unwrap(), 1, 11),
        Ok(Continue(RxEvent::Ignored))
    );
    assert_eq!(
        rx.on_frame(&frame(&[3, 0x41, 5, 70]), 2, 11),
        Ok(Continue(RxEvent::Ignored))
    );
    let Break(payload) = rx
        .on_frame(&frame(&[3, 0x41, 5, 70, 0xAA, 0xBB, 0, 0]), 1, 100)
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(payload.as_slice(), &[0x41, 5, 70]);
    for data in [&[0][..], &[8, 0, 0, 0, 0, 0, 0, 0], &[3, 0x41, 5], &[0x30, 0, 0]] {
        rx.begin(0x7E8, 1, 10, 100).unwrap();
        assert!(rx.on_frame(&frame(data), 1, 11).is_err());
        assert!(!rx.active());
    }
    rx.begin(0x7E8, 1, 10, 100).unwrap();
    assert_eq!(rx.on_frame(&frame(&[3, 0x41, 5, 70]), 1, 101), Err(IsoError::Timeout));
    rx.begin(0x7E8, 1, 10, 100).unwrap();
    assert_eq!(rx.on_frame(&frame(&[3, 0x41, 5, 70]), 1, 9), Err(IsoError::Clock));
}

/// Segmented payloads require acknowledged flow control after each four-frame block and preserve four-bit sequence
/// wrap.
#[test]
fn segmented_reply_requires_flow_control_and_handles_sequence_wrap_and_blocks() {
    let payload: Vec<u8> = (0..200).collect();
    let mut rx = IsoTpRx::new();
    rx.begin(0x7E8, 7, 0, 1000).unwrap();
    let first = frame(&[0x10, 200, 0, 1, 2, 3, 4, 5]);
    assert_eq!(
        rx.on_frame(&first, 7, 0),
        Ok(Continue(RxEvent::FlowControl([0x30, 4, 5, 0, 0, 0, 0, 0])))
    );
    rx.flow_control_sent(1).unwrap();
    for (index, chunk) in payload[6..].chunks(7).enumerate() {
        let mut data = vec![0x20 | ((index + 1) as u8 & 15)];
        data.extend_from_slice(chunk);
        let now = 2 + index as u64 * 5;
        let event = rx.on_frame(&frame(&data), 7, now).unwrap();
        if index == 27 {
            let Break(actual) = event else { panic!() };
            assert_eq!(actual.as_slice(), payload);
        } else if (index + 1) % 4 == 0 {
            assert!(matches!(event, Continue(RxEvent::FlowControl(_))));
            rx.flow_control_sent(now).unwrap();
        } else {
            assert_eq!(event, Continue(RxEvent::Pending));
        }
    }
    assert!(!rx.active());
}

/// Duplicate/out-of-order/truncated frames, missing FC acknowledgment and receive timeout abort the active reassembly.
#[test]
fn multi_frame_aborts_on_duplicate_sequence_missing_fc_truncation_and_timeouts() {
    for bad in [
        &[0x20, 6, 7, 8, 9][..],
        &[0x22, 6, 7, 8, 9],
        &[0x21, 6],
        &[0x10, 10, 0, 1, 2, 3, 4, 5],
    ] {
        let mut rx = IsoTpRx::new();
        rx.begin(0x7E8, 1, 0, 1000).unwrap();
        assert!(
            matches!(
                rx.on_frame(&frame(&[0x10, 10, 0, 1, 2, 3, 4, 5]), 1, 0).unwrap(),
                Continue(RxEvent::FlowControl(_))
            ),
            "first frame needs CTS"
        );
        rx.flow_control_sent(0).unwrap();
        assert!(rx.on_frame(&frame(bad), 1, 1).is_err());
        assert!(!rx.active());
    }
    let mut rx = IsoTpRx::new();
    rx.begin(0x7E8, 1, 0, 1000).unwrap();
    assert!(
        matches!(
            rx.on_frame(&frame(&[0x10, 10, 0, 1, 2, 3, 4, 5]), 1, 0).unwrap(),
            Continue(RxEvent::FlowControl(_))
        ),
        "first frame needs CTS"
    );
    assert_eq!(
        rx.on_frame(&frame(&[0x21, 6, 7, 8, 9]), 1, 1),
        Err(IsoError::FlowControl)
    );
    rx.begin(0x7E8, 1, 0, 1000).unwrap();
    assert!(
        matches!(
            rx.on_frame(&frame(&[0x10, 10, 0, 1, 2, 3, 4, 5]), 1, 0).unwrap(),
            Continue(RxEvent::FlowControl(_))
        ),
        "first frame needs CTS"
    );
    rx.flow_control_sent(0).unwrap();
    assert_eq!(rx.poll_timeout(1001), Err(IsoError::Timeout));
    assert!(!rx.active());
}

/// Legal consecutive-frame delays through 1000ms remain admitted;1001ms exceeds the independent N_Cr bound.
#[test]
fn transport_n_cr_allows_legal_delays_and_expires_after_one_second() {
    for now in [150, 1000, 1001] {
        let mut rx = IsoTpRx::new();
        rx.begin(0x7E8, 1, 0, 5000).unwrap();
        assert!(
            matches!(
                rx.on_frame(&frame(&[0x10, 10, 0, 1, 2, 3, 4, 5]), 1, 0).unwrap(),
                Continue(RxEvent::FlowControl(_))
            ),
            "first frame needs CTS"
        );
        rx.flow_control_sent(0).unwrap();
        let result = rx.on_frame(&frame(&[0x21, 6, 7, 8, 9]), 1, now);
        if now <= 1000 {
            assert!(matches!(result, Ok(Break(_))), "legal N_Cr delay {now}");
        } else {
            assert_eq!(result, Err(IsoError::Timeout));
        }
    }
}

/// Invalid/busy begin leaves admission controlled; oversized payload requests overflow FC and exact u64-max deadlines
/// remain valid.
#[test]
fn oversized_reply_gets_overflow_flow_control_and_invalid_begin_is_atomic() {
    let mut rx = IsoTpRx::new();
    assert_eq!(rx.begin(0x800, 1, 0, 1), Err(IsoError::Identifier));
    assert_eq!(rx.begin(0x7E8, 1, 2, 1), Err(IsoError::Clock));
    rx.begin(0x7E8, 1, 0, 1000).unwrap();
    assert_eq!(rx.begin(0x7E8, 2, 0, 1000), Err(IsoError::Busy));
    assert_eq!(
        rx.on_frame(&frame(&[0x11, 1, 0, 0, 0, 0, 0, 0]), 1, 0),
        Ok(Continue(RxEvent::Overflow([0x32, 0, 0, 0, 0, 0, 0, 0])))
    );
    assert!(!rx.active());
    rx.begin(0x7E8, 2, u64::MAX - 1, u64::MAX).unwrap();
    assert!(rx.on_frame(&frame(&[1, 0x41]), 2, u64::MAX).is_ok());
}

/// Every 1..256-byte payload round-trips through padding, block FC and all sequence values within fixed receiver/event
/// sizes.
#[test]
fn every_supported_payload_length_roundtrips_with_padding_and_all_sequence_values() {
    assert!(size_of::<IsoTpRx>() <= 336);
    assert!(size_of::<RxEvent>() <= 280);
    for length in 1..=256 {
        let expected: Vec<u8> = (0..length).map(|i| (i * 19 + 23) as u8).collect();
        let mut rx = IsoTpRx::new();
        rx.begin(0x7E8, 1, 0, 10000).unwrap();
        if length <= 7 {
            let mut bytes = [0xAA; 8];
            bytes[0] = length as u8;
            bytes[1..=length].copy_from_slice(&expected);
            let event = rx.on_frame(&frame(&bytes), 1, 0).unwrap();
            assert!(size_of_val(&event) <= 280, "owned event includes the payload");
            let Break(actual) = event else { panic!() };
            assert_eq!(actual.as_slice(), expected);
        } else {
            let mut first = [0; 8];
            first[0] = 0x10 | (length >> 8) as u8;
            first[1] = length as u8;
            first[2..].copy_from_slice(&expected[..6]);
            assert!(matches!(
                rx.on_frame(&frame(&first), 1, 0),
                Ok(Continue(RxEvent::FlowControl(_)))
            ));
            rx.flow_control_sent(0).unwrap();
            let mut seen = 6;
            for (index, chunk) in expected[6..].chunks(7).enumerate() {
                let mut bytes = [0xAA; 8];
                bytes[0] = 0x20 | ((index + 1) as u8 & 15);
                bytes[1..1 + chunk.len()].copy_from_slice(chunk);
                seen += chunk.len();
                let now = (index + 1) as u64 * 5;
                match rx.on_frame(&frame(&bytes), 1, now).unwrap() {
                    Break(actual) => {
                        assert_eq!(seen, length);
                        assert_eq!(actual.as_slice(), expected);
                    }
                    Continue(RxEvent::FlowControl(_)) => {
                        rx.flow_control_sent(now).unwrap();
                        assert!(seen < length);
                    }
                    Continue(RxEvent::Pending) => assert!(seen < length),
                    other => panic!("unexpected {other:?}"),
                }
            }
        }
        assert!(!rx.active());
    }
}
