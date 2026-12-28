# Examples

The missing-data scenario advances time without creating measurements. Inspection prevents a scenario change.

```rust
use dashboard_configurator::editor::Editor;
use dashboard_configurator::simulator::{ControlSimulator, Scenario, SimulationError};
let initial = Editor::try_default();
assert!(initial.is_ok(), "default editor admitted");
if let Ok(editor) = initial {
    assert_eq!(editor.revision().get(), 0, "fresh editor");
    let mut sim = ControlSimulator::new(editor.preview().clone());
    let start = sim.now_ms();
    assert_eq!(sim.set_scenario(Scenario::Missing), Ok(()), "missing data");
    assert_eq!(
        sim.scenario_step(0),
        Err(SimulationError::Backdated),
        "older than origin"
    );
    assert_eq!(sim.scenario_step(start), Ok(()), "same instant");
    let state = sim.projection();
    assert_eq!(state.scenario, Scenario::Missing, "selected fixture");
    sim.inspect_invalid(editor.preview().config().controls);
    assert_eq!(
        sim.set_scenario(Scenario::Normal),
        Err(SimulationError::InspectionOnly),
        "cannot dispatch"
    );
}
```
