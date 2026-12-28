# Examples

Even the same validated policy starts a fresh source lifetime.

```rust
use dashboard_configurator::editor::Editor;
use dashboard_configurator::simulator::{ControlSimulator, SAMPLE_START_MS, SourceSessionKey};
let initial = Editor::try_default();
assert!(initial.is_ok(), "default editor admitted");
if let Ok(editor) = initial {
    assert_eq!(editor.revision().get(), 0, "fresh editor");
    let mut sim = ControlSimulator::new(editor.preview().clone());
    let before = sim.source_key();
    assert_eq!(
        sim.source_key().is_none(),
        sim.source_epoch().is_none(),
        "issuance failure disables both callback and source epoch"
    );
    assert!(
        matches!(before, Some(SourceSessionKey { .. })),
        "initial source"
    );
    assert_eq!(sim.source_epoch(), Some(0), "first generation");
    sim.restart(editor.preview().clone());
    assert_ne!(
        sim.source_key(),
        before,
        "pending pixels cannot cross owners"
    );
    assert_eq!(sim.source_epoch(), Some(1), "next generation");
    assert_eq!(sim.now_ms(), SAMPLE_START_MS, "sample origin");
    assert_eq!(
        sim.config().config().boot_view,
        editor.preview().config().boot_view,
        "same policy"
    );
}
```
