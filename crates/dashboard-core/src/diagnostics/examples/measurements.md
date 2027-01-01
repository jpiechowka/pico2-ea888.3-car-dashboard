# Examples

The offline owner preserves reset identity and rejects an unobserved warning.

```rust
use dashboard_core::diagnostics::service::{OfflinePort, Profile, Vehicle};
use dashboard_core::warning_state::WarningCommand;
let request = WarningCommand {
    request_id: 4,
    run_id: 1,
    observed_event_serial: 1,
    rules: 5,
};
let result = Vehicle::new(OfflinePort::disconnected(), Profile::UNQUALIFIED, 0);
assert!(result.is_ok(), "valid responder");
if let Ok(mut owner) = result {
    let first = owner.publication_identity();
    assert!(Vehicle::reset_statistics(&mut owner, 7), "fresh reset");
    assert_ne!(owner.publication_identity(), first, "reset invalidates the proof");
    assert_eq!(
        owner.publication_identity(),
        owner.snapshot().publication_identity(),
        "snapshot includes the reset"
    );
    assert!(!Vehicle::reset_statistics(&mut owner, 7), "duplicate");
    assert_eq!(
        Vehicle::snapshot(&owner).reset_generation(),
        7,
        "recorded generation"
    );
    let receipt = Vehicle::apply_warning_command(&mut owner, request, 5);
    assert_eq!(
        (receipt.accepted, receipt.rejected),
        (0, 5),
        "no active rules"
    );
}
```
