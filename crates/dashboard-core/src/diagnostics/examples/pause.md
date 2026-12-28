# Examples

An idle software port can confirm a park in one pass. No request goes on the wire.

```rust
use core::task::{Context, Waker};

use dashboard_core::diagnostics::service::{OfflinePort, PauseError, Profile, Vehicle};
let mut cx = Context::from_waker(Waker::noop());
let result = Vehicle::new(OfflinePort::new(&[], &mut []), Profile::UNQUALIFIED, 0);
assert!(result.is_ok(), "valid address");
if let Ok(mut owner) = result {
    assert_eq!(
        Vehicle::resume(&mut owner, 0),
        Err(PauseError::State),
        "not parked"
    );
    assert_eq!(Vehicle::request_pause(&mut owner, 1), Ok(()), "begin drain");
    assert_eq!(
        Vehicle::request_pause(&mut owner, 1),
        Err(PauseError::State),
        "already draining"
    );
    assert!(!Vehicle::paused(&owner), "idle must be observed");
    let parked = {
        Vehicle::step(&mut owner, &mut cx, 2);
        owner.paused()
    };
    assert!(parked, "drained and parked");
    assert_eq!(
        Vehicle::resume(&mut owner, 3),
        Ok(()),
        "resume into recovery"
    );
    let quiet = {
        Vehicle::step_with_warning(&mut owner, &mut cx, 4, None);
        owner.link().handshakes_started
    };
    assert_eq!(quiet, 1, "fresh quiet guard");
}
```
