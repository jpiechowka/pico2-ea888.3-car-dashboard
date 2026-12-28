# Examples

Capture the center of the first widget and move it one cell right.

```rust
use dashboard_config::{Geometry, Placement, Span};
use dashboard_configurator::geometry::{
    ContentRect,
    GeometryError,
    GrabOffset,
    drop_placement_in,
    grab_offset_in,
};
let rect = ContentRect {
    left: 10.0,
    top: 20.0,
    width: 320.0,
    height: 240.0,
};
let origin = Placement {
    column: 0,
    row: 0,
    span: Span::OneByOne,
};
let offset = GrabOffset::center_in(Geometry::Landscape, origin.span);
assert_eq!(
    grab_offset_in(Geometry::Landscape, rect, 50.0, 99.5, origin),
    Ok(offset),
    "center"
);
assert_eq!(
    grab_offset_in(Geometry::Landscape, rect, 90.0, 99.5, origin),
    Err(GeometryError::OutsideWidget),
    "not grabbed"
);
assert_eq!(
    drop_placement_in(Geometry::Landscape, rect, 130.0, 99.5, origin.span, offset)
        .map(|placed| placed.column),
    Ok(1),
    "moved"
);
assert_eq!(
    drop_placement_in(Geometry::Landscape, rect, 10.0, 20.0, origin.span, offset),
    Err(GeometryError::Header),
    "header"
);
```
