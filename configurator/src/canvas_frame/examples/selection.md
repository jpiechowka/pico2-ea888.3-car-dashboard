# Examples

A selection-only edit can rebind hit targets for already published pixels.

```rust
use dashboard_config::Geometry;
use dashboard_configurator::canvas_frame::{CanvasFrame, PreviewMode, PublishedCanvas};
use dashboard_configurator::editor::{Editor, Selection};
let initial = Editor::try_default();
assert!(initial.is_ok(), "default editor admitted");
if let Ok(mut editor) = initial {
    assert_eq!(editor.revision().get(), 0, "fresh editor");
    let before = CanvasFrame::capture(&editor, PreviewMode::Appearance, Geometry::Landscape);
    let mut canvas = PublishedCanvas::default();
    assert!(
        canvas.publish(before, Ok::<(), &str>(())).is_ok(),
        "published"
    );
    assert!(
        editor
            .select(Selection {
                view: 1,
                widget: Some(1)
            })
            .is_ok(),
        "select the first widget"
    );
    let selected = CanvasFrame::capture(&editor, PreviewMode::Appearance, Geometry::Landscape);
    assert!(!canvas.permits(selected), "new stamp awaits confirmation");
    canvas.selected(before, selected);
    assert!(canvas.permits(selected), "same pixels and new selection");
}
```
