# Examples

Ordinary and diagnostic inputs keep parsing and nonfinite errors distinct.

```rust
use dashboard_config::Channel;
use dashboard_configurator::editor::Editor;
use dashboard_configurator::simulator::{ControlSimulator, InputOutcome};
let initial = Editor::try_default();
assert!(initial.is_ok(), "default editor admitted");
if let Ok(editor) = initial {
    assert_eq!(editor.revision().get(), 0, "fresh editor");
    let mut sim = ControlSimulator::new(editor.preview().clone());
    assert_eq!(
        sim.custom_input(Channel::Boost, "NaN"),
        InputOutcome::NotFinite,
        "nonfinite"
    );
    assert_eq!(
        sim.diagnostic_input(Channel::Boost, "abc"),
        InputOutcome::Parse,
        "invalid decimal"
    );
    assert_eq!(
        sim.input_outcomes().first(),
        Some(&Some(InputOutcome::Parse)),
        "latest outcome"
    );
}
```
