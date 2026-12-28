# Examples

The header ends at panel row 26.

```rust
use dashboard_config::Geometry;
use dashboard_configurator::geometry::{Cell, ContentRect, GeometryError, cell_at_in};
let rect = ContentRect {
    left: 10.0,
    top: 20.0,
    width: 320.0,
    height: 240.0,
};
assert_eq!(
    cell_at_in(Geometry::Landscape, rect, 90.0, 46.0),
    Ok(Cell { column: 1, row: 0 }),
    "second column"
);
assert_eq!(
    cell_at_in(Geometry::Landscape, rect, 90.0, 45.0),
    Err(GeometryError::Header),
    "noninteractive header"
);
```
