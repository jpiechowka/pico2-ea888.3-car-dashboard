
# Examples

A handshake at the exact deadline succeeds. Owner loss then permanently retires the peer.
All inputs below are synthetic. Real identities and fresh nonces come from the trusted owner.

```rust
use dashboard_helper_protocol::setup::{
    DelegationShape,
    Nonce,
    SetupAction,
    SetupAssignment,
    SetupCommand,
    SetupDirection,
    SetupExecutor,
    SetupFailure,
    SetupInputContext,
    SetupLeaseEnvelope,
    SetupLeaseFrame,
    SetupLeaseMessage,
    SetupLeasePeer,
    SetupLedger,
    SetupPeerIdentity,
    SetupPlan,
    SetupRole,
    SetupStepId,
};
use dashboard_helper_protocol::{AttemptId, Error, FileId128, SetupStage, Sha256, ToolId};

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
    let retired = association().and_then(|(envelope, identity)| {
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
        let hello = SetupLeaseFrame {
            schema_version: 1,
            attempt_id: envelope.attempt_id.clone(),
            peer_slot: 0,
            message_no: 1,
            context_sha256: envelope.context.context_sha256.clone(),
            body: SetupLeaseMessage::Hello {
                nonce: envelope.nonce.clone(),
                peer: identity.clone(),
            },
        };
        let mut peer = SetupLeasePeer::new(envelope, identity, 0)?;
        SetupLeasePeer::accept(
            &mut peer,
            SetupDirection::PeerToOwner,
            &hello,
            15_000,
            &mut ledger,
        )?;
        SetupLeasePeer::owner_lost(&mut peer, &mut ledger);
        let late = SetupLeasePeer::accept(
            &mut peer,
            SetupDirection::PeerToOwner,
            &hello,
            15_001,
            &mut ledger,
        );
        Ok((SetupLeasePeer::closed(&peer), ledger.stop_cause(), late))
    });
    assert_eq!(
        retired,
        Ok((true, Some(SetupFailure::OwnerLost), Err(Error::Closed))),
        "owner loss retires an admitted peer"
    );
}
```
