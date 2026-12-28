# Examples

Exported status identifies the exhausted counter even when no new permits can be issued.

```rust
use dashboard_configurator::timing::{TraceExhaustion, TraceStatus};
let state = TraceStatus::Exhausted(TraceExhaustion::RunIdentity);
assert_eq!(
    serde_json::to_string(&state).map_err(|error| error.to_string()),
    Ok(String::from("{\"Exhausted\":\"RunIdentity\"}")),
    "run counter diagnostic"
);
```
