# Examples

The snapshot copies display choices without carrying placement authority.

```rust
use dashboard_config::default_config;
use dashboard_configurator::appearance_presets::AppearanceSnapshot;
let defaults = default_config();
let first = defaults.widgets.first();
assert!(first.is_some(), "default widget");
if let Some(widget) = first {
    let snapshot = AppearanceSnapshot::from_widget(widget);
    assert_eq!(
        snapshot.decimals, widget.display.decimals,
        "widget precision"
    );
    assert!(
        AppearanceSnapshot::validate(snapshot).is_ok(),
        "valid portable appearance"
    );
    let mut invalid = snapshot;
    invalid.decimals = 4;
    assert!(
        AppearanceSnapshot::validate(invalid).is_err(),
        "precision above three"
    );
}
```
