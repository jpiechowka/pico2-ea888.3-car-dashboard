# Examples

A stopped interval admits late evidence at its endpoint, but no later input.

```rust
use dashboard_configurator::timing::{TraceCapture, TraceError, TraceStatus};
let mut trace = TraceCapture::default();
assert_eq!(
    trace.start(-1.0),
    Err(TraceError::InvalidTime),
    "reject a negative origin"
);
assert_eq!(trace.start(20.0), Ok(()), "open the interval");
assert_eq!(
    trace.stop(f64::NAN),
    Err(TraceError::InvalidTime),
    "invalid stop"
);
assert_eq!(trace.status(), TraceStatus::Recording, "still recording");
assert_eq!(trace.stop(30.0), Ok(()), "stop");
assert!(
    matches!(trace.begin(31.0), Err(TraceError::OutsideRun)),
    "outside the interval"
);
let admitted = trace.begin(30.0);
assert!(admitted.is_ok(), "inclusive endpoint");
if let Ok(mut permit) = admitted {
    assert_eq!(trace.abandon(&mut permit), Ok(()), "retire the late input");
}
```
