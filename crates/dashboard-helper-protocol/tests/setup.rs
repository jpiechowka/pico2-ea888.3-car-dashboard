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
//! Pure setup transcript/ledger tests; fixtures do not create processes, pipes or install tools.
#[cfg(test)]
#[path = "../../dashboard-config/tests/support/mod.rs"]
pub mod support;

#[cfg(test)]
mod tests {
    //! Check setup assignment, framing, receipt barriers and termination evidence.
    use std::io::{self, Write as _};

    use dashboard_helper_protocol::setup::*;
    use dashboard_helper_protocol::*;

    use super::support::{Checked as _, check, check_eq};
    /// Return the tuple from `tool`, `stage` and `command`; admission remains the tested implementation's job.
    const fn step(
        tool: ToolId,
        stage: SetupStage,
        command: SetupCommand,
    ) -> SetupStepId {
        SetupStepId { tool, stage, command }
    }
    /// Return 1 ms fixture evidence for `step`/`state`/`failure`, without a process exit or output loss.
    const fn outcome(
        step: SetupStepId,
        state: StageState,
        failure: Option<SetupFailure>,
    ) -> SetupStepOutcome {
        SetupStepOutcome {
            step,
            state,
            failure,
            raw_exit: None,
            elapsed_ms: 1,
            output_incomplete: false,
        }
    }
    #[test]
    /// A later Validate step keeps that aggregate Running while ordered Install work proceeds; double-start is inert.
    ///
    /// # Errors
    ///
    /// Return an incorrect stage projection, an unexpected second start or a rejected valid completion.
    fn cold_prefix_can_validate_before_install_without_reopening_aggregate() -> Result<(), String> {
        let smoke = step(ToolId::MsvcSdk, SetupStage::Validate, SetupCommand::HostLinkSmoke);
        let install = step(
            ToolId::NativeHelper,
            SetupStage::Install,
            SetupCommand::BuildNativeHelper,
        );
        let help = step(ToolId::Picotool, SetupStage::Validate, SetupCommand::HelpLoad);
        let plan = SetupPlan::new(
            vec![
                SetupAssignment {
                    step: smoke,
                    executor: SetupExecutor::OriginalOwner,
                },
                SetupAssignment {
                    step: install,
                    executor: SetupExecutor::OriginalOwner,
                },
                SetupAssignment {
                    step: help,
                    executor: SetupExecutor::Peer0,
                },
            ],
            DelegationShape::Cold,
        )
        .checked()?;
        let mut ledger = SetupLedger::new(plan);
        ledger.start_next(SetupExecutor::OriginalOwner, smoke).checked()?;
        ledger
            .finish_active(outcome(smoke, StageState::Succeeded, None))
            .checked()?;
        check_eq!(ledger.projection()[4].state, StageState::Running);
        ledger.start_next(SetupExecutor::OriginalOwner, install).checked()?;
        check_eq!(ledger.active(), Some(install));
        check_eq!(ledger.projection()[3].state, StageState::Running);
        check_eq!(ledger.projection()[4].state, StageState::Running);
        let before = ledger.clone();
        check!(ledger.start_next(SetupExecutor::Peer0, help).is_err());
        check_eq!(ledger, before);
        ledger
            .finish_active(outcome(install, StageState::Succeeded, None))
            .checked()?;
        ledger.start_next(SetupExecutor::Peer0, help).checked()?;
        ledger
            .finish_active(outcome(help, StageState::Succeeded, None))
            .checked()?;
        check_eq!(ledger.projection()[4].state, StageState::Succeeded);
        Ok(())
    }
    #[test]
    /// Stop retains active work until terminal completion, blocks new starts and marks pending skips with the cause.
    ///
    /// # Errors
    ///
    /// Return a lost active step, premature admission, or incorrect cancellation evidence.
    fn stop_retains_active_until_boundary_and_skips_with_truthful_cause() -> Result<(), String> {
        let steps = setup_steps();
        check_eq!(steps.len(), 82);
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
        let mut ledger = SetupLedger::new(plan);
        ledger
            .start_next(SetupExecutor::OriginalOwner, *steps.first().checked()?)
            .checked()?;
        ledger.stop(SetupFailure::Cancelled);
        check_eq!(ledger.active(), Some(*steps.first().checked()?));
        check_eq!(ledger.projection()[0].state, StageState::Running);
        check!(
            ledger
                .start_next(SetupExecutor::OriginalOwner, *steps.get(1).checked()?)
                .is_err()
        );
        ledger
            .finish_active(outcome(
                *steps.first().checked()?,
                StageState::Cancelled,
                Some(SetupFailure::Cancelled),
            ))
            .checked()?;
        check_eq!(ledger.projection()[0].state, StageState::Cancelled);
        check_eq!(ledger.projection()[1].failure, Some(SetupFailure::Cancelled));
        Ok(())
    }
    /// Return an all-f grammar-valid digest, not a hash of real tool bytes.
    ///
    /// # Errors
    ///
    /// Reject a noncanonical digest spelling.
    fn hash() -> Result<Sha256, String> { Sha256::new("f".repeat(64)).checked() }
    /// Return widest fixed digest bindings for private codec/transcript tests.
    ///
    /// # Errors
    ///
    /// Propagate any invalid digest binding.
    fn context() -> Result<SetupInputContext, String> {
        Ok(SetupInputContext {
            workspace_sha256: hash()?,
            context_sha256: hash()?,
            report_sha256: hash()?,
            source_sha256: hash()?,
            tool_manifest_sha256: hash()?,
            compiler_spec_sha256: hash()?,
            root_lock_sha256: hash()?,
            firmware_lock_sha256: hash()?,
            helper_lock_sha256: hash()?,
            options_sha256: hash()?,
        })
    }
    /// Return maximal integer process/file identifiers without claiming any real operating-system process.
    ///
    /// # Errors
    ///
    /// Reject invalid image or file identifiers.
    fn peer() -> Result<SetupPeerIdentity, String> {
        Ok(SetupPeerIdentity {
            pid: u32::MAX,
            creation_filetime_100ns: u64::MAX,
            image_sha256: hash()?,
            image_volume_serial: u64::MAX,
            image_file_id: FileId128::new("f".repeat(32)).checked()?,
        })
    }
    /// Return a cold continuation envelope for slot0 with a deterministic private test nonce.
    ///
    /// # Errors
    ///
    /// Reject invalid private identity or context bindings.
    fn envelope() -> Result<SetupLeaseEnvelope, String> {
        Ok(SetupLeaseEnvelope {
            schema_version: 1,
            attempt_id: AttemptId::new("f".repeat(32)).checked()?,
            action: SetupAction::UpdatePinned,
            role: SetupRole::Continuation,
            peer_slot: 0,
            context: context()?,
            owner: peer()?,
            expected_peer_image_sha256: hash()?,
            nonce: Nonce::new(&"e".repeat(64)).checked()?,
        })
    }

    /// Private setup data stays out of diagnostic formatting across all owning containers.
    #[cfg(test)]
    mod redaction {
        use core::fmt::Debug;

        use dashboard_helper_protocol::Error;
        use dashboard_helper_protocol::setup::{
            DelegationShape,
            Nonce,
            SetupLeaseMessage,
            SetupLeasePeer,
            SetupLeasePeers,
        };

        use super::{envelope, frame, peer};
        use crate::support::{check, check_eq};

        /// Exercise a nonce-bearing acknowledgement and a retained live peer without opening a pipe.
        ///
        /// # Errors
        ///
        /// Return a failure if either formatter emits any payload data or a valid fixture peer cannot register.
        #[test]
        fn private_setup_formatting_exposes_no_fields() -> Result<(), String> {
            let admission = envelope()?;
            let message = SetupLeaseMessage::HelloAck {
                nonce: admission.nonce.clone(),
            };
            let record = frame(2, message.clone())?;
            let active = SetupLeasePeer::new(admission.clone(), peer()?, 0);
            let mut peers = SetupLeasePeers::new(DelegationShape::Cold);
            check_eq!(
                peers.register(admission.clone(), peer()?, 0),
                Ok(()),
                "admit the retained peer"
            );
            let hidden_peer = active.as_ref().map(|value| {
                format!("{value:?}") == "SetupLeasePeer(<redacted>)"
                    && format!("{value:#?}") == "SetupLeasePeer(<redacted>)"
            });
            check_eq!(hidden_peer, Ok(true), "live peer diagnostics included private fields");
            let values: [(&dyn Debug, &str); 5] = [
                (&admission.nonce, "Nonce(<redacted>)"),
                (&admission, "SetupLeaseEnvelope(<redacted>)"),
                (&message, "SetupLeaseMessage(<redacted>)"),
                (&record, "SetupLeaseFrame(<redacted>)"),
                (&peers, "SetupLeasePeers(<redacted>)"),
            ];
            for (private, marker) in values {
                let ordinary = format!("{private:?}") == marker;
                let pretty = format!("{private:#?}") == marker;
                check!(ordinary, "ordinary diagnostics included private fields");
                check!(pretty, "alternate diagnostics included private fields");
            }
            Ok(())
        }

        /// Preserve the nonce width and lowercase alphabet while sharing the digest grammar.
        ///
        /// # Errors
        ///
        /// Return a failure on acceptance of an invalid spelling or mutation of valid input.
        #[test]
        fn nonce_requires_exactly_sixty_four_lowercase_hex_digits() -> Result<(), String> {
            for invalid in ["a".repeat(63), "b".repeat(65), "A".repeat(64), "g".repeat(64)] {
                check_eq!(Nonce::new(&invalid), Err(Error::Schema), "invalid private spelling");
            }
            let valid = "09abcdef".repeat(8);
            let parsed = Nonce::new(&valid);
            check_eq!(
                parsed.as_ref().map(Nonce::expose_for_redactor),
                Ok(valid.as_str()),
                "unchanged spelling"
            );
            Ok(())
        }
    }
    /// Return a slot0 frame with sequence `sequence` and typed `body`, bound to the fixture attempt/context.
    ///
    /// # Errors
    ///
    /// Reject missing test attempt or context identifiers.
    fn frame(
        sequence: u16,
        body: SetupLeaseMessage,
    ) -> Result<SetupLeaseFrame, String> {
        Ok(SetupLeaseFrame {
            schema_version: 1,
            attempt_id: AttemptId::new("f".repeat(32)).checked()?,
            context_sha256: hash()?,
            peer_slot: 0,
            message_no: sequence,
            body,
        })
    }
    /// Return a cold plan assigning ordered `steps` to Peer0.
    ///
    /// # Errors
    ///
    /// Reject repeated, invalid or excessive fixture steps.
    fn assigned(steps: &[SetupStepId]) -> Result<SetupPlan, String> {
        SetupPlan::new(
            steps
                .iter()
                .map(|&step| {
                    SetupAssignment {
                        step,
                        executor: SetupExecutor::Peer0,
                    }
                })
                .collect(),
            DelegationShape::Cold,
        )
        .checked()
    }
    #[test]
    /// A completed peer command blocks all new ledger work until its exact receipt is acknowledged.
    ///
    /// # Errors
    ///
    /// Return a transcript failure or premature admission while the receipt is outstanding.
    fn private_peer_requires_receipt_before_any_next_command() -> Result<(), String> {
        let steps = setup_steps();
        let mut ledger = SetupLedger::new(assigned(steps.get(..2).checked()?)?);
        let admission = envelope()?;
        let nonce = admission.nonce.clone();
        let mut association = SetupLeasePeer::new(admission, peer()?, 0).checked()?;
        let mut send = |direction, body, now: u64| -> Result<(), String> {
            association
                .accept(
                    direction,
                    &frame(u16::try_from(now).checked()?.checked_add(1).checked()?, body)?,
                    now,
                    &mut ledger,
                )
                .checked()
        };
        send(
            SetupDirection::PeerToOwner,
            SetupLeaseMessage::Hello {
                nonce: nonce.clone(),
                peer: peer()?,
            },
            0,
        )?;
        send(SetupDirection::OwnerToPeer, SetupLeaseMessage::HelloAck { nonce }, 1)?;
        send(
            SetupDirection::PeerToOwner,
            SetupLeaseMessage::AdmitStep {
                step: *steps.first().checked()?,
            },
            2,
        )?;
        send(
            SetupDirection::OwnerToPeer,
            SetupLeaseMessage::StepAdmitted {
                step: *steps.first().checked()?,
            },
            3,
        )?;
        send(
            SetupDirection::PeerToOwner,
            SetupLeaseMessage::StepFinished {
                outcome: outcome(*steps.first().checked()?, StageState::Succeeded, None),
            },
            4,
        )?;
        check!(
            ledger
                .start_next(SetupExecutor::Peer0, *steps.get(1).checked()?)
                .is_err(),
            "global ledger must block while finish receipt is outstanding"
        );
        association
            .accept(
                SetupDirection::OwnerToPeer,
                &frame(
                    6,
                    SetupLeaseMessage::StepReceived {
                        step: *steps.first().checked()?,
                    },
                )?,
                5,
                &mut ledger,
            )
            .checked()?;
        check!(
            ledger
                .start_next(SetupExecutor::Peer0, *steps.get(1).checked()?)
                .is_ok()
        );
        Ok(())
    }
    #[test]
    /// A full 82-step success transcript, wide result and cleanup-failure result fit actual serializer limits.
    ///
    /// Output loss remains explicit even with successful commands; no OS cleanup behavior is simulated here.
    ///
    /// # Errors
    ///
    /// Return missing steps, rejected frames, inconsistent byte accounting or invalid terminal evidence.
    fn private_serialized_maxima_and_full_82_step_transcript_fit_caps() -> Result<(), String> {
        let steps = setup_steps();
        check_eq!(steps.len(), 82);
        let mut ledger = SetupLedger::new(assigned(&steps)?);
        let admission = envelope()?;
        let nonce = admission.nonce.clone();
        let bytes = encode_private(&admission).checked()?;
        check!(bytes.len() <= 4096);
        check!(decode_private::<SetupLeaseEnvelope>(&bytes).is_ok());
        let mut association = SetupLeasePeer::new(admission, peer()?, 0).checked()?;
        let mut no = 1_u16;
        let mut max_frame = bytes.len();
        let mut send = |dir, body, state: &mut SetupLedger| -> Result<(), String> {
            let control = frame(no, body)?;
            let encoded = encode_private(&control).checked()?;
            max_frame = max_frame.max(encoded.len());
            check!(decode_private::<SetupLeaseFrame>(&encoded).is_ok());
            association.accept(dir, &control, u64::from(no), state).checked()?;
            no = no.checked_add(1).checked()?;
            Ok(())
        };
        send(
            SetupDirection::PeerToOwner,
            SetupLeaseMessage::Hello {
                nonce: nonce.clone(),
                peer: peer()?,
            },
            &mut ledger,
        )?;
        send(
            SetupDirection::OwnerToPeer,
            SetupLeaseMessage::HelloAck { nonce },
            &mut ledger,
        )?;
        for &tuple in &steps {
            send(
                SetupDirection::PeerToOwner,
                SetupLeaseMessage::AdmitStep { step: tuple },
                &mut ledger,
            )?;
            send(
                SetupDirection::OwnerToPeer,
                SetupLeaseMessage::StepAdmitted { step: tuple },
                &mut ledger,
            )?;
            let mut evidence = outcome(tuple, StageState::Succeeded, None);
            evidence.elapsed_ms = u64::MAX;
            evidence.raw_exit = Some(RawExit {
                windows_u32: u32::MAX,
                interpreted_i32: -1,
            });
            send(
                SetupDirection::PeerToOwner,
                SetupLeaseMessage::StepFinished { outcome: evidence },
                &mut ledger,
            )?;
            send(
                SetupDirection::OwnerToPeer,
                SetupLeaseMessage::StepReceived { step: tuple },
                &mut ledger,
            )?;
        }
        for (direction, body) in completion_messages(hash()?) {
            send(direction, body, &mut ledger)?;
        }
        let (count, total) = association.counts();
        check_eq!(count, 335);
        check!(total < 1_392_640);
        check!(association.closed());
        let result_size = check_result_caps(&ledger, &association)?;
        writeln!(
            io::stdout(),
            "82 steps: {count} actual records, {total} bytes; maximum exercised envelope/frame {max_frame}; result \
             {result_size} bytes"
        )
        .checked()?;
        Ok(())
    }

    /// Return the ordered result and retirement handshake carrying the shared `result_sha256` digest.
    fn completion_messages(result_sha256: Sha256) -> [(SetupDirection, SetupLeaseMessage); 4] {
        [
            (
                SetupDirection::PeerToOwner,
                SetupLeaseMessage::ResultReady {
                    result_sha256: result_sha256.clone(),
                    result_bytes: 0x0001_0000,
                },
            ),
            (
                SetupDirection::OwnerToPeer,
                SetupLeaseMessage::ResultReceived { result_sha256 },
            ),
            (
                SetupDirection::PeerToOwner,
                SetupLeaseMessage::Close {
                    disposition: SetupCloseDisposition::Completed,
                },
            ),
            (
                SetupDirection::OwnerToPeer,
                SetupLeaseMessage::Closed {
                    disposition: SetupCloseDisposition::Completed,
                },
            ),
        ]
    }

    /// Check wide success and cleanup-fatal results for a completed `ledger` and `association`.
    ///
    /// # Errors
    ///
    /// Return the success payload size in bytes or a fixture, admission, byte-limit or logging error.
    fn check_result_caps(
        ledger: &SetupLedger,
        association: &SetupLeasePeer,
    ) -> Result<usize, String> {
        let result = SetupContinuationResult {
            schema_version: 1,
            attempt_id: AttemptId::new("f".repeat(32)).checked()?,
            action: SetupAction::UpdatePinned,
            role: SetupRole::Continuation,
            peer_slot: 0,
            context: context()?,
            native_exe_sha256: Some(hash()?),
            resolved_tools_sha256: Some(hash()?),
            compiler_identity_sha256: Some(hash()?),
            stage_outcomes: ledger.projection(),
            step_outcomes: BoundedVec::new(ledger.outcomes().to_vec()).checked()?,
            terminal: SetupResultState::Succeeded,
            failure: None,
            closure: SetupInternalClosure {
                tree: SetupTreeState::Empty,
                workers: SetupWorkerState::Joined,
                output_incomplete: true,
                observed_discarded_chunks: u64::MAX,
                observed_discarded_bytes: u64::MAX,
                counter_overflow: true,
            },
            publication: SetupPublication::PendingPublication,
        };
        let encoded = encode(&result).checked()?;
        check!(encoded.len() <= 47360);
        check!(decode::<SetupContinuationResult>(&encoded).is_ok());
        association.validate_result(&result, ledger).checked()?;
        let mut failure_result = result;
        failure_result.terminal = SetupResultState::CleanupFatal;
        failure_result.failure = Some(SetupFailure::PrerequisiteUnavailable);
        failure_result.closure.tree = SetupTreeState::NotEmpty;
        failure_result.closure.workers = SetupWorkerState::Unjoined;
        let mut failed = failure_result.step_outcomes.clone().into_vec();
        for evidence in &mut failed {
            evidence.state = StageState::Cancelled;
            evidence.failure = Some(SetupFailure::PrerequisiteUnavailable);
            evidence.output_incomplete = false;
            evidence.raw_exit = Some(RawExit {
                windows_u32: 0x8000_0000,
                interpreted_i32: i32::MIN,
            });
        }
        failure_result.stage_outcomes = aggregate(&failed);
        failure_result.step_outcomes = BoundedVec::new(failed).checked()?;
        let maximum_result = encode(&failure_result).checked()?.len();
        check!(maximum_result <= 47360);
        writeln!(
            io::stdout(),
            "conservative widest result fixture: {maximum_result} bytes"
        )
        .checked()?;
        Ok(encoded.len())
    }

    #[test]
    /// Every control variant and admitted tuple fits framing; conservative whole-transcript bounds cover them.
    ///
    /// # Errors
    ///
    /// Return a missing control shape, frame rejection, a budget violation or a diagnostic output failure.
    fn all_private_control_variants_and_step_tuples_fit_real_serializer() -> Result<(), String> {
        let nonce = Nonce::new(&"a".repeat(64)).checked()?;
        let mut max = 0;
        for step in setup_steps() {
            let mut evidence = outcome(step, StageState::Cancelled, Some(SetupFailure::PrerequisiteUnavailable));
            evidence.elapsed_ms = u64::MAX;
            evidence.raw_exit = Some(RawExit {
                windows_u32: 0x8000_0000,
                interpreted_i32: i32::MIN,
            });
            for body in [
                SetupLeaseMessage::Hello {
                    nonce: nonce.clone(),
                    peer: peer()?,
                },
                SetupLeaseMessage::HelloAck { nonce: nonce.clone() },
                SetupLeaseMessage::AdmitStep { step },
                SetupLeaseMessage::StepAdmitted { step },
                SetupLeaseMessage::StepFinished { outcome: evidence },
                SetupLeaseMessage::StepReceived { step },
                SetupLeaseMessage::PrepareContinuation { image_sha256: hash()? },
                SetupLeaseMessage::ContinuationPrepared {
                    peer_slot: 1,
                    nonce: nonce.clone(),
                },
                SetupLeaseMessage::RegisterContinuation { peer: peer()? },
                SetupLeaseMessage::ContinuationRegistered { peer_slot: 1 },
                SetupLeaseMessage::ResultReady {
                    result_sha256: hash()?,
                    result_bytes: 0x0001_0000,
                },
                SetupLeaseMessage::ResultReceived { result_sha256: hash()? },
                SetupLeaseMessage::Close {
                    disposition: SetupCloseDisposition::CleanupFatal,
                },
                SetupLeaseMessage::Closed {
                    disposition: SetupCloseDisposition::CleanupFatal,
                },
                SetupLeaseMessage::Rejected {
                    failure: SetupFailure::PrerequisiteUnavailable,
                },
            ] {
                let mut proposal = frame(1024, body)?;
                proposal.peer_slot = 1;
                let encoded = encode_private(&proposal).checked()?;
                check!(decode_private::<SetupLeaseFrame>(&encoded).is_ok());
                check!(encoded.len() <= 4096);
                max = max.max(encoded.len());
            }
        }
        let conservative_records = setup_steps()
            .len()
            .checked_mul(4)
            .checked()?
            .checked_add(12)
            .checked()?;
        check_eq!(conservative_records, 340);
        check!(conservative_records <= 1024);
        check!(conservative_records.checked_mul(4096).checked()? <= 4 * 1024 * 1024);
        writeln!(
            io::stdout(),
            "15 control variants across all 82 tuples: largest frame {max} bytes; 340-record conservative cap 1392640 \
             bytes per peer"
        )
        .checked()?;
        Ok(())
    }
    /// Return a bootstrap waiting for registration acknowledgment, its ledger and
    /// the matching continuation envelope. Message five was accepted at 4 ms.
    ///
    /// # Errors
    ///
    /// Return any admission error before a pending registration is established.
    ///
    /// This requires two ordered native setup steps and valid test identities.
    fn pending_registration() -> Result<(SetupLeasePeers, SetupLedger, SetupLeaseEnvelope), String> {
        let steps = setup_steps();
        let plan = SetupPlan::new(
            vec![
                SetupAssignment {
                    step: *steps.first().checked()?,
                    executor: SetupExecutor::Peer0,
                },
                SetupAssignment {
                    step: *steps.get(1).checked()?,
                    executor: SetupExecutor::Peer1,
                },
            ],
            DelegationShape::Native,
        )
        .checked()?;
        let mut ledger = SetupLedger::new(plan);
        let mut peers = SetupLeasePeers::new(DelegationShape::Native);
        let mut admission = envelope()?;
        admission.role = SetupRole::Bootstrap;
        peers.register(admission.clone(), peer()?, 0).checked()?;
        let second_nonce = Nonce::new(&"c".repeat(64)).checked()?;
        for (index, (direction, body)) in [
            (
                SetupDirection::PeerToOwner,
                SetupLeaseMessage::Hello {
                    nonce: admission.nonce.clone(),
                    peer: peer()?,
                },
            ),
            (
                SetupDirection::OwnerToPeer,
                SetupLeaseMessage::HelloAck { nonce: admission.nonce },
            ),
            (
                SetupDirection::PeerToOwner,
                SetupLeaseMessage::PrepareContinuation { image_sha256: hash()? },
            ),
            (
                SetupDirection::OwnerToPeer,
                SetupLeaseMessage::ContinuationPrepared {
                    peer_slot: 1,
                    nonce: second_nonce.clone(),
                },
            ),
            (
                SetupDirection::PeerToOwner,
                SetupLeaseMessage::RegisterContinuation { peer: peer()? },
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let at = u16::try_from(index).checked()?;
            let number = at.checked_add(1).checked()?;
            peers
                .peer_mut(0)
                .checked()?
                .accept(direction, &frame(number, body)?, u64::from(at), &mut ledger)
                .checked()?;
        }
        let mut child = envelope()?;
        child.peer_slot = 1;
        child.nonce = second_nonce;
        Ok((peers, ledger, child))
    }

    /// Return message six with an owner acknowledgment for the continuation slot.
    ///
    /// # Errors
    ///
    /// Return an error if the fixed registration identity fails validation.
    fn registration_ack() -> Result<SetupLeaseFrame, String> {
        frame(6, SetupLeaseMessage::ContinuationRegistered { peer_slot: 1 })
    }

    #[test]
    /// Native delegation binds the prepared image, distinct nonce, inherited context/action and nonreusable slot.
    ///
    /// # Errors
    ///
    /// Return a rejected valid registration or acceptance of a mismatched or reused child identity.
    fn native_second_peer_binds_prepared_image_nonce_context_and_action() -> Result<(), String> {
        let (mut peers, mut ledger, child) = pending_registration()?;
        check_eq!(
            peers.register(child.clone(), peer()?, 4),
            Err(Error::InvalidState),
            "the proposed identity alone grants no authority"
        );
        check_eq!(
            peers
                .peer_mut(0)
                .checked()?
                .accept(SetupDirection::OwnerToPeer, &registration_ack()?, 5, &mut ledger),
            Ok(()),
            "the original pending registration remains intact"
        );
        let mut wrong_action = child.clone();
        wrong_action.action = SetupAction::MissingRequired;
        check!(peers.register(wrong_action, peer()?, 7).is_err());
        let mut same_nonce = child.clone();
        same_nonce.nonce = envelope()?.nonce;
        check!(peers.register(same_nonce, peer()?, 7).is_err());
        let mut wrong_source = child.clone();
        wrong_source.context.source_sha256 = Sha256::new("b".repeat(64)).checked()?;
        check!(peers.register(wrong_source, peer()?, 7).is_err());
        let mut reused_pid = peer()?;
        reused_pid.creation_filetime_100ns = 1;
        check_eq!(peers.register(child.clone(), reused_pid, 7), Err(Error::InvalidState));
        peers.register(child.clone(), peer()?, 7).checked()?;
        check!(peers.register(child, peer()?, 7).is_err());
        Ok(())
    }

    /// Return success only when each terminal transition prevents child admission.
    ///
    /// # Errors
    ///
    /// Return unexpected bootstrap fixture or ledger errors.
    ///
    /// A lost owner, rejected request, wrong direction or expired acknowledgment
    /// must not leave the proposed child executable. Exactly 15 seconds is valid.
    #[test]
    fn registration_authority_requires_a_live_on_time_receipt() -> Result<(), String> {
        use SetupDirection::{OwnerToPeer, PeerToOwner};
        let (mut on_time_peers, mut on_time_ledger, on_time_child) = pending_registration()?;
        on_time_peers
            .peer_mut(0)
            .checked()?
            .accept(OwnerToPeer, &registration_ack()?, 15_004, &mut on_time_ledger)
            .checked()?;
        on_time_peers.register(on_time_child, peer()?, 15_004).checked()?;
        for (direction, message, at, expected) in [
            (OwnerToPeer, registration_ack()?, 15_005, Err(Error::InvalidState)),
            (PeerToOwner, registration_ack()?, 5, Err(Error::InvalidState)),
            (
                OwnerToPeer,
                frame(
                    6,
                    SetupLeaseMessage::Rejected {
                        failure: SetupFailure::Cancelled,
                    },
                )?,
                5,
                Ok(()),
            ),
        ] {
            let (mut peers, mut ledger, child) = pending_registration()?;
            let parent = peers.peer_mut(0).checked()?;
            check_eq!(parent.accept(direction, &message, at, &mut ledger), expected);
            check!(parent.closed(), "the bootstrap must retire");
            check_eq!(peers.register(child, peer()?, at), Err(Error::InvalidState));
        }
        for acknowledged in [false, true] {
            let (mut peers, mut ledger, child) = pending_registration()?;
            let parent = peers.peer_mut(0).checked()?;
            if acknowledged {
                parent
                    .accept(OwnerToPeer, &registration_ack()?, 5, &mut ledger)
                    .checked()?;
            }
            parent.owner_lost(&mut ledger);
            check_eq!(peers.register(child, peer()?, 6), Err(Error::InvalidState));
        }
        Ok(())
    }
    /// Return success when closure immediately retires delegation but still permits
    /// the matching receipt. A refused child must never occupy slot one.
    ///
    /// # Errors
    ///
    /// Return any unexpected error preparing, registering or closing the bootstrap.
    ///
    /// Fails if an already closing parent admits a peer or loses its receipt barrier.
    #[test]
    fn closing_bootstrap_cannot_create_a_new_peer() -> Result<(), String> {
        use SetupDirection::{OwnerToPeer, PeerToOwner};
        for disposition in [
            SetupCloseDisposition::Cancelled,
            SetupCloseDisposition::Failed,
            SetupCloseDisposition::CleanupFatal,
        ] {
            let (mut peers, mut ledger, child) = pending_registration()?;
            let closing = peers.peer_mut(0).checked()?;
            closing
                .accept(OwnerToPeer, &registration_ack()?, 5, &mut ledger)
                .checked()?;
            closing
                .accept(
                    PeerToOwner,
                    &frame(7, SetupLeaseMessage::Close { disposition })?,
                    6,
                    &mut ledger,
                )
                .checked()?;
            check!(!closing.closed(), "the close receipt is still outstanding");
            check_eq!(
                peers.register(child.clone(), peer()?, 7),
                Err(Error::InvalidState),
                "Close already retired delegation for {disposition:?}"
            );
            check!(matches!(peers.peer_mut(1), Err(Error::NotFoundOrUnavailable)));
            let parent = peers.peer_mut(0).checked()?;
            parent
                .accept(
                    OwnerToPeer,
                    &frame(8, SetupLeaseMessage::Closed { disposition })?,
                    8,
                    &mut ledger,
                )
                .checked()?;
            check!(parent.closed(), "the original close receipt must succeed");
            check_eq!(peers.register(child, peer()?, 9), Err(Error::InvalidState));
        }
        Ok(())
    }

    #[test]
    /// Wrong nonce or a 15001 ms handshake retires the peer; repeated/out-of-range slots and oversized prefixes fail.
    ///
    /// # Errors
    ///
    /// Return a handshake, slot or framing error that fails to retire or reject the proposed peer.
    fn invalid_nonce_or_late_handshake_retires_peer_without_success() -> Result<(), String> {
        for late in [false, true] {
            let steps = setup_steps();
            let mut ledger = SetupLedger::new(assigned(steps.get(..1).checked()?)?);
            let admission = envelope()?;
            let mut association = SetupLeasePeer::new(admission, peer()?, 0).checked()?;
            let control = frame(
                1,
                SetupLeaseMessage::Hello {
                    nonce: Nonce::new(&if late { "e".repeat(64) } else { "a".repeat(64) }).checked()?,
                    peer: peer()?,
                },
            )?;
            check!(
                association
                    .accept(
                        SetupDirection::PeerToOwner,
                        &control,
                        if late { 15001 } else { 1 },
                        &mut ledger
                    )
                    .is_err()
            );
            check!(association.closed());
            check!(
                ledger
                    .start_next(SetupExecutor::Peer0, *steps.first().checked()?)
                    .is_err()
            );
        }
        let mut peers = SetupLeasePeers::new(DelegationShape::Cold);
        peers.register(envelope()?, peer()?, 0).checked()?;
        check!(peers.register(envelope()?, peer()?, 0).is_err());
        let mut admission = envelope()?;
        admission.peer_slot = 2;
        check!(peers.register(admission, peer()?, 0).is_err());
        let bad = 4093_u32.to_le_bytes();
        check!(decode_private::<SetupLeaseFrame>(&bad).is_err());
        Ok(())
    }

    #[test]
    /// Abnormal Close stops pending work before acknowledgement while preserving prior successful/active evidence.
    ///
    /// # Errors
    ///
    /// Return lost ownership evidence, a late stop or a new admission following abnormal closure.
    fn abnormal_close_immediately_stops_pending_work_and_preserves_prior_facts() -> Result<(), String> {
        for (disposition, failure) in [
            (SetupCloseDisposition::Failed, SetupFailure::CommandFailed),
            (SetupCloseDisposition::Cancelled, SetupFailure::Cancelled),
            (SetupCloseDisposition::CleanupFatal, SetupFailure::OwnershipCleanupFatal),
        ] {
            for active_owner in [false, true] {
                let steps = setup_steps();
                let plan = SetupPlan::new(
                    vec![
                        SetupAssignment {
                            step: *steps.first().checked()?,
                            executor: SetupExecutor::OriginalOwner,
                        },
                        SetupAssignment {
                            step: *steps.get(1).checked()?,
                            executor: SetupExecutor::Peer0,
                        },
                    ],
                    DelegationShape::Cold,
                )
                .checked()?;
                let mut ledger = SetupLedger::new(plan);
                ledger
                    .start_next(SetupExecutor::OriginalOwner, *steps.first().checked()?)
                    .checked()?;
                if !active_owner {
                    ledger
                        .finish_active(outcome(*steps.first().checked()?, StageState::Succeeded, None))
                        .checked()?;
                }
                let prior = *ledger.outcomes().first().checked()?;
                let admission = envelope()?;
                let nonce = admission.nonce.clone();
                let mut peer_lease = SetupLeasePeer::new(admission, peer()?, 0).checked()?;
                peer_lease
                    .accept(
                        SetupDirection::PeerToOwner,
                        &frame(
                            1,
                            SetupLeaseMessage::Hello {
                                nonce: nonce.clone(),
                                peer: peer()?,
                            },
                        )?,
                        0,
                        &mut ledger,
                    )
                    .checked()?;
                peer_lease
                    .accept(
                        SetupDirection::OwnerToPeer,
                        &frame(2, SetupLeaseMessage::HelloAck { nonce })?,
                        1,
                        &mut ledger,
                    )
                    .checked()?;
                peer_lease
                    .accept(
                        SetupDirection::PeerToOwner,
                        &frame(3, SetupLeaseMessage::Close { disposition })?,
                        2,
                        &mut ledger,
                    )
                    .checked()?;
                check_eq!(
                    ledger.stop_cause(),
                    Some(failure),
                    "Close must latch {disposition:?} before its acknowledgement"
                );
                check_eq!((*ledger.outcomes().first().checked()?), prior);
                check_eq!(ledger.active(), active_owner.then_some(*steps.first().checked()?));
                check_eq!(ledger.outcomes().get(1).checked()?.state, StageState::Skipped);
                check_eq!(ledger.outcomes().get(1).checked()?.failure, Some(failure));
                check!(
                    ledger
                        .start_next(SetupExecutor::Peer0, *steps.get(1).checked()?)
                        .is_err()
                );
                peer_lease
                    .accept(
                        SetupDirection::OwnerToPeer,
                        &frame(4, SetupLeaseMessage::Closed { disposition })?,
                        3,
                        &mut ledger,
                    )
                    .checked()?;
                check!(peer_lease.closed());
                check_eq!(ledger.stop_cause(), Some(failure));
                check_eq!((*ledger.outcomes().first().checked()?), prior);
                check!(
                    ledger
                        .start_next(SetupExecutor::Peer0, *steps.get(1).checked()?)
                        .is_err()
                );
            }
        }
        Ok(())
    }

    /// Exact handshake deadline is accepted; replay, changed context, wrong direction and backward time retire it.
    #[test]
    /// # Errors
    ///
    /// Return incorrect time admission or any counter, ledger or retirement mismatch after rejection.
    fn transcript_identity_direction_and_time_fail_closed_without_publishing_candidate() -> Result<(), String> {
        for fault in 0_u8..4 {
            let steps = setup_steps();
            let mut ledger = SetupLedger::new(assigned(steps.get(..1).checked()?)?);
            let envelope = envelope()?;
            let nonce = envelope.nonce.clone();
            let mut lease = SetupLeasePeer::new(envelope, peer()?, 0).checked()?;
            let hello = frame(
                1,
                SetupLeaseMessage::Hello {
                    nonce: nonce.clone(),
                    peer: peer()?,
                },
            )?;
            lease
                .accept(SetupDirection::PeerToOwner, &hello, 15000, &mut ledger)
                .checked()?;
            let accepted_counts = lease.counts();
            let mut next = frame(2, SetupLeaseMessage::HelloAck { nonce })?;
            let mut direction = SetupDirection::OwnerToPeer;
            let mut now = 15000_u64;
            match fault {
                0 => next = hello,
                1 => next.context_sha256 = Sha256::new("a".repeat(64)).checked()?,
                2 => direction = SetupDirection::PeerToOwner,
                _ => now = now.checked_sub(1).checked()?,
            }
            check!(lease.accept(direction, &next, now, &mut ledger).is_err());
            check!(lease.closed());
            check_eq!(
                lease.counts(),
                accepted_counts,
                "rejected record must not advance accounting"
            );
            check_eq!(ledger.stop_cause(), Some(SetupFailure::InvalidState));
            check_eq!(ledger.active(), None);
            check_eq!(ledger.outcomes().first().checked()?.state, StageState::Skipped);
            check!(
                ledger
                    .start_next(SetupExecutor::Peer0, *steps.first().checked()?)
                    .is_err()
            );
        }
        Ok(())
    }

    /// Every truncated prefix and trailing byte fails private framing before a value can escape admission.
    #[test]
    /// # Errors
    ///
    /// Return failure to round-trip the envelope or acceptance of a partial or mis-sized frame.
    fn private_framing_rejects_truncation_and_trailing_bytes() -> Result<(), String> {
        let valid = encode_private(&envelope()?).checked()?;
        check!(decode_private::<SetupLeaseEnvelope>(&valid).is_ok());
        for len in 0..valid.len() {
            check!(
                decode_private::<SetupLeaseEnvelope>(valid.get(..len).checked()?).is_err(),
                "prefix={len}"
            );
        }
        let mut trailing = valid.clone();
        trailing.push(b' ');
        check!(decode_private::<SetupLeaseEnvelope>(&trailing).is_err());
        let mut mismatched = valid;
        mismatched.get_mut(..4).checked()?.copy_from_slice(&0_u32.to_le_bytes());
        check!(decode_private::<SetupLeaseEnvelope>(&mismatched).is_err());
        Ok(())
    }
}
