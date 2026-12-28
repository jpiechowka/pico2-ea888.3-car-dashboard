# Examples

A clean selection makes the widget a source and destination. Before selection there is no portable value.

```rust
use dashboard_configurator::appearance_presets::{
    AppearanceOffer,
    AppearanceScope,
    AppearanceSession,
};
use dashboard_configurator::editor::{Editor, Selection};
let initial = Editor::try_default();
assert!(initial.is_ok(), "default editor admitted");
if let Ok(mut editor) = initial {
    assert_eq!(editor.revision().get(), 0, "fresh editor");
    let session = AppearanceSession::default();
    let empty = session.offer(&editor, editor.stamp());
    assert!(AppearanceOffer::snapshot(empty).is_none(), "no selection");
    assert!(
        AppearanceOffer::copy_request(empty).is_none(),
        "no authority"
    );
    assert!(
        AppearanceOffer::request(empty, AppearanceScope::Selected).is_none(),
        "no target"
    );
    assert!(
        editor
            .select(Selection {
                view: 1,
                widget: Some(1)
            })
            .is_ok(),
        "select"
    );
    let offer = session.offer(&editor, editor.stamp());
    assert!(
        AppearanceOffer::copy_request(offer).is_some(),
        "current selection"
    );
}
```
