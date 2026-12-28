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
//! Bounded synthetic transport sequences; no vehicle or adapter I/O.
/// Reproducible stream and frame context for returned errors and panic unwinding.
#[path = "../../test-support/generated.rs"]
pub mod generated;

/// Shared assertions and checked extraction retain the caller and observed error.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;

#[cfg(test)]
mod tests {
    //! Check the generated ISO-TP sequence or expected payload against the recorded scenarios.
    use core::ops::ControlFlow::{Break, Continue};

    use dashboard_core::diagnostics::CanFrame;
    use dashboard_core::diagnostics::isotp::{IsoError, IsoTpRx, RxEvent};

    use super::checks::{Checked as _, check, check_eq};
    use super::generated;

    /// Returns a classic CAN fixture for 11-bit `id` and at most eight payload `bytes`; reports invalid inputs.
    ///
    /// # Errors
    /// Reports a nonstandard identifier or a payload longer than eight bytes.
    fn frame(
        id: u16,
        bytes: &[u8],
    ) -> Result<CanFrame, String> {
        CanFrame::new(id, bytes).checked()
    }

    /// Returns success if all payloads from 1 through 256 bytes survive foreign traffic, flow control,
    /// sequence wrap and padding.
    ///
    /// # Errors
    /// Includes the payload length and, for rejected frames, the input index and original detail.
    #[test]
    fn every_payload_length_survives_foreign_traffic_and_sequence_wrap() -> Result<(), String> {
        // Mutation targets: accepting another responder/epoch, stale bytes after
        // abort, sequence wrap and final-frame padding entering the payload.
        for length in 1..=256 {
            generated::Case::run("payload-length", 0, length, || {
                let [high, low] = u16::try_from(length).checked()?.to_be_bytes();
                // The original affine byte pattern wraps modulo 256, including length 256.
                let payload: Vec<u8> = (0_u8..=u8::MAX)
                    .take(length)
                    .map(|index| index.wrapping_mul(173).wrapping_add(low.wrapping_mul(31)))
                    .collect();
                let mut receiver = IsoTpRx::new();
                receiver.begin(0x7E8, 17, 0, 60_000).checked()?;
                let mut frames = Vec::new();
                if length <= 7 {
                    let mut first = vec![low];
                    first.extend_from_slice(&payload);
                    first.resize(8, 0xAA);
                    frames.push(first);
                } else {
                    let mut first = vec![0x10 | high, low];
                    first.extend_from_slice(payload.get(..6).checked()?);
                    frames.push(first);
                    for (number, chunk) in payload.get(6..).checked()?.chunks(7).enumerate() {
                        let mut next = vec![0x20 | u8::try_from(number.strict_add(1) & 15).checked()?];
                        next.extend_from_slice(chunk);
                        next.resize(8, 0xAA);
                        frames.push(next);
                    }
                }
                let mut completed = None;
                for (index, bytes) in frames.iter().enumerate() {
                    generated::Case::run("frame", 0, index, || {
                        let now = u64::try_from(index).checked()?.strict_mul(10);
                        // An invalid frame from elsewhere must not poison the active reply.
                        check_eq!(
                            receiver.on_frame(&frame(0x7E9, &[0xFF])?, 17, now),
                            Ok(Continue(RxEvent::Ignored))
                        );
                        check_eq!(
                            receiver.on_frame(&frame(0x7E8, &[0xFF])?, 16, now),
                            Ok(Continue(RxEvent::Ignored))
                        );
                        match receiver.on_frame(&frame(0x7E8, bytes)?, 17, now).checked()? {
                            Break(value) => {
                                check_eq!(index + 1, frames.len(), "premature length={length} index={index}");
                                completed = Some(value);
                            }
                            Continue(RxEvent::FlowControl(control)) => {
                                check_eq!(control, [0x30, 4, 5, 0, 0, 0, 0, 0]);
                                receiver.flow_control_sent(now + 1).checked()?;
                            }
                            Continue(RxEvent::Pending) => {
                                check!(index + 1 < frames.len());
                            }
                            other @ Continue(_) => return Err(format!("length={length} index={index}: {other:?}")),
                        }
                        Ok(())
                    })?;
                }
                check_eq!(completed.checked()?.as_slice(), payload, "length={length}");
                check!(!receiver.active());
                check_eq!(
                    receiver.on_frame(&frame(0x7E8, frames.first().checked()?)?, 17, 1000),
                    Ok(Continue(RxEvent::Ignored))
                );
                Ok(())
            })?;
        }
        Ok(())
    }

    /// Returns success if each injected sequence, length, timeout or flow-control fault discards partial
    /// state and permits a fresh epoch.
    ///
    /// # Errors
    /// Identifies the interrupted segment and fault variant on failed abort or recovery.
    #[test]
    fn every_segment_failure_discards_partial_data_and_allows_a_fresh_transaction() -> Result<(), String> {
        // Interruption at every CF, including wrapped sequence and FC boundaries.
        for cut in 0_u8..36 {
            for fault in 0..4 {
                generated::Case::run("segment-fault", u64::from(cut), fault, || {
                    let mut receiver = IsoTpRx::new();
                    receiver.begin(0x7E8, 7, 0, 60_000).checked()?;
                    check!(matches!(
                        receiver.on_frame(&frame(0x7E8, &[0x11, 0, 0, 1, 2, 3, 4, 5])?, 7, 0),
                        Ok(Continue(RxEvent::FlowControl(_)))
                    ));
                    receiver.flow_control_sent(0).checked()?;
                    for index in 0_u8..cut {
                        generated::Case::run("prefix", u64::from(cut), usize::from(index), || {
                            let mut data = [0x55; 8];
                            data[0] = 0x20 | (index.strict_add(1) & 15);
                            let event = receiver
                                .on_frame(&frame(0x7E8, &data)?, 7, u64::from(index) + 1)
                                .checked()?;
                            if matches!(event, Continue(RxEvent::FlowControl(_))) {
                                receiver.flow_control_sent(u64::from(index) + 1).checked()?;
                            } else {
                                check_eq!(event, Continue(RxEvent::Pending));
                            }
                            Ok(())
                        })?;
                    }
                    let now = u64::from(cut) + 1;
                    let mut bad = [0x55; 8];
                    bad[0] = 0x20 | (cut.strict_add(1) & 15);
                    let error = match fault {
                        0 => {
                            bad[0] ^= 1;
                            receiver.on_frame(&frame(0x7E8, &bad)?, 7, now).err().checked()?
                        }
                        1 => receiver.on_frame(&frame(0x7E8, &bad[..1])?, 7, now).err().checked()?,
                        2 => receiver.poll_timeout(now + 1001).err().checked()?,
                        _ => receiver.flow_control_sent(now).err().checked()?,
                    };
                    check_eq!(
                        error,
                        [
                            IsoError::Sequence,
                            IsoError::Length,
                            IsoError::Timeout,
                            IsoError::FlowControl
                        ]
                        .get(fault)
                        .copied()
                        .checked()?
                    );
                    check!(!receiver.active(), "cut={cut} fault={fault}");
                    check_eq!(
                        receiver.on_frame(&frame(0x7E8, &bad)?, 7, now + 2000),
                        Ok(Continue(RxEvent::Ignored))
                    );
                    receiver.begin(0x7E8, 8, now + 3000, now + 4000).checked()?;
                    let Break(value) = receiver
                        .on_frame(&frame(0x7E8, &[3, 0x41, 5, 70])?, 8, now + 3001)
                        .checked()?
                    else {
                        return Err(format!("fresh transaction failed cut={cut} fault={fault}"));
                    };
                    check_eq!(value.as_slice(), [0x41, 5, 70]);
                    Ok(())
                })?;
            }
        }
        Ok(())
    }
}
