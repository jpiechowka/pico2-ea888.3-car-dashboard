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
//! Read-only capture USB command/framing admission with independent CRC fixture and fragmented input.

#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[cfg(test)]
mod tests {
    //! Check parser state and both header encoders against independent wire bytes.
    use dashboard_core::discovery::capture_store;
    use dashboard_core::discovery::capture_wire::*;

    use super::checks::{Checked as _, check, check_eq};
    /// Feeds `bytes` through persistent `parser`; returns every complete request/error, preserving partial-line state.
    fn parse(
        parser: &mut RequestParser,
        bytes: &[u8],
    ) -> Vec<Result<Request, WireError>> {
        bytes.iter().filter_map(|&byte| parser.feed(byte)).collect()
    }
    /// Only LIST/GET 1..4 parse; line overflow discards the whole command and reset discards a partial prefix.
    ///
    /// # Errors
    /// Returns an error if the parser accepts an invalid command or loses framing after reset or overflow.
    #[test]
    fn only_list_and_numbered_get_are_accepted_and_overflow_discards_whole_line() -> Result<(), String> {
        let mut parser = RequestParser::new();
        check_eq!(
            parse(&mut parser, b"BLECAP LIST\nBLECAP GET 1\r\nBLECAP GET 4\n"),
            vec![Ok(Request::List), Ok(Request::Get(0)), Ok(Request::Get(3))]
        );
        for bad in [
            b"BLECAP GET 0\n".as_slice(),
            b"BLECAP GET 5\n",
            b"BLECAP ERASE 1\n",
            b"BLECAP SAVE\n",
            b"BLECAP CONNECT\n",
            b"BLECAP GET 01\n",
            b"BLECAP GET 1 x\n",
        ] {
            check_eq!(parse(&mut parser, bad), vec![Err(WireError::InvalidCommand)]);
        }
        let mut flood = vec![b'X'; 100];
        flood.extend_from_slice(b"BLECAP GET 1\nBLECAP LIST\n");
        check_eq!(
            parse(&mut parser, &flood),
            vec![Err(WireError::TooLong), Ok(Request::List)]
        );
        check!(parse(&mut parser, b"BLECAP GET ").is_empty());
        parser.reset();
        check_eq!(parse(&mut parser, b"1\n"), vec![Err(WireError::InvalidCommand)]);
        Ok(())
    }
    /// Header and payload checks bind metadata/content; every truncated header and single-byte header mutation is
    /// rejected.
    ///
    /// # Errors
    /// Returns an error for changed request metadata, truncation acceptance or undetected corruption.
    #[test]
    fn frames_bind_slot_generation_kind_length_and_payload_and_reject_truncation() -> Result<(), String> {
        let header = FrameHeader::new(FrameKind::Capture, FrameStatus::Ok, Some(2), 19, b"abc").checked()?;
        let encoded = header.encode().checked()?;
        check_eq!(FrameHeader::decode(&encoded).checked()?, header);
        check_eq!(header.validate_payload(b"abc"), Ok(()));
        check!(header.validate_payload(b"abd").is_err());
        check!(header.validate_payload(b"ab").is_err());
        for end in 0..HEADER_BYTES {
            check!(FrameHeader::decode(encoded.get(..end).checked()?).is_err());
        }
        for at in 0..HEADER_BYTES {
            let mut damaged = encoded;
            *damaged.get_mut(at).checked()? ^= 1;
            check!(FrameHeader::decode(&damaged).is_err());
        }
        check!(FrameHeader::new(FrameKind::Capture, FrameStatus::Ok, None, 1, b"a").is_err());
        check!(FrameHeader::new(FrameKind::Capture, FrameStatus::Ok, Some(0), 0, b"a").is_err());
        Ok(())
    }

    /// Independent Python struct/zlib bytes match encoding; valid CRC cannot bypass field semantics or the 8192-byte
    /// limit.
    ///
    /// # Errors
    /// Returns an error for drift from independent CRC bytes or acceptance of a malformed field or oversized payload.
    #[test]
    fn frame_matches_independent_struct_zlib_fixture_and_enforces_semantics_after_crc() -> Result<(), String> {
        // Independent Python struct.pack little-endian fields and zlib.crc32.
        let fixture = [
            0x42, 0x4C, 0x45, 0x43, 0x55, 0x53, 0x42, 0x31, 1, 0, 3, 1, 19, 0, 0, 0, 0, 0, 0, 0, 3, 0, 0, 0, 0xC2,
            0x41, 0x24, 0x35, 0xC2, 0x64, 0xD6, 0x4F,
        ];
        let header = FrameHeader::decode(&fixture).checked()?;
        check_eq!(header.encode().checked()?, fixture);
        let mut destination = [0xA5; HEADER_BYTES];
        header.encode_into(&mut destination).checked()?;
        check_eq!(destination, fixture);
        check_eq!(header.validate_payload(b"abc"), Ok(()));
        for (at, value) in [(8, 2), (9, 255), (10, 5), (11, 255), (12, 0), (20, 0), (22, 1)] {
            let mut mutated = fixture;
            *mutated.get_mut(at).checked()? = value;
            let crc = capture_store::crc32(mutated.get(..28).checked()?);
            mutated.get_mut(28..).checked()?.copy_from_slice(&crc.to_le_bytes());
            check!(FrameHeader::decode(&mutated).is_err(), "field {at}");
        }
        check!(FrameHeader::new(FrameKind::Capture, FrameStatus::Ok, Some(0), 1, &vec![0; 8193]).is_err());
        check!(FrameHeader::new(FrameKind::Capture, FrameStatus::Ok, Some(0), 1, &vec![0; 8192]).is_ok());
        Ok(())
    }

    /// In-place encoding overwrites reused storage, including reserved bytes, at maximum length/generation.
    ///
    /// # Errors
    /// Returns an error for drift at the payload limit or reserved bytes left by a previous frame.
    #[test]
    fn in_place_header_matches_frozen_maximum_capture_and_reuses_destination() -> Result<(), String> {
        // Independent Python struct.pack("<8sBBBBQH2xI", ...) and zlib.crc32.
        let fixture = [
            66, 76, 69, 67, 85, 83, 66, 49, 1, 0, 4, 1, 255, 255, 255, 255, 255, 255, 255, 255, 0, 32, 0, 0, 232, 195,
            85, 178, 15, 137, 141, 223,
        ];
        let payload = vec![0xA5; capture_store::PAYLOAD_MAX];
        let header = FrameHeader::new(FrameKind::Capture, FrameStatus::Ok, Some(3), u64::MAX, &payload).checked()?;
        let mut destination = [0xFF; HEADER_BYTES];
        header.encode_into(&mut destination).checked()?;
        check_eq!(destination, fixture);
        check_eq!(header.encode().checked()?, fixture);
        check_eq!(FrameHeader::decode(&destination), Ok(header));
        header.validate_payload(&payload).checked()?;
        let end = FrameHeader::new(FrameKind::End, FrameStatus::Ok, None, 0, &[]).checked()?;
        end.encode_into(&mut destination).checked()?;
        check_eq!(destination, end.encode().checked()?);
        check_eq!(FrameHeader::decode(&destination), Ok(end));
        Ok(())
    }

    /// Every rejected header leaves all caller-owned bytes intact, even after prior successful encoding.
    ///
    /// # Errors
    /// Returns an error for an incorrect rejection or any change to the original destination on failure.
    #[test]
    fn invalid_in_place_headers_preserve_destination() -> Result<(), String> {
        let valid = FrameHeader::new(FrameKind::Capture, FrameStatus::Ok, Some(0), 1, b"a").checked()?;
        let invalid = [
            FrameHeader { slot: Some(4), ..valid },
            FrameHeader { slot: None, ..valid },
            FrameHeader { generation: 0, ..valid },
            FrameHeader { length: 8193, ..valid },
            FrameHeader { length: 0, ..valid },
            FrameHeader {
                status: FrameStatus::Empty,
                ..valid
            },
            FrameHeader {
                kind: FrameKind::End,
                ..valid
            },
            FrameHeader {
                kind: FrameKind::ListEntry,
                ..valid
            },
            FrameHeader {
                kind: FrameKind::Error,
                ..valid
            },
        ];
        for original in [[0xA5; HEADER_BYTES], valid.encode().checked()?] {
            let mut destination = original;
            for header in invalid {
                check_eq!(header.encode_into(&mut destination), Err(WireError::InvalidHeader));
                check_eq!(destination, original);
                check_eq!(header.encode(), Err(WireError::InvalidHeader));
            }
        }
        Ok(())
    }

    /// List/error/End combinations retain distinct slot/generation/payload semantics, including empty/oversized length
    /// rejection.
    ///
    /// # Errors
    /// Returns an error for incorrect slot or generation binding, terminal status or list length admission.
    #[test]
    fn list_and_error_frames_are_unambiguous_and_bound_payload_metadata() -> Result<(), String> {
        let bytes = list_payload(8192, 0x1234_5678).checked()?;
        check_eq!(parse_list_payload(&bytes), Ok((8192, 0x1234_5678)));
        let header = FrameHeader::new(FrameKind::ListEntry, FrameStatus::Ok, Some(3), 7, &bytes).checked()?;
        check_eq!(header.validate_payload(&bytes), Ok(()));
        for status in [
            FrameStatus::Empty,
            FrameStatus::Corrupt,
            FrameStatus::Unsupported,
            FrameStatus::Busy,
            FrameStatus::StorageError,
        ] {
            for kind in [FrameKind::ListEntry, FrameKind::Error] {
                let empty_header = FrameHeader::new(kind, status, Some(0), 0, &[]).checked()?;
                check_eq!(FrameHeader::decode(&empty_header.encode().checked()?), Ok(empty_header));
            }
        }
        check!(FrameHeader::new(FrameKind::End, FrameStatus::Ok, None, 0, &[]).is_ok());
        check!(FrameHeader::new(FrameKind::End, FrameStatus::Ok, Some(0), 0, &[]).is_err());
        check!(FrameHeader::new(FrameKind::ListEntry, FrameStatus::InvalidRequest, Some(0), 0, &[]).is_err());
        check!(list_payload(0, 0).is_err());
        check!(list_payload(8193, 0).is_err());
        check!(parse_list_payload(&[0; 8]).is_err());
        Ok(())
    }

    /// Exact line-size boundaries and all non-ASCII bytes reject safely; every split of a valid GET preserves one
    /// request.
    ///
    /// # Errors
    /// Returns an error for incorrect length or byte rejection or a request lost across a fragment boundary.
    #[test]
    fn command_boundary_and_each_non_ascii_byte_never_create_a_request() -> Result<(), String> {
        for length in [31, 32, 33] {
            let mut parser = RequestParser::new();
            let mut bytes = vec![b'X'; length];
            bytes.push(b'\n');
            check_eq!(
                parse(&mut parser, &bytes),
                vec![Err(if length > COMMAND_MAX {
                    WireError::TooLong
                } else {
                    WireError::InvalidCommand
                })]
            );
        }
        for byte in 128..=255 {
            let mut parser = RequestParser::new();
            check_eq!(parse(&mut parser, &[byte, b'\n']), vec![Err(WireError::InvalidCommand)]);
        }
        let command = b"BLECAP GET 2\n";
        for split in 0..=command.len() {
            let mut parser = RequestParser::new();

            let mut events = parse(&mut parser, command.get(..split).checked()?);
            events.extend(parse(&mut parser, command.get(split..).checked()?));
            check_eq!(events, vec![Ok(Request::Get(1))]);
        }
        Ok(())
    }
}
