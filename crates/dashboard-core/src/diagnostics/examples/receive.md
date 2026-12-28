# Examples

A disconnected endpoint reports a fault even before any poll.

```rust
use dashboard_core::diagnostics::service::{IoError, OfflinePort, Port};
let clean = OfflinePort::new(&[], &mut []);
let broken = OfflinePort::disconnected();
assert_eq!(Port::rx_error(&clean), None, "no fault yet");
assert_eq!(
    Port::rx_error(&broken),
    Some(IoError::Other),
    "disconnected"
);
```
