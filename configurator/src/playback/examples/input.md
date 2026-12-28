# Examples

A release baseline and the protected recovery gesture leave the displayed page on Dashboard.

```rust
use dashboard_config::{ButtonId, ControlPage};
use dashboard_configurator::editor::Editor;
use dashboard_configurator::simulator::ControlSimulator;
use dashboard_core::input_model::EncoderBatch;
let initial = Editor::try_default();
assert!(initial.is_ok(), "default editor admitted");
if let Ok(editor) = initial {
    assert_eq!(editor.revision().get(), 0, "fresh editor");
    let mut sim = ControlSimulator::new(editor.preview().clone());
    let start = sim.now_ms();
    sim.physical_at([false; 4], EncoderBatch::default(), start);
    sim.advance(5);
    assert_eq!(
        sim.now_ms(),
        start.saturating_add(5),
        "elapsed milliseconds"
    );
    sim.cancel_inputs();
    sim.hold(ButtonId::YGp15);
    assert_eq!(
        sim.session().page(),
        ControlPage::Dashboard,
        "held recovery"
    );
    sim.recover();
    assert_eq!(
        sim.session().page(),
        ControlPage::Dashboard,
        "idempotent recovery"
    );
}
```
