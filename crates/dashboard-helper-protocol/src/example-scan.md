
# Examples

A descriptor alone cannot establish flash readiness.

```rust
use dashboard_helper_protocol::{
    BoundedVec,
    DeviceCapacity,
    DeviceCapacityState,
    DeviceId,
    DeviceScanReport,
    DeviceStatus,
    DeviceSummary,
    Error,
    SessionId,
    Sha256,
    Text,
    Wire as _,
};
let check = DeviceId::new("a".repeat(32)).and_then(|device_id| {
    let device = DeviceSummary {
        device_id,
        descriptor_sha256: Sha256::new("b".repeat(64))?,
        vid: 0x2E8A,
        pid: 0x000F,
        serial: None,
        product: None,
        status: DeviceStatus::DescriptorOnly,
        reason: Text::new("descriptor")?,
        capacity: DeviceCapacity {
            state: DeviceCapacityState::Unverified,
            bytes: None,
            provenance: None,
        },
        flash_ready: true,
    };
    DeviceScanReport {
        schema_version: 1,
        session_id: SessionId::new("c".repeat(32))?,
        complete: true,
        reason: Text::new("")?,
        devices: BoundedVec::new(vec![device])?,
    }
    .validate()
});
assert_eq!(
    check,
    Err(Error::Schema),
    "enumeration cannot establish readiness"
);
```
