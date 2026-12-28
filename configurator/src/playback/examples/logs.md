# Examples

Compare the bounded diagnostic summaries of the latest and anchored log pages.

```rust
use dashboard_configurator::editor::Editor;
use dashboard_configurator::simulator::ControlSimulator;
let initial = Editor::try_default();
assert!(initial.is_ok(), "default editor admitted");
if let Ok(editor) = initial {
    assert_eq!(editor.revision().get(), 0, "fresh editor");
    let sim = ControlSimulator::new(editor.preview().clone());
    let latest = sim.log_page();
    let anchored = sim.log_page_at(Some(1));
    assert!(format!("{latest:?}").contains("anchored: false"), "latest");
    assert!(
        format!("{anchored:?}").contains("anchored: true"),
        "fixed anchor"
    );
    let duty = sim.led_duty();
    assert!(duty.green <= 10_000, "logical PWM bound");
}
```
