# Examples

The synthetic Debug page draws without producing an acquisition timestamp.

```rust
use dashboard_config::default_config;
use dashboard_configurator::preview::Preview;
use dashboard_core::debug_view::DebugData;
let mut preview = Preview::new();
let map = default_config().controls;
assert_eq!(
    preview.render_debug(&DebugData::default(), &map).len(),
    307_200,
    "full canvas"
);
assert_eq!(preview.rendered_at_ms(), None, "draw only");
```
