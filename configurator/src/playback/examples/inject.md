# Examples

An explicit transport error removes a coolant reading without fabricating a zero.

```rust
use dashboard_config::Channel;
use dashboard_configurator::editor::Editor;
use dashboard_configurator::simulator::{ControlSimulator, InputOutcome, SimulationInput};
use dashboard_core::samples::{Quality, SensorId};
let initial = Editor::try_default();
assert!(initial.is_ok(), "default editor admitted");
if let Ok(editor) = initial {
    assert_eq!(editor.revision().get(), 0, "fresh editor");
    let mut sim = ControlSimulator::new(editor.preview().clone());
    let start = sim.now_ms();
    let input = SimulationInput::Channel {
        channel: Channel::Water,
        value: 80.0,
        at_ms: start,
    };
    assert_eq!(
        sim.inject(input),
        InputOutcome::Accepted,
        "synthetic reading"
    );
    let later = start.saturating_add(1);
    sim.inject_fault(SensorId::Water, Quality::TransportError, later);
    assert_eq!(
        sim.snapshot().quality(SensorId::Water, later),
        Quality::TransportError,
        "fault"
    );
    assert_eq!(
        sim.snapshot().value_at(SensorId::Water, later),
        None,
        "no value"
    );
}
```
