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
//! Exercise identity through validated capture bytes and the real offline CLI.
#[cfg(test)]
#[path = "probe_capture/archive_hex.rs"]
pub mod archive_hex;
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[cfg(test)]
mod tests {
    //! Verify the same observed names and stable IDs through the host projections and the offline CLI.
    use core::str::from_utf8;
    use core::sync::atomic::{AtomicUsize, Ordering};
    use std::path::{Path, PathBuf};
    use std::process::{Command, Output};
    use std::time::{SystemTime, UNIX_EPOCH};
    use std::{env, fs, process};

    use dashboard_core::discovery::capture::{BuildIdentity, BuildProfile, encode};
    use dashboard_core::discovery::*;
    use dashboard_host_validation::probe_captures::{decode_json, hex, publish, text_report};
    use serde_json::Value;

    use super::archive_hex::decode_fixture;
    use super::checks::{Checked as _, check, check_eq};

    /// Returns one AD field of raw `kind` containing `name`.
    ///
    /// # Errors
    /// Reports a field whose type and data exceed 255 bytes.
    fn ad(
        kind: u8,
        name: &[u8],
    ) -> Result<Vec<u8>, String> {
        let mut bytes = vec![u8::try_from(name.len().checked_add(1).checked()?).checked()?, kind];
        bytes.extend_from_slice(name);
        Ok(bytes)
    }
    /// Returns a selected random-static peer with raw `adv` and optional nonempty `response` packets at 1/2 ms.
    /// Starts inspection via click at 3 ms; packet/name qualification remains production behavior.
    ///
    /// # Errors
    /// Reports failure to start an inspection of the selected peer.
    fn probe(
        adv: &[u8],
        response: &[u8],
    ) -> Result<Probe, String> {
        let mut scanner = Probe::new();
        let peer = Peer {
            address: [0xC0, 0x12, 0x34, 0x56, 0x78, 0x9A],
            random: true,
        };
        scanner
            .state_mut()
            .catalog
            .observe(Advertisement::new(peer, ReportKind::Connectable, -44, adv, 1));
        if !response.is_empty() {
            scanner
                .state_mut()
                .catalog
                .observe(Advertisement::new(peer, ReportKind::ScanResponse, -45, response, 2));
        }
        check!(matches!(
            scanner.input(Input::Click, 3).map(|request| request.action),
            Some(Action::Inspect(_))
        ));
        Ok(scanner)
    }
    /// Returns encoded selected-peer capture bytes from `scanner` at 100 ms with synthetic build metadata.
    ///
    /// # Errors
    /// Reports rejection of the inspection or insufficient capture capacity.
    fn bytes(scanner: &Probe) -> Result<Vec<u8>, String> {
        let mut bytes = vec![0; 8192];
        let length = encode(
            scanner,
            BuildIdentity {
                source_digest: [1; 32],
                source_identity_available: true,
                cpu_hz: 150_000_000,
                spi_hz: 75_000_000,
                profile: BuildProfile::Stock,
            },
            100,
            &mut bytes,
        )
        .checked()?;
        bytes.truncate(length);
        Ok(bytes)
    }
    /// Adds the GAP service and one 1 ms read of `name` with `result` to `scanner`'s inspection.
    ///
    /// # Errors
    /// Returns an error if the GAP service or name UUID bytes cannot be decoded.
    fn gap_name(
        scanner: &mut Probe,
        name: &[u8],
        result: ReadResult,
    ) -> Result<(), String> {
        scanner.state_mut().inspection.accept(InspectionItem::Service(Service {
            start: 1,
            end: 4,
            uuid: Uuid::from_wire(&[0, 0x18]).checked()?,
        }));
        scanner
            .state_mut()
            .inspection
            .accept(InspectionItem::Characteristic(Characteristic {
                service_start: 1,
                declaration: 2,
                handle: 3,
                properties: 2,
                uuid: Uuid::from_wire(&[0, 0x2A]).checked()?,
            }));
        scanner.state_mut().inspection.accept(InspectionItem::Value(InfoValue {
            service_start: 1,
            handle: 3,
            uuid: 0x2A00,
            value: Payload::new(name),
            result,
            failure: None,
            elapsed_ms: 1,
        }));
        Ok(())
    }
    /// Returns the JSON identity from encoded/validated `scanner`.
    ///
    /// # Errors
    /// Reports encoding or decoding failure or a missing identity object.
    fn identity(scanner: &Probe) -> Result<Value, String> {
        Ok(decode_json(&bytes(scanner)?)?.get("identity").checked()?.clone())
    }

    /// Directory/export names share cached provenance while current packets and cleared read inventories stay
    /// unmodified.
    ///
    /// # Errors
    /// Returns an error for inconsistent cached names, lost packet bytes or unexpected retained inventory.
    #[test]
    fn cached_packet_and_gap_names_agree_in_directory_and_export_without_fabricated_packets() -> Result<(), String> {
        use dashboard_core::discovery::capture;
        use dashboard_core::discovery::names::SavedIdentity;
        let mut scanner = probe(&ad(9, b"Light")?, &[])?;
        let peer = scanner.selected_device().checked()?.peer;
        scanner
            .state_mut()
            .catalog
            .observe(Advertisement::new(peer, ReportKind::Connectable, -60, &[2, 1, 6], 4));
        let data = bytes(&scanner)?;
        let capture = capture::decode(&data).checked()?;
        check_eq!(SavedIdentity::from_capture(&capture.view()).name.as_slice(), b"Light");
        let json = decode_json(&data).checked()?;
        check_eq!(*json.pointer("/identity/device_name/cached").checked()?, true);
        check_eq!(
            *json.pointer("/identity/device_name/observed_at_boot_ms").checked()?,
            1_u64
        );
        check_eq!(*json.pointer("/advertisement/raw_hex").checked()?, "020106");

        let mut gap = probe(&[], &[])?;
        let name = [b'A'; 64];
        gap_name(&mut gap, &name, ReadResult::Ok)?;
        gap.event(Event::InspectionEnd {
            revision: gap.state().request.revision,
            at_ms: 10,
            cleanup_complete: true,
            disconnect_reason: Some(0x16),
        });
        check_eq!(
            gap.input(Input::Back, 11).map(|request| request.action),
            Some(Action::Scan(true))
        );
        check_eq!(
            gap.input(Input::Details, 12).map(|request| request.action),
            Some(Action::Scan(false))
        );
        check!(gap.state().inspection.values.is_empty());
        let gap_bytes = bytes(&gap)?;
        let decoded = capture::decode(&gap_bytes).checked()?;
        let saved = SavedIdentity::from_capture(&decoded.view());
        check_eq!(saved.name.as_slice(), &[b'A'; 31]);
        check!(saved.name.truncated);
        let gap_json = decode_json(&gap_bytes).checked()?;
        check_eq!(*gap_json.pointer("/identity/device_name/cached").checked()?, true);
        check_eq!(
            *gap_json.pointer("/identity/device_name/source").checked()?,
            "gap_device_name"
        );
        check_eq!(
            *gap_json.pointer("/identity/device_name/utf8").checked()?,
            "A".repeat(64)
        );
        check_eq!(*gap_json.pointer("/record_counts/reads").checked()?, 0_u64);
        Ok(())
    }

    /// Content hash, observed address/type and portable names derive from the exact validated binary.
    ///
    /// # Errors
    /// Returns an error for changed identity fields, digest prefix, device key or reported capture ID.
    #[test]
    fn name_address_and_full_content_id_are_derived_from_validated_bytes() -> Result<(), String> {
        let bytes = bytes(&probe(&ad(9, b"NEEWER-TL21C")?, &[])?)?;
        let projection = decode_json(&bytes).checked()?;
        let digest = hex(&sha2_const_stable::Sha256::new().update(&bytes).finalize());
        let details = projection.get("identity").checked()?;
        check_eq!(*details.pointer("/version").checked()?, 1_u64);
        check_eq!(*details.pointer("/capture_id").checked()?, format!("sha256:{digest}"));
        check_eq!(*details.pointer("/short_id").checked()?, digest.get(..16).checked()?);
        check_eq!(*projection.pointer("/binary/sha256").checked()?, digest);
        check_eq!(*details.pointer("/device_key").checked()?, "r-c0123456789a");
        check_eq!(
            *details.pointer("/file_stem").checked()?,
            format!("blecap-neewer-tl21c-r-c0123456789a-{}", digest.get(..16).checked()?)
        );
        check_eq!(
            *details.pointer("/device_name/raw_hex").checked()?,
            hex(b"NEEWER-TL21C")
        );
        check_eq!(*details.pointer("/device_name/utf8").checked()?, "NEEWER-TL21C");
        check_eq!(*details.pointer("/device_name/source").checked()?, "advertisement");
        check_eq!(*details.pointer("/device_name/complete").checked()?, true);
        check_eq!(*details.pointer("/device_name/truncated").checked()?, false);
        check!(text_report(&projection).contains(&format!("identity.capture_id: \"sha256:{digest}\"")));
        Ok(())
    }

    /// Complete AD names outrank GAP, which outranks shortened names, retaining deterministic packet/read provenance.
    ///
    /// # Errors
    /// Returns an error for incorrect name precedence, completion or provenance.
    #[test]
    fn complete_ad_names_win_then_gap_then_shortened_names_with_deterministic_provenance() -> Result<(), String> {
        for (adv, response, expected, source, complete) in [
            (
                ad(9, b"Advert")?,
                ad(9, b"Response")?,
                "Response",
                "scan_response",
                true,
            ),
            (ad(9, b"Advert")?, ad(8, b"Short")?, "Advert", "advertisement", true),
            (ad(8, b"Advert")?, ad(8, b"Response")?, "GATT", "gap_device_name", true),
        ] {
            let mut scanner = probe(&adv, &response)?;
            gap_name(&mut scanner, b"GATT", ReadResult::Ok)?;
            let details = identity(&scanner)?;
            check_eq!(*details.pointer("/device_name/utf8").checked()?, expected);
            check_eq!(*details.pointer("/device_name/source").checked()?, source);
            check_eq!(*details.pointer("/device_name/complete").checked()?, complete);
        }
        let mut scanner = probe(&ad(8, b"Advert")?, &ad(8, b"Response")?)?;
        gap_name(&mut scanner, &[], ReadResult::Protected)?;
        let details = identity(&scanner)?;
        check_eq!(*details.pointer("/device_name/utf8").checked()?, "Response");
        check_eq!(*details.pointer("/device_name/source").checked()?, "scan_response");
        check_eq!(*details.pointer("/device_name/complete").checked()?, false);
        check!(details.pointer("/device_name/record_index").checked()?.is_null());
        let mut gap = probe(&[], &[])?;
        gap_name(&mut gap, b"GATT", ReadResult::Ok)?;
        check_eq!(*identity(&gap)?.pointer("/device_name/record_index").checked()?, 2_u64);
        Ok(())
    }

    /// Malformed/empty/duplicate/truncated name fields retain raw evidence and use only the valid qualified prefix.
    ///
    /// # Errors
    /// Returns an error for invented names, lost packet bytes or incorrect truncation metadata.
    #[test]
    fn malformed_empty_duplicate_and_truncated_packets_preserve_evidence_without_guessing() -> Result<(), String> {
        let cases = [
            (vec![8, 9, b'A'], None),
            (vec![0, 3, 9, b'N', b'O'], None),
            ([ad(9, b"")?, ad(9, b"Yes")?].concat(), Some("Yes")),
            ([ad(9, b"One")?, ad(9, b"Two")?].concat(), Some("One")),
            ([ad(9, b"Good")?, vec![30, 9, b'X']].concat(), Some("Good")),
        ];
        for (packet, expected) in cases {
            let scanner = probe(&packet, &[])?;
            let projection = decode_json(&bytes(&scanner)?).checked()?;
            let name = projection.pointer("/identity/device_name").checked()?;
            if let Some(label) = expected {
                check_eq!(name.get("utf8").checked()?.as_str(), Some(label));
            } else {
                check_eq!(name, &Value::Null, "malformed packet must have no selected name");
            }
            check_eq!(*projection.pointer("/advertisement/raw_hex").checked()?, hex(&packet));
        }
        let packet = [ad(9, b"Saved")?, vec![0; 40]].concat();
        let details = identity(&probe(&packet, &[])?)?;
        check_eq!(*details.pointer("/device_name/utf8").checked()?, "Saved");
        check_eq!(*details.pointer("/device_name/complete").checked()?, true);
        check_eq!(*details.pointer("/device_name/truncated").checked()?, true);
        let data = bytes(&probe(&packet, &[])?)?;
        let capture = capture::decode(&data).checked()?;
        check!(names::SavedIdentity::from_capture(&capture.view()).name.truncated);
        Ok(())
    }

    /// Path syntax, controls, Unicode and invalid UTF-8 cannot escape portable ASCII artifact basenames.
    ///
    /// # Errors
    /// Returns an error for unsafe path components or a mismatch between original bytes and the exported label.
    #[test]
    fn unsafe_non_ascii_and_invalid_utf8_names_never_become_path_syntax() -> Result<(), String> {
        for (name, slug) in [
            (&b"../../CON:<A>\\|?*\r\n. "[..], "con-a"),
            (&b"NUL"[..], "nul"),
            (&b"COM1"[..], "com1"),
            (&b"A\0B\x1B[31m"[..], "a-b-31m"),
            ("\u{6771}\u{4eac}".as_bytes(), "unnamed"),
            ("T\u{e9}st \u{1f4a1} Light".as_bytes(), "t-st-light"),
            (&b"....___--- "[..], "unnamed"),
            (&b"A\xFFB"[..], "unnamed"),
        ] {
            let details = identity(&probe(&ad(9, name)?, &[])?)?;
            let stem = details.pointer("/file_stem").checked()?.as_str().checked()?;
            check!(stem.starts_with(&format!("blecap-{slug}-r-c0123456789a-")), "{stem}");
            check!(
                stem.bytes()
                    .all(|character| character.is_ascii_lowercase() || character.is_ascii_digit() || character == b'-')
            );
            check_eq!(Path::new(stem).components().count(), 1);
            check_eq!(*details.pointer("/device_name/raw_hex").checked()?, hex(name));
            check_eq!(
                details.pointer("/device_name/utf8").checked()?.as_str(),
                from_utf8(name).ok()
            );
        }
        Ok(())
    }

    /// Unusable names fall back to unnamed; usable long names retain full evidence while limiting the slug.
    ///
    /// # Errors
    /// Returns an error for invented or unbounded labels or loss of the complete source name.
    #[test]
    fn missing_names_and_unusable_gap_reads_fall_back_and_long_names_are_bounded() -> Result<(), String> {
        check!(
            identity(&probe(&[], &[])?)?
                .pointer("/device_name")
                .checked()?
                .is_null()
        );
        for (name, result) in [
            (vec![], ReadResult::Ok),
            (vec![], ReadResult::Protected),
            (vec![b'X'; 200], ReadResult::Ok),
        ] {
            let mut scanner = probe(&[], &[])?;
            gap_name(&mut scanner, &name, result)?;
            check!(
                identity(&scanner)?
                    .pointer("/file_stem")
                    .checked()?
                    .as_str()
                    .checked()?
                    .starts_with("blecap-unnamed-")
            );
        }
        let mut scanner = probe(&[], &[])?;
        gap_name(&mut scanner, &[b'A'; 40], ReadResult::Ok)?;
        let details = identity(&scanner)?;
        check!(
            details
                .pointer("/file_stem")
                .checked()?
                .as_str()
                .checked()?
                .starts_with(&format!("blecap-{}-r-", "a".repeat(32)))
        );
        check_eq!(
            details
                .pointer("/device_name/utf8")
                .checked()?
                .as_str()
                .checked()?
                .len(),
            40
        );
        Ok(())
    }

    /// Every byte value and slug truncation boundary preserve raw names while producing portable single-component
    /// labels.
    ///
    /// # Errors
    /// Returns an error for a changed raw byte, invalid UTF-8 projection or illegal slug boundary.
    #[test]
    fn every_name_byte_and_slug_boundary_remain_portable_and_lossless() -> Result<(), String> {
        for byte in 0..=255_u8 {
            let name = [b'A', byte, b'Z'];
            let details = identity(&probe(&ad(9, &name)?, &[])?)?;
            let stem = details.pointer("/file_stem").checked()?.as_str().checked()?;
            check!(
                stem.bytes()
                    .all(|character| character.is_ascii_lowercase() || character.is_ascii_digit() || character == b'-')
            );
            check_eq!(*details.pointer("/device_name/raw_hex").checked()?, hex(&name));
            check_eq!(
                details.pointer("/device_name/utf8").checked()?.as_str(),
                from_utf8(&name).ok()
            );
        }
        let mut scanner = probe(&[], &[])?;
        let name = [vec![b'A'; 31], b" /trailing".to_vec()].concat();
        gap_name(&mut scanner, &name, ReadResult::Ok)?;
        let stem = identity(&scanner)?
            .get("file_stem")
            .checked()?
            .as_str()
            .checked()?
            .to_owned();
        check!(stem.starts_with(&format!("blecap-{}-r-", "a".repeat(31))));
        check!(!stem.contains("--"));
        Ok(())
    }

    /// Equal sanitized name slugs remain distinct when their captured bytes produce different content hashes.
    ///
    /// # Errors
    /// Returns an error for an incorrect slug or a collision between distinct input bytes.
    #[test]
    fn equal_sanitized_names_do_not_alias_distinct_captures() -> Result<(), String> {
        let first = identity(&probe(&ad(9, b"A/B")?, &[])?)?;
        let second = identity(&probe(&ad(9, b"A:B")?, &[])?)?;
        check!(
            first
                .pointer("/file_stem")
                .checked()?
                .as_str()
                .checked()?
                .starts_with("blecap-a-b-")
        );
        check!(
            second
                .pointer("/file_stem")
                .checked()?
                .as_str()
                .checked()?
                .starts_with("blecap-a-b-")
        );
        check!(first.pointer("/file_stem").checked()? != second.pointer("/file_stem").checked()?);
        check!(first.pointer("/capture_id").checked()? != second.pointer("/capture_id").checked()?);
        Ok(())
    }

    /// Changed evidence changes content identity; public/random address type remains part of observed device keys.
    ///
    /// # Errors
    /// Returns an error for unchanged content hashes or address keys that omit the observed type.
    #[test]
    fn changed_bytes_and_observed_peer_type_change_identity_without_claiming_permanent_device_id() -> Result<(), String>
    {
        let mut scanner = probe(&ad(9, b"Device")?, &[])?;
        let first = identity(&scanner)?;
        scanner.state_mut().inspection.link = Some(LinkInfo {
            connected_at_ms: 4,
            connect_elapsed_ms: 1,
            interval_us: 30_000,
            latency: 0,
            supervision_timeout_us: 5_000_000,
            att_mtu: None,
        });
        let second = identity(&scanner)?;
        check_eq!(
            first.pointer("/device_key").checked()?,
            second.pointer("/device_key").checked()?
        );
        check!(first.pointer("/capture_id").checked()? != second.pointer("/capture_id").checked()?);
        let mut public = Probe::new();
        public.state_mut().catalog.observe(Advertisement::new(
            Peer {
                address: [0xC0, 0x12, 0x34, 0x56, 0x78, 0x9A],
                random: false,
            },
            ReportKind::Connectable,
            -44,
            &ad(9, b"Device")?,
            1,
        ));
        check_eq!(*identity(&public)?.pointer("/device_key").checked()?, "p-c0123456789a");
        check!(first.pointer("/capture_id").checked()? != identity(&public)?.pointer("/capture_id").checked()?);
        Ok(())
    }

    /// Frozen v1/v2 binaries gain derived identity without rewriting their historical capture schema.
    ///
    /// # Errors
    /// Returns an error for a malformed frozen fixture or changed schema or hash projection.
    #[test]
    fn frozen_legacy_v1_and_v2_captures_gain_identity_without_schema_rewrites() -> Result<(), String> {
        for (schema, fixture) in [
            (1_u64, include_str!("fixtures/ble-capture-v1-failure.hex")),
            (2, include_str!("fixtures/ble-capture-v2-failure.hex")),
        ] {
            let bytes = decode_fixture(fixture.trim())?;
            let projection = decode_json(&bytes).checked()?;
            check_eq!(*projection.pointer("/schema").checked()?, schema);
            check_eq!(*projection.pointer("/export_schema").checked()?, 1_u64);
            check_eq!(*projection.pointer("/identity/version").checked()?, 1_u64);
            check_eq!(
                *projection.pointer("/identity/capture_id").checked()?,
                format!(
                    "sha256:{}",
                    projection.pointer("/binary/sha256").checked()?.as_str().checked()?
                )
            );
        }
        Ok(())
    }

    /// One newly created test directory with at most one level of artifact subdirectories.
    struct Temp(
        /// Unique path owned exclusively by this test guard.
        PathBuf,
    );
    impl Temp {
        /// Returns an exclusively created directory distinguished by process, time and sequence.
        ///
        /// # Errors
        /// Reports clock failure, a directory collision or filesystem errors.
        fn new() -> Result<Self, String> {
            /// Per-process suffix avoiding collisions for equal timestamp observations.
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let path = env::temp_dir().join(format!(
                "ble-identity-{}-{}-{}",
                process::id(),
                SystemTime::now().duration_since(UNIX_EPOCH).checked()?.as_nanos(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::DirBuilder::new().create(&path).checked()?;
            Ok(Self(path))
        }
    }
    /// Removes the temporary `root` and its single level of artifact directories.
    ///
    /// # Errors
    /// Returns path validation, unexpected file type or cleanup errors. Unremoved entries stay for inspection.
    fn cleanup(root: &Path) -> Result<(), String> {
        check_eq!(root.parent(), Some(env::temp_dir().as_path()));
        check!(
            root.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("ble-identity-"))
        );
        check!(fs::symlink_metadata(root).checked()?.is_dir());
        for entry in fs::read_dir(root).checked()? {
            let child = entry.checked()?;
            if child.file_type().checked()?.is_dir() {
                for file in fs::read_dir(child.path()).checked()? {
                    fs::remove_file(file.checked()?.path()).checked()?;
                }
                fs::remove_dir(child.path()).checked()?;
            } else {
                fs::remove_file(child.path()).checked()?;
            }
        }
        fs::remove_dir(root).checked()
    }
    impl Drop for Temp {
        /// Removes only the files and one-level artifact directories owned by this test.
        ///
        /// # Panics
        /// Reports unexpected paths or incomplete cleanup even after a failed comparison.
        fn drop(&mut self) {
            assert_eq!(cleanup(&self.0), Ok(()), "identity fixture cleanup");
        }
    }

    /// USB slot envelopes and offline publication share content-derived artifact names and reject output reuse.
    ///
    /// # Errors
    /// Returns an error for publication, file content, artifact inventory or overwrite errors.
    #[test]
    fn publication_uses_same_named_artifacts_across_slot_envelopes_and_offline_decode() -> Result<(), String> {
        let temp = Temp::new()?;
        let data = bytes(&probe(&ad(9, b"NEEWER-TL21C")?, &[])?)?;
        let details = decode_json(&data).checked()?.get("identity").checked()?.clone();
        let stem = details.pointer("/file_stem").checked()?.as_str().checked()?;
        for (dir, slot, generation) in [
            ("usb", Some(1), Some(1)),
            ("later", Some(3), Some(12)),
            ("offline", None, None),
        ] {
            let output = temp.0.join(dir);
            check_eq!(publish(&output, &data, slot, generation).checked()?.file_stem, stem);
            let binary = format!("{stem}.blecap");
            let json_name = format!("{stem}.json");
            let txt = format!("{stem}.txt");
            check_eq!(fs::read(output.join(&binary)).checked()?, data);
            let projection: Value = serde_json::from_slice(&fs::read(output.join(&json_name)).checked()?).checked()?;
            check_eq!(*projection.pointer("/identity").checked()?, details);
            check_eq!(*projection.pointer("/export/artifacts/binary").checked()?, binary);
            check_eq!(*projection.pointer("/export/artifacts/json").checked()?, json_name);
            check_eq!(*projection.pointer("/export/artifacts/text").checked()?, txt);
            check!(fs::read_to_string(output.join(&txt)).checked()?.contains(stem));
            let mut names: Vec<_> = fs::read_dir(&output)
                .checked()?
                .map(|entry| entry.checked()?.file_name().into_string().checked())
                .collect::<Result<_, String>>()?;
            names.sort();
            let mut expected = vec![binary, json_name, txt, "COMPLETE".into()];
            expected.sort();
            check_eq!(names, expected);
            check!(publish(&output, &data, None, None).is_err());
        }
        Ok(())
    }

    /// Runs the real binary's offline decode command with path `args` and returns captured status/stdout/stderr.
    /// Nonzero status remains observable and no USB command is issued.
    ///
    /// # Errors
    /// Reports child launch or output capture failure.
    fn cli(args: &[&Path]) -> Result<Output, String> {
        Command::new(env!("CARGO_BIN_EXE_ble_probe_captures"))
            .arg("decode")
            .args(args)
            .output()
            .checked()
    }

    /// Offline CLI accepts a legacy input filename and reports actual content-derived outputs without modifying
    /// input.
    ///
    /// # Errors
    /// Returns an error for a failed decode, missing output names, input mutation or reuse of the output directory.
    #[test]
    fn real_offline_cli_decodes_legacy_filename_and_reports_the_actual_named_outputs() -> Result<(), String> {
        let temp = Temp::new()?;
        let input = temp.0.join("capture.blecap");
        let output = temp.0.join("output");
        let data = bytes(&probe(&ad(9, b"Light")?, &[])?)?;
        fs::write(&input, &data).checked()?;
        let result = cli(&[&input, &output])?;
        check!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
        let projection = decode_json(&data).checked()?;
        let stdout = String::from_utf8(result.stdout).checked()?;
        for ext in ["blecap", "json", "txt"] {
            check!(stdout.contains(
                &format!("{}.{}", projection.pointer("/identity/file_stem").checked()?.as_str().checked()?, ext)
            ));
        }
        check!(
            stdout.contains(
                projection
                    .pointer("/identity/capture_id")
                    .checked()?
                    .as_str()
                    .checked()?
            )
        );
        check!(!cli(&[&input, &output])?.status.success());
        check_eq!(fs::read(&input).checked()?, data);
        Ok(())
    }

    /// Missing/corrupt/oversized input and unusable destinations fail without replacing existing output contents.
    ///
    /// # Errors
    /// Returns an error for fixture or command failures, invalid input acceptance or changed existing output.
    #[test]
    fn real_offline_cli_rejects_missing_corrupt_oversized_inputs_and_unwritable_destinations() -> Result<(), String> {
        let temp = Temp::new()?;
        let input = temp.0.join("bad.blecap");
        let output = temp.0.join("output");
        check!(!cli(&[&input, &output])?.status.success());
        for bad in [b"invalid".to_vec(), vec![0; capture_store::PAYLOAD_MAX + 1]] {
            fs::write(&input, bad).checked()?;
            check!(!cli(&[&input, &output])?.status.success());
            check!(!output.exists());
        }
        fs::write(&input, bytes(&probe(&[], &[])?)?).checked()?;
        check!(!cli(&[&input, &temp.0.join("missing").join("child")])?.status.success());
        fs::write(&output, b"existing-file").checked()?;
        check!(!cli(&[&input, &output])?.status.success());
        check_eq!(fs::read(&output).checked()?, b"existing-file");
        Ok(())
    }
}
