# Examples

A failed canvas write invalidates hit testing, even when the previous image is retained.

```rust
use dashboard_config::Geometry;
use dashboard_configurator::canvas_frame::{CanvasFrame, PreviewMode, PublishedCanvas};
use dashboard_configurator::editor::Editor;
let initial = Editor::try_default();
assert!(initial.is_ok(), "default editor admitted");
if let Ok(editor) = initial {
    assert_eq!(editor.revision().get(), 0, "fresh editor");
    let frame = CanvasFrame::capture(&editor, PreviewMode::Appearance, Geometry::Landscape);
    let mut canvas = PublishedCanvas::default();
    assert!(!canvas.permits(frame), "metadata is not a write receipt");
    assert_eq!(
        canvas.publish(frame, Ok::<(), &str>(())),
        Ok(()),
        "published"
    );
    assert!(canvas.permits(frame), "appearance is interactive");
    canvas.fail();
    assert!(!canvas.permits(frame), "drawing failed");
    let newer = CanvasFrame::capture(&editor, PreviewMode::Simulation, Geometry::Landscape);
    assert_eq!(
        canvas.publish(newer, Err("no context")),
        Err("no context"),
        "retain the failure"
    );
    assert!(!canvas.permits(frame), "old pixels stay blocked");
}
```
