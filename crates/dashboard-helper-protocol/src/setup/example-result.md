
# Examples

Check retained cancellation evidence against the ledger and the bound association.
Even an empty set of outcomes cannot establish a second peer in a Cold plan.
All inputs below are synthetic. Real identities and fresh nonces come from the trusted owner.

```rust
use dashboard_helper_protocol::setup::{
    DelegationShape,
    Nonce,
    SetupAction,
    SetupAssignment,
    SetupCommand,
    SetupContinuationResult,
    SetupExecutor,
    SetupFailure,
    SetupInputContext,
    SetupInternalClosure,
    SetupLeaseEnvelope,
    SetupLeasePeer,
    SetupLedger,
    SetupPeerIdentity,
    SetupPlan,
    SetupPublication,
    SetupResultState,
    SetupRole,
    SetupStepId,
    SetupTreeState,
    SetupWorkerState,
    aggregate,
};
use dashboard_helper_protocol::{
    AttemptId,
    BoundedVec,
    Error,
    FileId128,
    SetupStage,
    Sha256,
    ToolId,
};

/// Construct synthetic identities for a slot-zero continuation.
///
/// # Errors
///
/// Propagates invalid identifier, digest or nonce spelling.
fn association() -> Result<(SetupLeaseEnvelope, SetupPeerIdentity), Error> {
    let digest = Sha256::new("0".repeat(64))?;
    let context = SetupInputContext {
        workspace_sha256: digest.clone(),
        context_sha256: digest.clone(),
        report_sha256: digest.clone(),
        source_sha256: digest.clone(),
        tool_manifest_sha256: digest.clone(),
        compiler_spec_sha256: digest.clone(),
        root_lock_sha256: digest.clone(),
        firmware_lock_sha256: digest.clone(),
        helper_lock_sha256: digest.clone(),
        options_sha256: digest.clone(),
    };
    let owner = SetupPeerIdentity {
        pid: 1,
        creation_filetime_100ns: 100,
        image_sha256: digest.clone(),
        image_volume_serial: 1,
        image_file_id: FileId128::new("a".repeat(32))?,
    };
    let identity = SetupPeerIdentity {
        pid: 2,
        creation_filetime_100ns: 200,
        image_file_id: FileId128::new("b".repeat(32))?,
        ..owner.clone()
    };
    let envelope = SetupLeaseEnvelope {
        schema_version: 1,
        attempt_id: AttemptId::new("c".repeat(32))?,
        action: SetupAction::MissingRequired,
        role: SetupRole::Continuation,
        peer_slot: 0,
        context,
        owner,
        expected_peer_image_sha256: digest,
        nonce: Nonce::new(&"1".repeat(64))?,
    };
    Ok((envelope, identity))
}

/// Exercise the private protocol without contacting a process.
///
/// # Panics
///
/// Panics if the fixture or expected admission result changes.
fn main() {
    let checked = association().and_then(|(envelope, identity)| {
        let step = SetupStepId {
            tool: ToolId::Rustup,
            stage: SetupStage::Check,
            command: SetupCommand::Version,
        };
        let plan = SetupPlan::new(
            vec![SetupAssignment {
                step,
                executor: SetupExecutor::Peer0,
            }],
            DelegationShape::Cold,
        )?;
        let mut ledger = SetupLedger::new(plan);
        ledger.stop(SetupFailure::Cancelled);
        let mut result = SetupContinuationResult {
            schema_version: 1,
            attempt_id: envelope.attempt_id.clone(),
            action: envelope.action,
            role: envelope.role,
            peer_slot: 0,
            context: envelope.context.clone(),
            native_exe_sha256: None,
            resolved_tools_sha256: None,
            compiler_identity_sha256: None,
            stage_outcomes: ledger.projection(),
            step_outcomes: BoundedVec::new(ledger.assigned_outcomes(SetupExecutor::Peer0))?,
            terminal: SetupResultState::Cancelled,
            failure: Some(SetupFailure::Cancelled),
            publication: SetupPublication::NotPublishable,
            closure: SetupInternalClosure {
                tree: SetupTreeState::Empty,
                workers: SetupWorkerState::Joined,
                output_incomplete: false,
                observed_discarded_chunks: 0,
                observed_discarded_bytes: 0,
                counter_overflow: false,
            },
        };
        let peer = SetupLeasePeer::new(envelope, identity, 0)?;
        SetupLedger::validate_result(&ledger, &result)?;
        SetupLeasePeer::validate_result(&peer, &result, &ledger)?;
        let impossible = SetupContinuationResult {
            peer_slot: 1,
            step_outcomes: BoundedVec::default(),
            stage_outcomes: aggregate(&[]),
            ..result.clone()
        };
        result.peer_slot = 2;
        Ok((
            SetupLedger::validate_result(&ledger, &impossible),
            SetupLedger::validate_result(&ledger, &result),
            SetupLeasePeer::validate_result(&peer, &result, &ledger),
        ))
    });
    assert_eq!(
        checked,
        Ok((
            Err(Error::InvalidState),
            Err(Error::Schema),
            Err(Error::Schema)
        )),
        "an unassigned slot cannot report this evidence"
    );
}
```
