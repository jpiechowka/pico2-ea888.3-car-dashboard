# Examples

Only complete version-one files can replace a collection. The bounded empty store always serializes.

```rust
use dashboard_configurator::appearance_presets::{PresetError, PresetStore};
let mut store = PresetStore::restore(Ok(None));
let file = r#"{"version":1,"records":[]}"#;
assert_eq!(store.export().as_deref(), Ok(file), "empty file");
assert_eq!(store.import(file), Ok(()), "current schema");
assert_eq!(
    store.import("{"),
    Err(PresetError::InvalidData),
    "truncated"
);
assert_eq!(
    store.reload(Ok(Some(String::from("{")))),
    Err(PresetError::InvalidData),
    "invalid observation"
);
assert_eq!(store.reload(Ok(None)), Ok(()), "storage cleared");
```
