# Examples

A missing widget supplies no synthetic threshold witness.

```rust
use dashboard_configurator::editor::Editor;
use dashboard_configurator::simulator::{ControlSimulator, WarningFixture};
let sim = ControlSimulator::new(Editor::default().preview().clone());
assert_eq!(
    sim.warning_fixture(usize::MAX),
    WarningFixture::Disabled,
    "invalid index"
);
```
