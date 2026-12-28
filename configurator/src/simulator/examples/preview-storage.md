# Examples

Fresh scratch has panel capacity but no prepared acquisition or warning page.

```rust
use dashboard_config::Geometry;
use dashboard_configurator::preview::{Preview, PreviewMode};
use dashboard_core::cache_diagnostics::CacheExhaustionStatus;
let preview = Preview::new();
assert_eq!(
    preview.geometry(),
    Geometry::Landscape,
    "initial orientation"
);
assert_eq!(
    preview.mode(),
    PreviewMode::Appearance,
    "independent scratch"
);
assert_eq!(preview.rgb565().len(), 153_600, "panel bytes");
assert_eq!(preview.rgba().len(), 307_200, "canvas bytes");
assert!(preview.snapshot().is_none(), "no samples yet");
assert!(preview.warning_page().is_none(), "no prepared warning");
assert_eq!(preview.rendered_at_ms(), None, "no draw time");
assert!(preview.fit_issues().is_empty(), "no measured layout");
assert_eq!(
    preview.cache_exhaustion_status(),
    CacheExhaustionStatus::EMPTY,
    "new cache"
);
```
