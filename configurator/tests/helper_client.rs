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
//! Frozen build/upload identity and bounded helper event-feed admission regressions.

use dashboard_configurator::build_flash::BuildSelection;
use dashboard_configurator::editor::Editor;
use dashboard_configurator::helper_client::*;
use dashboard_helper_protocol::*;

/// Returns a synthetic upload receipt whose component hashes are computed from
/// `prepared` bytes; invalid frozen project/fixture construction panics.
fn receipt(prepared: &PreparedBuild) -> ProjectUploadResponse {
    let project = dashboard_config_tools::project::Project::decode(prepared.bytes()).unwrap();
    let hash = |bytes: &[u8]| {
        Sha256::new(
            dashboard_config_tools::project::digest(bytes)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>(),
        )
        .unwrap()
    };
    ProjectUploadResponse {
        session_id: connection().session().clone(),
        project_id: ProjectId::new("1".repeat(32)).unwrap(),
        project_sha256: hash(prepared.bytes()),
        config_sha256: hash(project.dashboard_bytes()),
        startup_profile_sha256: hash(&project.profile().encode().unwrap()),
        startup_asset_sha256: hash(project.artwork().map_or(&[], |art| art.converted())),
    }
}

#[test]
/// Build authorization rejects changed option revision/content, any component/session digest mismatch,
/// startup edits and an equal-content replacement editor.
fn build_upload_binds_editor_options_session_and_all_component_hashes() {
    let mut editor = Editor::default();
    let selection = BuildSelection::default();
    let prepared = PreparedBuild::capture(&editor, &selection, 4).unwrap();
    let reply = receipt(&prepared);
    let request = prepared
        .authorize(&reply, &connection(), &editor, &selection, 4)
        .unwrap();
    assert_eq!(request.options, selection.options);
    assert_eq!(request.project_id, reply.project_id);
    assert!(
        prepared
            .authorize(&reply, &connection(), &editor, &selection, 5)
            .is_err()
    );
    let mut changed = selection.clone();
    changed.options.full_frame = (!bool::from(changed.options.full_frame)).into();
    assert!(prepared.authorize(&reply, &connection(), &editor, &changed, 4).is_err());
    for index in 0..5 {
        let mut wrong = reply.clone();
        match index {
            0 => wrong.session_id = SessionId::new("f".repeat(32)).unwrap(),
            1 => wrong.project_sha256 = Sha256::new("f".repeat(64)).unwrap(),
            2 => wrong.config_sha256 = Sha256::new("f".repeat(64)).unwrap(),
            3 => wrong.startup_profile_sha256 = Sha256::new("f".repeat(64)).unwrap(),
            _ => wrong.startup_asset_sha256 = Sha256::new("f".repeat(64)).unwrap(),
        }
        assert!(
            prepared
                .authorize(&wrong, &connection(), &editor, &selection, 4)
                .is_err()
        );
    }
    let mut profile = editor.startup_profile();
    profile.duration_ms += 1;
    assert_eq!(editor.set_startup_profile(profile), Ok(editor.revision()));
    assert!(
        prepared
            .authorize(&reply, &connection(), &editor, &selection, 4)
            .is_err()
    );
    assert!(
        prepared
            .authorize(&reply, &connection(), &Editor::default(), &selection, 4)
            .is_err()
    );
}

#[test]
/// Artifact content matching does not grant device authority; downloaded bytes independently require
/// admitted length/SHA256 and reject altered, truncated or oversize metadata.
fn artifact_identity_and_download_are_independently_checked() {
    let selection = BuildSelection::default();
    let prepared = PreparedBuild::capture(&Editor::default(), &selection, 0).unwrap();
    let receipt = receipt(&prepared);
    let bytes = vec![42; 512];
    let mut artifact = ArtifactSummary {
        artifact_id: ArtifactId::new("1".repeat(64)).unwrap(),
        session_id: connection().session().clone(),
        editor_revision: 0,
        project_sha256: receipt.project_sha256,
        config_sha256: receipt.config_sha256,
        startup_profile_sha256: receipt.startup_profile_sha256,
        startup_asset_sha256: receipt.startup_asset_sha256,
        source_sha256: Sha256::new("a".repeat(64)).unwrap(),
        elf_sha256: Sha256::new("b".repeat(64)).unwrap(),
        converter_sha256: Sha256::new("c".repeat(64)).unwrap(),
        uf2_sha256: Sha256::new(
            dashboard_config_tools::project::digest(&bytes)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>(),
        )
        .unwrap(),
        options: selection.normalized().unwrap(),
        uf2_bytes: 512,
        hardware_qualified: false,
        flash_ready: false,
    };
    assert!(prepared.matches_artifact(&artifact));
    assert!(
        prepared
            .authorize_flash(&artifact, &connection(), &DeviceSelection::default())
            .is_err()
    );
    verify_artifact_download(&artifact, &bytes).unwrap();
    assert!(verify_artifact_download(&artifact, &bytes[..511]).is_err());
    let mut altered = bytes.clone();
    altered[3] ^= 1;
    assert!(verify_artifact_download(&artifact, &altered).is_err());
    artifact.startup_asset_sha256 = Sha256::new("e".repeat(64)).unwrap();
    assert!(!prepared.matches_artifact(&artifact));
    artifact.uf2_bytes = MAX_UF2_BYTES as u32 + 512;
    assert!(verify_artifact_download(&artifact, &bytes).is_err());
}

/// Returns a valid synthetic protocol2 connection with fixed session/capability; fixture errors panic.
fn connection() -> Connection {
    Connection::decode(
        format!(
            r#"{{"protocol_version":2,"session_id":"{}","capability":"{}"}}"#,
            "a".repeat(32),
            "b".repeat(64)
        )
        .as_bytes(),
    )
    .unwrap()
}
/// Returns one running prerequisite job with open events and no terminal/write/device evidence.
fn summary() -> JobSummary {
    JobSummary {
        session_id: connection().session().clone(),
        job_id: JobId::new("c".repeat(32)).unwrap(),
        operation: OperationKind::PrerequisiteCheck,
        stages: BoundedVec::new(vec![StageSummary {
            stage: StageId::Probe(ProbeStage::Prerequisites),
            state: StageState::Running,
            reason: None,
            started_ms: Some(0),
            ended_ms: None,
            tools: BoundedVec::new(vec![]).unwrap(),
        }])
        .unwrap(),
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
    }
}
/// Returns `count` contiguous events starting at nonzero `from`, optionally finalizing
/// the synthetic job when `closed`. Caller must keep count≤128 and arithmetic within u64;
/// invalid fixture bounds panic.
fn batch(
    from: u64,
    count: u64,
    closed: bool,
) -> EventBatch {
    let mut summary = summary();
    let next = from + count;
    if closed {
        summary.stages = BoundedVec::new(vec![StageSummary {
            stage: StageId::Probe(ProbeStage::Prerequisites),
            state: StageState::Succeeded,
            reason: None,
            started_ms: Some(0),
            ended_ms: Some(next),
            tools: BoundedVec::new(vec![]).unwrap(),
        }])
        .unwrap();
        summary.terminal_cause = Some(TerminalCause::Succeeded);
        summary.events_closed = true;
        summary.final_next = Some(next);
    }
    EventBatch {
        session_id: summary.session_id.clone(),
        job_id: summary.job_id.clone(),
        oldest: from,
        next,
        dropped: from - 1,
        records: BoundedVec::new(
            (from..next)
                .map(|n| {
                    Event {
                        sequence: n,
                        utc_ms: None,
                        elapsed_ms: n,
                        stage: StageId::Probe(ProbeStage::Prerequisites),
                        kind: EventKind::Log,
                        level: Level::Info,
                        source: Source::Internal,
                        text: Text::new("check").unwrap(),
                        progress: None,
                        tool: None,
                        setup_step: None,
                    }
                })
                .collect(),
        )
        .unwrap(),
        summary,
    }
}
#[test]
/// Connection admission rejects oversized/unknown schema, unsupported versions and malformed capability bytes.
fn connection_rejects_wrong_version_oversize_unknown_fields_and_non_hex_capability() {
    assert!(Connection::decode(b"{}").is_err());
    assert!(Connection::decode(&vec![b' '; 1025]).is_err());
    for (version, cap, extra) in [
        (1, "b".repeat(64), ""),
        (2, "X".repeat(64), ""),
        (2, "b".repeat(63), ""),
        (2, "b".repeat(64), ",\"extra\":true"),
    ] {
        let input = format!(
            r#"{{"protocol_version":{version},"session_id":"{}","capability":"{cap}"{extra}}}"#,
            "a".repeat(32)
        );
        assert!(Connection::decode(input.as_bytes()).is_err());
    }
    assert_eq!(connection().capability().len(), 64);
}

#[test]
/// Only protocol2 is admitted; older/newer versions cannot bypass the genuine-Pico-2-W consent contract.
fn connection_requires_the_pico2w_consent_protocol() {
    for (version, accepted) in [(0, false), (1, false), (2, true), (3, false), (u16::MAX, false)] {
        let input = format!(
            r#"{{"protocol_version":{version},"session_id":"{}","capability":"{}"}}"#,
            "a".repeat(32),
            "b".repeat(64)
        );
        assert_eq!(Connection::decode(input.as_bytes()).is_ok(), accepted);
    }
}
#[test]
/// A 512-event feed tracks local eviction plus upstream gaps exactly and refuses replay/foreign-session publication.
fn job_feed_retains_bounded_events_tracks_gaps_and_rejects_replays() {
    let mut feed = JobFeed::default();
    feed.start(&connection(), summary()).unwrap();
    for n in 0..5 {
        feed.accept(batch(1 + n * 128, 128, false)).unwrap();
    }
    assert_eq!(feed.events.len(), 512);
    assert_eq!(feed.omitted, 128);
    assert_eq!(feed.after(), 640);
    assert!(feed.accept(batch(513, 128, false)).is_err());
    assert_eq!(feed.after(), 640);
    feed.accept(batch(645, 2, true)).unwrap();
    assert_eq!(feed.omitted, 134);
    assert!(feed.drained());
    assert!(!feed.active());
    let mut wrong = batch(647, 1, true);
    wrong.session_id = SessionId::new("d".repeat(32)).unwrap();
    assert!(feed.accept(wrong).is_err());
    assert_eq!(feed.after(), 646);
}
#[test]
/// Terminal summary alone is insufficient: feed drains only through final_next, and foreign restart cannot replace it.
fn closed_summary_is_not_drained_until_last_batch_arrives() {
    let mut feed = JobFeed::default();
    feed.start(&connection(), summary()).unwrap();
    let mut first = batch(1, 2, true);
    first.next = 5;
    first.summary.final_next = Some(5);
    feed.accept(first).unwrap();
    assert!(!feed.drained());
    feed.accept(batch(3, 2, true)).unwrap();
    assert!(feed.drained());
    let mut foreign = summary();
    foreign.session_id = SessionId::new("e".repeat(32)).unwrap();
    assert!(feed.start(&connection(), foreign).is_err());
    assert!(feed.drained());
}

#[test]
/// Missing sequence prefixes, empty nonempty ranges and reopening a terminal job fail without changing prior feed
/// state.
fn malformed_gaps_and_terminal_regressions_leave_prior_state_intact() {
    let mut feed = JobFeed::default();
    feed.start(&connection(), summary()).unwrap();
    let mut gap = batch(1, 2, false);
    gap.records = BoundedVec::new(vec![gap.records[1].clone()]).unwrap();
    assert!(feed.accept(gap).is_err());
    assert_eq!(feed.after(), 0);
    let mut empty = batch(1, 2, false);
    empty.records = BoundedVec::new(vec![]).unwrap();
    assert!(feed.accept(empty).is_err());
    assert!(feed.events.is_empty());
    feed.accept(batch(1, 2, true)).unwrap();
    assert!(feed.accept(batch(3, 1, false)).is_err());
    assert!(feed.drained());
}

#[test]
/// An explicit unchecked report differs from completed zero counts; only missing/incompatible checks count as
/// attention.
fn prerequisite_summary_distinguishes_unchecked_from_completed_zero_counts() {
    let unchecked = serde_json::json!({"schema_version":1,"ready":false,"checks":[],"reason":"Check not run"});
    assert_eq!(
        prerequisite_summary(&unchecked),
        "Not checked in this helper session. Choose Check prerequisites to inspect installed tool versions."
    );
    let empty = serde_json::json!({"schema_version":1,"checks":[]});
    assert!(prerequisite_summary(&empty).starts_with("0 installed checks passed · 0 need attention."));
    let checked = serde_json::json!({"checks":[{"status":"passed"},{"status":"missing"},{"status":"incompatible"},{"status":"not_checked"}]});
    assert!(prerequisite_summary(&checked).starts_with("1 installed checks passed · 2 need attention."));
}
