# Examples

A completed render consumes its permit. Reusing the permit cannot append another sample.

```rust
use dashboard_configurator::timing::{TraceCapture, TraceError, TracePermit, TraceSample};
let mut trace = TraceCapture::default();
assert_eq!(trace.start(0.0), Ok(()), "start a run");
let input: Result<TracePermit, _> = trace.begin(5.0);
assert!(input.is_ok(), "valid input");
if let Ok(mut permit) = input {
    let sample = TraceSample {
        input_ms: 5.0,
        canvas_ms: 6.0,
        presentation_boundary_ms: 12.0,
        render_ms: 1.0,
        widgets: 2,
        views: 1,
        warning_preview: false,
    };
    assert_eq!(trace.in_flight(), 1, "one outstanding render");
    assert_eq!(
        trace.finish(&mut permit, sample),
        Ok(()),
        "submit one render"
    );
    assert_eq!(
        trace.finish(&mut permit, sample),
        Err(TraceError::StalePermit),
        "no replay"
    );
    assert_eq!(
        trace.abandon(&mut permit),
        Err(TraceError::StalePermit),
        "already consumed"
    );
    assert_eq!(trace.in_flight(), 0, "nothing remains outstanding");
    assert_eq!(
        trace.samples().len(),
        1,
        "only the first submission survives"
    );
}
```
