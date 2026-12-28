# Examples

Capture the center of the first widget and move it one cell right.

```rust
use dashboard_config::{Placement, Span};
use dashboard_configurator::geometry::{
    ContentRect,
    GeometryError,
    GrabOffset,
    drop_placement,
    grab_offset,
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
let offset = GrabOffset::center(origin.span);
assert_eq!(grab_offset(rect, 50.0, 99.5, origin), Ok(offset), "center");
assert_eq!(
    grab_offset(rect, 90.0, 99.5, origin),
    Err(GeometryError::OutsideWidget),
    "not grabbed"
);
assert_eq!(
    drop_placement(rect, 130.0, 99.5, origin.span, offset).map(|placed| placed.column),
    Ok(1),
    "moved"
);
assert_eq!(
    drop_placement(rect, 10.0, 20.0, origin.span, offset),
    Err(GeometryError::Header),
    "header"
);
```
