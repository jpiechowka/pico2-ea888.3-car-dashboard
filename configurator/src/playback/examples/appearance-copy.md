# Examples

Reject excessive precision before replacing the clipboard.

```rust
use dashboard_config::default_config;
use dashboard_configurator::appearance_presets::{AppearanceSession, AppearanceSnapshot};
let defaults = default_config();
let first = defaults.widgets.first();
assert!(first.is_some(), "default widget");
if let Some(widget) = first {
    let snapshot = AppearanceSnapshot::from_widget(widget);
    let mut session = AppearanceSession::default();
    assert_eq!(session.copy(snapshot), Ok(()), "admitted");
    let mut invalid = snapshot;
    invalid.decimals = 4;
    assert!(session.copy(invalid).is_err(), "invalid clipboard");
}
```
