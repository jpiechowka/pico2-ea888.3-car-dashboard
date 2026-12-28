# Examples

Changing the palette retires a captured offer. Choice generation exhaustion requires a fresh session.

```rust
use dashboard_configurator::appearance_presets::{
    AppearanceSession,
    AppearanceSource,
    ColorPalette,
    PresetError,
};
use dashboard_configurator::editor::Editor;
let initial = Editor::try_default();
assert!(initial.is_ok(), "default editor admitted");
if let Ok(editor) = initial {
    assert_eq!(editor.revision().get(), 0, "fresh editor");
    let mut session = AppearanceSession::default();
    let first = session.offer(&editor, editor.stamp());
    assert_eq!(
        session.source(),
        AppearanceSource::Selected,
        "initial choice"
    );
    assert_eq!(session.palette(), None, "no override");
    assert_ne!(
        session.choose(AppearanceSource::Copied, Some(ColorPalette::RedAccent)),
        Err(PresetError::Exhausted),
        "choice generation available"
    );
    assert!(!session.is_current(first), "previous offer stale");
    let active = session.offer(&editor, editor.stamp());
    assert_ne!(
        session.cancel(),
        Err(PresetError::Exhausted),
        "cancellation generation available"
    );
    assert!(!session.is_current(active), "close without applying");
    assert_eq!(
        session.palette(),
        Some(ColorPalette::RedAccent),
        "choice retained"
    );
}
```
