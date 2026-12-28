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
//! Offline identity export and USB-selection regressions; no ports or devices are opened.
#[cfg(test)]
#[path = "probe_capture/archive_hex.rs"]
pub mod archive_hex;
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[cfg(test)]
mod tests {
    //! Exercise INFO projections and matching USB inventory without any transport.
    use core::str::from_utf8;
    use std::time::{SystemTime, UNIX_EPOCH};
    use std::{env, fs, process};

    use dashboard_core::ble::canyonero::{CleanupOutcome, Fault, Reason, Stage, TransportDomain, TransportFault};
    use dashboard_core::discovery::capture::{self, BuildIdentity, BuildProfile};
    use dashboard_core::discovery::identity::{ChannelParameters, Update, VENDOR_UUIDS};
    use dashboard_core::discovery::*;
    use dashboard_host_validation::probe_captures::*;

    use super::archive_hex::decode_fixture;
    use super::checks::{Checked as _, check, check_eq};

    /// Returns an inspected synthetic peer whose advertised label differs from its INFO model.
    ///
    /// # Errors
    /// Fails if the peer cannot be inspected or the initial identity update is invalid.
    fn probe() -> Result<Probe, String> {
        let mut scanner = Probe::new();
        scanner.state_mut().identity_mode = true;
        scanner.state_mut().catalog.observe(Advertisement::new(
            Peer {
                address: [1, 2, 3, 4, 5, 6],
                random: false,
            },
            ReportKind::Connectable,
            -50,
            b"\x06\x09Label",
            10,
        ));
        check!(matches!(
            scanner.input(Input::Click, 20).map(|request| request.action),
            Some(Action::Inspect(_))
        ));
        scanner.state_mut().phase = RadioPhase::Paused;
        update(&mut scanner, Update::Start { at_ms: 20 })?;
        Ok(scanner)
    }
    /// Applies identity `observation` to current inspection `scanner`, asserting successful evidence admission.
    ///
    /// # Errors
    /// Returns an error for an unexpected increment in the malformed-record count.
    fn update(
        scanner: &mut Probe,
        observation: Update,
    ) -> Result<(), String> {
        let before = scanner.state().inspection.malformed;
        scanner
            .state_mut()
            .inspection
            .accept(InspectionItem::Identity(observation));
        check_eq!(scanner.state().inspection.malformed, before);
        Ok(())
    }
    /// Returns a validated capture of synthetic `scanner` at 100 ms after boot, never initiating discovery.
    ///
    /// # Errors
    /// Reports rejection of the synthetic archive or insufficient payload capacity.
    fn encode(scanner: &Probe) -> Result<Vec<u8>, String> {
        let mut bytes = vec![0; 8192];
        let length = capture::encode(
            scanner,
            BuildIdentity {
                source_digest: [0x55; 32],
                cpu_hz: 150_000_000,
                spi_hz: 37_500_000,
                profile: BuildProfile::Stock,
                source_identity_available: true,
            },
            100,
            &mut bytes,
        )
        .checked()?;
        bytes.truncate(length);
        Ok(bytes)
    }
    /// Returns the value handle of vendor characteristic number `index`, starting at handle three.
    ///
    /// # Errors
    /// Returns an error if the three-handle stride overflows the ATT address space.
    fn vendor_handle(index: usize) -> Result<u16, String> {
        u16::try_from(index)
            .checked()?
            .checked_mul(3)
            .and_then(|offset| offset.checked_add(3))
            .checked()
    }
    /// Adds unique fresh service/readable declarations and four retained reads to `scanner`.
    ///
    /// # Errors
    /// Returns an error for invalid handles, UUIDs, value indices or rejected read evidence.
    fn vendor_reads(scanner: &mut Probe) -> Result<(), String> {
        scanner.state_mut().inspection.accept(InspectionItem::Service(Service {
            start: 1,
            end: 30,
            uuid: Uuid::from_wire(&0xFFF1_u16.to_le_bytes()).checked()?,
        }));
        for (index, uuid) in VENDOR_UUIDS.into_iter().enumerate() {
            let handle = vendor_handle(index)?;
            scanner
                .state_mut()
                .inspection
                .accept(InspectionItem::Characteristic(Characteristic {
                    service_start: 1,
                    declaration: handle.checked_sub(1).checked()?,
                    handle,
                    properties: 2,
                    uuid: Uuid::from_wire(&uuid.to_le_bytes()).checked()?,
                }));
        }
        scanner.state_mut().inspection.stages = [true; 4];
        for (index, uuid) in VENDOR_UUIDS.into_iter().enumerate() {
            let handle = vendor_handle(index)?;
            update(
                scanner,
                Update::Vendor(InfoValue {
                    service_start: 1,
                    handle,
                    uuid,
                    value: Payload::new(&[u8::try_from(index).checked()?, 0xFF]),
                    result: ReadResult::Ok,
                    failure: None,
                    elapsed_ms: 4,
                }),
            )?;
        }
        Ok(())
    }
    /// Adds offered/established channel values, one submitted request and raw `reply` to `scanner`.
    ///
    /// # Errors
    /// Returns an error for out-of-range SDU lengths, offsets or rejected channel and reply evidence.
    fn reply(
        scanner: &mut Probe,
        reply: &[u8],
    ) -> Result<(), String> {
        update(
            scanner,
            Update::Channel(ChannelParameters {
                offered_mtu: 245,
                offered_mps: 247,
                offered_credits: 1,
                local_mtu: Some(245),
                local_mps: Some(247),
                peer_mtu: Some(512),
                peer_mps: Some(247),
                local_cid: Some(0x40),
                peer_cid: Some(0x41),
                local_credits: Some(0),
                peer_credits: Some(8),
            }),
        )?;
        update(scanner, Update::RequestSubmitted { at_ms: 30 })?;
        update(
            scanner,
            Update::Sdu {
                length: u16::try_from(reply.len()).checked()?,
            },
        )?;
        for (index, chunk) in reply.chunks(64).enumerate() {
            update(
                scanner,
                Update::Chunk {
                    offset: u16::try_from(index.checked_mul(64).checked()?).checked()?,
                    bytes: Payload::new(chunk),
                },
            )?;
        }
        Ok(())
    }
    /// Ends `scanner` with observed clean transport cleanup at 50 ms; earlier faults remain sticky.
    ///
    /// # Errors
    /// Returns an error if the model rejects the terminal cleanup record.
    fn end(scanner: &mut Probe) -> Result<(), String> {
        update(
            scanner,
            Update::End {
                at_ms: 50,
                cleanup: CleanupOutcome::Clean,
            },
        )?;
        Ok(())
    }
    /// Legacy formats retain all prior fields and explicitly lack producer mode and identity evidence.
    ///
    /// # Errors
    /// Returns an error for malformed fixture bytes, archive rejection or a changed schema, digest or legacy
    /// projection.
    #[test]
    fn legacy_exports_do_not_infer_identity_mode() -> Result<(), String> {
        for (index, text) in [
            include_str!("fixtures/ble-capture-v1-failure.hex"),
            include_str!("fixtures/ble-capture-v2-failure.hex"),
            include_str!("fixtures/ble-capture-v3-watchdog.hex"),
            include_str!("fixtures/ble-capture-v4-legacy.hex"),
        ]
        .into_iter()
        .enumerate()
        {
            let bytes = decode_fixture(text)?;
            let value = decode_json(&bytes).checked()?;
            check_eq!(*value.get("schema").checked()?, index.checked_add(1).checked()?);
            check!(value.get("identity_tool_mode").checked()?.is_null());
            check!(value.get("ngm_identity").checked()?.is_null());
            check_eq!(*value.pointer("/connection_handoff/enabled").checked()?, false);
            check_eq!(
                *value.pointer("/binary/sha256").checked()?,
                hex(&sha2_const_stable::Sha256::new().update(&bytes).finalize())
            );
        }
        let mut scanner = probe()?;
        scanner.state_mut().identity_mode = false;
        scanner.state_mut().inspection.identity = None;
        let value = decode_json(&encode(&scanner)?).checked()?;
        check_eq!(*value.get("identity_tool_mode").checked()?, false);
        check!(value.get("ngm_identity").checked()?.is_null());
        Ok(())
    }

    /// Connect failures retain original u16 transport status, unavailable observations and clean later cleanup.
    ///
    /// # Errors
    /// Returns an error for fixture or export failures and inconsistent fault, cleanup or channel metadata.
    #[test]
    fn connection_error_exports_raw_domain_code_without_inventing_channel_or_reply() -> Result<(), String> {
        let mut scanner = probe()?;
        update(
            &mut scanner,
            Update::Stage {
                stage: Stage::Closing,
                at_ms: 25,
                fault: Some(Fault {
                    stage: Stage::Connecting,
                    at_ms: 25,
                    reason: Reason::Transport(TransportFault {
                        domain: TransportDomain::L2cap,
                        code: Some(0x1234),
                        partial_send: false,
                    }),
                }),
            },
        )?;
        end(&mut scanner)?;
        let value = decode_json(&encode(&scanner)?).checked()?;
        let projection = value.get("ngm_identity").checked()?;
        check_eq!(*value.get("identity_tool_mode").checked()?, true);
        check_eq!(
            *projection.pointer("/fault/transport/raw_code_u16").checked()?,
            0x1234_u64
        );
        check_eq!(*projection.pointer("/fault/transport/domain").checked()?, "L2cap");
        check_eq!(*projection.pointer("/fault/stage").checked()?, "Connecting");
        check_eq!(*projection.get("cleanup").checked()?, "Clean");
        check_eq!(*projection.get("successful").checked()?, false);
        check!(projection.get("channel").checked()?.is_null());
        check_eq!(*projection.pointer("/request/submitted").checked()?, false);
        check_eq!(
            *projection.pointer("/request/local_completion_confirmed").checked()?,
            false
        );
        check_eq!(*projection.pointer("/request/outcome").checked()?, "unconfirmed");
        check!(projection.pointer("/reply/derived_fields").checked()?.is_null());
        check!(projection.pointer("/reply/max_observed_sdu_bytes").checked()?.is_null());
        check_eq!(*projection.pointer("/candidate/configured_spsm").checked()?, 129_u64);
        check!(projection.pointer("/candidate/discovered_spsm").checked()?.is_null());
        check!(
            projection
                .get("vendor_reads")
                .checked()?
                .as_array()
                .checked()?
                .iter()
                .all(|reading| reading.get("read").is_some_and(serde_json::Value::is_null))
        );
        check!(text_report(&value).contains("ngm_identity.fault.transport.raw_code_u16: 4660"));
        check!(text_report(&value).contains("ngm_identity.request.outcome: \"unconfirmed\""));
        Ok(())
    }

    /// A database-invalidated first vendor read survives capture admission and JSON export without transport claims.
    ///
    /// # Errors
    /// Returns an error for absent vendor evidence or a mismatch between the injected ATT failure and the export.
    #[test]
    fn database_out_of_sync_retains_failed_vendor_read_in_capture_export() -> Result<(), String> {
        let mut scanner = probe()?;
        vendor_reads(&mut scanner)?;
        let evidence = scanner.state_mut().inspection.identity.as_mut().checked()?;
        let failed = evidence
            .metadata_mut()
            .vendor_values
            .first_mut()
            .checked()?
            .as_mut()
            .checked()?;
        failed.result = ReadResult::Error;
        failed.failure = Some(FailureReason::Att(0x12));
        failed.value = Payload::empty();
        evidence.metadata_mut().vendor_values.get_mut(1..).checked()?.fill(None);
        update(
            &mut scanner,
            Update::Stage {
                stage: Stage::Closing,
                at_ms: 25,
                fault: Some(Fault {
                    stage: Stage::TransportParameters,
                    reason: Reason::Transport(TransportFault {
                        domain: TransportDomain::Att,
                        code: Some(0x12),
                        partial_send: false,
                    }),
                    at_ms: 25,
                }),
            },
        )?;
        end(&mut scanner)?;
        let value = decode_json(&encode(&scanner)?).checked()?;
        let identity = value.get("ngm_identity").checked()?;
        check_eq!(*identity.pointer("/fault/transport/domain").checked()?, "Att");
        check_eq!(*identity.pointer("/fault/transport/raw_code_u16").checked()?, 0x12_u64);
        check_eq!(*identity.pointer("/vendor_reads/0/read/result").checked()?, "Error");
        check_eq!(
            *identity.pointer("/vendor_reads/0/read/failure/raw_code").checked()?,
            0x12_u64
        );
        check_eq!(*identity.pointer("/vendor_reads/0/read/raw_hex").checked()?, "");
        for index in 1_usize..4 {
            check!(
                identity
                    .get("vendor_reads")
                    .checked()?
                    .get(index)
                    .checked()?
                    .get("read")
                    .checked()?
                    .is_null()
            );
        }
        check_eq!(*identity.get("cleanup").checked()?, "Clean");
        check_eq!(*identity.get("successful").checked()?, false);
        check_eq!(*identity.pointer("/request/submitted").checked()?, false);
        check!(identity.get("channel").checked()?.is_null());
        check!(identity.pointer("/reply/derived_fields").checked()?.is_null());
        Ok(())
    }

    /// Raw partial/malformed replies and protected vendor reads stay inspectable without parsed success.
    ///
    /// # Errors
    /// Returns an error for fixture rejection or an incorrect projection of retained, malformed or extra bytes.
    #[test]
    fn partial_and_negative_replies_preserve_raw_failures() -> Result<(), String> {
        for raw in [&b"\x1f\x91\x00\x09v"[..], &b"\x1f\xe1\x00\x02\xaa\xbb"[..]] {
            let mut scanner = probe()?;
            vendor_reads(&mut scanner)?;
            reply(&mut scanner, raw)?;
            let reading = scanner
                .state_mut()
                .inspection
                .identity
                .as_mut()
                .checked()?
                .metadata_mut()
                .vendor_values
                .first_mut()
                .checked()?
                .as_mut()
                .checked()?;
            reading.result = ReadResult::Protected;
            reading.failure = Some(FailureReason::Att(5));
            reading.value = Payload::empty();
            end(&mut scanner)?;
            let value = decode_json(&encode(&scanner)?).checked()?;
            let projection = value.get("ngm_identity").checked()?;
            check_eq!(*projection.get("successful").checked()?, false);
            check_eq!(*projection.pointer("/reply/raw_prefix_hex").checked()?, hex(raw));
            check!(projection.pointer("/reply/derived_fields").checked()?.is_null());
            check_eq!(
                *projection.pointer("/vendor_reads/0/read/failure/raw_code").checked()?,
                5_u64
            );
            check_eq!(
                *projection.pointer("/vendor_reads/0/read/result").checked()?,
                "Protected"
            );
            if *raw.get(1).checked()? == 0xE1 {
                check_eq!(
                    *projection
                        .pointer("/reply/retained_prefix_parse_error/raw_message_type")
                        .checked()?,
                    225_u64
                );
            } else {
                check_eq!(
                    *projection.pointer("/reply/retained_prefix_parse_status").checked()?,
                    "NeedMore"
                );
            }
        }
        let mut scanner = probe()?;
        reply(&mut scanner, b"\x1f\x91\x00\x09v\nm\nh\ns\nf")?;
        update(&mut scanner, Update::Sdu { length: 1 })?;
        end(&mut scanner)?;
        let overflow = decode_json(&encode(&scanner)?).checked()?;
        check_eq!(
            *overflow
                .pointer("/ngm_identity/reply/omitted_observed_bytes")
                .checked()?,
            1_u64
        );
        check!(
            overflow
                .pointer("/ngm_identity/reply/derived_fields")
                .checked()?
                .is_null()
        );
        Ok(())
    }

    /// Success derives five fields while retaining direction, raw bytes, original filename labels and disabled handoff.
    ///
    /// # Errors
    /// Returns an error for invalid input, changed INFO or handoff fields, file mismatch or temporary directory errors.
    #[test]
    fn success_projection_and_publication_keep_content_identity_and_observed_name() -> Result<(), String> {
        let mut scanner = probe()?;
        vendor_reads(&mut scanner)?;
        let raw = b"\x1f\x91\x00\x09v\nm\nh\ns\nf";
        reply(&mut scanner, raw)?;
        end(&mut scanner)?;
        let bytes = encode(&scanner)?;
        let value = decode_json(&bytes).checked()?;
        let projection = value.get("ngm_identity").checked()?;
        check_eq!(*projection.get("successful").checked()?, true);
        check_eq!(*projection.pointer("/request/submitted").checked()?, true);
        check_eq!(
            *projection.pointer("/request/local_completion_confirmed").checked()?,
            true
        );
        check_eq!(
            *projection.pointer("/request/outcome").checked()?,
            "local_completion_confirmed"
        );
        check_eq!(*projection.pointer("/request/submitted_at_boot_ms").checked()?, 30_u64);
        for (field, expected) in [
            ("vendor", "v"),
            ("model", "m"),
            ("hardware", "h"),
            ("serial", "s"),
            ("firmware", "f"),
        ] {
            check_eq!(
                *projection
                    .pointer("/reply/derived_fields")
                    .checked()?
                    .get(field)
                    .checked()?,
                expected
            );
        }
        check_eq!(*projection.pointer("/reply/raw_prefix_hex").checked()?, hex(raw));
        check_eq!(*projection.pointer("/reply/observed_bytes").checked()?, raw.len());
        check_eq!(
            *projection
                .pointer("/channel/observed_local_receive/remaining_credits")
                .checked()?,
            0_u64
        );
        check_eq!(
            *projection
                .pointer("/channel/observed_peer_receive/mtu_bytes")
                .checked()?,
            512_u64
        );
        check_eq!(
            *projection.pointer("/channel/observed_local_receive/cid").checked()?,
            64_u64
        );
        check_eq!(*projection.get("source_commit").checked()?, identity::SOURCE_COMMIT);
        check_eq!(*value.pointer("/connection_handoff/enabled").checked()?, false);
        check!(value.pointer("/connection_handoff/profile").checked()?.is_null());
        check_eq!(
            *value.pointer("/connection_handoff/saved_handles_reusable").checked()?,
            false
        );
        check_eq!(
            *value.pointer("/connection_handoff/observation_scope").checked()?,
            "standard_advertisement_and_gatt_hints_only"
        );
        check_eq!(
            *value
                .pointer("/connection_handoff/independent_identity_evidence_path")
                .checked()?,
            "ngm_identity"
        );
        check!(
            value
                .pointer("/connection_handoff/unobserved")
                .checked()?
                .as_array()
                .checked()?
                .iter()
                .any(|item| item == "l2cap_spsm_and_channel_limits")
        );
        check_eq!(*value.pointer("/identity/device_name/utf8").checked()?, "Label");
        verify_files(&bytes, &value)
    }
    /// Publishes synthetic capture `bytes` and checks all three files against decoded `value`.
    ///
    /// # Errors
    /// Returns path, clock, publication, content mismatch or cleanup failures. Failed checks can leave artifacts.
    fn verify_files(
        bytes: &[u8],
        value: &serde_json::Value,
    ) -> Result<(), String> {
        let output = env::temp_dir().join(format!(
            "ngm-export-{}-{}",
            process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH).checked()?.as_nanos()
        ));
        let published = publish(&output, bytes, None, None).checked()?;
        check!(published.file_stem.starts_with("blecap-label-p-010203040506-"));
        check_eq!(*value.pointer("/identity/capture_id").checked()?, published.capture_id);
        for suffix in ["blecap", "json", "txt"] {
            let file = output.join(format!("{}.{suffix}", published.file_stem));
            let data = fs::read(&file).checked()?;
            if suffix == "blecap" {
                check_eq!(data, bytes);
            } else if suffix == "txt" {
                check!(
                    from_utf8(&data)
                        .checked()?
                        .contains("ngm_identity.reply.derived_fields.model: \"m\"")
                );
            } else {
                let saved: serde_json::Value = serde_json::from_slice(&data).checked()?;
                check_eq!(saved.get("identity").checked()?, value.get("identity").checked()?);
            }
            fs::remove_file(file).checked()?;
        }
        fs::remove_file(output.join("COMPLETE")).checked()?;
        fs::remove_dir(output).checked()?;
        Ok(())
    }

    /// Returns enumerated fake `name` with capture VID/PID and supplied `product`; does not open hardware.
    fn port(
        name: &str,
        product: &str,
    ) -> serialport::SerialPortInfo {
        serialport::SerialPortInfo {
            port_name: name.into(),
            port_type: serialport::SerialPortType::UsbPort(serialport::UsbPortInfo {
                vid: USB_VID,
                pid: USB_PID,
                serial_number: None,
                manufacturer: None,
                product: Some(product.into()),
                location: Some(serialport::Location::new("USBROOT(0)".into(), vec![2])),
                interface: Some(0),
            }),
        }
    }
    /// Exact products and their same-port Windows friendly names auto-select; mixed tools remain ambiguous.
    ///
    /// # Errors
    /// Returns an error for a changed automatic or explicit choice, including ambiguous products and incorrect COM
    /// suffixes.
    #[test]
    fn usb_selection_accepts_exact_tool_products_and_rejects_ambiguity_without_io() -> Result<(), String> {
        for product in [USB_PRODUCT, NGM_USB_PRODUCT] {
            check_eq!(select_port(&[port("COM1", product)], None).checked()?, "COM1");
            check_eq!(
                select_port(&[port("COM3", &format!("{product} (COM3)"))], None).checked()?,
                "COM3"
            );
        }
        let ports = [port("COM1", USB_PRODUCT), port("COM2", NGM_USB_PRODUCT)];
        check!(select_port(&ports, None).is_err());
        check_eq!(select_port(&ports, Some("COM2")).checked()?, "COM2");
        let friendly = [
            port("COM1", &format!("{USB_PRODUCT} (COM1)")),
            port("COM2", &format!("{NGM_USB_PRODUCT} (COM2)")),
        ];
        check!(select_port(&friendly, None).is_err());
        for product in [
            "Pico NGM Identity Captures other",
            "Pico NGM Identity Captures (COM4)",
            "Pico NGM Identity Captures (COM3) other",
            "Pico NGM Identity Captures (COM3",
            "Pico BLE Probe Captures (COM4)",
            "USB Serial Device",
        ] {
            check!(select_port(&[port("COM3", product)], None).is_err());
            check_eq!(select_port(&[port("COM3", product)], Some("COM3")).checked()?, "COM3");
        }
        Ok(())
    }
}
