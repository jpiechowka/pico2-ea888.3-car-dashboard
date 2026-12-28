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
//! Wire bounds, exact integer identity, clock normalization and explicit board-consent regressions.
#[cfg(test)]
#[path = "../../dashboard-config/tests/support/mod.rs"]
pub mod support;

#[cfg(test)]
mod tests {
    //! Check exact wire bytes and semantic admission of session, job and capture records.
    use core::fmt::Debug;
    use std::io::{self, Write as _};

    use dashboard_helper_protocol::*;
    use serde::de::DeserializeOwned;

    use super::support::{Checked as _, check, check_eq};

    #[test]
    /// Default demo features and false flags normalize exactly; vehicle mode selects BLE without discarded options.
    ///
    /// # Errors
    ///
    /// Return a rejected default or any changed clock, backend or feature list.
    fn normalized_defaults_and_false_features_are_exact() -> Result<(), String> {
        let mut options = BuildOptions::default();
        let recipe = normalize(&options).checked()?;
        check_eq!(
            recipe.feature_names(),
            ["cpu150-spi62-1v10", "demo", "frame-trace", "simple-outline", "te-trace"]
        );
        check_eq!(recipe.clock.actual_spi_hz, 37_500_000);
        options.mode = Mode::Vehicle;
        options.frame_trace = false;
        options.te_trace = false;
        options.simple_outline = OutlineStyle::Detailed;
        check_eq!(
            normalize(&options).checked()?.feature_names(),
            ["ble-obd", "cpu150-spi62-1v10"]
        );
        Ok(())
    }

    /// Return success when all six build flags preserve canonical JSON and feature membership.
    ///
    /// # Errors
    ///
    /// Report a changed default, boolean spelling, option order, or normalized feature set.
    #[test]
    fn legacy_display_options_are_exact_for_both_backends() -> Result<(), String> {
        let defaults = BuildOptions::default();
        check_eq!(defaults.simple_outline, OutlineStyle::Simple);
        check_eq!(defaults.serial_display, DisplayTransfer::Pipelined);
        check_eq!(defaults.full_frame, RepaintPolicy::PartialAllowed);
        for (mode, spelling, backend) in [(Mode::Demo, "demo", "demo"), (Mode::Vehicle, "vehicle", "ble-obd")] {
            for mask in 0_u8..64 {
                let [simple, serial, full, frame, te, expert] = [1_u8, 2, 4, 8, 16, 32].map(|bit| mask & bit != 0);
                let legacy = format!(
                    r#"{{"mode":"{spelling}","clock":{{"named":"stock"}},"optimization":"speed3","simple_outline":{simple},"serial_display":{serial},"full_frame":{full},"frame_trace":{frame},"te_trace":{te},"expert":{expert}}}"#
                );
                let options = serde_json::from_str::<BuildOptions>(&legacy).checked()?;
                check_eq!(options.mode, mode);
                check_eq!(
                    options.simple_outline,
                    if simple {
                        OutlineStyle::Simple
                    } else {
                        OutlineStyle::Detailed
                    }
                );
                check_eq!(
                    options.serial_display,
                    if serial {
                        DisplayTransfer::Serial
                    } else {
                        DisplayTransfer::Pipelined
                    }
                );
                check_eq!(
                    options.full_frame,
                    if full {
                        RepaintPolicy::FullFrame
                    } else {
                        RepaintPolicy::PartialAllowed
                    }
                );
                check_eq!(serde_json::to_string(&options).checked()?, legacy, "mask {mask}");
                let canonical = normalize(&options).checked()?;
                let mut expected = vec!["cpu150-spi62-1v10", backend];
                for (active, feature) in [
                    (simple, "simple-outline"),
                    (serial, "serial-display"),
                    (full, "full-frame"),
                    (frame, "frame-trace"),
                    (te, "te-trace"),
                ] {
                    if active {
                        expected.push(feature);
                    }
                }
                expected.sort_unstable();
                check_eq!(canonical.feature_names(), expected, "mask {mask}");
                let bytes = encode(&canonical).checked()?;
                check_eq!(decode::<NormalizedBuildOptions>(&bytes).checked()?, canonical);
            }
        }
        Ok(())
    }

    /// Return success when only a JSON boolean can construct a policy of type `Policy`.
    ///
    /// # Errors
    ///
    /// Report any accepted coercion or disagreement between Rust conversion and Serde.
    fn strict_boolean<Policy>() -> Result<(), String>
    where
        Policy: DeserializeOwned + serde::Serialize + From<bool> + Debug + PartialEq,
        bool: From<Policy>,
    {
        for (raw, expected) in [("false", false), ("true", true)] {
            let value = serde_json::from_str::<Policy>(raw).checked()?;
            check_eq!(value, Policy::from(expected));
            check_eq!(serde_json::to_string(&value).checked()?, raw);
            check_eq!(bool::from(value), expected);
        }
        for invalid in [
            "null",
            "0",
            "1",
            r#""false""#,
            r#""true""#,
            r#""Simple""#,
            r#""Observed""#,
            "[]",
            "{}",
        ] {
            check!(
                serde_json::from_str::<Policy>(invalid).is_err(),
                "unexpected policy input {invalid}"
            );
        }
        Ok(())
    }

    /// Return success for the original boolean grammar across display and evidence inputs.
    ///
    /// # Errors
    ///
    /// Report wrong polarity, extra accepted spellings or weakened container validation.
    #[test]
    fn typed_policy_wire_is_strictly_boolean() -> Result<(), String> {
        strict_boolean::<OutlineStyle>()?;
        strict_boolean::<DisplayTransfer>()?;
        strict_boolean::<RepaintPolicy>()?;
        strict_boolean::<UtcAvailability>()?;
        strict_boolean::<FirmwareObservation>()?;
        let options = serde_json::to_string(&BuildOptions::default()).checked()?;
        for entry in [
            r#""simple_outline":true"#,
            r#""serial_display":false"#,
            r#""full_frame":false"#,
        ] {
            check!(options.contains(entry), "missing original key {entry}");
            let duplicate = options.replace(entry, &format!("{entry},{entry}"));
            check!(
                serde_json::from_str::<BuildOptions>(&duplicate).is_err(),
                "duplicate {entry}"
            );
            let absent = options.replace(&format!("{entry},"), "");
            check!(
                serde_json::from_str::<BuildOptions>(&absent).is_err(),
                "missing {entry}"
            );
        }
        let unknown = options.replace(r#""full_frame""#, r#""repaint_policy""#);
        check!(
            serde_json::from_str::<BuildOptions>(&unknown).is_err(),
            "keep original field names"
        );
        Ok(())
    }

    /// Return success for exact live and historical flag spellings and conservative status admission.
    ///
    /// # Errors
    ///
    /// Reject changes to recorded bytes, anomaly polarity or the ban on inferred application startup.
    #[test]
    fn reported_firmware_execution_is_never_admitted() -> Result<(), String> {
        /// Frozen pending device scan emitted by the original boolean protocol.
        const LIVE: &str = r#"{"session_id":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","job_id":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","operation":"device_scan","stages":[{"stage":{"scope":"probe","name":"device_detection"},"state":"pending","reason":null,"started_ms":null,"ended_ms":null,"tools":[]}],"cancel_requested":false,"raw_exit":null,"write_outcome":"not_started","artifact_id":null,"device_id":null,"retry_of":null,"terminal_cause":null,"final_next":null,"events_closed":false,"running_firmware_observed":false,"output_incomplete":false,"output_dropped_chunks":0,"output_dropped_bytes":0,"anomalies":{"utc_unavailable":false,"elapsed_anomaly":false,"counter_overflow":false,"event_sequence_exhausted":false},"active_setup_step":null}"#;
        /// Frozen unpublished observation from the original journal projection.
        const HISTORY: &str = r#"{"job_id":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","original_session":null,"artifact_id":null,"device_id":null,"phase":"unpublished","write_outcome":"unknown","recovery_write_outcome":"not_started","exit":null,"historical_observation":true,"automatic_resume":false,"running_firmware_observed":false,"hardware_qualified":false}"#;
        check_eq!(Anomalies::default().utc_unavailable, UtcAvailability::Available);
        for mask in 0_u8..16 {
            let [utc, elapsed, counter, exhausted] = [1_u8, 2, 4, 8].map(|bit| mask & bit != 0);
            let flags = format!(
                r#"{{"utc_unavailable":{utc},"elapsed_anomaly":{elapsed},"counter_overflow":{counter},"event_sequence_exhausted":{exhausted}}}"#
            );
            let parsed = serde_json::from_str::<Anomalies>(&flags).checked()?;
            check_eq!(
                parsed.utc_unavailable,
                if utc {
                    UtcAvailability::Unavailable
                } else {
                    UtcAvailability::Available
                }
            );
            check_eq!(serde_json::to_string(&parsed).checked()?, flags);
        }
        let job = decode::<JobSummary>(LIVE.as_bytes()).checked()?;
        let history = decode::<FlashAttemptSummary>(HISTORY.as_bytes()).checked()?;
        check_eq!(job.running_firmware_observed, FirmwareObservation::Unobserved);
        check_eq!(history.running_firmware_observed, FirmwareObservation::Unobserved);
        check_eq!(encode(&job).checked()?, LIVE.as_bytes());
        check_eq!(encode(&history).checked()?, HISTORY.as_bytes());
        let observed = FirmwareObservation::Observed;
        check_eq!(
            encode(&JobSummary {
                running_firmware_observed: observed,
                ..job
            }),
            Err(Error::Schema)
        );
        check_eq!(
            encode(&FlashAttemptSummary {
                running_firmware_observed: observed,
                ..history
            }),
            Err(Error::Schema)
        );
        for value in ["true", "1", "null", r#""false""#] {
            let replace = |text: &str| {
                text.replace(
                    r#""running_firmware_observed":false"#,
                    &format!(r#""running_firmware_observed":{value}"#),
                )
            };
            check!(matches!(
                decode::<JobSummary>(replace(LIVE).as_bytes()),
                Err(Error::Schema)
            ));
            check!(matches!(
                decode::<FlashAttemptSummary>(replace(HISTORY).as_bytes()),
                Err(Error::Schema)
            ));
        }
        Ok(())
    }
    #[test]
    /// Rust JSON decoding preserves full u64 values and separately bounds browser UTC; coercible numeric spellings
    /// fail.
    ///
    /// # Errors
    ///
    /// Return codec errors, a rounded revision, an incorrect UTC bound or accepted non-integer input.
    fn integer_and_timestamp_wire_never_rounds() -> Result<(), String> {
        for revision in [
            0,
            8_640_000_000_000_000,
            8_640_000_000_000_001,
            (1_u64 << 53_u32) - 1,
            1_u64 << 53_u32,
            (1_u64 << 53_u32) + 1,
            u64::MAX,
        ] {
            let request = BuildRequest {
                editor_revision: revision,
                config_sha256: Sha256::new("a".repeat(64)).checked()?,
                eav_hex: Text::new("00").checked()?,
                options: BuildOptions::default(),
                retry_of: None,
            };
            let encoded = encode(&request).checked()?;
            check_eq!(decode::<BuildRequest>(&encoded).checked()?.editor_revision, revision);
            check_eq!(browser_utc_ms(revision).is_some(), revision <= 8_640_000_000_000_000);
        }
        for bad in ["-1", "1.0", "1e0", "18446744073709551616", "\"12\""] {
            let json = format!(
                "{{\"editor_revision\":{bad},\"config_sha256\":\"{}\",\"eav_hex\":\"00\",\"options\":{},\"retry_of\":\
                 null}}",
                "a".repeat(64),
                serde_json::to_string(&BuildOptions::default()).checked()?
            );
            check!(decode::<BuildRequest>(json.as_bytes()).is_err());
        }
        Ok(())
    }

    #[test]
    /// ID grammar, unique cleanup IDs, denied unknown/duplicate fields and request-size limits fail closed.
    ///
    /// # Errors
    ///
    /// Return any unexpected acceptance of invalid identifiers, ambiguous requests or oversized JSON.
    fn bounded_requests_and_exact_ids_reject_bad_input() -> Result<(), String> {
        check!(ArtifactId::new("a".repeat(32)).is_err());
        check!(AttemptId::new("a".repeat(64)).is_err());
        check!(Sha256::new("A".repeat(64)).is_err());
        let json = format!(
            "{{\"attempts\":[{}]}}",
            (0_u8..17)
                .map(|index| format!("\"{index:032x}\""))
                .collect::<Vec<_>>()
                .join(",")
        );
        check!(decode::<CleanupRequest>(json.as_bytes()).is_err());
        let dup = format!("{{\"attempts\":[\"{}\",\"{}\"]}}", "a".repeat(32), "a".repeat(32));
        check!(decode::<CleanupRequest>(dup.as_bytes()).is_err());
        check!(decode::<CleanupRequest>(br#"{"attempts":[],"path":"x"}"#).is_err());
        check!(decode::<CleanupRequest>(br#"{"attempts":[],"attempts":[]}"#).is_err());
        check!(decode::<BuildRequest>(&vec![b' '; 0x0001_0001]).is_err());
        Ok(())
    }

    #[test]
    /// Actual escaped JSON envelope size controls event admission; Unicode survives and zero progress totals fail.
    ///
    /// # Errors
    ///
    /// Return altered Unicode, missed envelope bounds or admission of a zero progress total.
    fn serialized_event_limit_includes_envelope_and_escapes() -> Result<(), String> {
        let mut event = Event {
            sequence: u64::MAX - 1,
            utc_ms: Some(u64::MAX),
            elapsed_ms: u64::MAX,
            stage: StageId::Setup(SetupStage::Download),
            kind: EventKind::Diagnostic,
            level: Level::Warning,
            source: Source::Internal,
            text: Text::new("\\\"".repeat(400)).checked()?,
            progress: Some(Progress {
                completed: u64::MAX,
                total: u64::MAX,
                unit: ProgressUnit::Bytes,
            }),
            tool: Some(ToolId::RustToolchain),
            setup_step: None,
        };
        check!(encode(&event).is_err());
        event.text = Text::new("\u{754c}\u{1f600}").checked()?;
        check_eq!(decode::<Event>(&encode(&event).checked()?).checked()?, event);
        event.progress.as_mut().checked()?.total = 0;
        check!(encode(&event).is_err());
        Ok(())
    }

    #[test]
    /// Operation layouts and exact Pico 2 W consent spelling stay closed; mismatched selected IDs cannot flash.
    ///
    /// # Errors
    ///
    /// Return changed stage counts, rejected genuine consent or acceptance of mismatched board or device IDs.
    fn layouts_and_board_confirmation_are_closed() -> Result<(), String> {
        check_eq!(OperationKind::Build.layout().len(), 4);
        check_eq!(OperationKind::Flash.layout().len(), 6);
        check_eq!(OperationKind::Setup.layout().len(), 5);
        check_eq!(OperationKind::PrerequisiteCheck.layout().len(), 1);
        check_eq!(OperationKind::DeviceScan.layout().len(), 1);
        check_eq!(OperationKind::Cleanup.layout().len(), 1);
        let id = DeviceId::new("1".repeat(32)).checked()?;
        let mut request = FlashRequest {
            artifact_id: ArtifactId::new("a".repeat(64)).checked()?,
            device_id: id.clone(),
            editor_revision: u64::MAX,
            project_sha256: Sha256::new("d".repeat(64)).checked()?,
            config_sha256: Sha256::new("b".repeat(64)).checked()?,
            expected_options: BuildOptions::default(),
            retry_of: None,
            board_acknowledgement: BoardAcknowledgement {
                device_id: id,
                session_id: SessionId::new("2".repeat(32)).checked()?,
                information_sha256: Sha256::new("c".repeat(64)).checked()?,
                board: BoardContract::GenuinePico2W,
            },
        };
        check!(encode(&request).is_ok());
        let mut wire = serde_json::to_value(&request).checked()?;
        for unsupported in ["genuine_pico2", "genuine_pico", "genuine_pico2w", "", "unknown"] {
            *wire.pointer_mut("/board_acknowledgement/board").checked()? = unsupported.into();
            check!(decode::<FlashRequest>(&serde_json::to_vec(&wire).checked()?).is_err());
        }
        *wire.pointer_mut("/board_acknowledgement/board").checked()? = "genuine_pico2_w".into();
        check!(decode::<FlashRequest>(&serde_json::to_vec(&wire).checked()?).is_ok());
        request.board_acknowledgement.device_id = DeviceId::new("3".repeat(32)).checked()?;
        check!(encode(&request).is_err());
        Ok(())
    }

    #[test]
    /// Enumerate event metadata shapes and prove the 1024-byte limit includes setup tuples plus JSON escaping.
    ///
    /// # Errors
    ///
    /// Return encoding, event-budget or diagnostic output failures, including off-by-one escape limits.
    fn actual_maximum_event_envelopes_include_setup_step_and_escape_budget() -> Result<(), String> {
        use dashboard_helper_protocol::setup::*;
        let mut shapes = Vec::new();
        for op in [
            OperationKind::Build,
            OperationKind::Flash,
            OperationKind::Setup,
            OperationKind::PrerequisiteCheck,
            OperationKind::DeviceScan,
            OperationKind::Cleanup,
        ] {
            for stage in op.layout() {
                shapes.push((stage, None, None));
                if matches!(stage, StageId::Setup(_)) {
                    for tool in TOOLS {
                        shapes.push((stage, Some(tool), None));
                    }
                }
            }
        }
        for step in setup_steps() {
            shapes.push((StageId::Setup(step.stage), Some(step.tool), Some(step)));
        }
        let mut max = 0;
        let mut largest = None;
        for (stage, tool, setup_step) in shapes {
            for kind in [
                EventKind::Log,
                EventKind::Progress,
                EventKind::Stage,
                EventKind::Diagnostic,
            ] {
                for level in [Level::Info, Level::Warning, Level::Error] {
                    for source in [Source::Stdout, Source::Stderr, Source::Internal] {
                        for unit in [ProgressUnit::Bytes, ProgressUnit::Items, ProgressUnit::Percent] {
                            let event = Event {
                                sequence: u64::MAX - 1,
                                utc_ms: Some(u64::MAX),
                                elapsed_ms: u64::MAX,
                                stage,
                                kind,
                                level,
                                source,
                                text: Text::new("").checked()?,
                                progress: Some(Progress {
                                    completed: if unit == ProgressUnit::Percent { 100 } else { u64::MAX },
                                    total: if unit == ProgressUnit::Percent { 100 } else { u64::MAX },
                                    unit,
                                }),
                                tool,
                                setup_step,
                            };
                            let encoded = encode(&event).checked()?;
                            if encoded.len() > max {
                                max = encoded.len();
                                largest = Some(event);
                            }
                        }
                    }
                }
            }
        }
        let mut event = largest.checked()?;
        let remaining = 1024_usize.checked_sub(max).checked()?;
        event.text = Text::new("x".repeat(remaining)).checked()?;
        check_eq!(encode(&event).checked()?.len(), 1024);
        event.text = Text::new("x".repeat(remaining.checked_add(1).checked()?)).checked()?;
        check!(encode(&event).is_err());
        event.text = Text::new("\0".repeat(remaining.checked_div(6).checked()?)).checked()?;
        check!(encode(&event).is_ok());
        event.text = Text::new("\0".repeat(remaining.checked_div(6).checked()?.checked_add(1).checked()?)).checked()?;
        check!(encode(&event).is_err());
        writeln!(
            io::stdout(),
            "Largest enumerated empty event envelope={max}; plain text budget={remaining}"
        )
        .checked()?;
        Ok(())
    }
    #[test]
    /// Worst-case escaped session reason fits its cap; tampered derived clock neighbors fail normalization checks.
    ///
    /// # Errors
    ///
    /// Return failed bounded session encoding or acceptance of inconsistent clock metadata.
    fn session_cap_and_normalized_tampering_are_enforced() -> Result<(), String> {
        let response = SessionResponse {
            protocol_version: PROTOCOL_VERSION,
            session_id: SessionId::new("f".repeat(32)).checked()?,
            ready: false,
            reason: Some(Text::new("\0".repeat(512)).checked()?),
        };
        let bytes = encode(&response).checked()?;
        check!(bytes.len() < 0x0001_0000);
        check!(decode::<SessionResponse>(&bytes).is_ok());
        let mut recipe = normalize(&BuildOptions::default()).checked()?;
        recipe.clock.spi_neighbors.below_or_equal = None;
        check!(encode(&recipe).is_err());
        Ok(())
    }

    #[test]
    /// Only protocol version 2 can represent the current W-board consent contract; stale/future versions fail.
    ///
    /// # Errors
    ///
    /// Return a version admitted or rejected contrary to the current session contract.
    fn non_wireless_helper_sessions_cannot_supply_current_board_consent() -> Result<(), String> {
        for (version, accepted) in [(0, false), (1, false), (2, true), (3, false), (u16::MAX, false)] {
            let wire = format!(
                r#"{{"protocol_version":{version},"session_id":"{}","ready":false,"reason":null}}"#,
                "a".repeat(32)
            );
            check_eq!(decode::<SessionResponse>(wire.as_bytes()).is_ok(), accepted);
        }
        Ok(())
    }
}
/// Checks that serialization keeps the policy attached to the request's original source.
#[cfg(test)]
mod clock_origins {
    use dashboard_build_profiles::{ClockSelection, ProfileId};
    use dashboard_helper_protocol::{BuildOptions, Error, NormalizedBuildOptions, decode, encode, normalize};

    /// Legacy overclock requires Expert and retains its requested and actual rates.
    ///
    /// # Panics
    ///
    /// Panics if the legacy preset loses its gate or rounding, or if the timing reference needs Expert.
    #[test]
    fn expert_and_legacy_admission_preserve_requested_identity() {
        let mut options = BuildOptions {
            clock: ClockSelection::named(ProfileId::Legacy290Spi72),
            ..BuildOptions::default()
        };
        assert_eq!(normalize(&options), Err(Error::ExpertRequired), "legacy needs Expert");
        options.expert = true;
        let applied = normalize(&options).map(|build| build.clock);
        assert_eq!(
            applied.map(|clock| (clock.requested_cpu_hz, clock.actual_cpu_hz, clock.actual_spi_hz)),
            Ok((290_000_000, 290_400_000, 48_400_000)),
            "named legacy keeps its original PLL"
        );
        options.clock = ClockSelection::named(ProfileId::Timing150Spi15);
        options.expert = false;
        assert_eq!(
            normalize(&options).map(|build| build.clock.actual_spi_hz),
            Ok(15_000_000),
            "the timing reference does not require Expert"
        );
    }

    /// Equal numeric inputs must never grant the stock profile's implicit admission.
    ///
    /// # Panics
    ///
    /// Panics if a custom request loses its gate, changes origin or acquires a named feature.
    #[test]
    fn explicit_stock_numbers_remain_custom_after_round_trip() {
        let stock = ClockSelection::named(ProfileId::Stock);
        let mut options = BuildOptions {
            clock: ClockSelection::custom(stock.requested()),
            ..BuildOptions::default()
        };
        assert_eq!(
            normalize(&options),
            Err(Error::ExpertRequired),
            "all custom inputs need Expert"
        );
        options.expert = true;
        let decoded = normalize(&options)
            .and_then(|build| encode(&build))
            .and_then(|bytes| decode::<NormalizedBuildOptions>(&bytes));
        assert_eq!(
            decoded.as_ref().map(|build| build.requested.clock),
            Ok(options.clock),
            "the helper must preserve explicit selection"
        );
        assert_eq!(
            decoded.as_ref().map(NormalizedBuildOptions::feature_names),
            Ok(vec!["demo", "frame-trace", "simple-outline", "te-trace"]),
            "custom options must not add the stock feature"
        );
    }
}
