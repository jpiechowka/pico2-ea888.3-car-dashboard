
# Examples

The envelope counts toward the record budget. Its slot cannot be reused.
All inputs below are synthetic. Real identities and fresh nonces come from the trusted owner.

```rust
use dashboard_helper_protocol::setup::{
    DelegationShape,
    Nonce,
    SetupAction,
    SetupInputContext,
    SetupLeaseEnvelope,
    SetupLeasePeer,
    SetupLeasePeers,
    SetupPeerIdentity,
    SetupRole,
};
use dashboard_helper_protocol::{AttemptId, Error, FileId128, Sha256};

let fixture = Sha256::new("0".repeat(64)).and_then(|digest| {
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
});
let registration = fixture.and_then(|(envelope, identity)| {
    let mut peers = SetupLeasePeers::new(DelegationShape::Cold);
    SetupLeasePeers::register(&mut peers, envelope.clone(), identity.clone(), 0)?;
    let records = SetupLeasePeer::counts(peers.peer_mut(0)?).0;
    let duplicate =
        SetupLeasePeers::register(&mut peers, envelope.clone(), identity.clone(), 0);
    let invalid = SetupLeasePeer::new(envelope, SetupPeerIdentity { pid: 0, ..identity }, 0);
    Ok((records, duplicate, invalid.is_err()))
});
assert!(
    matches!(registration, Ok((1, Err(Error::Bounds), true))),
    "one envelope, no slot reuse and no zero PID"
);
```
