# Examples

Replacement retains the name and invalidates the old removal token.

```rust
use dashboard_config::default_config;
use dashboard_configurator::appearance_presets::{
    AppearanceSnapshot,
    PresetError,
    PresetStore,
};
let defaults = default_config();
let first = defaults.widgets.first();
assert!(first.is_some(), "default widget");
if let Some(widget) = first {
    let snapshot = AppearanceSnapshot::from_widget(widget);
    let mut store = PresetStore::restore(Ok(None));
    assert_eq!(store.add("Day", snapshot), Ok(()), "inserted");
    let prior = store.version();
    assert_eq!(
        store.replace(prior, 1, snapshot),
        Err(PresetError::Index),
        "no second record"
    );
    assert_eq!(store.replace(prior, 0, snapshot), Ok(()), "existing record");
    assert_eq!(
        store.remove(prior, 0),
        Err(PresetError::Stale),
        "old version"
    );
    assert_eq!(store.remove(store.version(), 0), Ok(()), "removed");
    assert!(store.records().is_empty(), "empty again");
}
```
