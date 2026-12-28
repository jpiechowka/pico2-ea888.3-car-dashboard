# Examples

A selection-only edit can rebind hit targets for already published pixels.

```rust
use dashboard_config::Geometry;
use dashboard_configurator::canvas_frame::{CanvasFrame, PreviewMode, PublishedCanvas};
use dashboard_configurator::editor::{Editor, Selection};
let mut editor = Editor::default();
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
```
