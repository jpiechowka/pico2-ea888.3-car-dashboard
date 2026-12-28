# Examples

Inspecting a map uses a separate display clock and cannot acknowledge accepted warnings.

```rust
use dashboard_configurator::editor::Editor;
use dashboard_configurator::simulator::ControlSimulator;
let initial = Editor::try_default();
assert!(initial.is_ok(), "default editor admitted");
if let Ok(editor) = initial {
    assert_eq!(editor.revision().get(), 0, "fresh editor");
    let mut sim = ControlSimulator::new(editor.preview().clone());
    let map = editor.preview().config().controls;
    sim.inspect_invalid(map);
    assert!(sim.invalid(), "separate session");
    assert_eq!(sim.display_map(), &map, "candidate bindings");
    assert_eq!(
        sim.display_session().view_id(),
        sim.session().view_id(),
        "same initial view"
    );
    assert_eq!(sim.inspection_outcome(), None, "no action");
    sim.acknowledge_warnings();
    assert!(sim.inspection_outcome().is_some(), "blocked");
    sim.advance(20);
    assert!(
        sim.display_now_ms() > sim.now_ms(),
        "accepted time unchanged"
    );
    sim.resume_accepted_bindings();
    assert!(!sim.invalid(), "accepted bindings");
}
```
