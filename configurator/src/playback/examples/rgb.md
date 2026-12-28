# Examples

Convert a red pixel from panel byte order. A partial word cannot overwrite the previous pixel.

```rust
use dashboard_configurator::preview::{PreviewError, rgb565_to_rgba};
let mut pixel = [0; 4];
assert_eq!(rgb565_to_rgba(&[0xF8, 0], &mut pixel), Ok(()), "one pixel");
assert_eq!(
    rgb565_to_rgba(&[0xF8], &mut pixel),
    Err(PreviewError::BufferLength),
    "incomplete"
);
assert_eq!(pixel, [255, 0, 0, 255], "opaque red retained");
```
