# Examples

A callback requires both a source and the captured editor lineage. Retirement revokes it.

```rust
use dashboard_configurator::editor::Editor;
use dashboard_configurator::simulator::{CallbackGate, CallbackToken, ControlSimulator};
let editor = Editor::default();
let sim = ControlSimulator::new(editor.preview().clone());
let source = sim.source_key();
let key = editor.accepted_config_key();
let mut gate = CallbackGate::new();
assert!(gate.capture(None).is_none(), "no source");
assert!(
    gate.capture_for_editor(None, key).is_none(),
    "editor alone is insufficient"
);
let captured = gate.capture_for_editor(source, key);
assert!(matches!(captured, Some(CallbackToken { .. })), "issued");
if let Some(token) = captured {
    assert!(
        gate.is_current_for_editor(token, source, key),
        "matching editor"
    );
    assert!(gate.is_current(token, source), "live callback");
    gate.retire();
    assert!(!gate.is_current(token, source), "retired");
}
```
