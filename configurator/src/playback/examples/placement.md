# Examples

A missing view cannot become a drop destination, even for an otherwise valid layout.

```rust
use dashboard_config::{Placement, Span, default_config, validate};
use dashboard_configurator::editor::PointerTarget;
use dashboard_configurator::geometry::{
    GeometryError,
    first_free_placement,
    validate_draft_drop,
    validate_drop,
};
let origin = Placement {
    column: 0,
    row: 0,
    span: Span::OneByOne,
};
let config = default_config();
let target = PointerTarget::Widget(1);
assert_eq!(
    first_free_placement(&config, 255, origin.span, None),
    None,
    "missing view"
);
assert_eq!(
    validate_draft_drop(&config, 255, target, origin),
    Err(GeometryError::MissingView),
    "unknown draft destination"
);
let admitted = validate(config);
assert!(admitted.is_ok(), "default policy");
if let Ok(policy) = admitted {
    assert_eq!(
        validate_drop(&policy, 255, target, origin),
        Err(GeometryError::MissingView),
        "unknown destination"
    );
}
```
