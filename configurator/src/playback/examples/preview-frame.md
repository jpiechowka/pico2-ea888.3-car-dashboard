# Examples

A submitted frame retains scratch until its matching completion.

```rust
use dashboard_configurator::editor::Editor;
use dashboard_configurator::preview::{Preview, PreviewError};
use dashboard_configurator::simulator::ControlSimulator;
use dashboard_core::display::pipeline::{BufferId, FrameToken};
let mut preview = Preview::new();
let initial = Editor::try_default();
assert!(initial.is_ok(), "default editor admitted");
if let Ok(editor) = initial {
    assert_eq!(editor.revision().get(), 0, "fresh editor");
    let mut sim = ControlSimulator::new(editor.preview().clone());
    let token = FrameToken {
        buffer: BufferId::First,
        sequence: 1,
    };
    sim.require_frame_completion();
    assert_eq!(preview.pending_frame(), None, "no submission");
    assert!(
        preview.pending_pixels(&sim, token).is_none(),
        "unowned pixels"
    );
    assert_eq!(sim.completed_frame(), None, "no completion yet");
    assert_eq!(
        preview
            .render_simulation_submitted(&mut sim, token)
            .map(<[u8]>::len),
        Ok(307_200),
        "submitted"
    );
    assert_eq!(preview.pending_frame(), Some(token), "retained");
    assert_eq!(
        preview.render_simulation(&sim),
        Err(PreviewError::PendingFrame),
        "protected pixels"
    );
    assert_eq!(
        preview.render_simulation_submitted(&mut sim, token),
        Err(PreviewError::PendingFrame),
        "duplicate"
    );
    assert!(sim.complete_frame(token), "complete once");
    assert_eq!(sim.completed_frame(), Some(token), "matching token");
    assert!(preview.finish_pending(token), "release scratch");
    assert_eq!(preview.pending_frame(), None, "retired");
}
```
