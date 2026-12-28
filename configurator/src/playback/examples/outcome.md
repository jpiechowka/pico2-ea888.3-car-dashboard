# Examples

A numeric failure does not display the typed payload.

```rust
use dashboard_configurator::simulator::InputOutcome;
let outcome = InputOutcome::NotFinite;
assert_eq!(
    outcome.label(),
    "Ordinary input must be finite",
    "finite values only"
);
```
