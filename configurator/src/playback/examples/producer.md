# Examples

A producer observation advances the sample sequence without acknowledging an unpresented warning.

```rust
use dashboard_configurator::editor::Editor;
use dashboard_configurator::simulator::ControlSimulator;
use dashboard_core::cache_diagnostics::CacheExhaustionStatus;
let initial = Editor::try_default();
assert!(initial.is_ok(), "default editor admitted");
if let Ok(editor) = initial {
    assert_eq!(editor.revision().get(), 0, "fresh editor");
    let mut sim = ControlSimulator::new(editor.preview().clone());
    let first = sim.snapshot().sequence();
    sim.producer_step(Some([1.0; 8]));
    assert!(sim.snapshot().sequence() > first, "batch accepted");
    sim.advance_to(sim.now_ms().saturating_add(1), None);
    assert_eq!(sim.completed_warning().rules, 0, "no displayed warning");
    assert_eq!(sim.pending_warning_command(), None, "no acknowledgment");
    assert_eq!(
        sim.cache_exhaustion_status(),
        CacheExhaustionStatus::EMPTY,
        "fresh cache"
    );
}
```
