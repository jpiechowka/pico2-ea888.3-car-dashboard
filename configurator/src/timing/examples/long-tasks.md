# Examples

The first valid observation beyond capacity increments the drop counter.

```rust
use dashboard_configurator::timing::{TraceCapture, TraceError};
let mut trace = TraceCapture::default();
assert_eq!(trace.start(0.0), Ok(()), "open a capture");
assert_eq!(
    trace.record_long_task(1.0, -1.0),
    Err(TraceError::InvalidTime),
    "invalid duration"
);
for start in 0_u16..=512 {
    assert_eq!(
        trace.record_long_task(f64::from(start), 50.0),
        Ok(()),
        "valid long task"
    );
}
assert_eq!(trace.long_tasks().len(), 512, "retained limit");
assert_eq!(trace.dropped().value, 1, "one omitted observation");
```
