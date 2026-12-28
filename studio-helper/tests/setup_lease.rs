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
//! Synthetic setup-peer handshakes and authoritative job-ledger closure regressions.

/// Shared checked fixture diagnostics for fallible setup and comparisons.
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
#[cfg(test)]
pub mod checks;

#[cfg(test)]
mod tests {
    //! Exercise the public helper API with deterministic fixtures.
    use dashboard_helper_protocol::setup::*;
    use dashboard_helper_protocol::*;
    use studio_helper::jobs::*;

    use super::checks::{Checked as _, check, check_eq};
    /// Returns a deterministic syntactically valid SHA256 fixture, without claiming content provenance.
    ///
    /// # Errors
    /// Report invalid fixture encoding.
    fn hash() -> Result<Sha256, String> { Sha256::new("a".repeat(64)).checked() }
    #[test]
    /// Admitted peer work updates one ledger; replay closes the peer while retaining active-step
    /// truth and denying another start or premature event closure.
    ///
    /// # Errors
    /// Return an error for fixture failure or a lost active step or an accepted replay.
    fn lease_control_updates_the_only_store_ledger_and_rejection_keeps_active_truth() -> Result<(), String> {
        let (mut store, id, mut peer, attempt_id) = idle_lease()?;
        let step = *setup_steps().first().checked()?;
        for (number, (direction, body)) in (3_u16..).zip([
            (SetupDirection::PeerToOwner, SetupLeaseMessage::AdmitStep { step }),
            (SetupDirection::OwnerToPeer, SetupLeaseMessage::StepAdmitted { step }),
        ]) {
            let frame = SetupLeaseFrame {
                schema_version: 1,
                attempt_id: attempt_id.clone(),
                context_sha256: hash()?,
                peer_slot: 0,
                message_no: number,
                body,
            };
            store
                .setup_accept(&id, &mut peer, direction, &frame, u64::from(number.strict_sub(1)))
                .checked()?;
        }
        check_eq!(store.summaries().first().checked()?.active_setup_step, Some(step));
        check!(!peer.closed(), "valid step admission keeps the peer open");
        let replay = SetupLeaseFrame {
            schema_version: 1,
            attempt_id,
            context_sha256: hash()?,
            peer_slot: 0,
            message_no: 1,
            body: SetupLeaseMessage::AdmitStep { step },
        };
        check!(
            store
                .setup_accept(&id, &mut peer, SetupDirection::PeerToOwner, &replay, 4)
                .is_err()
        );
        check!(peer.closed());
        check_eq!(store.summaries().first().checked()?.active_setup_step, Some(step));
        check!(!store.summaries().first().checked()?.events_closed);
        check!(store.setup_start_next(&id, SetupExecutor::Peer0, step).is_err());
        Ok(())
    }

    #[test]
    /// Abnormal peer close skips pending work but cannot claim joined output; fatal disposition
    /// remains fatal through acknowledgment and finalization.
    ///
    /// # Errors
    /// Return an error for fixture failure or an incorrect abort projection or false output closure.
    fn abnormal_lease_close_projects_abort_skips_without_claiming_output_closure() -> Result<(), String> {
        for disposition in [
            SetupCloseDisposition::Failed,
            SetupCloseDisposition::Cancelled,
            SetupCloseDisposition::CleanupFatal,
        ] {
            let (mut store, id, mut peer, attempt_id) = idle_lease()?;
            let context_digest = hash()?;
            let frame = |message_no, body| {
                SetupLeaseFrame {
                    schema_version: 1,
                    attempt_id: attempt_id.clone(),
                    context_sha256: context_digest.clone(),
                    peer_slot: 0,
                    message_no,
                    body,
                }
            };
            store
                .setup_accept(
                    &id,
                    &mut peer,
                    SetupDirection::PeerToOwner,
                    &frame(3, SetupLeaseMessage::Close { disposition }),
                    2,
                )
                .checked()?;
            let summary = store.summaries().into_iter().next().checked()?;
            check!(summary.stages.iter().all(|stage| stage.state == StageState::Skipped));
            check!(
                summary
                    .stages
                    .first()
                    .checked()?
                    .reason
                    .as_ref()
                    .checked()?
                    .as_str()
                    .contains("interrupted")
            );
            check_eq!(summary.active_setup_step, None);
            check!(!summary.events_closed);
            check_eq!(summary.final_next, None);
            check!(
                store
                    .setup_start_next(&id, SetupExecutor::Peer0, *setup_steps().first().checked()?)
                    .is_err()
            );
            store
                .setup_accept(
                    &id,
                    &mut peer,
                    SetupDirection::OwnerToPeer,
                    &frame(4, SetupLeaseMessage::Closed { disposition }),
                    3,
                )
                .checked()?;
            check!(peer.closed());
            check_eq!(store.summaries().first().checked()?, &summary);
            if disposition == SetupCloseDisposition::CleanupFatal {
                check_eq!(summary.terminal_cause, Some(TerminalCause::OwnershipCleanupFatal));
                check!(store.finish(&id, TerminalCause::Failed, joined(), None, None).is_err());
                store
                    .finish(&id, TerminalCause::OwnershipCleanupFatal, joined(), None, None)
                    .checked()?;
            }
        }
        Ok(())
    }

    #[test]
    /// Fatal rejection closes the peer and refuses ordinary failure finalization without altering the ledger.
    ///
    /// # Errors
    /// Return an error for fixture failure or a downgraded cleanup-fatal acknowledgment.
    fn cleanup_fatal_rejected_acknowledgement_cannot_be_downgraded() -> Result<(), String> {
        let (mut store, id, mut peer, attempt_id) = idle_lease()?;
        let context_digest = hash()?;
        let frame = |message_no, body| {
            SetupLeaseFrame {
                schema_version: 1,
                attempt_id: attempt_id.clone(),
                context_sha256: context_digest.clone(),
                peer_slot: 0,
                message_no,
                body,
            }
        };
        store
            .setup_accept(
                &id,
                &mut peer,
                SetupDirection::PeerToOwner,
                &frame(
                    3,
                    SetupLeaseMessage::AdmitStep {
                        step: *setup_steps().first().checked()?,
                    },
                ),
                2,
            )
            .checked()?;
        store
            .setup_accept(
                &id,
                &mut peer,
                SetupDirection::OwnerToPeer,
                &frame(
                    4,
                    SetupLeaseMessage::Rejected {
                        failure: SetupFailure::OwnershipCleanupFatal,
                    },
                ),
                3,
            )
            .checked()?;
        check!(peer.closed());
        let before = store.summaries();
        check!(store.finish(&id, TerminalCause::Failed, joined(), None, None).is_err());
        check_eq!(store.summaries(), before);
        check_eq!(
            before.first().checked()?.terminal_cause,
            Some(TerminalCause::OwnershipCleanupFatal)
        );
        check!(!before.first().checked()?.events_closed);
        store
            .finish(&id, TerminalCause::OwnershipCleanupFatal, joined(), None, None)
            .checked()?;
        Ok(())
    }

    /// Returns synthetic joined/tree-empty closure with no discarded output.
    fn joined() -> OutputClosure {
        OutputClosure {
            workers_joined: true,
            tree_empty: true,
            output_incomplete: false,
            discarded_chunks: 0,
            discarded_bytes: 0,
        }
    }

    /// Returns store/job/peer/attempt after a valid Hello/HelloAck exchange with one pending
    /// `Peer0` step.
    ///
    /// # Errors
    /// Report rejected identities or handshake frames.
    fn idle_lease() -> Result<(JobStore, JobId, SetupLeasePeer, AttemptId), String> {
        let context = SetupInputContext {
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
        };
        let identity = SetupPeerIdentity {
            pid: 1,
            creation_filetime_100ns: 1,
            image_sha256: hash()?,
            image_volume_serial: 1,
            image_file_id: FileId128::new("a".repeat(32)).checked()?,
        };
        let nonce = Nonce::new(&"b".repeat(64)).checked()?;
        let attempt_id = AttemptId::new("a".repeat(32)).checked()?;
        let envelope = SetupLeaseEnvelope {
            schema_version: 1,
            attempt_id: attempt_id.clone(),
            action: SetupAction::MissingRequired,
            role: SetupRole::Continuation,
            peer_slot: 0,
            context,
            owner: identity.clone(),
            expected_peer_image_sha256: hash()?,
            nonce: nonce.clone(),
        };
        let mut peer = SetupLeasePeer::new(envelope, identity.clone(), 0).checked()?;
        let plan = SetupPlan::new(
            vec![SetupAssignment {
                step: *setup_steps().first().checked()?,
                executor: SetupExecutor::Peer0,
            }],
            DelegationShape::Cold,
        )
        .checked()?;
        let mut store = JobStore::new(SessionId::new("a".repeat(32)).checked()?);
        let id = JobId::new("b".repeat(32)).checked()?;
        check_eq!(store.start_setup(id.clone(), plan, None).checked()?.job_id, id);
        for (number, (direction, body)) in (1_u16..).zip([
            (
                SetupDirection::PeerToOwner,
                SetupLeaseMessage::Hello {
                    nonce: nonce.clone(),
                    peer: identity,
                },
            ),
            (SetupDirection::OwnerToPeer, SetupLeaseMessage::HelloAck { nonce }),
        ]) {
            let frame = SetupLeaseFrame {
                schema_version: 1,
                attempt_id: attempt_id.clone(),
                context_sha256: hash()?,
                peer_slot: 0,
                message_no: number,
                body,
            };
            store
                .setup_accept(&id, &mut peer, direction, &frame, u64::from(number.strict_sub(1)))
                .checked()?;
        }
        Ok((store, id, peer, attempt_id))
    }
}
