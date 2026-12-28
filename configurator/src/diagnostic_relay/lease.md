# Examples

```rust
use dashboard_configurator::diagnostic_relay::{Lease, Queue};
use dashboard_configurator::events::{Category, EventInput, EventSink, EventStore, Severity};
use dashboard_configurator::workspace::Workspace;
let mut queue = Queue::default();
let mut store = EventStore::default();
let stored_receipt = EventSink::record(
    &mut store,
    EventInput {
        category: Category::Storage,
        severity: Severity::Warn,
        code: "storage.failed",
        subject: None,
        message: "private",
        elapsed_ms: 7,
        wall_clock_ms: None,
    },
);
assert!(stored_receipt.is_ok(), "record admitted");
if let Ok(receipt) = stored_receipt {
    let stored_event = store.get(receipt.seq);
    assert!(stored_event.is_some(), "warning available");
    if let Some(event) = stored_event {
        assert!(queue.synchronize(Some(1), true), "connected");
        queue.offer(event, 9, Workspace::Views, 0);
        let transfer: Option<(Lease, Vec<u8>)> = queue.begin();
        assert!(transfer.is_some(), "warning available");
        if let Some((lease, _)) = transfer {
            assert_eq!(Lease::id(lease), 1_u64, "first dispatch");
            assert_eq!(Lease::epoch(lease), 1_u64, "helper epoch");
            assert_eq!(Lease::count(lease), 1, "single event");
            assert!(queue.busy(), "outstanding transfer");
            assert!(queue.begin().is_none(), "no concurrent lease");
            assert!(queue.settle(lease, None), "uncertain delivery accounted");
            assert_eq!(queue.dropped(), 1, "never replayed");
        }
    }
}
```
