# Examples

Pending JSON blocks exports even if its text equals the last accepted document. The cached measurement stays explicitly historical.

```rust
use dashboard_configurator::editor::{ActionBlock, Editor, EditorError};
use dashboard_configurator::resources::{ResourceAvailability, ResourceCache, ResourceReport};
let initial = Editor::try_default();
assert!(initial.is_ok(), "default editor admitted");
if let Ok(mut editor) = initial {
    assert_eq!(editor.revision().get(), 0, "fresh editor");
    let mut cache = ResourceCache::default();
    let measured: Result<ResourceReport, _> = cache.inspect(&editor);
    assert_eq!(
        measured.map(|row| row.availability),
        Ok(ResourceAvailability::Current),
        "ready"
    );
    let pending = editor.open_json().and_then(|handle| {
        let text = editor.export_json()?;
        editor.set_json_text(handle, text)
    });
    assert!(pending.is_ok(), "pending draft");
    let historical = cache.inspect(&editor);
    assert!(
        !matches!(historical, Err(EditorError::JsonPending)),
        "inspection is still allowed"
    );
    assert_eq!(
        historical.map(|row| row.availability),
        Ok(ResourceAvailability::LastAccepted(ActionBlock::JsonPending)),
        "never reuse as current"
    );
}
```
