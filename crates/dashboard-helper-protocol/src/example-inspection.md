
# Examples

A size estimate can accompany an inspection while capacity remains unverified.

```rust
use dashboard_helper_protocol::{
    BootselFacts,
    DeviceCapacity,
    DeviceCapacityState,
    DeviceId,
    DeviceInspection,
    SessionId,
    Sha256,
    Text,
    Wire as _,
};
let check = DeviceId::new("a".repeat(32)).and_then(|device_id| {
    let facts = BootselFacts {
        revision: Text::new("A2")?,
        chip_id: Text::new("0x0123456789abcdef")?,
        boot_random: Text::new("00000000:11111111:22222222:33333333")?,
        available_cpus: Text::new("ARM")?,
        secure_boot: false,
        debug_enabled: true,
        secure_debug_enabled: true,
        unpartitioned_families: Text::new("")?,
        flash_size_estimate: Some(0x0040_0000),
    };
    DeviceInspection {
        session_id: SessionId::new("b".repeat(32))?,
        device_id,
        descriptor_sha256: Sha256::new("c".repeat(64))?,
        complete: true,
        facts: Some(facts),
        information_sha256: Some(Sha256::new("d".repeat(64))?),
        reason: Text::new("")?,
        capacity: DeviceCapacity {
            state: DeviceCapacityState::Unverified,
            bytes: None,
            provenance: None,
        },
        flash_ready: false,
    }
    .validate()
});
assert_eq!(
    check,
    Ok(()),
    "a size estimate may coexist with unverified capacity"
);
```
