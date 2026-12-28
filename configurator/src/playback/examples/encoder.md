# Examples

A zero-motion event is harmless. One click changes full brightness to dim.

```rust
use dashboard_configurator::editor::Editor;
use dashboard_configurator::simulator::ControlSimulator;
let editor = Editor::default();
let mut sim = ControlSimulator::new(editor.preview().clone());
let ignored = sim.ignored();
sim.encoder(0, 0);
assert_eq!(sim.ignored(), ignored, "no actions");
sim.rotate(1);
let before = sim.session().backlight().compare();
sim.click();
assert!(sim.session().backlight().compare() < before, "dim");
assert_eq!(sim.control_outcome(), None, "no reset exhaustion");
assert!(sim.summary().contains("PWM"), "brightness summary");
```
