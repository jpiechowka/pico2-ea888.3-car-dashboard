# Examples

Record access requires a current version and names are unique.

```rust
use dashboard_config::default_config;
use dashboard_configurator::appearance_presets::{
    AppearanceSnapshot,
    PresetError,
    PresetRecord,
    PresetStore,
    PresetVersion,
};
let defaults = default_config();
let first = defaults.widgets.first();
assert!(first.is_some(), "default widget");
if let Some(widget) = first {
    let snapshot = AppearanceSnapshot::from_widget(widget);
    let mut store = PresetStore::restore(Ok(None));
    let prior = store.version();
    assert_eq!(store.add("Night", snapshot), Ok(()), "first record");
    assert!(!PresetVersion::eq(&prior, &store.version()), "new version");
    assert_eq!(
        store.add("Night", snapshot),
        Err(PresetError::DuplicateName),
        "duplicate"
    );
    assert_eq!(
        store.record(prior, 0),
        Err(PresetError::Stale),
        "old version"
    );
    assert_eq!(
        store
            .record(store.version(), 0)
            .map(|entry: &PresetRecord| PresetRecord::name(entry).len()),
        Ok(5),
        "exact name length"
    );
    let current = store.record(store.version(), 0);
    assert!(current.is_ok(), "current record available");
    if let Ok(record) = current {
        assert_eq!(
            PresetRecord::snapshot(record),
            snapshot,
            "captured appearance"
        );
    }
    assert_eq!(store.records().len(), 1, "one record");
}
```
