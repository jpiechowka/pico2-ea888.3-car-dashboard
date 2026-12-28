# Examples

A disconnected port can be assembled without I/O. Invalid addressing fails before assembly.

```rust
use dashboard_core::diagnostics::client::TransactionError;
use dashboard_core::diagnostics::service::{
    LinkSnapshot,
    LinkState,
    OfflinePort,
    Profile,
    ReceiveContract,
    Vehicle,
};
use dashboard_core::diagnostics::session::SessionError;
let profile = Profile {
    responder: 0x7E7,
    receive: ReceiveContract::Unqualified,
};
assert!(
    matches!(
        Vehicle::new(OfflinePort::disconnected(), profile, 0),
        Err(SessionError::Client(TransactionError::Address))
    ),
    "not a response ID"
);
let ready = Vehicle::new(OfflinePort::disconnected(), Profile::UNQUALIFIED, 0);
assert!(ready.is_ok(), "observe-only profile");
if let Ok(owner) = ready {
    let link: LinkSnapshot = Vehicle::link(&owner);
    assert_eq!(link.state, LinkState::Recovering, "no handshake yet");
    assert_eq!(Vehicle::raw(&owner).count(), 0, "no records");
    assert_eq!(Vehicle::telemetry(&owner).ecu, 0x7E8, "responder");
    assert!(
        Vehicle::configuration(&owner).is_none(),
        "no configuration bound"
    );
}
```
