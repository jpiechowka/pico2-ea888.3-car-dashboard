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
//! Synthetic `CANyonero` INFO regressions; no fixture is captured adapter traffic.

#[cfg(test)]
#[path = "../../dashboard-config/tests/support/mod.rs"]
pub mod support;

#[cfg(test)]
mod tests {
    //! Exercise borrowed, incremental and session decoding with synthetic INFO bytes.
    use core::cmp::Ordering;
    use core::slice::from_ref;

    use dashboard_core::ble::canyonero::{
        CleanupOutcome,
        CleanupResult,
        DecodeError,
        DecodeStatus,
        Epoch,
        Event,
        Fault,
        FrameDecoder,
        Identity,
        InfoRequest,
        Outcome,
        Reason,
        Rejected,
        Session,
        Stage,
        TransportDomain,
        TransportFault,
        parse_frame,
        validate_frame,
    };

    use super::support::{Checked as _, check, check_eq};

    /// Synthetic operation identity with no peer address or private device data.
    const EPOCH: Epoch = Epoch {
        connection: 1,
        operation: 1,
        maintenance: 0,
    };

    /// Returns success when an admitted identity attempt enters the connecting stage.
    ///
    /// # Errors
    ///
    /// Reports an unexpected first stage for an admitted epoch.
    #[test]
    fn session_enters_connecting_once_started() -> Result<(), String> {
        check_eq!(Session::new().start(EPOCH, 100), Ok(Stage::Connecting));

        Ok(())
    }

    /// Returns success when a complete nine-byte INFO body finishes decoding in one push.
    ///
    /// # Errors
    ///
    /// Reports failure to complete the five-field INFO reply in one push.
    #[test]
    fn complete_info_frame_is_recognized() -> Result<(), String> {
        let mut decoder = FrameDecoder::new();
        check_eq!(
            decoder.push(b"\x1f\x91\x00\x09A\nB\nC\nD\nE"),
            Ok(DecodeStatus::Complete)
        );

        Ok(())
    }

    /// Returns success when exact frames borrow the original field bytes and every prefix or suffix fails.
    ///
    /// # Errors
    ///
    /// Reports framing, field, suffix, trailing newline or original-buffer pointer mismatches.
    #[test]
    fn complete_frame_parser_borrows_fields_and_requires_exact_input() -> Result<(), String> {
        let bytes = frame(0x91, "Synthetic\nModel\nH2\nTEST\n\u{3b2}1".as_bytes())?;
        let identity = parse_frame(&bytes).checked()?;
        check_eq!(identity.vendor, Some("Synthetic"));
        check_eq!(identity.firmware, Some("\u{3b2}1"));
        check_eq!(identity.vendor.checked()?.as_ptr(), bytes.get(4..).checked()?.as_ptr());
        check!(!identity.trailing_lf);
        for end in 0..bytes.len() {
            check_eq!(parse_frame(bytes.get(..end).checked()?), Err(DecodeError::Truncated));
        }
        for suffix in [b"\x1f".as_slice(), b"garbage", bytes.as_slice()] {
            let mut combined = bytes.clone();
            combined.extend_from_slice(suffix);
            check_eq!(parse_frame(&combined), Err(DecodeError::TrailingData));
        }
        let empty = parse_frame(b"\x1f\x91\0\x04\n\n\n\n").checked()?;
        check_eq!(empty.firmware, None);
        check!(!empty.trailing_lf);
        let extra = parse_frame(b"\x1f\x91\0\x05\n\n\n\n\n").checked()?;
        check_eq!(extra.firmware, None);
        check!(extra.trailing_lf);

        Ok(())
    }

    /// Returns success when validation rejects all incomplete frames, suffixes and explicit remote errors.
    ///
    /// # Errors
    ///
    /// Reports incorrect complete, prefix, suffix or remote error classification.
    #[test]
    fn validation_without_field_views_rejects_every_incomplete_prefix() -> Result<(), String> {
        let bytes = frame(0x91, "Synthetic\nModel\nH2\nTEST\n\u{3b2}1".as_bytes())?;
        check_eq!(validate_frame(&bytes), Ok(()));
        for end in 0..bytes.len() {
            check_eq!(validate_frame(bytes.get(..end).checked()?), Err(DecodeError::Truncated));
        }
        for suffix in [b"\x1f".as_slice(), bytes.as_slice()] {
            let mut combined = bytes.clone();
            combined.extend_from_slice(suffix);
            check_eq!(validate_frame(&combined), Err(DecodeError::TrailingData));
        }
        for code in [0xE0, 0xE1, 0xE2, 0xE3, 0xE4, 0xE5, 0xEF] {
            check_eq!(validate_frame(&[0x1F, code, 0, 9]), Err(DecodeError::Remote(code)));
        }

        Ok(())
    }

    /// Returns success when both parsers preserve the expected error precedence for malformed frames.
    ///
    /// # Errors
    ///
    /// Reports a changed error or precedence in either parser.
    #[test]
    fn complete_parser_preserves_hostile_header_and_text_errors() -> Result<(), String> {
        for (bytes, error) in [
            (b"x\x91\xff\xff".as_slice(), DecodeError::Marker),
            (b"\x1f\xe5\xff\xff".as_slice(), DecodeError::UnsupportedSize),
            (b"\x1f\xe5\0\x09".as_slice(), DecodeError::Remote(0xE5)),
            (b"\x1f\x80\0\x09".as_slice(), DecodeError::UnexpectedType(0x80)),
            (b"\x1f\x91\0\x04bad!extra".as_slice(), DecodeError::TrailingData),
            (b"\x1f\x91\0\x04bad!".as_slice(), DecodeError::FieldCount),
            (b"\x1f\x91\0\x05\n\n\n\n\xff".as_slice(), DecodeError::InvalidUtf8),
            (b"\x1f\x91\0\x05\n\n\n\n\0".as_slice(), DecodeError::ControlCharacter),
            (
                b"\x1f\x91\0\x06\n\n\n\n\xc2\x85".as_slice(),
                DecodeError::ControlCharacter,
            ),
        ] {
            check_eq!(parse_frame(bytes), Err(error));
            check_eq!(validate_frame(bytes), Err(error));
        }

        Ok(())
    }

    /// Returns success when all splits and single-byte mutations agree with incremental decoding at EOF.
    ///
    /// # Errors
    ///
    /// Reports a fixture error, split-point byte loss or a mutated input with inconsistent parser results.
    #[test]
    fn complete_parser_matches_incremental_input_boundaries_and_mutations() -> Result<(), String> {
        let mut maximum = vec![b'A'; 64];
        for width in [64, 64, 44, 1] {
            maximum.push(b'\n');
            maximum.extend(vec![b'B'; width]);
        }
        for bytes in [
            frame(0x91, "V\nM\nH\nS\n\u{3b2}".as_bytes())?,
            frame(0x91, b"\n\n\n\n")?,
            frame(0x91, b"A\nB\nC\nD\nE\n")?,
            frame(0x91, &maximum)?,
        ] {
            for split in 0..=bytes.len() {
                equivalent_complete_parse(bytes.get(..split).checked()?)?;
                let mut decoder = FrameDecoder::new();
                let first_status = if split == bytes.len() {
                    DecodeStatus::Complete
                } else {
                    DecodeStatus::NeedMore
                };
                check_eq!(
                    decoder.push(bytes.get(..split).checked()?),
                    Ok(first_status),
                    "split {split}"
                );
                check_eq!(decoder.raw().len(), split, "retained prefix length");
                check_eq!(
                    decoder.push(bytes.get(split..).checked()?),
                    Ok(DecodeStatus::Complete),
                    "split {split}"
                );
                check_eq!(decoder.raw(), bytes, "full frame retained");
                check_eq!(parse_frame(&bytes), Ok(decoder.identity().checked()?));
            }
            for offset in 0..bytes.len() {
                for byte in 0..=u8::MAX {
                    let mut mutated = bytes.clone();
                    *mutated.get_mut(offset).checked()? = byte;
                    equivalent_complete_parse(&mutated)?;
                }
            }
        }

        Ok(())
    }

    /// Returns success when both borrowed parsers agree with one-shot decoding of `bytes` followed by EOF.
    ///
    /// # Errors
    /// Reports disagreement on status, identity, terminal failure or end of input.
    fn equivalent_complete_parse(bytes: &[u8]) -> Result<(), String> {
        check_eq!(validate_frame(bytes), parse_frame(bytes).map(|_| ()));
        let mut decoder = FrameDecoder::new();
        let result = decoder.push(bytes).and_then(|_| decoder.finish());
        match result {
            Ok(DecodeStatus::Complete) => check_eq!(parse_frame(bytes), Ok(decoder.identity().checked()?)),
            Ok(DecodeStatus::NeedMore) => return Err(String::from("EOF returned incomplete progress")),
            Err(error) => check_eq!(parse_frame(bytes), Err(error)),
        }
        Ok(())
    }

    /// Returns a synthetic frame of `kind` with the declared length of `body` bytes.
    ///
    /// # Errors
    /// Reports a body too large for the big-endian `u16` length.
    fn frame(
        kind: u8,
        body: &[u8],
    ) -> Result<Vec<u8>, String> {
        let mut bytes = vec![0x1F, kind];
        bytes.extend_from_slice(&u16::try_from(body.len()).checked()?.to_be_bytes());
        bytes.extend_from_slice(body);
        Ok(bytes)
    }

    /// Returns success when every split and byte-at-a-time feed preserves all five UTF-8 fields.
    ///
    /// # Errors
    ///
    /// Reports incorrect progress, retained bytes, decoded fields or newline state at any split.
    #[test]
    fn every_split_and_single_byte_chunks_preserve_identity() -> Result<(), String> {
        let bytes = frame(0x91, "Synthetic\nModel\nH2\nTEST\n\u{3b2}1".as_bytes())?;
        for split in 0..=bytes.len() {
            let mut decoder = FrameDecoder::new();
            let first_status = if split == bytes.len() {
                DecodeStatus::Complete
            } else {
                DecodeStatus::NeedMore
            };
            check_eq!(
                decoder.push(bytes.get(..split).checked()?),
                Ok(first_status),
                "split {split}"
            );
            check_eq!(decoder.raw().len(), split, "retained prefix length");
            check_eq!(decoder.push(bytes.get(split..).checked()?), Ok(DecodeStatus::Complete));
            let identity = decoder.identity().checked()?;
            check_eq!(
                (
                    identity.vendor,
                    identity.model,
                    identity.hardware,
                    identity.serial,
                    identity.firmware
                ),
                (
                    Some("Synthetic"),
                    Some("Model"),
                    Some("H2"),
                    Some("TEST"),
                    Some("\u{3b2}1")
                )
            );
            check!(!identity.trailing_lf);
            check_eq!(decoder.raw(), bytes);
        }
        let mut decoder = FrameDecoder::new();
        let mut remaining = bytes.iter().peekable();
        while let Some(byte) = remaining.next() {
            let expected = if remaining.peek().is_none() {
                DecodeStatus::Complete
            } else {
                DecodeStatus::NeedMore
            };
            check_eq!(decoder.push(from_ref(byte)), Ok(expected), "single byte progress");
        }
        check_eq!(decoder.raw(), bytes, "single byte assembly");
        check!(decoder.identity().is_some());

        Ok(())
    }

    /// Returns success when empty firmware remains distinct from an optional terminal newline.
    ///
    /// # Errors
    ///
    /// Reports a missing identity, nonempty field or incorrect trailing newline flag.
    #[test]
    fn empty_fields_and_one_terminal_lf_are_distinguished() -> Result<(), String> {
        for (body, trailing) in [(b"\n\n\n\n".as_slice(), false), (b"\n\n\n\n\n".as_slice(), true)] {
            let mut decoder = FrameDecoder::new();
            check_eq!(decoder.push(&frame(0x91, body)?), Ok(DecodeStatus::Complete));
            let identity = decoder.identity().checked()?;
            check_eq!(
                (
                    identity.vendor,
                    identity.model,
                    identity.hardware,
                    identity.serial,
                    identity.firmware
                ),
                (None, None, None, None, None)
            );
            check_eq!(identity.trailing_lf, trailing);
        }

        Ok(())
    }

    /// Returns success when malformed text stays rejected even after additional bytes arrive.
    ///
    /// # Errors
    ///
    /// Reports incorrect text error, error recovery or retained evidence.
    #[test]
    fn malformed_text_is_explicit_and_sticky() -> Result<(), String> {
        for (body, error) in [
            (b"".as_slice(), DecodeError::FieldCount),
            (b"A\nB\nC\nD", DecodeError::FieldCount),
            (b"A\nB\nC\nD\nE\nF", DecodeError::FieldCount),
            (b"A\nB\nC\nD\nE\n\n", DecodeError::FieldCount),
            (b"A\nB\nC\nD\n\xff", DecodeError::InvalidUtf8),
            (b"A\nB\nC\nD\n\0", DecodeError::ControlCharacter),
            (b"A\nB\nC\nD\n\x1f", DecodeError::ControlCharacter),
            (b"A\nB\nC\nD\n\x7f", DecodeError::ControlCharacter),
            (b"A\nB\nC\nD\n\xc2\x85", DecodeError::ControlCharacter),
        ] {
            let mut decoder = FrameDecoder::new();
            let bytes = frame(0x91, body)?;
            check_eq!(parse_frame(&bytes), Err(error));
            check_eq!(decoder.push(&bytes), Err(error));
            check_eq!(decoder.push(b"anything"), Err(error));
            check_eq!(decoder.raw(), bytes);
            check!(decoder.identity().is_none());
        }

        Ok(())
    }

    /// Returns success when the 64-byte field and 245-byte frame limits hold independently.
    ///
    /// # Errors
    ///
    /// Reports a mismatched size boundary, field length, overflow classification or byte count.
    #[test]
    fn maximum_frame_and_field_bounds_are_enforced() -> Result<(), String> {
        let mut body = vec![b'A'; 64];
        for width in [64, 64, 44, 1] {
            body.push(b'\n');
            body.extend(vec![b'B'; width]);
        }
        let bytes = frame(0x91, &body)?;
        check_eq!(bytes.len(), 245);
        check_eq!(parse_frame(&bytes).checked()?.vendor.checked()?.len(), 64);
        let mut decoder = FrameDecoder::new();
        check_eq!(decoder.push(&bytes), Ok(DecodeStatus::Complete));
        check_eq!(decoder.identity().checked()?.vendor.checked()?.len(), 64);
        check!(!decoder.evidence_truncated());
        body.push(b'C');
        check_eq!(parse_frame(&frame(0x91, &body)?), Err(DecodeError::UnsupportedSize));
        let mut oversize = FrameDecoder::new();
        check_eq!(oversize.push(&frame(0x91, &body)?), Err(DecodeError::UnsupportedSize));
        check!(oversize.evidence_truncated());
        check_eq!(oversize.observed_bytes(), 246);
        check_eq!(oversize.raw().len(), 245);
        let mut long_field = vec![b'A'; 65];
        long_field.extend_from_slice(b"\nB\nC\nD\nE");
        check_eq!(parse_frame(&frame(0x91, &long_field)?), Err(DecodeError::FieldTooLong));
        check_eq!(
            FrameDecoder::new().push(&frame(0x91, &long_field)?),
            Err(DecodeError::FieldTooLong)
        );
        let mut length_probe = FrameDecoder::new();
        check_eq!(
            length_probe.push(b"\x1f\x91\xff\xff"),
            Err(DecodeError::UnsupportedSize)
        );
        check_eq!(length_probe.declared_body_bytes(), Some(0xFFFF));

        Ok(())
    }

    /// Returns success when remote errors and unrelated reply types fail on the header alone.
    ///
    /// # Errors
    ///
    /// Reports failure to classify reply types immediately or retain the supplied evidence.
    #[test]
    fn negative_and_wrong_reply_types_never_succeed() -> Result<(), String> {
        for kind in [0xE0, 0xE1, 0xE2, 0xE3, 0xE4, 0xE5, 0xEF] {
            let mut decoder = FrameDecoder::new();
            let bytes = frame(kind, b"opaque diagnostic")?;
            check_eq!(decoder.push(&bytes), Err(DecodeError::Remote(kind)));
            check_eq!(decoder.raw(), bytes);
            check_eq!(
                FrameDecoder::new().push(bytes.get(..4).checked()?),
                Err(DecodeError::Remote(kind))
            );
        }
        for kind in [0x00, 0x11, 0x80, 0x90, 0x92, 0xFF] {
            check_eq!(
                FrameDecoder::new().push(&frame(kind, b"")?),
                Err(DecodeError::UnexpectedType(kind))
            );
        }

        Ok(())
    }

    /// Returns success when every split of a suffixed reply leaves no usable identity.
    ///
    /// # Errors
    ///
    /// Reports incorrect progress or a surviving identity after a duplicate or suffix.
    #[test]
    fn duplicate_or_suffix_revokes_identity_at_every_split() -> Result<(), String> {
        let bytes = frame(0x91, b"A\nB\nC\nD\nE")?;
        for suffix in [bytes.as_slice(), b"garbage".as_slice(), b"\x1f".as_slice()] {
            let mut combined = bytes.clone();
            combined.extend_from_slice(suffix);
            for split in 0..=combined.len() {
                let mut decoder = FrameDecoder::new();
                let expected = match split.cmp(&bytes.len()) {
                    Ordering::Less => Ok(DecodeStatus::NeedMore),
                    Ordering::Equal => Ok(DecodeStatus::Complete),
                    Ordering::Greater => Err(DecodeError::TrailingData),
                };
                check_eq!(
                    decoder.push(combined.get(..split).checked()?),
                    expected,
                    "suffix split {split}"
                );
                check_eq!(
                    decoder.push(combined.get(split..).checked()?),
                    Err(DecodeError::TrailingData)
                );
                check!(decoder.identity().is_none());
            }
        }
        check_eq!(FrameDecoder::new().push(b"x\x1f\x91\0\0"), Err(DecodeError::Marker));

        Ok(())
    }

    /// Returns success when every truncated frame retains exactly the prefix received.
    ///
    /// # Errors
    ///
    /// Reports failure to reject a partial frame or retain exactly its prefix.
    #[test]
    fn eof_preserves_partial_evidence() -> Result<(), String> {
        let bytes = frame(0x91, b"A\nB\nC\nD\nE")?;
        for cut in 0..bytes.len() {
            let mut decoder = FrameDecoder::new();
            check_eq!(decoder.push(bytes.get(..cut).checked()?), Ok(DecodeStatus::NeedMore));
            check_eq!(decoder.finish(), Err(DecodeError::Truncated));
            check_eq!(decoder.raw(), bytes.get(..cut).checked()?);
        }

        Ok(())
    }

    /// Returns success when `session` issues the expected four-byte INFO permit at monotonic `now_ms` milliseconds.
    ///
    /// # Errors
    ///
    /// Rejects a missing permit, wrong epoch, or deviation from the four-byte INFO command.
    fn check_info_request(
        session: &mut Session,
        now_ms: u64,
    ) -> Result<(), String> {
        let permit = session.take_request(EPOCH, now_ms);
        check_eq!(
            permit.map(|request| (request.epoch(), *request.bytes())),
            Ok((EPOCH, [0x1F, 0x11, 0, 0])),
            "one scoped INFO command"
        );
        Ok(())
    }

    /// Returns a synthetic session at `SendingInfo` at 104 ms without taking its request.
    ///
    /// # Errors
    /// Reports an unexpected connection, discovery, transport or channel stage.
    fn sending() -> Result<Session, String> {
        let mut session = Session::new();
        check_eq!(
            session.start(EPOCH, 100),
            Ok(Stage::Connecting),
            "start identity attempt"
        );
        for (time, event, stage) in [
            (101, Event::Connected, Stage::Discovering),
            (102, Event::Discovered, Stage::TransportParameters),
            (103, Event::ParametersReady, Stage::OpeningCoc),
            (104, Event::ChannelOpened, Stage::SendingInfo),
        ] {
            check_eq!(session.event(EPOCH, time, event), Ok(stage), "setup at {time} ms");
        }
        Ok(session)
    }

    /// Returns a synthetic session at `AwaitingInfo` at 106 ms after taking/submitting one request.
    ///
    /// # Errors
    /// Reports a failed setup, missing permit or unexpected send completion stage.
    fn awaiting() -> Result<Session, String> {
        let mut session = sending()?;
        check_info_request(&mut session, 105)?;
        check_eq!(
            session.event(EPOCH, 106, Event::InfoSent),
            Ok(Stage::AwaitingInfo),
            "identity transition"
        );
        Ok(session)
    }

    /// Returns success when only a complete send and clean teardown authorize the single accepted reply.
    ///
    /// # Errors
    ///
    /// Reports an unexpected permit, send, close, cleanup, outcome or retained vendor.
    #[test]
    fn identity_success_requires_whole_send_and_normal_cleanup() -> Result<(), String> {
        let mut session = awaiting()?;
        check_eq!(
            session.take_request(EPOCH, 107).err().checked()?,
            Rejected::RequestAlreadyTaken
        );
        check_eq!(
            session.receive(EPOCH, 108, &frame(0x91, b"A\nB\nC\nD\nE")?),
            Ok(DecodeStatus::Complete)
        );
        check_eq!(session.stage(), Stage::Closing);
        check_eq!(session.outcome(), None);
        check_eq!(session.cleanup(), CleanupOutcome::Pending);
        check_eq!(
            session.event(EPOCH, 109, Event::CleanupComplete(CleanupResult::Clean)),
            Ok(Stage::Finished)
        );
        check_eq!(session.outcome(), Some(Outcome::Success));
        check_eq!(
            session.receive(EPOCH, 110, &frame(0x91, b"X\nX\nX\nX\nX")?),
            Err(Rejected::NotActive)
        );
        check_eq!(session.decoder().identity().checked()?.vendor, Some("A"));

        Ok(())
    }

    /// Returns success when an early reply waits for send completion and cannot mask a failed send.
    ///
    /// # Errors
    ///
    /// Reports a premature identity decision or a final outcome inconsistent with send status.
    #[test]
    fn early_reply_waits_for_send_completion_and_send_failure_wins() -> Result<(), String> {
        for fail in [false, true] {
            let mut session = sending()?;
            check_info_request(&mut session, 105)?;
            check_eq!(
                session.receive(EPOCH, 106, &frame(0x91, b"A\nB\nC\nD\nE")?),
                Ok(DecodeStatus::Complete),
                "INFO receive progress"
            );
            check_eq!(session.stage(), Stage::SendingInfo);
            check_eq!(session.outcome(), None);
            let event = if fail {
                Event::TransportFailed(TransportFault {
                    domain: TransportDomain::Local,
                    code: None,
                    partial_send: true,
                })
            } else {
                Event::InfoSent
            };
            check_eq!(
                session.event(EPOCH, 107, event),
                Ok(Stage::Closing),
                "identity transition"
            );
            check_eq!(session.stage(), Stage::Closing);
            check_eq!(
                session.event(EPOCH, 108, Event::CleanupComplete(CleanupResult::Clean)),
                Ok(Stage::Finished),
                "identity transition"
            );
            if fail {
                check!(matches!(session.outcome(), Some(Outcome::Failed(_))));
            } else {
                check_eq!(session.outcome(), Some(Outcome::Success));
            }
        }

        Ok(())
    }

    /// Returns success when early and late cached replies preserve EOF, protocol faults and cleanup outcomes.
    ///
    /// # Errors
    ///
    /// Reports disagreement with the parser on progress, EOF, fault retention or final cleanup.
    #[test]
    fn cached_session_completion_preserves_protocol_faults_and_cleanup() -> Result<(), String> {
        let valid = frame(0x91, b"A\nB\nC\nD\nE")?;
        let mut cases = Vec::new();
        for end in 1..=valid.len() {
            cases.push(valid.get(..end).checked()?.to_vec());
        }
        let mut suffix = valid;
        suffix.push(0x1F);
        cases.push(suffix);
        cases.push(frame(0x91, b"A\nB\nC\nD\n\xff")?);
        cases.push(frame(0x91, b"A\nB\nC\nD\n\0")?);
        for code in [0xE0, 0xE1, 0xE2, 0xE3, 0xE4, 0xE5, 0xEF] {
            cases.push(frame(code, b"")?);
        }
        for bytes in cases {
            let parsed = parse_frame(&bytes);
            for early in [false, true] {
                for clean in [false, true] {
                    let mut session = if early { sending()? } else { awaiting()? };
                    if early {
                        check_info_request(&mut session, 105)?;
                    }
                    let expected = match parsed {
                        Ok(_) => Ok(DecodeStatus::Complete),
                        Err(DecodeError::Truncated) => Ok(DecodeStatus::NeedMore),
                        Err(_) => Err(Rejected::Faulted),
                    };
                    check_eq!(session.receive(EPOCH, 107, &bytes), expected, "admit cached bytes");
                    check_eq!(session.decoder().identity().is_some(), parsed.is_ok());
                    if early && session.fault().is_none() {
                        let expected_stage = if parsed.is_ok() {
                            Stage::Closing
                        } else {
                            Stage::AwaitingInfo
                        };
                        check_eq!(
                            session.event(EPOCH, 108, Event::InfoSent),
                            Ok(expected_stage),
                            "early reply handoff"
                        );
                    }
                    let eof = session.event(EPOCH, 109, Event::Eof);
                    check_eq!(
                        eof,
                        if parsed.is_ok() {
                            Ok(Stage::Closing)
                        } else {
                            Err(Rejected::Faulted)
                        },
                        "EOF disposition"
                    );
                    if let Err(error) = parsed {
                        check_eq!(session.fault().checked()?.reason, Reason::Protocol(error));
                    }
                    check_eq!(session.outcome(), None);
                    let cleanup = if clean {
                        CleanupResult::Clean
                    } else {
                        CleanupResult::Failed
                    };
                    check_eq!(
                        session.event(EPOCH, 110, Event::CleanupComplete(cleanup)),
                        Ok(Stage::Finished),
                        "identity transition"
                    );
                    check_eq!(session.outcome() == Some(Outcome::Success), parsed.is_ok() && clean);
                    if let Err(error) = parsed {
                        check_eq!(session.fault().checked()?.reason, Reason::Protocol(error));
                    }
                }
            }
        }

        Ok(())
    }

    /// Returns success when a duplicate during teardown revokes success and retains both frames.
    ///
    /// # Errors
    ///
    /// Reports incorrect duplicate evidence, identity retention or final success.
    #[test]
    fn late_duplicate_before_cleanup_is_a_failure() -> Result<(), String> {
        let mut session = awaiting()?;
        let bytes = frame(0x91, b"A\nB\nC\nD\nE")?;
        check_eq!(
            session.receive(EPOCH, 107, &bytes),
            Ok(DecodeStatus::Complete),
            "INFO receive progress"
        );
        check_eq!(session.receive(EPOCH, 108, &bytes), Err(Rejected::Faulted));
        check_eq!(
            session.fault().checked()?.reason,
            Reason::Protocol(DecodeError::TrailingData)
        );
        check!(session.decoder().identity().is_none());
        check_eq!(session.decoder().raw().len(), bytes.len().checked_mul(2).checked()?);
        check_eq!(
            session.event(EPOCH, 109, Event::CleanupComplete(CleanupResult::Clean)),
            Ok(Stage::Finished),
            "identity transition"
        );
        check!(matches!(session.outcome(), Some(Outcome::Failed(_))));

        Ok(())
    }

    /// Returns success when ticks and partial replies leave each stage's exact timeout boundary unchanged.
    ///
    /// # Errors
    ///
    /// Reports any unexpected stage, deadline, timeout reason or post-timeout byte admission.
    #[test]
    fn stage_deadlines_include_boundary_and_do_not_slide() -> Result<(), String> {
        let mut connection = Session::new();
        check_eq!(
            connection.start(EPOCH, 100),
            Ok(Stage::Connecting),
            "start identity attempt"
        );
        check_eq!(connection.event(EPOCH, 8_100, Event::Connected), Err(Rejected::Faulted));
        check_eq!(connection.fault().checked()?.stage, Stage::Connecting);
        let mut discovery = Session::new();
        check_eq!(
            discovery.start(EPOCH, 100),
            Ok(Stage::Connecting),
            "start identity attempt"
        );
        check_eq!(
            discovery.event(EPOCH, 7_000, Event::Connected),
            Ok(Stage::Discovering),
            "identity transition"
        );
        check_eq!(discovery.deadline_ms(), Some(37_000));
        check_eq!(
            discovery.event(EPOCH, 36_999, Event::Tick),
            Ok(Stage::Discovering),
            "identity transition"
        );
        check_eq!(
            discovery.event(EPOCH, 37_000, Event::Discovered),
            Err(Rejected::Faulted)
        );
        check_eq!(discovery.fault().checked()?.stage, Stage::Discovering);
        let mut transport = Session::new();
        check_eq!(
            transport.start(EPOCH, 100),
            Ok(Stage::Connecting),
            "start identity attempt"
        );
        check_eq!(
            transport.event(EPOCH, 7_000, Event::Connected),
            Ok(Stage::Discovering),
            "identity transition"
        );
        check_eq!(
            transport.event(EPOCH, 36_999, Event::Discovered),
            Ok(Stage::TransportParameters),
            "identity transition"
        );
        check_eq!(transport.deadline_ms(), Some(51_999));
        check_eq!(
            transport.event(EPOCH, 51_998, Event::Tick),
            Ok(Stage::TransportParameters),
            "identity transition"
        );
        check_eq!(
            transport.event(EPOCH, 51_999, Event::ParametersReady),
            Err(Rejected::Faulted)
        );
        check_eq!(transport.fault().checked()?.stage, Stage::TransportParameters);
        check_eq!(transport.fault().checked()?.reason, Reason::TimedOut);

        let mut opening = Session::new();
        check_eq!(
            opening.start(EPOCH, 100),
            Ok(Stage::Connecting),
            "start identity attempt"
        );
        check_eq!(
            opening.event(EPOCH, 101, Event::Connected),
            Ok(Stage::Discovering),
            "identity transition"
        );
        check_eq!(
            opening.event(EPOCH, 102, Event::Discovered),
            Ok(Stage::TransportParameters),
            "identity transition"
        );
        check_eq!(
            opening.event(EPOCH, 103, Event::ParametersReady),
            Ok(Stage::OpeningCoc),
            "identity transition"
        );
        check_eq!(
            opening.event(EPOCH, 5_103, Event::ChannelOpened),
            Err(Rejected::Faulted)
        );
        check_eq!(opening.fault().checked()?.stage, Stage::OpeningCoc);

        let mut sending_stage = sending()?;
        check_info_request(&mut sending_stage, 2_103)?;
        check_eq!(
            sending_stage.event(EPOCH, 2_104, Event::InfoSent),
            Err(Rejected::Faulted)
        );
        check_eq!(sending_stage.fault().checked()?.stage, Stage::SendingInfo);

        let mut reply = awaiting()?;
        check_eq!(reply.receive(EPOCH, 2_105, b"\x1f"), Ok(DecodeStatus::NeedMore));
        check_eq!(reply.deadline_ms(), Some(2_106));
        check_eq!(reply.receive(EPOCH, 2_106, b"\x91"), Err(Rejected::Faulted));
        check_eq!(reply.decoder().raw(), &[0x1F]);
        check_eq!(reply.fault().checked()?.stage, Stage::AwaitingInfo);

        Ok(())
    }

    /// Returns success when cancellation and parking prevent success at every stage, including cleanup.
    ///
    /// # Errors
    ///
    /// Reports a stop attributed to the wrong stage, continued activity or success after cleanup.
    #[test]
    fn cancellation_and_parking_at_every_stage_never_turn_green() -> Result<(), String> {
        for stop in [Event::Cancel, Event::Park] {
            for stage_index in 0..7 {
                let mut session = Session::new();
                check_eq!(
                    session.start(EPOCH, 100),
                    Ok(Stage::Connecting),
                    "start identity attempt"
                );
                for &(event, stage) in [
                    (Event::Connected, Stage::Discovering),
                    (Event::Discovered, Stage::TransportParameters),
                    (Event::ParametersReady, Stage::OpeningCoc),
                    (Event::ChannelOpened, Stage::SendingInfo),
                ]
                .iter()
                .take(stage_index.min(4))
                {
                    check_eq!(session.event(EPOCH, 101, event), Ok(stage), "setup stage");
                }
                if stage_index >= 5 {
                    check_info_request(&mut session, 102)?;
                    check_eq!(
                        session.event(EPOCH, 103, Event::InfoSent),
                        Ok(Stage::AwaitingInfo),
                        "identity transition"
                    );
                }
                if stage_index >= 6 {
                    check_eq!(
                        session.receive(EPOCH, 104, &frame(0x91, b"A\nB\nC\nD\nE")?),
                        Ok(DecodeStatus::Complete),
                        "INFO receive progress"
                    );
                }
                let original_stage = session.stage();
                check_eq!(
                    session.event(EPOCH, 105, stop),
                    Ok(Stage::Closing),
                    "identity transition"
                );
                let fault = session.fault().checked()?;
                check_eq!(fault.stage, original_stage);
                check_eq!(
                    fault.reason,
                    if stop == Event::Cancel {
                        Reason::Cancelled
                    } else {
                        Reason::Parked
                    }
                );
                check_eq!(session.event(EPOCH, 106, Event::InfoSent), Err(Rejected::Faulted));
                check_eq!(
                    session.receive(EPOCH, 106, &frame(0x91, b"A\nB\nC\nD\nE")?),
                    Err(Rejected::Faulted)
                );
                check_eq!(session.take_request(EPOCH, 106).err().checked()?, Rejected::Faulted);
                check_eq!(
                    session.event(EPOCH, 107, Event::CleanupComplete(CleanupResult::Clean)),
                    Ok(Stage::Finished),
                    "identity transition"
                );
                check_eq!(session.outcome(), Some(Outcome::Failed(fault)));
            }
        }

        Ok(())
    }

    /// Returns success when the original transport fault survives cleanup failure and later confirmation.
    ///
    /// # Errors
    ///
    /// Reports a lost transport fault, stale bytes or retry before confirmed cleanup.
    #[test]
    fn transport_failure_and_cleanup_failure_remain_separate() -> Result<(), String> {
        let mut session = awaiting()?;
        check_eq!(
            session.receive(EPOCH, 107, b"\x1f\x91\0\x09A"),
            Ok(DecodeStatus::NeedMore),
            "INFO receive progress"
        );
        let error = TransportFault {
            domain: TransportDomain::Hci,
            code: Some(0x08),
            partial_send: false,
        };
        check_eq!(
            session.event(EPOCH, 108, Event::TransportFailed(error)),
            Ok(Stage::Closing),
            "identity transition"
        );
        let fault = session.fault().checked()?;
        check_eq!(fault.reason, Reason::Transport(error));
        check_eq!(
            session.event(EPOCH, 109, Event::CleanupComplete(CleanupResult::Failed)),
            Ok(Stage::Finished),
            "identity transition"
        );
        check_eq!(session.cleanup(), CleanupOutcome::Failed);
        check_eq!(session.outcome(), Some(Outcome::Failed(fault)));
        check_eq!(session.decoder().raw(), b"\x1f\x91\0\x09A");
        let next = Epoch {
            connection: 2,
            operation: 2,
            maintenance: 0,
        };
        check_eq!(session.start(next, 110), Err(Rejected::CleanupUnconfirmed));
        check_eq!(
            session.event(EPOCH, 111, Event::CleanupComplete(CleanupResult::Clean)),
            Ok(Stage::Finished),
            "identity transition"
        );
        check_eq!(session.cleanup(), CleanupOutcome::Clean);
        check_eq!(session.outcome(), Some(Outcome::Failed(fault)));
        check_eq!(session.start(next, 112), Ok(Stage::Connecting));
        check!(session.decoder().raw().is_empty());

        Ok(())
    }

    /// Returns success when late cleanup records its outcome without undoing a timeout or replacing cancellation.
    ///
    /// # Errors
    ///
    /// Reports a sliding deadline, replaced fault or success after late cleanup.
    #[test]
    fn cleanup_timeout_is_terminal_but_late_cleanup_is_recorded() -> Result<(), String> {
        let mut timeout = awaiting()?;
        check_eq!(
            timeout.receive(EPOCH, 107, &frame(0x91, b"A\nB\nC\nD\nE")?),
            Ok(DecodeStatus::Complete),
            "INFO receive progress"
        );
        check_eq!(timeout.event(EPOCH, 5_107, Event::Tick), Err(Rejected::Faulted));
        check_eq!(timeout.stage(), Stage::Finished);
        check_eq!(timeout.cleanup(), CleanupOutcome::TimedOut);
        let fault = timeout.fault().checked()?;
        check_eq!(fault.reason, Reason::CleanupTimedOut);
        check_eq!(
            timeout.event(EPOCH, 5_108, Event::CleanupComplete(CleanupResult::Clean)),
            Ok(Stage::Finished),
            "identity transition"
        );
        check_eq!(timeout.outcome(), Some(Outcome::Failed(fault)));

        let mut cancellation = awaiting()?;
        check_eq!(
            cancellation.event(EPOCH, 107, Event::Cancel),
            Ok(Stage::Closing),
            "identity transition"
        );
        check_eq!(
            cancellation.event(EPOCH, 4_000, Event::Park),
            Ok(Stage::Closing),
            "identity transition"
        );
        check_eq!(cancellation.deadline_ms(), Some(5_107));
        check_eq!(
            cancellation.event(EPOCH, 5_107, Event::CleanupComplete(CleanupResult::Clean)),
            Ok(Stage::Finished),
            "identity transition"
        );
        check_eq!(cancellation.fault().checked()?.reason, Reason::Cancelled);
        check_eq!(cancellation.cleanup(), CleanupOutcome::Clean);

        Ok(())
    }

    /// Returns success when reversed time and overflowing deadlines both prevent success.
    ///
    /// # Errors
    ///
    /// Reports incorrect reversal, overflow, terminal outcome or cleanup classification.
    #[test]
    fn backwards_time_and_overflow_prevent_success() -> Result<(), String> {
        let mut reversal = awaiting()?;
        check_eq!(reversal.event(EPOCH, 105, Event::Tick), Err(Rejected::Faulted));
        check_eq!(reversal.fault().checked()?.reason, Reason::TimeReversed);
        check_eq!(reversal.deadline_ms(), Some(5_106));
        check_eq!(
            reversal.event(EPOCH, 107, Event::CleanupComplete(CleanupResult::Clean)),
            Ok(Stage::Finished),
            "identity transition"
        );
        check!(matches!(reversal.outcome(), Some(Outcome::Failed(_))));
        let mut overflow = Session::new();
        check_eq!(overflow.start(EPOCH, u64::MAX), Err(Rejected::Faulted));
        check_eq!(overflow.fault().checked()?.reason, Reason::ClockOverflow);
        check_eq!(overflow.cleanup(), CleanupOutcome::TimedOut);
        check_eq!(overflow.stage(), Stage::Finished);

        Ok(())
    }

    /// Returns success when stale callbacks and reused epochs leave the active session unchanged.
    ///
    /// # Errors
    ///
    /// Reports an accepted stale event, mutated active session or reused epoch.
    #[test]
    fn stale_events_and_epoch_reuse_are_rejected_without_mutation() -> Result<(), String> {
        let mut session = awaiting()?;
        let stale = Epoch {
            connection: 1,
            operation: 1,
            maintenance: 1,
        };
        check_eq!(
            session.event(stale, u64::MAX, Event::CleanupComplete(CleanupResult::Clean)),
            Err(Rejected::StaleEpoch)
        );
        check_eq!(session.receive(stale, 0, b"bad"), Err(Rejected::StaleEpoch));
        check_eq!(session.take_request(stale, 0).err().checked()?, Rejected::StaleEpoch);
        check_eq!(session.stage(), Stage::AwaitingInfo);
        check_eq!(session.deadline_ms(), Some(2_106));
        check_eq!(session.fault(), None);
        check!(session.decoder().raw().is_empty());
        check_eq!(
            session.event(EPOCH, 107, Event::Cancel),
            Ok(Stage::Closing),
            "identity transition"
        );
        check_eq!(
            session.event(EPOCH, 108, Event::CleanupComplete(CleanupResult::Clean)),
            Ok(Stage::Finished),
            "identity transition"
        );
        check_eq!(session.start(EPOCH, 109), Err(Rejected::InvalidEpoch));
        let next = Epoch {
            connection: 2,
            operation: 2,
            maintenance: 1,
        };
        check_eq!(
            session.start(next, 110),
            Ok(Stage::Connecting),
            "start identity attempt"
        );
        check_eq!(session.event(EPOCH, 111, Event::Connected), Err(Rejected::StaleEpoch));
        check_eq!(session.epoch(), Some(next));
        check_eq!(session.stage(), Stage::Connecting);

        Ok(())
    }

    /// Returns success when invalid send order, empty packets and premature EOF retain distinct failures.
    ///
    /// # Errors
    ///
    /// Reports an unexpected permit, empty packet or EOF decision, including lost partial evidence.
    #[test]
    fn invalid_events_empty_sdu_and_eof_have_explicit_failures() -> Result<(), String> {
        let mut missing_permit = sending()?;
        check_eq!(
            missing_permit.event(EPOCH, 105, Event::InfoSent),
            Err(Rejected::Faulted)
        );
        check_eq!(missing_permit.fault().checked()?.reason, Reason::UnexpectedEvent);
        let mut empty = awaiting()?;
        check_eq!(empty.receive(EPOCH, 107, b""), Err(Rejected::Faulted));
        check_eq!(empty.fault().checked()?.reason, Reason::UnexpectedEmptySdu);
        let mut truncated = awaiting()?;
        check_eq!(
            truncated.receive(EPOCH, 107, b"\x1f\x91"),
            Ok(DecodeStatus::NeedMore),
            "INFO receive progress"
        );
        check_eq!(truncated.event(EPOCH, 108, Event::Eof), Err(Rejected::Faulted));
        check_eq!(
            truncated.fault().checked()?.reason,
            Reason::Protocol(DecodeError::Truncated)
        );
        check_eq!(truncated.decoder().raw(), b"\x1f\x91");

        Ok(())
    }

    /// Returns success when all six layouts fit the pinned x86-64 Windows storage ceilings.
    /// Smaller pointer widths may use less storage. These are not ARM image budgets.
    ///
    /// # Errors
    ///
    /// A larger decoder, identity view, owner, epoch, fault or INFO permit fails with
    /// the actual six byte counts so reviewers can identify the changed layout.
    #[test]
    fn report_fixed_storage_sizes() -> Result<(), String> {
        let measured = [
            size_of::<FrameDecoder>(),
            size_of::<Identity<'_>>(),
            size_of::<Session>(),
            size_of::<Epoch>(),
            size_of::<Fault>(),
            size_of::<InfoRequest>(),
        ];
        let limits = [272, 88, 344, 24, 16, 24];
        check!(
            measured.into_iter().zip(limits).all(|(size, limit)| size <= limit),
            "FrameDecoder, BorrowedIdentity, Session, Epoch, Fault, InfoRequest bytes {measured:?} exceed {limits:?}"
        );

        Ok(())
    }

    /// Returns success when cleanup deadline overflow ends the session without a deadline or confirmed cleanup.
    ///
    /// # Errors
    ///
    /// Reports an incorrect clock fault, lingering deadline or falsely confirmed cleanup.
    #[test]
    fn cleanup_deadline_overflow_finishes_without_confirmed_cleanup() -> Result<(), String> {
        let mut session = Session::new();
        let start = u64::MAX - 45_000;
        check_eq!(
            session.start(EPOCH, start),
            Ok(Stage::Connecting),
            "start identity attempt"
        );
        check_eq!(
            session.event(EPOCH, u64::MAX - 40_000, Event::Connected),
            Ok(Stage::Discovering),
            "identity transition"
        );
        check_eq!(
            session.event(EPOCH, u64::MAX - 15_000, Event::Discovered),
            Ok(Stage::TransportParameters),
            "identity transition"
        );
        check_eq!(
            session.event(EPOCH, u64::MAX - 6_000, Event::ParametersReady),
            Ok(Stage::OpeningCoc),
            "identity transition"
        );
        check_eq!(
            session.event(EPOCH, u64::MAX - 4_000, Event::ChannelOpened),
            Ok(Stage::SendingInfo),
            "identity transition"
        );
        check_info_request(&mut session, u64::MAX - 4_000)?;
        check_eq!(
            session.event(EPOCH, u64::MAX - 4_000, Event::InfoSent),
            Ok(Stage::AwaitingInfo),
            "identity transition"
        );
        check_eq!(
            session.receive(EPOCH, u64::MAX - 3_999, &frame(0x91, b"A\nB\nC\nD\nE")?),
            Err(Rejected::Faulted)
        );
        check_eq!(session.fault().checked()?.reason, Reason::ClockOverflow);
        check_eq!(session.stage(), Stage::Finished);
        check_eq!(session.cleanup(), CleanupOutcome::TimedOut);
        check_eq!(session.deadline_ms(), None);

        Ok(())
    }
}
