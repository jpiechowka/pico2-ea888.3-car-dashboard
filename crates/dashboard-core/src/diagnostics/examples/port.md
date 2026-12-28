# Examples

Replay one receive prefix, capture a shorter transmit prefix and check disconnected behavior. No poll waits for a wakeup.

```rust
use core::task::{Context, Poll, Waker};

use dashboard_core::diagnostics::service::{IoError, OfflinePort, Port};
let mut cx = Context::from_waker(Waker::noop());
let mut output = [0; 2];
let mut port = OfflinePort::new(b"OK", &mut output);
let mut bytes = [0; 2];
assert_eq!(
    Port::poll_read(&mut port, &mut cx, &mut bytes),
    Poll::Ready(Ok(2)),
    "transcript"
);
assert_eq!(&bytes, b"OK", "exact bytes");
assert_eq!(
    Port::poll_read(&mut port, &mut cx, &mut bytes),
    Poll::Ready(Err(IoError::Other)),
    "exhausted"
);
assert_eq!(
    Port::poll_write(&mut port, &mut cx, b"AT\r"),
    Poll::Ready(Ok(2)),
    "partial write"
);
assert_eq!(
    Port::poll_write(&mut port, &mut cx, b"\r"),
    Poll::Ready(Err(IoError::Other)),
    "output full"
);
assert_eq!(
    Port::poll_flush(&mut port, &mut cx),
    Poll::Ready(Ok(())),
    "immediate flush"
);
assert!(!Port::busy(&port), "no pending hardware transfer");
assert_eq!(Port::discard_rx(&mut port), Ok(()), "clear receive fault");
assert_eq!(&output, b"AT", "accepted prefix");
let mut offline = OfflinePort::disconnected();
assert_eq!(
    Port::poll_flush(&mut offline, &mut cx),
    Poll::Ready(Err(IoError::Other)),
    "disconnected"
);
assert_eq!(
    Port::discard_rx(&mut offline),
    Err(IoError::Other),
    "discard failed"
);
```
