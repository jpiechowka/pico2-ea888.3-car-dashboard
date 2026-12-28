# Examples

The monochrome palette supplies a black background.

```rust
use dashboard_config::Color;
use dashboard_configurator::appearance_presets::ColorPalette;
let palette = ColorPalette::Monochrome;
assert_eq!(palette.label(), "High-contrast monochrome", "visible name");
assert_eq!(palette.colors().background, Color(0), "black background");
```
