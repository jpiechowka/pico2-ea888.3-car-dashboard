# Examples

The content origin is included. The right edge is excluded.

```rust
use dashboard_config::Geometry;
use dashboard_configurator::geometry::{
    ContentRect,
    GeometryError,
    PanelPoint,
    panel_point_in,
};
let rect = ContentRect {
    left: 10.0,
    top: 20.0,
    width: 320.0,
    height: 240.0,
};
assert_eq!(
    panel_point_in(Geometry::Landscape, rect, 10.0, 20.0),
    Ok(PanelPoint { x: 0.0, y: 0.0 }),
    "first pixel"
);
assert_eq!(
    panel_point_in(Geometry::Landscape, rect, 330.0, 20.0),
    Err(GeometryError::OutsideCanvas),
    "right edge"
);
```
