# Examples

A storage change blocks ordinary saves while retaining memory state.

```rust
use dashboard_configurator::appearance_presets::{PresetError, PresetStatus, PresetStore};
let mut store = PresetStore::restore(Ok(None));
assert_eq!(store.status(), PresetStatus::Empty, "absent storage");
store.observe(Ok(Some(String::from("{}"))));
assert_eq!(store.status(), PresetStatus::Conflict, "different baseline");
assert_eq!(
    PresetError::Stale.message(),
    "Presets changed; refresh this action",
    "retired action"
);
```
