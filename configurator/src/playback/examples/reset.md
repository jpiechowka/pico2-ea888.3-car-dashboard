# Examples

A default reset request requires the current reset identity.

```rust
use dashboard_config::ButtonId;
use dashboard_configurator::editor::Editor;
use dashboard_configurator::simulator::ControlSimulator;
let editor = Editor::default();
let mut sim = ControlSimulator::new(editor.preview().clone());
assert_eq!(sim.pending_reset_token(), None, "no reset");
sim.tap(ButtonId::BGp13);
assert!(sim.reset_pending(), "waiting for producer");
assert!(!sim.acknowledge_reset_token(0), "invalid token");
sim.acknowledge_reset();
assert!(!sim.reset_pending(), "settled");
```
