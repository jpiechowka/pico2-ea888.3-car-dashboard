# Examples

The default editor exposes real encoded sizes and accepted geometry. The AFR value at lambda one is the configured reference.

```rust
use dashboard_configurator::editor::Editor;
use dashboard_configurator::resources::{
    ConfigResources,
    ResourceCache,
    ResourceLimits,
    ViewUsage,
    WidgetUsage,
};
let initial = Editor::try_default();
assert!(initial.is_ok(), "default editor admitted");
if let Ok(editor) = initial {
    assert_eq!(editor.revision().get(), 0, "fresh editor");
    let report = ResourceCache::default().inspect(&editor);
    assert!(report.is_ok(), "accepted default");
    if let Ok(current) = report {
        let accepted: Option<ConfigResources> = current.accepted;
        assert!(accepted.is_some(), "actual measurement");
        if let Some(config) = accepted {
            assert_eq!(
                config.limits,
                ResourceLimits::CURRENT,
                "shared schema bounds"
            );
            assert_eq!(
                editor.export_binary().map(|bytes| bytes.len()),
                Ok(config.eav_bytes),
                "actual encoded bytes"
            );
            let view: Option<&ViewUsage> = config.views.first();
            assert!(
                view.is_some_and(|entry| {
                    entry.occupied_cells > 0
                        && entry.occupied_cells <= config.limits.cells_per_view
                }),
                "bounded grid"
            );
            let first: Option<&WidgetUsage> = config.widgets.first();
            assert!(
                first.is_some_and(|widget| widget.view == editor.selection().view),
                "first widget belongs to the initial view"
            );
            assert_eq!(
                ConfigResources::afr_for_lambda(&config, 1.0).to_bits(),
                editor.preview().stoich().to_bits(),
                "assumed ratio"
            );
        }
    }
}
```
