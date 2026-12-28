# Examples

Ignore clock reversals and freeze elapsed playback while paused.

```rust
use dashboard_configurator::timing::Playback;
let mut clock = Playback::new(100);
clock.start(10.0);
assert_eq!(clock.sample(12.75), 102, "whole elapsed milliseconds");
assert_eq!(clock.pause(11.0), 102, "a backward clock cannot rewind");
assert_eq!(clock.sample(90.0), 102, "paused");
clock.start(100.0);
assert_eq!(
    clock.sample(f64::MAX),
    u64::MAX,
    "saturate instead of wrapping"
);
```
