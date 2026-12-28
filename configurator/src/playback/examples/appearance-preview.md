# Examples

Preview the selected scope without committing the captured values.

```rust
use dashboard_configurator::appearance_presets::{
    AppearancePreview,
    AppearanceRequest,
    AppearanceScope,
    AppearanceSession,
};
use dashboard_configurator::editor::{Editor, Selection};
let initial = Editor::try_default();
assert!(initial.is_ok(), "default editor admitted");
if let Ok(mut editor) = initial {
    assert_eq!(editor.revision().get(), 0, "fresh editor");
    assert!(
        editor
            .select(Selection {
                view: 1,
                widget: Some(1)
            })
            .is_ok(),
        "default widget"
    );
    let session = AppearanceSession::default();
    let offer = session.offer(&editor, editor.stamp());
    let selected = offer.request(AppearanceScope::Selected);
    assert!(selected.is_some(), "selected scope available");
    if let Some(request) = selected {
        assert_eq!(
            AppearanceRequest::scope(request),
            AppearanceScope::Selected,
            "bound target"
        );
        assert_eq!(
            Some(AppearanceRequest::snapshot(request)),
            offer.snapshot(),
            "captured source"
        );
        let summary = editor.appearance_preview(request);
        assert_eq!(
            summary.map(|preview: AppearancePreview| preview.target_count),
            Ok(1),
            "one destination"
        );
    }
}
```
