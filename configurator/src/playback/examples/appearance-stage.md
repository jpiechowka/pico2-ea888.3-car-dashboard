# Examples

Closing the preview retires the captured offer and makes a duplicate close stale.

```rust
use dashboard_configurator::appearance_presets::{
    AppearanceScope,
    AppearanceSession,
    PresetError,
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
    let mut session = AppearanceSession::default();
    let offer = session.offer(&editor, editor.stamp());
    assert!(session.request().is_none(), "no preview");
    let selected = offer.request(AppearanceScope::Selected);
    assert!(selected.is_some(), "selected");
    if let Some(request) = selected {
        assert_eq!(session.stage(request, offer), Ok(()), "preview staged");
        assert_eq!(session.request(), Some(request), "bound preview");
        assert_eq!(
            session.close_preview(request, offer),
            Ok(AppearanceScope::Selected),
            "focus scope"
        );
        assert!(!session.can_return_focus(offer), "old event retired");
        assert_eq!(
            session.close_preview(request, offer),
            Err(PresetError::Stale),
            "closed"
        );
        assert_eq!(
            session.stage(request, offer),
            Err(PresetError::Stale),
            "expired offer"
        );
    }
}
```
