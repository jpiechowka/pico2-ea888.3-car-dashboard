# Examples

A failed time preflight leaves the previous image intact.

```rust
use dashboard_configurator::editor::Editor;
use dashboard_configurator::preview::{Preview, PreviewError, PreviewOptions};
let mut preview = Preview::new();
let initial = Editor::try_default();
assert!(initial.is_ok(), "default editor admitted");
if let Ok(editor) = initial {
    assert_eq!(editor.revision().get(), 0, "fresh editor");
    let config = editor.preview();
    let view = config.config().boot_view;
    let options = PreviewOptions::default();
    assert_eq!(
        preview.render(config, view, options).map(<[u8]>::len),
        Ok(307_200),
        "complete canvas"
    );
    let previous = preview.rendered_at_ms();
    let late = PreviewOptions {
        sample_ms: u64::MAX,
        ..options
    };
    assert_eq!(
        preview.render_appearance(config, view, late),
        Err(PreviewError::TimeOverflow),
        "no history room"
    );
    assert_eq!(
        preview.render(config, 255, options),
        Err(PreviewError::UnknownView(255)),
        "unknown view"
    );
    assert_eq!(preview.rendered_at_ms(), previous, "previous time retained");
}
```
