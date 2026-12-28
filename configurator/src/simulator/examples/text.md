# Examples

A longer edit blocks dispatch without losing the previous display text.

```rust
use dashboard_configurator::simulator::BoundedText;
let mut field = BoundedText::<2>::default();
assert!(field.observe("10"), "two bytes");
assert!(!field.observe("100"), "over limit");
assert!(field.is_blocked(), "cannot submit previous value");
assert_eq!(field.admitted(), None, "withheld input");
assert_eq!(field.text(), "10", "display text retained");
```
