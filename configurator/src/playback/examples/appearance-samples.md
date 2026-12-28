# Examples

The live demo supplies each frame. Zero is an explicit override for both channel groups.

```rust
use dashboard_configurator::preview::SampleSet;
let sample = SampleSet::Demo;
assert_eq!(sample.values(), None, "generated scalars");
assert_eq!(sample.ignition_values(), None, "generated cylinder group");
let zero = SampleSet::Zero;
assert_eq!(
    zero.values().map(|values| values.len()),
    Some(8),
    "all scalars"
);
assert_eq!(
    zero.ignition_values().map(|values| values.len()),
    Some(4),
    "all cylinders"
);
```
