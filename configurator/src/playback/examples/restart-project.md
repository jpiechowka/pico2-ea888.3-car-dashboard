# Examples

A synthetic fault exits the captured startup. Inspection never authorizes a restart.

```rust
use dashboard_configurator::editor::Editor;
use dashboard_configurator::simulator::{ControlSimulator, SimulationError};
use dashboard_core::startup::{Exit, Phase};
let initial = Editor::try_default();
assert!(initial.is_ok(), "default editor admitted");
if let Ok(editor) = initial {
    assert_eq!(editor.revision().get(), 0, "fresh editor");
    let mut sim = ControlSimulator::new(editor.preview().clone());
    let project = editor.accepted_project();
    assert!(project.is_ok(), "default project");
    if let Ok(source) = project {
        assert_eq!(sim.restart_project(&source), Ok(()), "replay");
        assert_eq!(sim.startup_exit(), None, "still active");
        sim.startup_fault();
        assert_eq!(sim.startup_exit(), Some(Exit::Fault), "synthetic fault");
        sim.cancel_startup_replay();
        assert_eq!(sim.startup_phase(), Phase::Dashboard, "replay cleared");
        sim.inspect_invalid(editor.preview().config().controls);
        assert_eq!(
            sim.restart_project(&source),
            Err(SimulationError::InspectionOnly),
            "inspection"
        );
    }
}
```
