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
//! Native job ledger regressions using in-memory state only; no device/process operations.

/// Shared checked fixture diagnostics for fallible setup and comparisons.
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
#[cfg(test)]
pub mod checks;

#[cfg(test)]
mod tests {
    //! Exercise the public helper API with deterministic fixtures.
    use dashboard_helper_protocol::*;
    use studio_helper::jobs::logs::LogInput;
    use studio_helper::jobs::*;

    use super::checks::{Checked as _, check, check_eq};
    #[test]
    /// A full 256-record ingress queue accounts dropped bytes while preserving cancellation
    /// and refusing terminal sealing until retained logs drain.
    ///
    /// # Errors
    /// Return an error for fixture failure or incorrect saturation accounting or premature sealing.
    fn saturated_ingress_drops_only_logs_and_requires_drain_before_seal() -> Result<(), String> {
        let mut ledger = store()?;
        check_eq!(
            ledger
                .start(id(1)?, OperationKind::PrerequisiteCheck, None)
                .checked()?
                .job_id,
            id(1)?
        );
        for _ in 0_u16..256 {
            check!(ledger.enqueue(&id(1)?, log("x")).checked()?);
        }
        check!(!ledger.enqueue(&id(1)?, log("lost")).checked()?);
        ledger.cancel(&id(1)?).checked()?;
        check!(ledger.summaries().first().checked()?.cancel_requested);
        check!(
            ledger
                .finish(&id(1)?, TerminalCause::Cancelled, closure(), None, None)
                .is_err()
        );
        ledger.drain(&id(1)?).checked()?;
        ledger
            .finish(&id(1)?, TerminalCause::Cancelled, closure(), None, None)
            .checked()?;
        let batch = poll(&ledger, 1)?;
        check_eq!(
            (batch.summary.output_dropped_chunks, batch.summary.output_dropped_bytes),
            (1, 4)
        );
        check_eq!(batch.next, 257);
        check_eq!(batch.dropped, 0);
        Ok(())
    }
    #[test]
    /// Epoch zero remains available; pre-epoch/overflow are unavailable and monotonic reversal latches anomaly.
    ///
    /// # Errors
    /// Return an error for fixture failure or a mistaken clock boundary or a missing anomaly.
    fn timestamp_conversion_distinguishes_epoch_unavailable_and_overflow() -> Result<(), String> {
        use core::time::Duration;
        use std::time::UNIX_EPOCH;

        use studio_helper::jobs::time::*;
        check_eq!(utc_millis(UNIX_EPOCH), Some(0));
        check_eq!(utc_millis(UNIX_EPOCH - Duration::from_millis(1)), None);
        check_eq!(checked_millis(u128::from(u64::MAX) + 1), None);
        let mut anomaly = false;
        check_eq!(monotonic_elapsed(100, Some(99), &mut anomaly), 100);
        check!(anomaly);
        Ok(())
    }
    /// Return a hexadecimal job identity for `number`.
    ///
    /// # Errors
    /// Return the rejected protocol field.
    fn id(number: u32) -> Result<JobId, String> { JobId::new(format!("{number:032x}")).checked() }
    /// Return an empty store for the fixture session.
    ///
    /// # Errors
    /// Report invalid session identity.
    fn store() -> Result<JobStore, String> { Ok(JobStore::new(SessionId::new("a".repeat(32)).checked()?)) }
    /// Return synthetic joined/tree-empty output closure with no losses.
    fn closure() -> OutputClosure {
        OutputClosure {
            workers_joined: true,
            tree_empty: true,
            output_incomplete: false,
            discarded_chunks: 0,
            discarded_bytes: 0,
        }
    }
    /// Return the prerequisite probe stage used by the log fixtures.
    fn stage() -> StageId { StageId::Probe(ProbeStage::Prerequisites) }
    /// Return an ordinary stdout record containing `text` at the prerequisite stage.
    fn log(text: &str) -> LogInput {
        LogInput {
            stage: stage(),
            source: Source::Stdout,
            text: text.to_owned(),
            progress: false,
        }
    }
    /// Return the first 128 retained records for job `number` in `ledger`.
    ///
    /// # Errors
    /// Report invalid identifiers and unavailable records.
    fn poll(
        ledger: &JobStore,
        number: u32,
    ) -> Result<EventBatch, String> {
        ledger
            .poll(&id(number)?, PollRequest { after: 0, limit: 128 })
            .checked()
    }

    #[test]
    /// Rolling 1024-record retention preserves exact oldest/next/drop cursors and terminal
    /// summary; sealed jobs reject append and future cursors return no records.
    ///
    /// # Errors
    /// Return an error for fixture failure or incorrect retention, cursor, sealing or terminal evidence.
    fn rolling_records_do_not_lose_terminal_summary_and_poll_cursor() -> Result<(), String> {
        let mut ledger = store()?;
        check_eq!(
            ledger
                .start(id(1)?, OperationKind::PrerequisiteCheck, None)
                .checked()?
                .job_id,
            id(1)?
        );
        for _ in 0_u16..1100 {
            ledger.append(&id(1)?, log("line")).checked()?;
        }
        let batch = poll(&ledger, 1)?;
        check_eq!(
            (batch.oldest, batch.next, batch.dropped, batch.records.len()),
            (77, 1101, 76, 128)
        );
        check_eq!(batch.records.last().checked()?.sequence, 204);
        ledger
            .transition(&id(1)?, stage(), StageState::Running, None)
            .checked()?;
        ledger
            .transition(&id(1)?, stage(), StageState::Succeeded, None)
            .checked()?;
        ledger
            .finish(&id(1)?, TerminalCause::Succeeded, closure(), None, None)
            .checked()?;
        let terminal = poll(&ledger, 1)?;
        check!(terminal.summary.events_closed);
        check_eq!(terminal.summary.final_next, Some(terminal.next));
        check_eq!(ledger.append(&id(1)?, log("late")), Err(Error::Closed));
        check!(
            ledger
                .poll(
                    &id(1)?,
                    PollRequest {
                        after: u64::MAX,
                        limit: 128
                    }
                )
                .checked()?
                .records
                .is_empty()
        );
        Ok(())
    }

    #[test]
    /// Active-job rejection preserves summaries, and completing 17 jobs retains 16 with an expiry tombstone.
    ///
    /// # Errors
    /// Return an error for fixture failure or non-atomic rejection or incorrect oldest-job eviction.
    fn seventeen_jobs_retain_sixteen_and_active_rejection_is_atomic() -> Result<(), String> {
        let mut ledger = store()?;
        for number in 1..=17 {
            check_eq!(
                ledger
                    .start(id(number)?, OperationKind::PrerequisiteCheck, None)
                    .checked()?
                    .job_id,
                id(number)?
            );
            let before = ledger.summaries();
            check!(matches!(
                ledger.start(id(100)?, OperationKind::Setup, None),
                Err(Error::Busy)
            ));
            check_eq!(ledger.summaries(), before);
            ledger
                .transition(&id(number)?, stage(), StageState::Running, None)
                .checked()?;
            ledger
                .transition(&id(number)?, stage(), StageState::Succeeded, None)
                .checked()?;
            ledger
                .finish(&id(number)?, TerminalCause::Succeeded, closure(), None, None)
                .checked()?;
        }
        check_eq!(ledger.summaries().len(), 16);
        check_eq!(ledger.summaries().first().checked()?.job_id, id(2)?);
        check!(matches!(
            ledger.poll(&id(1)?, PollRequest { after: 0, limit: 1 }),
            Err(Error::Expired)
        ));
        Ok(())
    }

    #[test]
    /// Out-of-order/wrong-operation stages and unjoined closure fail atomically; failed stages skip successors.
    ///
    /// # Errors
    /// Return an error for fixture failure or a forbidden transition or incorrect output closure.
    fn illegal_transitions_and_unjoined_seal_preserve_state() -> Result<(), String> {
        let mut ledger = store()?;
        check_eq!(
            ledger.start(id(1)?, OperationKind::Build, None).checked()?.job_id,
            id(1)?
        );
        let before = ledger.summaries();
        check!(
            ledger
                .transition(
                    &id(1)?,
                    StageId::Firmware(FirmwareStage::Validation),
                    StageState::Running,
                    None
                )
                .is_err()
        );
        check_eq!(ledger.summaries(), before);
        check!(ledger.transition(&id(1)?, stage(), StageState::Running, None).is_err());
        check_eq!(ledger.summaries(), before);
        let first = StageId::Firmware(FirmwareStage::Prerequisites);
        ledger.transition(&id(1)?, first, StageState::Running, None).checked()?;
        ledger
            .transition(
                &id(1)?,
                first,
                StageState::Failed,
                Some(Text::new("failure").checked()?),
            )
            .checked()?;
        check!(
            ledger
                .summaries()
                .first()
                .checked()?
                .stages
                .get(1..)
                .checked()?
                .iter()
                .all(|item| item.state == StageState::Skipped)
        );
        let mut pending = closure();
        pending.workers_joined = false;
        let active = ledger.summaries();
        check!(
            ledger
                .finish(&id(1)?, TerminalCause::Failed, pending, None, None)
                .is_err()
        );
        check_eq!(ledger.summaries(), active);
        let mut incomplete = closure();
        incomplete.output_incomplete = true;
        ledger
            .finish(&id(1)?, TerminalCause::Failed, incomplete, None, None)
            .checked()?;
        check!(ledger.summaries().first().checked()?.output_incomplete);
        Ok(())
    }

    #[test]
    /// Transfer cancellation remains pending until the boundary; reboot failure cannot erase prior byte verification.
    ///
    /// # Errors
    /// Return an error for fixture failure or a cancelled in-flight write or lost verification evidence.
    fn transfer_cancel_waits_boundary_and_verified_reboot_failure_remains_verified() -> Result<(), String> {
        for cancel in [true, false] {
            let mut ledger = store()?;
            check_eq!(
                ledger.start(id(1)?, OperationKind::Flash, None).checked()?.job_id,
                id(1)?
            );
            for stage in [
                FirmwareStage::Prerequisites,
                FirmwareStage::Validation,
                FirmwareStage::DeviceSelection,
            ] {
                ledger
                    .transition(&id(1)?, StageId::Firmware(stage), StageState::Running, None)
                    .checked()?;
                ledger
                    .transition(&id(1)?, StageId::Firmware(stage), StageState::Succeeded, None)
                    .checked()?;
            }
            let transfer = StageId::Firmware(FirmwareStage::Transfer);
            ledger
                .transition(&id(1)?, transfer, StageState::Running, None)
                .checked()?;
            if cancel {
                ledger.cancel(&id(1)?).checked()?;
                check_eq!(
                    ledger.summaries().first().checked()?.stages.get(3).checked()?.state,
                    StageState::Running
                );
            }
            ledger
                .transition(&id(1)?, transfer, StageState::Succeeded, None)
                .checked()?;
            if cancel {
                ledger
                    .finish(&id(1)?, TerminalCause::Cancelled, closure(), None, None)
                    .checked()?;
                check_eq!(
                    ledger.summaries().first().checked()?.write_outcome,
                    WriteOutcome::TransferredUnverified
                );
            } else {
                let verify = StageId::Firmware(FirmwareStage::Verification);
                ledger
                    .transition(&id(1)?, verify, StageState::Running, None)
                    .checked()?;
                ledger
                    .transition(&id(1)?, verify, StageState::Succeeded, None)
                    .checked()?;
                let reboot = StageId::Firmware(FirmwareStage::Reboot);
                ledger
                    .transition(&id(1)?, reboot, StageState::Running, None)
                    .checked()?;
                ledger
                    .transition(
                        &id(1)?,
                        reboot,
                        StageState::Failed,
                        Some(Text::new("failed").checked()?),
                    )
                    .checked()?;
                ledger
                    .finish(&id(1)?, TerminalCause::Failed, closure(), None, None)
                    .checked()?;
                check_eq!(
                    ledger.summaries().first().checked()?.write_outcome,
                    WriteOutcome::Verified
                );
            }
        }
        Ok(())
    }

    #[test]
    /// Setup summary stages derive from their ledger; active-step cancellation requires a recorded outcome before seal.
    ///
    /// # Errors
    /// Return an error for fixture failure or inconsistent setup ownership or premature cancellation.
    fn setup_aggregates_are_ledger_owned_and_cancellation_cannot_seal_active_step() -> Result<(), String> {
        use dashboard_helper_protocol::setup::*;
        let step = SetupStepId {
            tool: ToolId::MsvcSdk,
            stage: SetupStage::Validate,
            command: SetupCommand::HostLinkSmoke,
        };
        let plan = SetupPlan::new(
            vec![SetupAssignment {
                step,
                executor: SetupExecutor::OriginalOwner,
            }],
            DelegationShape::Cold,
        )
        .checked()?;
        let mut ledger = store()?;
        check_eq!(ledger.start_setup(id(1)?, plan, None).checked()?.job_id, id(1)?);
        check_eq!(
            ledger.summaries().first().checked()?.stages.first().checked()?.state,
            StageState::Skipped
        );
        check!(
            ledger
                .transition(&id(1)?, StageId::Setup(SetupStage::Check), StageState::Running, None)
                .is_err()
        );
        ledger
            .setup_start_next(&id(1)?, SetupExecutor::OriginalOwner, step)
            .checked()?;
        check_eq!(ledger.summaries().first().checked()?.active_setup_step, Some(step));
        ledger.cancel(&id(1)?).checked()?;
        check!(
            ledger
                .finish(&id(1)?, TerminalCause::Cancelled, closure(), None, None)
                .is_err()
        );
        ledger
            .setup_finish_active(
                &id(1)?,
                SetupStepOutcome {
                    step,
                    state: StageState::Cancelled,
                    failure: Some(SetupFailure::Cancelled),
                    raw_exit: None,
                    elapsed_ms: 1,
                    output_incomplete: false,
                },
            )
            .checked()?;
        ledger
            .finish(&id(1)?, TerminalCause::Cancelled, closure(), None, None)
            .checked()?;
        check!(ledger.summaries().first().checked()?.events_closed);
        Ok(())
    }
    #[test]
    /// A skipped build with forged success and no artifact fails protocol serialization.
    ///
    /// # Errors
    /// Return an error for fixture failure or admission of a forged success summary.
    fn summaries_reject_forged_success_and_terminal_write_facts() -> Result<(), String> {
        let mut ledger = store()?;
        check_eq!(
            ledger.start(id(1)?, OperationKind::Build, None).checked()?.job_id,
            id(1)?
        );
        let mut summary = ledger.summaries().into_iter().next().checked()?;
        summary.terminal_cause = Some(TerminalCause::Succeeded);
        summary.events_closed = true;
        summary.final_next = Some(1);
        let mut stages = summary.stages.clone().into_vec();
        for stage in &mut stages {
            stage.state = StageState::Skipped;
            stage.reason = Some(Text::new("not run").checked()?);
        }
        summary.stages = BoundedVec::new(stages).checked()?;
        check!(
            encode(&summary).is_err(),
            "a skipped build without artifact cannot claim success"
        );
        Ok(())
    }
    #[test]
    /// Long mixed Unicode/escaped text splits losslessly; bounded expiry tombstones eventually become unavailable.
    ///
    /// # Errors
    /// Return an error for fixture failure or split-event data loss or unexpected tombstone lifetime.
    fn event_utf8_split_and_tombstone_expiry_are_exact() -> Result<(), String> {
        let mut ledger = store()?;
        check_eq!(
            ledger
                .start(id(1)?, OperationKind::PrerequisiteCheck, None)
                .checked()?
                .job_id,
            id(1)?
        );
        let input = "\u{754c}\"".repeat(256);
        ledger.append(&id(1)?, log(&input)).checked()?;
        let batch = poll(&ledger, 1)?;
        check!(batch.records.len() > 1);
        check_eq!(
            batch.records.iter().map(|item| item.text.as_str()).collect::<String>(),
            input
        );
        for entry in batch.records.iter() {
            check!(encode(entry).checked()?.len() <= 1024);
        }
        ledger.cancel(&id(1)?).checked()?;
        ledger
            .finish(&id(1)?, TerminalCause::Cancelled, closure(), None, None)
            .checked()?;
        for number in 2..=34 {
            check_eq!(
                ledger
                    .start(id(number)?, OperationKind::PrerequisiteCheck, None)
                    .checked()?
                    .job_id,
                id(number)?
            );
            ledger.cancel(&id(number)?).checked()?;
            ledger
                .finish(&id(number)?, TerminalCause::Cancelled, closure(), None, None)
                .checked()?;
        }
        check!(matches!(
            ledger.poll(&id(1)?, PollRequest { after: 0, limit: 1 }),
            Err(Error::NotFoundOrUnavailable)
        ));
        check!(matches!(
            ledger.poll(&id(18)?, PollRequest { after: 0, limit: 1 }),
            Err(Error::Expired)
        ));
        Ok(())
    }

    #[test]
    /// Large valid summaries, lists and event batches fit their separate envelopes; escaped
    /// maximum reasons exceed summary admission rather than silently truncate.
    ///
    /// # Errors
    /// Return an error for fixture failure or an invalid envelope size or inconsistent list round-trip.
    fn public_summary_list_and_poll_bounds_use_independent_envelopes() -> Result<(), String> {
        let mut ledger = store()?;
        check_eq!(
            ledger.start(id(1)?, OperationKind::Build, None).checked()?.job_id,
            id(1)?
        );
        let mut summary = ledger.summaries().into_iter().next().checked()?;
        summary.operation = OperationKind::Setup;
        let mut expanded = Vec::new();
        for stage in SETUP_STAGES {
            let mut tools = Vec::new();
            for tool in TOOLS {
                tools.push(ToolSummary {
                    tool,
                    state: StageState::Pending,
                    reason: Some(Text::new("x".repeat(512)).checked()?),
                });
            }
            expanded.push(StageSummary {
                stage: StageId::Setup(stage),
                state: StageState::Pending,
                reason: None,
                started_ms: None,
                ended_ms: None,
                tools: BoundedVec::new(tools).checked()?,
            });
        }
        summary.stages = BoundedVec::new(expanded).checked()?;
        let summary_bytes = encode(&summary).checked()?;
        check!(
            summary_bytes.len() < 0x0001_0000,
            "80-cell summary used {} bytes",
            summary_bytes.len()
        );
        check!(summary_bytes.len() > 40_000);
        let mut summaries = Vec::new();
        for number in 1..=16 {
            let mut entry = summary.clone();
            entry.job_id = id(number)?;
            summaries.push(entry);
        }
        let list = JobList {
            session_id: summary.session_id.clone(),
            jobs: BoundedVec::new(summaries).checked()?,
        };
        let encoded = encode(&list).checked()?;
        check!(encoded.len() > 0x0001_0000);
        check!(
            encoded.len() < JobList::MAX_BYTES,
            "16-summary list used {} bytes",
            encoded.len()
        );
        check!(decode::<JobList>(&encoded).is_ok());
        let event = Event {
            sequence: 1,
            utc_ms: Some(u64::MAX),
            elapsed_ms: u64::MAX,
            stage: StageId::Setup(SetupStage::Check),
            kind: EventKind::Diagnostic,
            level: Level::Warning,
            source: Source::Internal,
            text: Text::new("x".repeat(500)).checked()?,
            progress: None,
            tool: None,
            setup_step: None,
        };
        let records = (1..=128)
            .map(|number| {
                let mut record = event.clone();
                record.sequence = number;
                record
            })
            .collect();
        let batch = EventBatch {
            session_id: summary.session_id.clone(),
            job_id: summary.job_id.clone(),
            oldest: 1,
            next: 129,
            dropped: 0,
            records: BoundedVec::new(records).checked()?,
            summary: summary.clone(),
        };
        check!(encode(&batch).checked()?.len() < 0x0004_0000);
        let mut stages = summary.stages.into_vec();
        for stage in &mut stages {
            let mut tools = stage.tools.clone().into_vec();
            for tool in &mut tools {
                tool.reason = Some(Text::new("\0".repeat(512)).checked()?);
            }
            stage.tools = BoundedVec::new(tools).checked()?;
        }
        summary.stages = BoundedVec::new(stages).checked()?;
        check!(encode(&summary).is_err());

        Ok(())
    }

    #[test]
    /// Flash artifact/device binding cannot change; cleanup-fatal retains unknown write outcome
    /// and open events until output closure is proven.
    ///
    /// # Errors
    /// Return an error for fixture failure or mutable flash binding or lost ownership-failure evidence.
    fn immutable_flash_binding_and_unjoined_cleanup_fatal_survive_polling() -> Result<(), String> {
        let mut ledger = store()?;
        check_eq!(
            ledger.start(id(1)?, OperationKind::Flash, None).checked()?.job_id,
            id(1)?
        );
        let artifact = ArtifactId::new("a".repeat(64)).checked()?;
        let device = DeviceId::new("b".repeat(32)).checked()?;
        ledger.bind_flash(&id(1)?, artifact.clone(), device.clone()).checked()?;
        check!(
            ledger
                .bind_flash(&id(1)?, ArtifactId::new("c".repeat(64)).checked()?, device.clone())
                .is_err()
        );
        for stage in OperationKind::Flash.layout() {
            ledger.transition(&id(1)?, stage, StageState::Running, None).checked()?;
            if stage == StageId::Firmware(FirmwareStage::Transfer) {
                break;
            }
            ledger
                .transition(&id(1)?, stage, StageState::Succeeded, None)
                .checked()?;
        }
        ledger.note_cleanup_fatal(&id(1)?, true).checked()?;
        let summary = ledger.summaries().into_iter().next().checked()?;
        check_eq!(summary.terminal_cause, Some(TerminalCause::OwnershipCleanupFatal));
        check_eq!(summary.write_outcome, WriteOutcome::Unknown);
        check!(summary.output_incomplete);
        check!(!summary.events_closed);
        check_eq!(summary.final_next, None);
        check_eq!(summary.artifact_id, Some(artifact.clone()));
        check_eq!(summary.device_id, Some(device.clone()));
        check!(ledger.start(id(2)?, OperationKind::Build, None).is_err());
        ledger
            .finish(&id(1)?, TerminalCause::OwnershipCleanupFatal, closure(), None, None)
            .checked()?;
        let closed = ledger.summaries().into_iter().next().checked()?;
        check_eq!(closed.artifact_id, Some(artifact));
        check_eq!(closed.device_id, Some(device));
        check!(closed.events_closed);
        Ok(())
    }

    #[test]
    /// A setup cleanup-fatal outcome dominates cancellation/failure/success and refuses unjoined sealing.
    ///
    /// # Errors
    /// Return an error for fixture failure or a downgraded cleanup failure or premature event closure.
    fn setup_ledger_cleanup_fatal_cannot_be_downgraded_at_finalization() -> Result<(), String> {
        use dashboard_helper_protocol::setup::*;
        let mut ledger = store()?;
        let steps = setup_steps();
        let plan = SetupPlan::new(
            steps
                .get(..2)
                .checked()?
                .iter()
                .map(|&step| {
                    SetupAssignment {
                        step,
                        executor: SetupExecutor::OriginalOwner,
                    }
                })
                .collect(),
            DelegationShape::Cold,
        )
        .checked()?;
        check_eq!(ledger.start_setup(id(1)?, plan, None).checked()?.job_id, id(1)?);
        ledger
            .setup_start_next(&id(1)?, SetupExecutor::OriginalOwner, *steps.first().checked()?)
            .checked()?;
        ledger.cancel(&id(1)?).checked()?;
        // Cleanup-fatal supersedes the earlier cancellation, through the ledger only.
        ledger
            .setup_finish_active(
                &id(1)?,
                SetupStepOutcome {
                    step: *steps.first().checked()?,
                    state: StageState::Failed,
                    failure: Some(SetupFailure::OwnershipCleanupFatal),
                    raw_exit: None,
                    elapsed_ms: 1,
                    output_incomplete: true,
                },
            )
            .checked()?;
        let before = ledger.summaries();
        for cause in [
            TerminalCause::Failed,
            TerminalCause::Cancelled,
            TerminalCause::Succeeded,
        ] {
            check!(
                ledger.finish(&id(1)?, cause, closure(), None, None).is_err(),
                "must reject downgrade to {cause:?}"
            );
            check_eq!(ledger.summaries(), before);
        }
        check_eq!(
            before.first().checked()?.terminal_cause,
            Some(TerminalCause::OwnershipCleanupFatal)
        );
        check!(!before.first().checked()?.events_closed);
        check_eq!(before.first().checked()?.final_next, None);
        let mut unjoined = closure();
        unjoined.workers_joined = false;
        check!(
            ledger
                .finish(&id(1)?, TerminalCause::OwnershipCleanupFatal, unjoined, None, None)
                .is_err()
        );
        check_eq!(ledger.summaries(), before);
        ledger
            .finish(&id(1)?, TerminalCause::OwnershipCleanupFatal, closure(), None, None)
            .checked()?;
        let final_summary = ledger.summaries().into_iter().next().checked()?;
        check_eq!(final_summary.terminal_cause, Some(TerminalCause::OwnershipCleanupFatal));
        check!(final_summary.events_closed);
        Ok(())
    }
}
