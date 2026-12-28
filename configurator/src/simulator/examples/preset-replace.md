# Examples

Read failures revoke outstanding saves. A callback arriving after cancellation cannot record another failure.

```rust
use dashboard_configurator::appearance_presets::{MAX_PRESET_BYTES, PresetError, PresetStore};
use dashboard_configurator::editor::StorageFailure;
let mut store = PresetStore::restore(Ok(None));
let huge = "a".repeat(MAX_PRESET_BYTES.saturating_add(1));
assert!(
    matches!(store.begin_replace(Some(&huge)), Err(PresetError::TooLarge)),
    "oversized baseline"
);
assert!(
    matches!(
        store.begin_replace_observation(Err(StorageFailure::Unavailable)),
        Err(PresetError::Storage(StorageFailure::Unavailable))
    ),
    "read failure"
);
let request = store.begin_replace(None);
assert!(request.is_ok(), "fresh baseline");
if let Ok(active) = request {
    store.cancel();
    assert!(!store.reject_lock(&active), "cancelled");
}
```
