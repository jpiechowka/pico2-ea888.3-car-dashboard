# Examples

Bind a validated configuration without stepping the disconnected transport.

```rust
use core::ptr;

use dashboard_config::{default_config, validate};
use dashboard_core::diagnostics::client::TransactionError;
use dashboard_core::diagnostics::service::{
    LinkState,
    OfflinePort,
    PreparedVehicle,
    Profile,
    ReceiveContract,
    Vehicle,
};
use dashboard_core::diagnostics::session::SessionError;
let validated = validate(default_config());
assert!(validated.is_ok(), "default policy");
if let Ok(config) = validated {
    let invalid = Profile {
        responder: 0x7F0,
        receive: ReceiveContract::Unqualified,
    };
    assert!(
        matches!(
            Vehicle::prepare_configured(OfflinePort::disconnected(), invalid, 0, &config),
            Err(SessionError::Client(TransactionError::Address))
        ),
        "invalid responder"
    );
    assert!(
        matches!(
            Vehicle::configured(OfflinePort::disconnected(), invalid, 0, &config),
            Err(SessionError::Client(TransactionError::Address))
        ),
        "invalid owner"
    );
    let prepared = Vehicle::prepare_configured(
        OfflinePort::disconnected(),
        Profile::UNQUALIFIED,
        0,
        &config,
    );
    let admitted = prepared.is_ok_and(|input| {
        let owner = PreparedVehicle::assemble(input);
        owner.link().state == LinkState::Recovering
            && owner
                .configuration()
                .is_some_and(|doc| ptr::eq(doc, ptr::from_ref(&config)))
    });
    assert!(admitted, "recovering with original policy");
    let bound = Vehicle::configured(
        OfflinePort::disconnected(),
        Profile::UNQUALIFIED,
        0,
        &config,
    );
    assert!(
        bound.is_ok_and(|owner| owner.configuration().is_some()),
        "configured directly"
    );
}
```
