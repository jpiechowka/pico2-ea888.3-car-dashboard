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
//! Synthetic legacy advertising frames through the locked HCI transport and report decoders.
//! This covers host-side framing, not CYW bus/ring execution or physical RF behavior.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[cfg(test)]
mod tests {
    //! Exercise the locked transport, LE envelope and lazy record iterator.
    use core::convert::Infallible;

    use bt_hci::event::EventKind;
    use bt_hci::event::le::{LeAdvertisingReport, LeEventKind, LeEventPacket};
    use bt_hci::param::LeAdvReports;
    use bt_hci::{ControllerToHostPacket, FromHciBytes as _, FromHciBytesError, PacketKind};
    use bt_hci_transport::{PacketToHost as _, ReadHciError};

    use super::checks::{Checked as _, check, check_eq};

    /// Layer at which the synthetic transport-to-report path rejected a packet.
    #[derive(Debug, PartialEq)]
    enum FrameError {
        /// Packet-kind/header/payload read failed after all input was consumed.
        Transport(
            /// Exact H4 parsing or slice-reader failure.
            ReadHciError<Infallible>,
        ),
        /// Transport left unconsumed bytes; takes precedence over any simultaneous read error.
        TrailingBytes,
        /// Complete transport event had a malformed LE/report envelope.
        Envelope(
            /// Exact dependency size/value category.
            FromHciBytesError,
        ),
        /// Parsed packet, event or LE subevent was not a legacy advertising report.
        UnexpectedEvent,
    }

    /// Returns one wire record with raw event `kind`, `length` data bytes and RSSI -94 dBm.
    /// `seed` identifies the address and starts wrapping payload bytes; supports at most 255 data bytes.
    ///
    /// # Errors
    /// The data length cannot fit in one HCI byte.
    fn record(
        kind: u8,
        length: usize,
        seed: u8,
    ) -> Result<Vec<u8>, String> {
        let count = u8::try_from(length).checked()?;
        let mut bytes = vec![kind, 0, seed, 2, 3, 4, 5, 6, count];
        bytes.extend((0..count).map(|offset| offset.wrapping_add(seed)));
        bytes.push(0xA2);
        Ok(bytes)
    }

    /// Returns a framed HCI LE legacy-report event containing counted `records` in order.
    ///
    /// # Errors
    /// The record count or total payload exceeds its one-byte field.
    fn event(records: &[Vec<u8>]) -> Result<Vec<u8>, String> {
        let mut params = vec![2, u8::try_from(records.len()).checked()?];
        for record in records {
            params.extend(record);
        }
        let mut bytes = vec![4, 0x3E, u8::try_from(params.len()).checked()?];
        bytes.extend(params);
        Ok(bytes)
    }

    /// Decodes `wire` through the locked transport into caller-owned `buffer`.
    /// Returns reports borrowing the supplied storage.
    ///
    /// # Errors
    /// Unread bytes take precedence over a malformed H4 header, packet or LE report envelope.
    /// Failed decoding may partially overwrite scratch bytes. Inner records are checked lazily by the returned
    /// iterator.
    fn decode<'storage>(
        wire: &[u8],
        buffer: &'storage mut [u8],
    ) -> Result<LeAdvReports<'storage>, FrameError> {
        let mut reader = wire;
        // Match BtDriver::read: real PacketToHost decoding, then reject unconsumed
        // transport bytes. LE dispatch then removes the subevent and report count.
        let packet =
            PacketKind::read(&mut reader).and_then(|kind| ControllerToHostPacket::read_hci(kind, &mut reader, buffer));
        if !reader.is_empty() {
            return Err(FrameError::TrailingBytes);
        }
        let ControllerToHostPacket::Event(event) = packet.map_err(FrameError::Transport)? else {
            return Err(FrameError::UnexpectedEvent);
        };
        if event.kind != EventKind::Le {
            return Err(FrameError::UnexpectedEvent);
        }
        let le = LeEventPacket::from_hci_bytes_complete(event.data).map_err(FrameError::Envelope)?;
        if le.kind != LeEventKind::LeAdvertisingReport {
            return Err(FrameError::UnexpectedEvent);
        }
        Ok(LeAdvertisingReport::from_hci_bytes_complete(le.data)
            .map_err(FrameError::Envelope)?
            .reports)
    }

    /// Returns success if the locked transport and report decoders preserve raw data across all 40,960
    /// length, kind and RSSI combinations.
    ///
    /// # Errors
    /// A length, RSSI bit pattern, address or report count failed to round-trip.
    #[test]
    fn all_single_lengths_kinds_and_rssi_patterns_survive_actual_transport_and_report_decoders() -> Result<(), String> {
        let mut cases = 0_usize;
        for length in 0..=31 {
            for kind in 0..=4 {
                for rssi in 0..=u8::MAX {
                    let mut record = record(kind, length, 0x41)?;
                    *record.last_mut().checked()? = rssi;
                    let wire = event(&[record.clone()])?;
                    check_eq!(wire.len(), 15 + length);
                    let mut buffer = [0; 259];
                    let reports = decode(&wire, &mut buffer).checked()?;
                    check_eq!(reports.len(), 1);
                    let mut iter = reports.iter();
                    let actual = iter.next().checked()?.checked()?;
                    check_eq!(actual.data, record.get(9..9_usize.strict_add(length)).checked()?);
                    check_eq!(actual.rssi.cast_unsigned(), rssi);
                    check_eq!(actual.addr.raw(), &[0x41, 2, 3, 4, 5, 6]);
                    check!(iter.next().is_none());
                    cases = cases.strict_add(1);
                }
            }
        }
        // 32 data lengths x 5 report kinds x all 256 RSSI encodings; these include
        // reserved RSSI encodings accepted by the decoder, not 256 legal RF values.
        check_eq!(cases, 40_960);
        Ok(())
    }

    /// Returns success if mixed reports and the maximum 255-parameter-byte event preserve record order and
    /// payload lengths.
    ///
    /// # Errors
    /// A batch lost a report, exceeded the parameter limit or changed record order.
    #[test]
    fn mixed_batches_and_maximum_event_preserve_lengths_order_and_payloads() -> Result<(), String> {
        for lengths in [
            vec![0, 31],
            vec![31; 6],
            vec![0; 25],
            vec![31, 0, 1, 30, 2],
            vec![31, 31, 31, 31, 31, 28, 0],
        ] {
            let records: Vec<_> = lengths
                .iter()
                .enumerate()
                .map(|(index, &length)| {
                    let seed = u8::try_from(index).checked()?;
                    record(seed.rem_euclid(5), length, seed)
                })
                .collect::<Result<_, String>>()?;
            let wire = event(&records)?;
            if lengths == [31, 31, 31, 31, 31, 28, 0] {
                check_eq!((*wire.get(2).checked()?, wire.len()), (255, 258));
            }
            let mut buffer = [0; 259];
            let reports = decode(&wire, &mut buffer).checked()?;
            check_eq!(reports.len(), lengths.len());
            for (i, actual) in reports.iter().enumerate() {
                let decoded = actual.checked()?;
                let length = *lengths.get(i).checked()?;
                check_eq!(
                    decoded.data,
                    records.get(i).checked()?.get(9..9_usize.strict_add(length)).checked()?
                );
                check_eq!(*decoded.addr.raw().first().checked()?, u8::try_from(i).checked()?);
            }
        }
        Ok(())
    }

    /// Returns success if every truncated record inside an accurate outer envelope produces one terminal
    /// inner size error.
    ///
    /// # Errors
    /// A truncated record failed to terminate with one size error.
    #[test]
    fn every_truncated_single_record_is_an_inner_size_error() -> Result<(), String> {
        for length in 0..=31 {
            let record = record(0, length, 1)?;
            for keep in 0..record.len() {
                let wire = event(&[record.get(..keep).checked()?.to_vec()])?;
                let mut buffer = [0; 259];
                // The outer length truthfully describes this short record.
                let reports = decode(&wire, &mut buffer).checked()?;
                let mut iter = reports.iter();
                check_eq!(iter.next().checked()?.err().checked()?, FromHciBytesError::InvalidSize);
                check!(iter.next().is_none());
            }
        }
        Ok(())
    }

    /// Returns success if truncating record three preserves both valid predecessors and ends iteration
    /// after exactly one error.
    ///
    /// # Errors
    /// A valid prefix was lost or the malformed suffix yielded the wrong number of errors.
    #[test]
    fn malformed_batch_retains_prefix_and_terminates_once() -> Result<(), String> {
        for keep in 0..41 {
            let records = [
                record(0, 0, 1)?,
                record(2, 31, 2)?,
                record(4, 31, 3)?.get(..keep).checked()?.to_vec(),
            ];
            let wire = event(&records)?;
            let mut buffer = [0; 259];
            let reports = decode(&wire, &mut buffer).checked()?;
            let mut iter = reports.iter();
            for seed in [1, 2] {
                check_eq!(
                    iter.next().checked()?.checked()?.addr.raw().first().copied(),
                    Some(seed)
                );
            }
            check_eq!(iter.next().checked()?.err().checked()?, FromHciBytesError::InvalidSize);
            check!(iter.next().is_none());
        }
        Ok(())
    }

    /// Outer truncation, padding, length mismatch and short buffers reject before any report iterator is returned.
    ///
    /// # Errors
    /// An outer length, trailing byte or buffer mismatch reached the wrong decoding layer.
    #[test]
    fn outer_truncation_padding_and_wrong_lengths_do_not_reach_the_report_iterator() -> Result<(), String> {
        for length in 0..=31 {
            let wire = event(&[record(0, length, 1)?])?;
            for keep in 0..wire.len() {
                // Slice read_exact leaves a short remainder untouched. BtDriver's
                // trailing-byte guard can therefore take precedence over read EOF.
                check!(matches!(
                    decode(wire.get(..keep).checked()?, &mut [0; 259]),
                    Err(FrameError::Transport(_) | FrameError::TrailingBytes)
                ));
            }
            for padding in 1..=4 {
                let mut extra = wire.clone();
                extra.extend(vec![0; padding]);
                check!(matches!(decode(&extra, &mut [0; 259]), Err(FrameError::TrailingBytes)));
            }
            let mut short_length = wire.clone();
            let count = *wire.get(2).checked()?;
            *short_length.get_mut(2).checked()? = count.checked_sub(1).checked()?;
            check!(matches!(
                decode(&short_length, &mut [0; 259]),
                Err(FrameError::TrailingBytes)
            ));
            let mut long_length = wire.clone();
            *long_length.get_mut(2).checked()? = count.checked_add(1).checked()?;
            check!(matches!(
                decode(&long_length, &mut [0; 259]),
                Err(FrameError::TrailingBytes)
            ));
            let mut exact_buffer = vec![0; usize::from(*wire.get(2).checked()?)];
            check_eq!(decode(&wire, &mut exact_buffer).checked()?.len(), 1);
            check!(exact_buffer.pop().is_some(), "test frame must have a body");
            check!(matches!(
                decode(&wire, &mut exact_buffer),
                Err(FrameError::TrailingBytes)
            ));
        }
        // Complete event framing can still lack the LE subevent or report count.
        for wire in [&[4, 0x3E, 0][..], &[4, 0x3E, 1, 2][..]] {
            check!(matches!(
                decode(wire, &mut [0; 259]),
                Err(FrameError::Envelope(FromHciBytesError::InvalidSize))
            ));
        }
        Ok(())
    }

    /// Returns success if the locked parser still accepts oversized data and ignores trailing records. This
    /// characterizes parser behavior only.
    ///
    /// # Errors
    /// The locked parser changed how it handles overlength data or mismatched report counts.
    #[test]
    fn current_parser_permissiveness_is_explicit_not_mistaken_for_wire_validation() -> Result<(), String> {
        // Characterize the locked decoder; these are not legal legacy data lengths.
        for length in [32, 40, 243] {
            let wire = event(&[record(0, length, 1)?])?;
            let mut buffer = [0; 259];
            check_eq!(
                decode(&wire, &mut buffer)
                    .checked()?
                    .iter()
                    .next()
                    .checked()?
                    .checked()?
                    .data
                    .len(),
                length
            );
        }
        for count in [0, 1] {
            let mut wire = event(&[record(0, 0, 1)?, record(4, 0, 2)?])?;
            *wire.get_mut(4).checked()? = count;
            let mut buffer = [0; 259];
            check_eq!(decode(&wire, &mut buffer).checked()?.iter().count(), usize::from(count));
        }
        let mut wire = event(&[record(0, 0, 1)?])?;
        *wire.get_mut(4).checked()? = 2;
        let mut buffer = [0; 259];
        let reports = decode(&wire, &mut buffer).checked()?;
        let result: Vec<_> = reports.iter().collect();
        check_eq!(result.len(), 2);
        check_eq!(result.first().checked()?.as_ref().checked()?.data.len(), 0);
        check_eq!(
            result.get(1).checked()?.as_ref().err().checked()?,
            &FromHciBytesError::InvalidSize
        );
        Ok(())
    }

    /// Declared-length truncation is a size error, while an invalid event kind retains its value-error category.
    ///
    /// # Errors
    /// Declared lengths or invalid event kinds returned the wrong inner rejection category.
    #[test]
    fn declared_data_length_and_invalid_kind_keep_inner_error_categories() -> Result<(), String> {
        for declared in 0..=u8::MAX {
            let mut record = record(0, 31, 1)?;
            *record.get_mut(8).checked()? = declared;
            let wire = event(&[record])?;
            let mut buffer = [0; 259];
            let reports = decode(&wire, &mut buffer).checked()?;
            let result = reports.iter().next().checked()?;
            if declared <= 31 {
                check_eq!(result.checked()?.data.len(), usize::from(declared));
            } else {
                check_eq!(result.err().checked()?, FromHciBytesError::InvalidSize);
            }
        }
        let wire = event(&[record(5, 0, 1)?])?;
        let mut buffer = [0; 259];
        let reports = decode(&wire, &mut buffer).checked()?;
        check_eq!(
            reports.iter().next().checked()?.err().checked()?,
            FromHciBytesError::InvalidValue
        );
        Ok(())
    }
}
