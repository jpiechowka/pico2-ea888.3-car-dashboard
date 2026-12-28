# Examples

A fresh projection is the synthetic demo, never a vehicle connection.

```rust
use dashboard_configurator::editor::Editor;
use dashboard_configurator::simulator::{ControlSimulator, Scenario, SimulatorProjection};
let initial = Editor::try_default();
assert!(initial.is_ok(), "default editor admitted");
if let Ok(editor) = initial {
    assert_eq!(editor.revision().get(), 0, "fresh editor");
    let sim = ControlSimulator::new(editor.preview().clone());
    let projection = sim.projection();
    assert!(
        matches!(
            projection,
            SimulatorProjection {
                scenario: Scenario::Normal,
                source_epoch: Some(0),
                now_ms: _,
                snapshot: _,
                page: _,
                view: _,
                invalid: false,
                reset_token: None,
                completed_warning: _,
                led: _,
                outcomes: [None, None, None, None, None, None, None, None]
            }
        ),
        "normal fixture"
    );
    assert_eq!(Scenario::Normal.label(), "Normal demo", "menu label");
}
```
