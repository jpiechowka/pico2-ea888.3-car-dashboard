# Examples

The destination also selects the focus restoration target.

```rust
use dashboard_configurator::appearance_presets::AppearanceScope;
let scope = AppearanceScope::ThisView;
assert_eq!(scope.label(), "This view", "destination");
assert_eq!(
    scope.preview_control_id(),
    "studio-appearance-open-view",
    "focus target"
);
```
