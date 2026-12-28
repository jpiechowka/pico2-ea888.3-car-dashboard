# Examples

The configured coolant source still needs live qualification. Switching the pressure display cannot change the canonical boost unit.

```rust
use dashboard_config::Channel;
use dashboard_configurator::editor::Editor;
use dashboard_configurator::resources::{
    ResourceCache,
    SourceSelectionStatus,
    SourceUsage,
    boost_display_unit,
    canonical_unit,
};
let initial = Editor::try_default();
assert!(initial.is_ok(), "default editor admitted");
if let Ok(editor) = initial {
    assert_eq!(editor.revision().get(), 0, "fresh editor");
    let measured = ResourceCache::default().inspect(&editor);
    assert!(measured.is_ok(), "default report");
    if let Ok(report) = measured {
        let water = report
            .accepted
            .as_ref()
            .and_then(|config| config.sources.get(Channel::Water.index()));
        assert_eq!(
            water.map(|source: &SourceUsage| source.status),
            Some(SourceSelectionStatus::ExecutableSelectionUnqualified),
            "not a live reading"
        );
    }
    assert_eq!(boost_display_unit(true), "PSI", "physical toggle");
    assert_eq!(canonical_unit(Channel::Boost), "bar", "canonical pressure");
}
```
