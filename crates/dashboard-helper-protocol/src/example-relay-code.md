
# Examples

The helper accepts a fixed label and rejects an unknown one.

```rust
use dashboard_helper_protocol::diagnostics::Code;

let known = Code::parse("helper.request_failed");
assert_eq!(known, Some(Code::HelperFailed), "known helper code");
assert_eq!(
    Code::HelperFailed.label(),
    "helper.request_failed",
    "wire spelling"
);
assert_eq!(Code::parse("helper.other"), None, "unknown diagnostic");
```
