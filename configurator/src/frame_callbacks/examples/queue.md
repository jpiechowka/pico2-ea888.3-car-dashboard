# Examples

Reserve before scheduling and explicitly return rejected handles. Retirement cancels completion before appearance.

```rust
use dashboard_configurator::frame_callbacks::{DrawRequest, FrameCallbacks};
let mut queue = FrameCallbacks::new();
let first: Option<DrawRequest> = queue.queue_appearance();
assert!(first.is_some(), "first reservation");
assert_eq!(queue.queue_appearance(), None, "one slot");
if let Some(request) = first {
    assert_eq!(
        queue.set_appearance_handle(request, 7_u8),
        Ok(()),
        "installed"
    );
    assert_eq!(
        queue.set_appearance_handle(request, 8_u8),
        Err(8_u8),
        "caller still owns this handle"
    );
    assert!(queue.gate().capture(None).is_none(), "no source");
    assert!(queue.completion_mut().is_none(), "completion starts vacant");
    *queue.completion_mut() = Some(6_u8);
    assert!(queue.has_completion(), "completion installed");
    let mut cancelled = Vec::new();
    queue.retire(|handle| cancelled.push(handle));
    assert_eq!(cancelled, [6_u8, 7_u8], "both installed handles released");
    assert!(!queue.finish_appearance(request), "late delivery");
    assert!(queue.queue_appearance().is_some(), "slot available");
}
```
