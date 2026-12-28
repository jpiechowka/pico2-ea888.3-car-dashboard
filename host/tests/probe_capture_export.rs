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
//! Offline capture stream/export validation, explicit USB candidate selection and create-new publication.

#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[cfg(test)]
mod tests {
    //! Run CDC framing, deadline, USB inventory and offline publication fixtures.
    use core::time::Duration;
    use std::io::{self, Cursor, Read, Write};
    use std::time::{Instant, SystemTime, UNIX_EPOCH};
    use std::{env, fs, process, thread};

    use dashboard_core::discovery::capture::*;
    use dashboard_core::discovery::capture_wire::{Request, *};
    use dashboard_core::discovery::*;
    use dashboard_host_validation::probe_captures::*;

    use super::checks::{Checked as _, check, check_eq};
    /// Supplies synthetic writes. A separate observer traps every attempted flush.
    trait FragmentWriter {
        /// Accepts the next prefix of `buf` and returns its byte count.
        ///
        /// # Errors
        /// A fixture can inject transient failures or report counter overflow.
        fn send(
            &mut self,
            buf: &[u8],
        ) -> io::Result<usize>;
    }
    /// Observes any flush independently of the expected result of the transaction.
    struct Observed<'stream, Stream> {
        /// Exclusive borrow for the duration of a single exchange.
        stream: &'stream mut Stream,
        /// True after even one attempted flush, including an ignored error.
        flushed: bool,
    }
    impl<Stream> Read for Observed<'_, Stream>
    where
        Stream: Read,
    {
        /// Returns the number of bytes read into `buf` by the timed or fragmented stream.
        ///
        /// # Errors
        /// Propagates the underlying read error without retrying.
        fn read(
            &mut self,
            buf: &mut [u8],
        ) -> io::Result<usize> {
            self.stream.read(buf)
        }
    }
    impl<Stream> Write for Observed<'_, Stream>
    where
        Stream: FragmentWriter,
    {
        /// Returns the exact number of bytes accepted from `buf`, including short writes.
        ///
        /// # Errors
        /// Propagates the scripted write failure unchanged.
        fn write(
            &mut self,
            buf: &[u8],
        ) -> io::Result<usize> {
            self.stream.send(buf)
        }

        /// Records the attempt and returns an error to expose any potentially unbounded flush.
        ///
        /// # Errors
        /// Always rejects serial flushing, including after a complete write.
        fn flush(&mut self) -> io::Result<()> {
            self.flushed = true;
            Err(io::Error::other("unexpected serial flush"))
        }
    }
    /// Runs `request` against `stream` under `timeout`, returning the original reply or protocol error.
    ///
    /// # Errors
    /// The outer error means a flush was attempted, even if a protocol failure was expected.
    fn observe_exchange<Stream>(
        stream: &mut Stream,
        request: Request,
        timeout: Duration,
    ) -> Result<Result<Vec<Reply>, String>, String>
    where
        Stream: Read + FragmentWriter,
    {
        let mut observed = Observed { stream, flushed: false };
        let outcome = exchange(&mut observed, request, timeout);
        check!(!observed.flushed, "exchange must not flush");
        Ok(outcome)
    }
    /// Fragmented synchronous byte stream with captured writes; no serial port is opened.
    struct Fake {
        /// Response bytes and current read cursor.
        incoming: Cursor<Vec<u8>>,
        /// Accepted command bytes in order.
        sent: Vec<u8>,
        /// Maximum read/write progress per call; zero injects closed/zero-progress behavior.
        chunk: usize,
    }
    impl Read for Fake {
        /// Copies at most the configured chunk into `buf`; returns cursor progress or zero at EOF without blocking.
        fn read(
            &mut self,
            buf: &mut [u8],
        ) -> io::Result<usize> {
            let length = buf.len().min(self.chunk);
            self.incoming.read(buf.split_at_mut(length).0)
        }
    }
    impl FragmentWriter for Fake {
        /// Appends at most the configured chunk of `buf`; returns accepted count, including injected zero.
        fn send(
            &mut self,
            buf: &[u8],
        ) -> io::Result<usize> {
            let length = buf.len().min(self.chunk);
            self.sent.extend_from_slice(buf.split_at(length).0);
            Ok(length)
        }
    }
    /// Returns encoded `kind`/`status` frame for zero-based `slot`, `generation` and exact `body` bytes.
    /// Includes header and payload checksums.
    ///
    /// # Errors
    /// Reports an invalid frame combination or payload length.
    fn frame(
        kind: FrameKind,
        status: FrameStatus,
        slot: Option<u8>,
        generation: u64,
        body: &[u8],
    ) -> Result<Vec<u8>, String> {
        let mut bytes = FrameHeader::new(kind, status, slot, generation, body)
            .checked()?
            .encode()
            .checked()?
            .to_vec();
        bytes.extend_from_slice(body);
        Ok(bytes)
    }
    /// Returns an empty-write-capture stream serving `bytes` one byte per read/write call.
    fn fake(bytes: Vec<u8>) -> Fake {
        Fake {
            incoming: Cursor::new(bytes),
            sent: Vec::new(),
            chunk: 1,
        }
    }
    /// Returns the canonical successful unbound empty End frame.
    ///
    /// # Errors
    /// Reports failure to encode the empty terminal frame.
    fn end() -> Result<Vec<u8>, String> { frame(FrameKind::End, FrameStatus::Ok, None, 0, &[]) }
    /// Returns a selected-advertisement capture at boot-relative 2 ms with synthetic build and clock metadata.
    ///
    /// # Errors
    /// Reports rejection of the synthetic 8192-byte capture buffer or its contents.
    fn payload() -> Result<Vec<u8>, String> {
        let mut scanner = Probe::new();
        scanner.state_mut().catalog.observe(Advertisement::new(
            Peer {
                address: [1, 2, 3, 4, 5, 6],
                random: true,
            },
            ReportKind::Connectable,
            -44,
            &[2, 1, 6],
            1,
        ));
        let mut bytes = vec![0; 8192];
        let length = encode(
            &scanner,
            BuildIdentity {
                source_digest: [1; 32],
                cpu_hz: 150_000_000,
                spi_hz: 75_000_000,
                profile: BuildProfile::Stock,
                source_identity_available: true,
            },
            2,
            &mut bytes,
        )
        .checked()?;
        bytes.truncate(length);
        Ok(bytes)
    }
    /// Byte-fragmented LIST succeeds only after four distinct slot entries and End, preserving exact command bytes.
    ///
    /// # Errors
    /// Returns an error for invalid frames, transaction failure, incorrect slot count or changed LIST bytes.
    #[test]
    fn list_requires_four_unique_slots_and_end_with_fragmented_io() -> Result<(), String> {
        let mut incoming = Vec::new();
        for slot in 0..4 {
            incoming.extend(frame(FrameKind::ListEntry, FrameStatus::Empty, Some(slot), 0, &[])?);
        }
        incoming.extend(end()?);
        let mut io = fake(incoming);
        let list = observe_exchange(&mut io, Request::List, Duration::from_secs(1))?.checked()?;
        check_eq!(list.len(), 4);
        check_eq!(io.sent, b"BLECAP LIST\n");
        Ok(())
    }
    /// GET binds its requested slot, validates capture bytes and rejects an otherwise complete payload missing End.
    ///
    /// # Errors
    /// Returns an error for malformed fixtures, payload changes, or acceptance of the wrong slot or incomplete
    /// response.
    #[test]
    fn get_binds_slot_validates_capture_and_requires_end() -> Result<(), String> {
        let body = payload()?;
        let mut incoming = frame(FrameKind::Capture, FrameStatus::Ok, Some(2), 9, &body)?;
        incoming.extend(end()?);
        let mut io = fake(incoming.clone());
        let replies = observe_exchange(&mut io, Request::Get(2), Duration::from_secs(1))?.checked()?;
        check_eq!(replies.first().checked()?.payload, body);
        check_eq!(io.sent, b"BLECAP GET 3\n");
        let mut mismatch = fake(incoming);
        check!(observe_exchange(&mut mismatch, Request::Get(1), Duration::from_secs(1))?.is_err());
        let mut incomplete = fake(frame(FrameKind::Capture, FrameStatus::Ok, Some(2), 9, &body)?);
        check!(observe_exchange(&mut incomplete, Request::Get(2), Duration::from_secs(1))?.is_err());
        Ok(())
    }
    /// JSON preserves raw packet/address display order and boot-relative time without inventing UTC identity.
    ///
    /// # Errors
    /// Returns an error for missing fields or inconsistent packet, address, clock and source information.
    #[test]
    fn json_contains_raw_selected_peer_packet_and_truthful_boot_relative_identity() -> Result<(), String> {
        let value = decode_json(&payload()?).checked()?;
        check_eq!(*value.pointer("/peer/address_display_hex").checked()?, "010203040506");
        check_eq!(*value.pointer("/peer/address_display").checked()?, "01:02:03:04:05:06");
        check!(value.get("peer").checked()?.get("address_wire_hex").is_none());
        check!(text_report(&value).contains("peer addresses use display order"));
        check_eq!(*value.pointer("/advertisement/raw_hex").checked()?, "020106");
        check_eq!(*value.get("captured_at_boot_ms").checked()?, 2_u64);
        check_eq!(*value.pointer("/build/cpu_hz").checked()?, 150_000_000_u64);
        check!(value.get("utc").is_none());
        Ok(())
    }

    /// Current capture binary, JSON and text retain batch-boundary cursors without inventing a data length.
    ///
    /// # Errors
    /// Returns an error for counter overflow, invalid fixture admission or changed binary, JSON or text diagnostics.
    #[test]
    fn batch_framing_diagnostics_survive_capture_and_export() -> Result<(), String> {
        for (kind, count, index, remaining) in [
            (ScanErrorKind::InvalidValue, 0, 0, 0),
            (ScanErrorKind::InvalidValue, 26, 0, 10),
            (ScanErrorKind::InvalidSize, 1, 1, 1),
        ] {
            let mut probe = Probe::new();
            probe.state_mut().catalog.observe(Advertisement::new(
                Peer {
                    address: [1; 6],
                    random: false,
                },
                ReportKind::Connectable,
                -44,
                &[],
                1,
            ));
            probe.state_mut().scan_diagnostics.record(ScanFailure {
                kind,
                revision: 7,
                index,
                total_reports: count,
                report_bytes: 10_u16.checked_add(remaining).checked()?,
                remaining_bytes: remaining,
                declared_data_len: None,
                at_ms: 1,
            });
            let mut bytes = [0; 8192];
            let length = encode(
                &probe,
                BuildIdentity {
                    source_digest: [1; 32],
                    cpu_hz: 150_000_000,
                    spi_hz: 37_500_000,
                    profile: BuildProfile::Stock,
                    source_identity_available: true,
                },
                2,
                &mut bytes,
            )
            .checked()?;
            let json = decode_json(bytes.get(..length).checked()?).checked()?;
            let error = json.pointer("/global_scan/last_error").checked()?;
            check_eq!(*error.get("index").checked()?, index);
            check_eq!(*error.get("total_reports").checked()?, count);
            check_eq!(*error.get("remaining_bytes").checked()?, remaining);
            check!(error.get("declared_data_len").checked()?.is_null());
            let text = text_report(&json);
            check!(text.contains(&format!("global_scan.last_error.index: {index}")));
            check!(text.contains("global_scan.last_error.declared_data_len: null"));
        }
        Ok(())
    }

    /// Duplicate/missing response records, unsupported capture schemas, payload corruption and terminal status errors
    /// are rejected.
    ///
    /// # Errors
    /// Returns an error for encoding or mutation failures and any sequence or checksum error that escaped admission.
    #[test]
    fn malformed_response_sequences_and_crc_valid_invalid_capture_are_refused() -> Result<(), String> {
        let valid = payload()?;
        let mut duplicate = Vec::new();
        for _ in 0_u8..4 {
            duplicate.extend(frame(FrameKind::ListEntry, FrameStatus::Empty, Some(0), 0, &[])?);
        }
        duplicate.extend(end()?);
        check!(observe_exchange(&mut fake(duplicate), Request::List, Duration::from_secs(1))?.is_err());
        check!(observe_exchange(&mut fake(end()?), Request::List, Duration::from_secs(1))?.is_err());
        let mut unknown = valid.clone();
        unknown
            .get_mut(8..10)
            .checked()?
            .copy_from_slice(&u16::MAX.to_le_bytes());
        let checksum = capture_store::crc32(unknown.get(..20).checked()?);
        unknown
            .get_mut(20..24)
            .checked()?
            .copy_from_slice(&checksum.to_le_bytes());
        let mut bad = frame(FrameKind::Capture, FrameStatus::Ok, Some(0), 1, &unknown)?;
        bad.extend(end()?);
        check!(observe_exchange(&mut fake(bad), Request::Get(0), Duration::from_secs(1))?.is_err());
        let mut corrupt = frame(FrameKind::Capture, FrameStatus::Ok, Some(0), 1, &valid)?;
        *corrupt.get_mut(32).checked()? ^= 1;
        corrupt.extend(end()?);
        check!(observe_exchange(&mut fake(corrupt), Request::Get(0), Duration::from_secs(1))?.is_err());
        for status in [
            FrameStatus::Busy,
            FrameStatus::Corrupt,
            FrameStatus::Empty,
            FrameStatus::Unsupported,
            FrameStatus::StorageError,
        ] {
            let mut incoming = frame(FrameKind::Error, status, Some(0), 0, &[])?;
            incoming.extend(end()?);
            let error = observe_exchange(&mut fake(incoming), Request::Get(0), Duration::from_secs(1))?
                .err()
                .checked()?;
            check!(error.contains(&format!("{status:?}")));
        }
        let mut incoming = frame(FrameKind::Capture, FrameStatus::Ok, Some(0), 1, &valid)?;
        incoming.extend(frame(FrameKind::Capture, FrameStatus::Ok, Some(0), 1, &valid)?);
        check!(observe_exchange(&mut fake(incoming), Request::Get(0), Duration::from_secs(1))?.is_err());
        Ok(())
    }

    /// Stream whose writes succeed but every read returns a timeout immediately.
    struct Timeout;
    impl Read for Timeout {
        /// Returns `TimedOut` without copying or waiting.
        fn read(
            &mut self,
            _: &mut [u8],
        ) -> io::Result<usize> {
            Err(io::ErrorKind::TimedOut.into())
        }
    }
    impl FragmentWriter for Timeout {
        /// Accepts all `buf` bytes without retaining them and returns their length.
        fn send(
            &mut self,
            buf: &[u8],
        ) -> io::Result<usize> {
            Ok(buf.len())
        }
    }
    /// Repeated read timeouts obey the overall deadline; invalid requests/zero duration write nothing and zero progress
    /// fails.
    ///
    /// # Errors
    /// Returns an error for late termination, unexpected writes or incorrect handling of zero progress.
    #[test]
    fn deadlines_invalid_requests_and_closed_streams_are_bounded() -> Result<(), String> {
        let start = Instant::now();
        check!(observe_exchange(&mut Timeout, Request::List, Duration::from_millis(2))?.is_err());
        check!(start.elapsed() < Duration::from_secs(1));
        let mut io = fake(Vec::new());
        check!(observe_exchange(&mut io, Request::Get(4), Duration::from_secs(1))?.is_err());
        check!(io.sent.is_empty());
        check!(observe_exchange(&mut io, Request::List, Duration::ZERO)?.is_err());
        check!(io.sent.is_empty());
        let mut closed = fake(vec![]);
        closed.chunk = 0;
        check!(observe_exchange(&mut closed, Request::List, Duration::from_secs(1))?.is_err());
        Ok(())
    }

    /// Stream returning one delayed byte per read, so positive progress cannot renew the total transaction budget.
    struct SlowProgress {
        /// Valid response and command recorder, limited to one byte per operation.
        inner: Fake,
        /// Number of read calls; the expired transaction must stop before a second one.
        reads: usize,
    }
    impl Read for SlowProgress {
        /// Delays 600 milliseconds before returning positive progress from `buf`; returns the fixture's I/O result.
        fn read(
            &mut self,
            buf: &mut [u8],
        ) -> io::Result<usize> {
            self.reads = self
                .reads
                .checked_add(1)
                .ok_or_else(|| io::Error::other("read counter overflow"))?;
            thread::sleep(Duration::from_millis(600));
            self.inner.read(buf)
        }
    }
    impl FragmentWriter for SlowProgress {
        /// Records the accepted prefix of `buf` without delay and returns its byte count.
        fn send(
            &mut self,
            buf: &[u8],
        ) -> io::Result<usize> {
            self.inner.send(buf)
        }
    }

    /// Positive read progress after expiry does not start another blocking call or reset the original deadline.
    ///
    /// # Errors
    /// Returns an error for renewed deadlines, additional reads or failure to make the initial byte of progress.
    #[test]
    fn slow_positive_read_progress_does_not_renew_the_transaction_deadline() -> Result<(), String> {
        let mut stream = SlowProgress {
            inner: fake(end()?),
            reads: 0,
        };
        let error = observe_exchange(&mut stream, Request::List, Duration::from_millis(500))?
            .err()
            .checked()?;
        check!(error.contains("timed out"), "{error}");
        check_eq!(stream.reads, 1, "no additional I/O after the original deadline");
        check_eq!(
            stream.inner.incoming.position(),
            1,
            "the read did make positive progress"
        );
        Ok(())
    }

    /// Stream with retryable command-write failures before fragmented successful progress, or permanently.
    struct RetryWrites {
        /// Valid response and exact command bytes actually accepted.
        inner: Fake,
        /// Number of attempts, including failures; failed writes accept no bytes.
        attempts: usize,
        /// Permanent failure mode; false injects the first three retryable error categories once.
        permanent: bool,
    }
    impl Read for RetryWrites {
        /// Returns the next bounded fixture response prefix into `buf` without accessing a device.
        fn read(
            &mut self,
            buf: &mut [u8],
        ) -> io::Result<usize> {
            self.inner.read(buf)
        }
    }
    impl FragmentWriter for RetryWrites {
        /// Returns retryable errors without accepting `buf`, then records fragmented progress unless permanent.
        fn send(
            &mut self,
            buf: &[u8],
        ) -> io::Result<usize> {
            let attempt = self.attempts;
            self.attempts = attempt
                .checked_add(1)
                .ok_or_else(|| io::Error::other("attempt counter overflow"))?;
            if self.permanent || attempt < 3 {
                let kind = *[
                    io::ErrorKind::TimedOut,
                    io::ErrorKind::WouldBlock,
                    io::ErrorKind::Interrupted,
                ]
                .get(attempt.rem_euclid(3))
                .ok_or_else(|| io::Error::other("retry cycle index"))?;
                Err(kind.into())
            } else {
                self.inner.send(buf)
            }
        }
    }

    /// Retryable writes retain the unsent suffix exactly; permanent failures stop under the original deadline.
    ///
    /// # Errors
    /// Returns an error for duplicated or missing bytes, an invalid retry count or reads after permanent write failure.
    #[test]
    fn retryable_command_writes_preserve_bytes_and_remain_deadline_bounded() -> Result<(), String> {
        let mut incoming = Vec::new();
        for slot in 0..4 {
            incoming.extend(frame(FrameKind::ListEntry, FrameStatus::Empty, Some(slot), 0, &[])?);
        }
        incoming.extend(end()?);
        let mut stream = RetryWrites {
            inner: fake(incoming),
            attempts: 0,
            permanent: false,
        };
        check_eq!(
            observe_exchange(&mut stream, Request::List, Duration::from_secs(1))?
                .checked()?
                .len(),
            4
        );
        check_eq!(stream.inner.sent, b"BLECAP LIST\n");
        check_eq!(stream.attempts, stream.inner.sent.len().checked_add(3).checked()?);

        let mut stalled = RetryWrites {
            inner: fake(Vec::new()),
            attempts: 0,
            permanent: true,
        };
        let error = observe_exchange(&mut stalled, Request::List, Duration::from_millis(2))?
            .err()
            .checked()?;
        check!(error.contains("command timed out"), "{error}");
        check!(stalled.inner.sent.is_empty());
        check_eq!(
            stalled.inner.incoming.position(),
            0,
            "no response read before command completion"
        );
        Ok(())
    }

    /// Returns candidate `name` with probe VID/PID and optional `product`; serial/manufacturer metadata is absent.
    fn port(
        name: &str,
        product: Option<&str>,
    ) -> serialport::SerialPortInfo {
        serialport::SerialPortInfo {
            port_name: name.into(),
            port_type: serialport::SerialPortType::UsbPort(serialport::UsbPortInfo {
                vid: USB_VID,
                pid: USB_PID,
                serial_number: None,
                manufacturer: None,
                product: product.map(str::to_owned),
                location: None,
                interface: None,
            }),
        }
    }
    /// Automatic selection needs one exact product; explicit selection still requires matching USB identity and an
    /// existing candidate.
    ///
    /// # Errors
    /// Returns an error for unexpected automatic or explicit choices for missing, ambiguous or incorrect USB
    /// candidates.
    #[test]
    fn port_selection_requires_known_product_or_explicit_matching_usb_candidate() -> Result<(), String> {
        let single = [port("COM1", Some(USB_PRODUCT))];
        check_eq!(select_port(&single, None).checked()?, "COM1");
        let ports = vec![port("COM1", Some(USB_PRODUCT)), port("COM2", Some(USB_PRODUCT))];
        check!(select_port(&ports, None).is_err());
        check_eq!(select_port(&ports, Some("COM2")).checked()?, "COM2");
        let generic = vec![port("COM3", Some("USB Serial Device (COM3)"))];
        check!(select_port(&generic, None).is_err());
        check_eq!(select_port(&generic, Some("COM3")).checked()?, "COM3");
        check!(select_port(&generic, Some("COM9")).is_err());
        let mut wrong = port("COM4", Some(USB_PRODUCT));
        let serialport::SerialPortType::UsbPort(ref mut usb) = wrong.port_type else {
            return Err("wrong-PID fixture requires a USB candidate".into());
        };
        usb.pid = 1;
        check!(select_port(&[wrong], Some("COM4")).is_err());
        Ok(())
    }

    /// Collector USB naming is accepted exactly, including only the matching Windows COM suffix.
    ///
    /// # Errors
    /// Returns an error if selection rejects a valid collector name or accepts a lookalike or ambiguous match.
    #[test]
    fn collector_product_is_automatically_selected_without_accepting_lookalikes() -> Result<(), String> {
        for name in ["Pico NGM Collector Captures", "Pico NGM Collector Captures (COM7)"] {
            check_eq!(select_port(&[port("COM7", Some(name))], None).checked()?, "COM7");
        }
        for name in [
            "Pico NGM Collector Captures (COM8)",
            "Pico NGM Collector Captures extra",
            "Pico NGM Collector",
        ] {
            check!(select_port(&[port("COM7", Some(name))], None).is_err());
        }
        check!(
            select_port(
                &[
                    port("COM7", Some("Pico NGM Collector Captures")),
                    port("COM8", Some(USB_PRODUCT))
                ],
                None
            )
            .is_err()
        );
        Ok(())
    }

    /// Publication validates first, creates binary/JSON/text plus COMPLETE once and never overwrites an existing
    /// export.
    ///
    /// # Errors
    /// Returns an error for filesystem errors, changed content or overwrites. Failure may leave temporary artifacts.
    #[test]
    fn publication_is_validated_unique_complete_and_never_overwrites() -> Result<(), String> {
        let root = env::temp_dir().join(format!(
            "ble-capture-test-{}-{}",
            process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH).checked()?.as_nanos()
        ));
        fs::DirBuilder::new().create(&root).checked()?;
        let output = root.join("export");
        let invalid = root.join("invalid");
        check!(publish(&invalid, b"invalid", None, None).is_err());
        check!(!invalid.exists());
        let bytes = payload()?;
        let published = publish(&output, &bytes, Some(2), Some(9)).checked()?;
        let binary_name = format!("{}.blecap", published.file_stem);
        let json_name = format!("{}.json", published.file_stem);
        let text_name = format!("{}.txt", published.file_stem);
        check_eq!(fs::read(output.join(&binary_name)).checked()?, bytes);
        check!(output.join("COMPLETE").exists());
        let value: serde_json::Value =
            serde_json::from_slice(&fs::read(output.join(&json_name)).checked()?).checked()?;
        check_eq!(*value.pointer("/export/slot").checked()?, 3_u64);
        check_eq!(*value.pointer("/export/generation").checked()?, 9_u64);
        check_eq!(*value.get("export_schema").checked()?, 1_u64);
        check_eq!(*value.pointer("/connection_handoff/enabled").checked()?, false);
        check_eq!(*value.pointer("/binary/byte_length").checked()?, bytes.len());
        check!(
            fs::read_to_string(output.join(&text_name))
                .checked()?
                .contains("advertisement.raw_hex: \"020106\"")
        );
        check!(publish(&output, &bytes, None, None).is_err());
        check_eq!(fs::read(output.join(&binary_name)).checked()?, bytes);
        for name in [&binary_name, &json_name, &text_name, "COMPLETE"] {
            fs::remove_file(output.join(name)).checked()?;
        }
        fs::remove_dir(output).checked()?;
        fs::remove_dir(root).checked()?;
        Ok(())
    }

    /// Invalid slot/generation pairs reject before creating an output directory.
    ///
    /// # Errors
    /// Returns an error if the export admits an invalid slot or generation or creates a directory prematurely.
    #[test]
    fn publication_rejects_invalid_or_incomplete_slot_envelopes_before_writing() -> Result<(), String> {
        let output = env::temp_dir().join(format!("ble-invalid-envelope-{}", process::id()));
        check!(!output.exists());
        for (slot, generation) in [
            (Some(4), Some(1)),
            (Some(255), Some(1)),
            (Some(0), None),
            (None, Some(1)),
            (Some(0), Some(0)),
        ] {
            check!(publish(&output, &payload()?, slot, generation).is_err());
            check!(!output.exists());
        }
        Ok(())
    }

    /// Structured export retains each GATT row, raw ATT code, elapsed read time, negotiated MTU and cleanup evidence.
    ///
    /// # Errors
    /// Returns an error for inspection, UUID and encoding failures or missing or altered export fields.
    #[test]
    fn structured_export_includes_every_gatt_row_raw_status_link_and_cleanup() -> Result<(), String> {
        let mut scanner = Probe::new();
        scanner.state_mut().catalog.observe(Advertisement::new(
            Peer {
                address: [2; 6],
                random: false,
            },
            ReportKind::Connectable,
            -55,
            &[],
            10,
        ));
        check!(matches!(
            scanner.input(Input::Click, 11).map(|request| request.action),
            Some(Action::Inspect(_))
        ));
        scanner.state_mut().inspection.accept(InspectionItem::Service(Service {
            start: 1,
            end: 10,
            uuid: Uuid::from_wire(&[10, 24]).checked()?,
        }));
        scanner
            .state_mut()
            .inspection
            .accept(InspectionItem::Characteristic(Characteristic {
                service_start: 1,
                declaration: 2,
                handle: 3,
                properties: 2,
                uuid: Uuid::from_wire(&[0x29, 0x2A]).checked()?,
            }));
        scanner
            .state_mut()
            .inspection
            .accept(InspectionItem::Descriptor(Descriptor {
                service_start: 1,
                characteristic_handle: 3,
                handle: 4,
                uuid: Uuid::from_wire(&[1, 0x29]).checked()?,
            }));
        scanner.state_mut().inspection.accept(InspectionItem::Value(InfoValue {
            service_start: 1,
            handle: 3,
            uuid: 0x2A29,
            value: Payload::empty(),
            result: ReadResult::Protected,
            failure: Some(FailureReason::Att(5)),
            elapsed_ms: 14,
        }));
        scanner.state_mut().inspection.link = Some(LinkInfo {
            connected_at_ms: 12,
            connect_elapsed_ms: 1,
            interval_us: 30_000,
            latency: 2,
            supervision_timeout_us: 5_000_000,
            att_mtu: Some(247),
        });
        scanner.state_mut().inspection.ended_at_ms = Some(30);
        scanner.state_mut().inspection.disconnect_reason = Some(0x13);
        scanner.state_mut().inspection.cleanup_complete = true;
        let mut bytes = vec![0; 8192];
        let length = encode(
            &scanner,
            BuildIdentity {
                source_digest: [0; 32],
                source_identity_available: false,
                profile: BuildProfile::Stock,
                cpu_hz: 150_000_000,
                spi_hz: 75_000_000,
            },
            31,
            &mut bytes,
        )
        .checked()?;
        let json = decode_json(bytes.get(..length).checked()?).checked()?;
        check_eq!(*json.pointer("/records/0/uuid/wire_hex").checked()?, "0a18");
        check_eq!(*json.pointer("/records/1/properties").checked()?, 2_u64);
        check_eq!(
            *json.pointer("/records/2/characteristic_value_handle").checked()?,
            3_u64
        );
        check_eq!(*json.pointer("/records/3/failure/kind").checked()?, "Att");
        check_eq!(*json.pointer("/records/3/failure/raw_code").checked()?, 5_u64);
        check_eq!(*json.pointer("/records/3/elapsed_ms").checked()?, 14_u64);
        check_eq!(*json.pointer("/records/3/raw_hex").checked()?, "");
        check_eq!(*json.pointer("/link/att_mtu").checked()?, 247_u64);
        check_eq!(*json.pointer("/inspection/disconnect_reason").checked()?, 19_u64);
        check_eq!(*json.pointer("/inspection/cleanup_complete").checked()?, true);
        check!(text_report(&json).contains("records[3].failure.raw_code: 5"));
        Ok(())
    }
}
