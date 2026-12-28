# Examples

A diagnostic render uses accepted timed inputs. Neither inspection path can replace retained pixels.

```rust
use dashboard_config::default_config;
use dashboard_configurator::diagnostic::Draft;
use dashboard_configurator::editor::{Editor, EditorError};
use dashboard_configurator::preview::{Preview, PreviewError, PreviewOptions};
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
    let mut candidate = default_config();
    candidate.views.clear();
    let draft = Draft {
        config: candidate,
        raw: Vec::new(),
        error: EditorError::InvalidDraft,
    };
    let view = sim.config().config().boot_view;
    assert_eq!(
        preview
            .render_diagnostic(sim.config(), &draft, view, PreviewOptions::default())
            .map(<[u8]>::len),
        Ok(307_200),
        "watermarked scratch"
    );
    assert!(
        preview.render_simulation_submitted(&mut sim, token).is_ok(),
        "frame retained"
    );
    assert_eq!(
        preview.render_diagnostic(sim.config(), &draft, view, PreviewOptions::default()),
        Err(PreviewError::PendingFrame),
        "retained"
    );
    assert_eq!(
        preview.render_inspection(&sim, None),
        Err(PreviewError::PendingFrame),
        "no overwrite"
    );
}
```
