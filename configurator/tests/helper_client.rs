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
//! Native launch instructions, frozen build/upload identity and bounded helper events.

/// Shared integration-test failures include the actual observation and call site.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod fixture_checks;

#[cfg(test)]
#[path = "../src/ui/helper"]
mod tests {
    //! Exercise wire-validated receipts, event retention and immutable terminal state.
    /// Use the actual Wasm panel's pure helpers against native protocol fixtures.
    mod progress;
    use dashboard_config_tools::project::Project;
    use dashboard_config_tools::sha256_hex;
    use dashboard_configurator::build_flash::BuildSelection;
    use dashboard_configurator::editor::Editor;
    use dashboard_configurator::helper_client::{
        Connection,
        DeviceSelection,
        JobFeed,
        PreparedBuild,
        prerequisite_summary,
        verify_artifact_download,
    };
    use dashboard_helper_protocol::{
        Anomalies,
        ArtifactId,
        ArtifactSummary,
        BoundedVec,
        Event,
        EventBatch,
        EventKind,
        FirmwareObservation,
        JobId,
        JobList,
        JobSummary,
        Level,
        MAX_UF2_BYTES,
        OperationKind,
        ProbeStage,
        ProjectId,
        ProjectUploadResponse,
        SessionId,
        Sha256,
        Source,
        StageId,
        StageState,
        StageSummary,
        TerminalCause,
        Text,
        Wire as _,
        WriteOutcome,
        decode,
        encode,
    };
    use serde_json::json;

    use super::fixture_checks::{Checked as _, check, check_eq};

    /// Check the native entry point exits cleanly and directs users to both workflows.
    ///
    /// # Errors
    /// Return launch, exit status, output decoding or instruction mismatches.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn native_launch_explains_browser_and_test_workflows() -> Result<(), String> {
        use core::str;
        use std::process::Command;

        let output = Command::new(env!("CARGO_BIN_EXE_dashboard-configurator"))
            .output()
            .checked()?;
        check!(output.status.success(), "{output:?}");
        check!(output.stderr.is_empty(), "{output:?}");
        let hint = str::from_utf8(&output.stdout).checked()?;
        check!(hint.contains("Trunk") && hint.contains("cargo test"), "{hint:?}");
        Ok(())
    }

    /// Return a wire-checked upload receipt from the original frozen `prepared` container.
    ///
    /// Changing the frozen component hashes prevents authorization in
    /// [`build_upload_binds_editor_options_session_and_all_component_hashes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/helper_client.rs).
    ///
    /// # Errors
    /// Return project decoding, profile encoding, identity or wire errors.
    fn receipt(prepared: &PreparedBuild) -> Result<ProjectUploadResponse, String> {
        let project = Project::decode(prepared.bytes()).checked()?;
        let profile = project.profile().encode().checked()?;
        let asset = project.artwork().map_or_else(<&[u8]>::default, |art| art.converted());
        let response = ProjectUploadResponse {
            session_id: connection()?.session().clone(),
            project_id: ProjectId::new("1".repeat(32)).checked()?,
            project_sha256: Sha256::new(sha256_hex(prepared.bytes())).checked()?,
            config_sha256: Sha256::new(sha256_hex(project.dashboard_bytes())).checked()?,
            startup_profile_sha256: Sha256::new(sha256_hex(&profile)).checked()?,
            startup_asset_sha256: Sha256::new(sha256_hex(asset)).checked()?,
        };
        decode(&encode(&response).checked()?).checked()
    }

    /// Build authorization rejects changed option revision/content, any component/session digest mismatch,
    /// startup edits and an equal-content replacement editor.
    ///
    /// # Errors
    /// Return upload, authorization, edit or identity mismatches.
    #[test]
    fn build_upload_binds_editor_options_session_and_all_component_hashes() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        let selection = BuildSelection::default();
        let prepared = PreparedBuild::capture(&editor, &selection, 4).checked()?;
        let reply = receipt(&prepared)?;
        let request = prepared
            .authorize(&reply, &connection()?, &editor, &selection, 4)
            .checked()?;
        check_eq!(request.options, selection.options);
        check_eq!(request.project_id, reply.project_id);
        check_eq!(request.project_sha256, reply.project_sha256);
        check!(
            prepared
                .authorize(&reply, &connection()?, &editor, &selection, 5)
                .is_err()
        );
        let mut changed = selection.clone();
        changed.options.full_frame = (!bool::from(changed.options.full_frame)).into();
        check!(
            prepared
                .authorize(&reply, &connection()?, &editor, &changed, 4)
                .is_err()
        );
        for index in 0_u8..5 {
            let mut wrong = reply.clone();
            match index {
                0 => wrong.session_id = SessionId::new("f".repeat(32)).checked()?,
                1 => wrong.project_sha256 = Sha256::new("f".repeat(64)).checked()?,
                2 => wrong.config_sha256 = Sha256::new("f".repeat(64)).checked()?,
                3 => wrong.startup_profile_sha256 = Sha256::new("f".repeat(64)).checked()?,
                _ => wrong.startup_asset_sha256 = Sha256::new("f".repeat(64)).checked()?,
            }
            check_eq!(
                prepared.authorize(&wrong, &connection()?, &editor, &selection, 4).err(),
                Some("Helper upload identity does not match the accepted project")
            );
        }
        let mut profile = editor.startup_profile();
        profile.duration_ms = profile.duration_ms.checked_add(1).checked()?;
        check_eq!(editor.set_startup_profile(profile), Ok(editor.revision()));
        check!(
            prepared
                .authorize(&reply, &connection()?, &editor, &selection, 4)
                .is_err()
        );
        check!(
            prepared
                .authorize(&reply, &connection()?, &Editor::try_default().checked()?, &selection, 4)
                .is_err()
        );
        Ok(())
    }

    /// Artifact content matching does not grant device authority; downloaded bytes independently require
    /// admitted length/SHA256 and reject altered, truncated or oversize metadata.
    ///
    /// # Errors
    /// Return fixture failures or unexpected download or device authorization.
    #[test]
    fn artifact_identity_and_download_are_independently_checked() -> Result<(), String> {
        let selection = BuildSelection::default();
        let prepared = PreparedBuild::capture(&Editor::try_default().checked()?, &selection, 0).checked()?;
        let response = receipt(&prepared)?;
        let bytes = vec![42_u8; 512];
        let mut artifact = ArtifactSummary {
            artifact_id: ArtifactId::new("1".repeat(64)).checked()?,
            session_id: connection()?.session().clone(),
            editor_revision: 0,
            project_sha256: response.project_sha256,
            config_sha256: response.config_sha256,
            startup_profile_sha256: response.startup_profile_sha256,
            startup_asset_sha256: response.startup_asset_sha256,
            source_sha256: Sha256::new("a".repeat(64)).checked()?,
            elf_sha256: Sha256::new("b".repeat(64)).checked()?,
            converter_sha256: Sha256::new("c".repeat(64)).checked()?,
            uf2_sha256: Sha256::new(sha256_hex(&bytes)).checked()?,
            options: selection.normalized().checked()?,
            uf2_bytes: 512,
            hardware_qualified: false,
            flash_ready: false,
        };
        check!(prepared.matches_artifact(&artifact));
        check!(
            prepared
                .authorize_flash(&artifact, &connection()?, &DeviceSelection::default())
                .is_err()
        );
        verify_artifact_download(&artifact, &bytes).checked()?;
        check_eq!(
            verify_artifact_download(&artifact, bytes.get(..511).checked()?),
            Err("Artifact download length does not match its admitted metadata")
        );
        let mut altered = bytes.clone();
        *altered.get_mut(3).checked()? ^= 1;
        check_eq!(
            verify_artifact_download(&artifact, &altered),
            Err("Artifact download checksum mismatch")
        );
        artifact.startup_asset_sha256 = Sha256::new("e".repeat(64)).checked()?;
        check!(!prepared.matches_artifact(&artifact));
        artifact.uf2_bytes = u32::try_from(MAX_UF2_BYTES).checked()?.checked_add(512).checked()?;
        check_eq!(
            verify_artifact_download(&artifact, &bytes),
            Err("Invalid artifact metadata")
        );
        Ok(())
    }

    /// Return a decoded protocol 2 connection with fixed synthetic session and capability.
    ///
    /// The accepted capability contains 64 hexadecimal digits in
    /// [`connection_rejects_wrong_version_oversize_unknown_fields_and_non_hex_capability`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/helper_client.rs).
    ///
    /// # Errors
    /// Return a connection decoding or schema failure.
    fn connection() -> Result<Connection, String> {
        Connection::decode(
            format!(
                r#"{{"protocol_version":2,"session_id":"{}","capability":"{}"}}"#,
                "a".repeat(32),
                "b".repeat(64)
            )
            .as_bytes(),
        )
        .checked()
    }

    /// Returns one running prerequisite job with open events and no terminal/write/device evidence.
    ///
    /// The open job starts at cursor zero before any history is admitted in
    /// [`malformed_gaps_and_terminal_regressions_leave_prior_state_intact`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/helper_client.rs).
    ///
    /// # Errors
    /// Return a connection, job identifier or stage collection failure.
    fn summary() -> Result<JobSummary, String> {
        Ok(JobSummary {
            session_id: connection()?.session().clone(),
            job_id: JobId::new("c".repeat(32)).checked()?,
            operation: OperationKind::PrerequisiteCheck,
            stages: BoundedVec::new(vec![StageSummary {
                stage: StageId::Probe(ProbeStage::Prerequisites),
                state: StageState::Running,
                reason: None,
                started_ms: Some(0),
                ended_ms: None,
                tools: BoundedVec::default(),
            }])
            .checked()?,
            cancel_requested: false,
            raw_exit: None,
            write_outcome: WriteOutcome::NotStarted,
            artifact_id: None,
            device_id: None,
            retry_of: None,
            terminal_cause: None,
            final_next: None,
            events_closed: false,
            running_firmware_observed: FirmwareObservation::Unobserved,
            output_incomplete: false,
            output_dropped_chunks: 0,
            output_dropped_bytes: 0,
            anomalies: Anomalies::default(),
            active_setup_step: None,
        })
    }

    /// Return `count` contiguous records beginning at `from`. The producer retains
    /// records from `oldest` and the summary is terminal only when `closed`.
    ///
    /// One sealed four-record snapshot supplies two pages in
    /// [`closed_summary_is_not_drained_until_last_batch_arrives`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/helper_client.rs).
    ///
    /// # Errors
    /// Reject zero or inconsistent positions, overflow, counts above 128 and invalid wire data.
    fn batch(
        oldest: u64,
        from: u64,
        count: u8,
        closed: bool,
    ) -> Result<EventBatch, String> {
        let mut summary = summary()?;
        check!(oldest > 0 && oldest <= from && count <= 128);
        let next = from.checked_add(u64::from(count)).checked()?;
        if closed {
            summary.stages = BoundedVec::new(vec![StageSummary {
                stage: StageId::Probe(ProbeStage::Prerequisites),
                state: StageState::Succeeded,
                reason: None,
                started_ms: Some(0),
                // The clock and the sequence cursor have independent units.
                ended_ms: Some(1_000),
                tools: BoundedVec::default(),
            }])
            .checked()?;
            summary.terminal_cause = Some(TerminalCause::Succeeded);
            summary.events_closed = true;
            summary.final_next = Some(next);
        }
        let batch = EventBatch {
            session_id: summary.session_id.clone(),
            job_id: summary.job_id.clone(),
            oldest,
            next,
            dropped: oldest.checked_sub(1).checked()?,
            records: BoundedVec::new(
                (from..next)
                    .map(|sequence| {
                        Ok::<Event, String>(Event {
                            sequence,
                            utc_ms: None,
                            elapsed_ms: sequence,
                            stage: StageId::Probe(ProbeStage::Prerequisites),
                            kind: EventKind::Log,
                            level: Level::Info,
                            source: Source::Internal,
                            text: Text::new("check").checked()?,
                            progress: None,
                            tool: None,
                            setup_step: None,
                        })
                    })
                    .collect::<Result<Vec<_>, _>>()?,
            )
            .checked()?,
            summary,
        };
        decode(&encode(&batch).checked()?).checked()
    }

    /// Connection admission rejects oversized/unknown schema, unsupported versions and malformed capability bytes.
    ///
    /// # Errors
    /// Return unexpected metadata admission or capability length.
    #[test]
    fn connection_rejects_wrong_version_oversize_unknown_fields_and_non_hex_capability() -> Result<(), String> {
        check!(Connection::decode(b"{}").is_err());
        check!(Connection::decode(&vec![b' '; 1025]).is_err());
        for (version, cap, extra) in [
            (1_u16, "b".repeat(64), ""),
            (2, "X".repeat(64), ""),
            (2, "b".repeat(63), ""),
            (2, "b".repeat(64), ",\"extra\":true"),
        ] {
            let input = format!(
                r#"{{"protocol_version":{version},"session_id":"{}","capability":"{cap}"{extra}}}"#,
                "a".repeat(32)
            );
            check!(Connection::decode(input.as_bytes()).is_err());
        }
        check_eq!(connection()?.capability().len(), 64);
        Ok(())
    }

    /// Only protocol 2 is admitted. Older/newer versions cannot bypass the genuine-Pico-2-W consent contract.
    ///
    /// # Errors
    /// Return any unexpected protocol version decision.
    #[test]
    fn connection_requires_the_pico2w_consent_protocol() -> Result<(), String> {
        for (version, accepted) in [(0, false), (1, false), (2, true), (3, false), (u16::MAX, false)] {
            let input = format!(
                r#"{{"protocol_version":{version},"session_id":"{}","capability":"{}"}}"#,
                "a".repeat(32),
                "b".repeat(64)
            );
            check_eq!(Connection::decode(input.as_bytes()).is_ok(), accepted);
        }
        Ok(())
    }

    /// A 512-event feed tracks local eviction plus upstream gaps exactly and refuses replay/foreign-session
    /// publication.
    ///
    /// # Errors
    /// Return an invalid batch, wrong event totals or an unexpected cursor transition.
    #[test]
    fn job_feed_retains_bounded_events_tracks_gaps_and_rejects_replays() -> Result<(), String> {
        let mut feed = JobFeed::default();
        feed.start(&connection()?, summary()?).checked()?;
        for first in [1_u64, 129, 257, 385, 513] {
            feed.accept(batch(1, first, 128, false)?).checked()?;
        }
        check_eq!(feed.events().len(), 512);
        check_eq!(feed.omitted(), 128);
        check_eq!(feed.after(), 640);
        check_eq!(
            feed.accept(batch(1, 513, 128, false)?),
            Err("Out-of-order helper events")
        );
        check_eq!(feed.after(), 640);
        feed.accept(batch(645, 645, 2, true)?).checked()?;
        check_eq!(feed.omitted(), 134);
        check!(feed.drained());
        check!(!feed.active());
        let mut wrong = batch(645, 647, 1, true)?;
        wrong.session_id = SessionId::new("d".repeat(32)).checked()?;
        check_eq!(feed.accept(wrong.clone()), Err("Invalid helper event batch"));
        wrong.summary.session_id = wrong.session_id.clone();
        wrong.validate().checked()?;
        check_eq!(feed.accept(wrong), Err("Helper job identity changed"));
        check_eq!(feed.after(), 646);
        check_eq!(feed.omitted(), 134);
        check!(feed.drained());
        Ok(())
    }

    /// Drain through `final_next` only after receiving every page of the sealed job.
    ///
    /// An altered stage end time cannot advance the cursor. A foreign restart cannot replace the drained job.
    ///
    /// # Errors
    /// Return a changed cursor, summary, retained events or terminal state after rejection.
    #[test]
    fn closed_summary_is_not_drained_until_last_batch_arrives() -> Result<(), String> {
        let mut feed = JobFeed::default();
        feed.start(&connection()?, summary()?).checked()?;
        // One closed producer snapshot, polled with limit 2 and after cursors 0 then 2.
        // The oldest retained record, drop count and final summary are common to both pages.
        let mut last = batch(1, 1, 4, true)?;
        let records = last.records.into_vec();
        let (prefix, suffix) = records.split_at_checked(2).checked()?;
        last.records = BoundedVec::new(suffix.to_vec()).checked()?;
        let mut first = last.clone();
        first.records = BoundedVec::new(prefix.to_vec()).checked()?;
        let sealed = last.summary.clone();
        check_eq!((first.oldest, first.dropped, first.next), (1_u64, 0_u64, 5_u64));
        check_eq!(sealed.final_next, Some(5_u64));
        check_eq!(sealed.stages.first().checked()?.ended_ms, Some(1_000_u64));
        feed.accept(first).checked()?;
        check!(!feed.drained());
        check!(progress::headline(&feed, true).contains("Receiving final logs"));
        check!(!progress::cancellable(&feed));
        check_eq!(feed.after(), 2_u64);
        let retained = feed.events().clone();

        let mut altered = last.clone();
        let mut stages = altered.summary.stages.into_vec();
        stages.first_mut().checked()?.ended_ms = Some(1_001);
        altered.summary.stages = BoundedVec::new(stages).checked()?;
        altered.validate().checked()?;
        check_eq!(feed.accept(altered), Err("Closed helper job changed"));
        check_eq!(feed.after(), 2_u64);
        check_eq!(feed.events(), &retained);
        check_eq!(feed.omitted(), 0_u64);
        check_eq!(feed.summary(), Some(&sealed));
        check!(!feed.drained());

        feed.accept(last).checked()?;
        check!(progress::headline(&feed, true).contains("Succeeded"));
        check!(progress::headline(&feed, true).contains("1/1 passed"));
        check_eq!(feed.summary(), Some(&sealed));
        check_eq!(feed.after(), 4_u64);
        check_eq!(feed.omitted(), 0_u64);
        check!(feed.events().iter().eq(records.iter()));
        check!(feed.drained());
        let mut foreign = summary()?;
        foreign.session_id = SessionId::new("e".repeat(32)).checked()?;
        check_eq!(
            feed.start(&connection()?, foreign),
            Err("Helper session changed; reconnect")
        );
        check_eq!(feed.after(), 4_u64);
        check_eq!(feed.summary(), Some(&sealed));
        check!(feed.drained());
        Ok(())
    }

    /// Missing sequence prefixes, empty nonempty ranges and reopening a terminal job fail without changing prior feed
    /// state.
    ///
    /// # Errors
    /// Return an accepted malformed range or a mutated cursor or terminal state.
    #[test]
    fn malformed_gaps_and_terminal_regressions_leave_prior_state_intact() -> Result<(), String> {
        let mut feed = JobFeed::default();
        feed.start(&connection()?, summary()?).checked()?;
        let mut gap = batch(1, 1, 2, false)?;
        gap.records = BoundedVec::new(vec![gap.records.get(1).checked()?.clone()]).checked()?;
        check_eq!(feed.accept(gap), Err("Missing helper events without a retention gap"));
        check_eq!(feed.after(), 0);
        let mut empty = batch(1, 1, 2, false)?;
        empty.records = BoundedVec::default();
        check_eq!(feed.accept(empty), Err("Empty helper batch before pending events"));
        check!(feed.events().is_empty());
        feed.accept(batch(1, 1, 2, true)?).checked()?;
        check_eq!(feed.accept(batch(1, 3, 1, false)?), Err("Closed helper job changed"));
        check!(feed.drained());
        Ok(())
    }

    /// An unchecked report differs from a completed report with no installed tools.
    ///
    /// # Errors
    /// Return any incorrect unchecked, passed or attention count.
    #[test]
    fn prerequisite_summary_distinguishes_unchecked_from_completed_zero_counts() -> Result<(), String> {
        let unchecked = json!({"schema_version":1_u8,"ready":false,"checks":[],"reason":"Check not run"});
        check_eq!(
            prerequisite_summary(&unchecked),
            "Not checked in this helper session. Choose Check prerequisites to inspect installed tool versions."
        );
        let empty = json!({"schema_version":1_u8,"checks":[]});
        check!(prerequisite_summary(&empty).starts_with("0 installed checks passed \u{b7} 0 need attention."));
        let checked = json!({"checks":[{"status":"passed"},{"status":"missing"},{"status":"incompatible"},{"status":"not_checked"}]});
        check!(prerequisite_summary(&checked).starts_with("1 installed checks passed \u{b7} 2 need attention."));
        Ok(())
    }

    /// Return success for unambiguous recovery only. Multiple live jobs cannot share one cancellation control.
    ///
    /// # Errors
    /// Reject a fixture or a mismatch in chosen identity, session, concurrency or duplication checks.
    #[test]
    fn resume_validates_all_jobs() -> Result<(), String> {
        let open = summary()?;
        let mut closed = batch(1, 1, 1, true)?.summary;
        closed.job_id = JobId::new("e".repeat(32)).checked()?;
        let mut list = JobList {
            session_id: open.session_id.clone(),
            jobs: BoundedVec::default(),
        };
        check_eq!(progress::resume(&list).checked()?, None);
        list.jobs = BoundedVec::new(vec![open.clone(), closed.clone()]).checked()?;
        check_eq!(progress::resume(&list).checked()?, Some(&open));
        list.jobs = BoundedVec::new(vec![closed.clone(), closed.clone()]).checked()?;
        check!(progress::resume(&list).is_err());
        let mut other = open.clone();
        other.job_id = closed.job_id.clone();
        list.jobs = BoundedVec::new(vec![other, open.clone()]).checked()?;
        check!(progress::resume(&list).is_err());
        closed.session_id = SessionId::new("f".repeat(32)).checked()?;
        list.jobs = BoundedVec::new(vec![closed, open]).checked()?;
        check!(progress::resume(&list).is_err());
        Ok(())
    }

    /// Return success when the same job keeps its evidence until new events are validated.
    ///
    /// # Errors
    /// Report lost entries, stale job acceptance or inconsistent cancellation and closure cursors.
    #[test]
    fn reconnect_preserves_log_cursor_and_sealed_evidence() -> Result<(), String> {
        let session = connection()?;
        let mut feed = JobFeed::default();
        let open = summary()?;
        feed.start(&session, open.clone()).checked()?;
        feed.accept(batch(2, 2, 2, false)?).checked()?;
        let retained = feed.events().clone();
        // Reconnecting may fail at the jobs endpoint even after a valid handshake.
        progress::retain_session(&mut feed, session.session());
        check_eq!(feed.events(), &retained);
        check!(progress::export(&feed, false).contains("Last known"));
        feed.start(&session, open.clone()).checked()?;
        check_eq!(feed.after(), 3_u64);
        check_eq!(feed.events(), &retained);
        check_eq!(feed.omitted(), 1_u64);

        let mut cancel = open.clone();
        cancel.cancel_requested = true;
        feed.confirm_cancel(cancel.clone()).checked()?;
        check!(feed.start(&session, open.clone()).is_err());
        check_eq!(feed.summary(), Some(&cancel));
        let mut final_page = batch(2, 4, 1, true)?;
        final_page.summary.cancel_requested = true;
        final_page.summary.terminal_cause = Some(TerminalCause::Cancelled);
        final_page.validate().checked()?;
        let closed = final_page.summary.clone();
        feed.start(&session, closed.clone()).checked()?;
        check!(!feed.drained(), "the job list cannot advance past a missing event");
        check_eq!(feed.events(), &retained);
        feed.accept(final_page).checked()?;
        check!(feed.drained());
        check_eq!(feed.events().len(), 3_usize);
        check!(feed.start(&session, open).is_err());
        check_eq!(feed.summary(), Some(&closed));
        check!(feed.drained());
        progress::retain_session(&mut feed, &SessionId::new("e".repeat(32)).checked()?);
        check!(feed.summary().is_none() && feed.events().is_empty());
        check!(progress::export(&feed, false).is_empty());
        check_eq!(feed.omitted(), 0_u64);
        check_eq!(feed.after(), 0_u64);
        Ok(())
    }

    /// Return success if a sealed receipt cannot turn a previous open cursor into completion.
    ///
    /// # Errors
    /// Report an invalid fixture or a premature change in the selected job.
    #[test]
    fn cancel_cannot_close_a_stream() -> Result<(), String> {
        let mut feed = JobFeed::default();
        let live = summary()?;
        feed.start(&connection()?, live.clone()).checked()?;
        feed.accept(batch(1, 1, 1, false)?).checked()?;
        let mut sealed = batch(1, 1, 2, true)?.summary;
        sealed.cancel_requested = true;
        sealed.terminal_cause = Some(TerminalCause::Cancelled);
        sealed.validate().checked()?;
        check!(feed.confirm_cancel(sealed).is_err());
        check_eq!(feed.summary(), Some(&live));
        check_eq!(feed.after(), 1_u64);
        check!(!feed.drained());
        Ok(())
    }

    /// Return success if cancellation is sticky for one job and clears on a later admission.
    ///
    /// # Errors
    /// Report a mutated cursor, stale acknowledgement or misleading live status.
    #[test]
    fn cancellation_and_last_known_progress() -> Result<(), String> {
        let mut feed = JobFeed::default();
        let session = connection()?;
        let mut receipt = summary()?;
        check!(progress::headline(&feed, true).is_empty());
        check!(progress::export(&feed, true).is_empty());
        feed.start(&session, receipt.clone()).checked()?;
        feed.accept(batch(1, 1, 1, false)?).checked()?;
        check!(progress::cancellable(&feed));
        check!(feed.confirm_cancel(receipt.clone()).is_err());
        receipt.cancel_requested = true;
        let mut foreign = receipt.clone();
        foreign.job_id = JobId::new("2".repeat(32)).checked()?;
        check!(feed.confirm_cancel(foreign).is_err());
        feed.confirm_cancel(receipt).checked()?;
        check!(!progress::cancellable(&feed));
        check!(progress::headline(&feed, false).starts_with("Last known"));
        check!(progress::headline(&feed, true).contains("Cancelling"));
        check!(feed.accept(batch(1, 2, 1, false)?).is_err());
        check_eq!(feed.after(), 1_u64);
        let mut fresh = summary()?;
        fresh.job_id = JobId::new("3".repeat(32)).checked()?;
        feed.start(&session, fresh).checked()?;
        check!(progress::cancellable(&feed));
        check_eq!(feed.after(), 0_u64);
        Ok(())
    }

    /// Return success when the last available page stops polling without inventing closure.
    ///
    /// # Errors
    /// Report early evidence loss, missed ownership faults or accidental cancellation authority.
    #[test]
    fn fatal_worker_keeps_unsealed_evidence() -> Result<(), String> {
        let mut feed = JobFeed::default();
        feed.start(&connection()?, summary()?).checked()?;
        check!(!progress::ownership_fault(&feed, 1));
        let mut page = batch(1, 1, 1, false)?;
        page.next = 3;
        page.summary.terminal_cause = Some(TerminalCause::OwnershipCleanupFatal);
        page.summary.output_incomplete = true;
        feed.accept(page.clone()).checked()?;
        check!(!progress::ownership_fault(&feed, page.next));
        check!(!progress::cancellable(&feed));
        page.records = batch(1, 2, 1, false)?.records;
        let next = page.next;
        feed.accept(page).checked()?;
        check!(progress::ownership_fault(&feed, next));
        check!(feed.active() && !feed.drained());
        check!(progress::headline(&feed, false).contains("Cleanup unconfirmed"));
        check_eq!(feed.events().len(), 2_usize);
        Ok(())
    }

    /// Keep producer loss separate from gaps. Omit suspect durations and protect exported record boundaries.
    ///
    /// # Errors
    /// Return validation or text mismatches for the deadline, clock or escaped event.
    #[test]
    fn bounded_progress_and_log_evidence() -> Result<(), String> {
        let mut feed = JobFeed::default();
        let session = connection()?;
        feed.start(&session, summary()?).checked()?;
        let mut failed = batch(3, 3, 1, true)?;
        let mut events = failed.records.into_vec();
        let event = events.first_mut().checked()?;
        event.text = Text::new("first\nsecond").checked()?;
        event.level = Level::Error;
        failed.records = BoundedVec::new(events).checked()?;
        let job = &mut failed.summary;
        job.terminal_cause = Some(TerminalCause::Deadline);
        let mut steps = job.stages.clone().into_vec();
        let step = steps.first_mut().checked()?;
        step.state = StageState::Failed;
        step.reason = Some(Text::new("deadline").checked()?);
        check_eq!(progress::tone(step.state), "failed");
        check!(progress::timing(step, false).contains("1000 ms"));
        check!(!progress::timing(step, true).contains("ms"));
        job.stages = BoundedVec::new(steps).checked()?;
        job.output_incomplete = true;
        job.output_dropped_bytes = u64::MAX;
        job.output_dropped_chunks = 2;
        job.anomalies.elapsed_anomaly = true;
        job.anomalies.counter_overflow = true;
        feed.accept(failed).checked()?;
        let text = progress::export(&feed, true);
        for expected in [
            "Deadline exceeded",
            "Timing unreliable",
            "0/1 passed",
            "2 events omitted",
            "2 chunks, 18446744073709551615 bytes",
            "Counters saturated",
            "Error  Probe(Prerequisites)  Internal",
            "first\\nsecond",
        ] {
            check!(text.contains(expected), "missing {expected} in {text}");
        }
        check!(!text.contains(session.capability()) && !text.contains(session.session().as_str()));
        Ok(())
    }
}
