
# Examples

Counter text must use canonical decimal spelling.

```rust
use dashboard_helper_protocol::diagnostics::{Category, Code, Event, Severity, Workspace};
use dashboard_helper_protocol::{Error, Text};
let result = Text::new("01").and_then(|counter| {
    let event = Event {
        severity: Severity::Warn,
        category: Category::Storage,
        workspace: Workspace::Views,
        code: Code::StorageConflict,
        sequence: counter,
        client_elapsed_ms: Text::new("10")?,
        accepted_revision: Text::new("1")?,
    };
    Event::validate(&event)
});
assert_eq!(
    result,
    Err(Error::Schema),
    "sequence numbers cannot have leading zeros"
);
```
