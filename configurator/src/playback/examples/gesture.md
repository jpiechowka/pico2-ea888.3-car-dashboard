# Examples

Motion is measured in CSS pixels. A failed drop does not undo the drag threshold.

```rust
use dashboard_config::{Geometry, Span};
use dashboard_configurator::editor::PointerTarget;
use dashboard_configurator::geometry::{ContentRect, DragGesture, GeometryError, GrabOffset};
let rect = ContentRect {
    left: 10.0,
    top: 20.0,
    width: 320.0,
    height: 240.0,
};
let target = PointerTarget::Widget(1);
let span = Span::OneByOne;
let anchor = GrabOffset::TOP_LEFT;
assert_eq!(
    DragGesture::new(f64::NAN, 46.0),
    Err(GeometryError::NonFinitePointer),
    "invalid origin"
);
let gesture = DragGesture::new(10.0, 46.0);
assert!(gesture.is_ok(), "finite origin");
if let Ok(mut drag) = gesture {
    assert_eq!(
        DragGesture::placement(&mut drag, rect, 12.0, 46.0, target, span, anchor),
        Ok(None),
        "below threshold"
    );
    assert_eq!(
        DragGesture::placement(&mut drag, rect, 10.0, 20.0, target, span, anchor),
        Err(GeometryError::Header),
        "header"
    );
    assert!(DragGesture::is_dragging(drag), "sticky drag");
    assert_eq!(
        DragGesture::placement_in(
            &mut drag,
            Geometry::Landscape,
            rect,
            (330.0_f64, 46.0_f64),
            target,
            span,
            anchor
        ),
        Err(GeometryError::OutsideCanvas),
        "right edge"
    );
}
```
