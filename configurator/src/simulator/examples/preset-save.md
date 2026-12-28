# Examples

A save must still match storage immediately before writing. Simulate a successful write and a late duplicate.

```rust
use dashboard_configurator::appearance_presets::{PresetError, PresetSaveRequest, PresetStore};
let mut store = PresetStore::restore(Ok(None));
let pending = store.begin_save();
assert!(pending.is_ok(), "trusted empty baseline");
if let Ok(request) = pending {
    assert!(store.save_is_current(&request), "sole request");
    assert_eq!(
        PresetSaveRequest::json(&request),
        r#"{"version":1,"records":[]}"#,
        "frozen bytes"
    );
    assert_eq!(
        store.check_write(&request, Some("changed")),
        Err(PresetError::Conflict),
        "changed"
    );
    assert_eq!(
        store.check_write(&request, None),
        Ok(()),
        "baseline matches"
    );
    assert_eq!(store.finish_save(&request, Ok(())), Ok(()), "settle");
    assert_eq!(
        store.finish_save(&request, Ok(())),
        Err(PresetError::Stale),
        "duplicate"
    );
}
store.observe(Ok(None));
assert!(
    matches!(store.begin_save(), Err(PresetError::Conflict)),
    "external removal"
);
```
