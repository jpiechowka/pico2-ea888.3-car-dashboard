# Examples

A missing widget supplies no synthetic threshold witness.

```rust
use dashboard_configurator::editor::Editor;
use dashboard_configurator::simulator::{ControlSimulator, WarningFixture};
let initial = Editor::try_default();
assert!(initial.is_ok(), "default editor admitted");
if let Ok(editor) = initial {
    assert_eq!(editor.revision().get(), 0, "fresh editor");
    let sim = ControlSimulator::new(editor.preview().clone());
    assert_eq!(
        sim.warning_fixture(usize::MAX),
        WarningFixture::Disabled,
        "invalid index"
    );
}
```
