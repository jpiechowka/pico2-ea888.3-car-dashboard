
# Examples

Consent for one device cannot be used for a different selection.

```rust
use dashboard_helper_protocol::{
    ArtifactId,
    BoardAcknowledgement,
    BoardContract,
    BuildOptions,
    DeviceId,
    Error,
    FlashRequest,
    SessionId,
    Sha256,
    Wire as _,
};
let admitted = DeviceId::new("a".repeat(32)).and_then(|device_id| {
    let board_acknowledgement = BoardAcknowledgement {
        device_id: DeviceId::new("b".repeat(32))?,
        session_id: SessionId::new("c".repeat(32))?,
        information_sha256: Sha256::new("d".repeat(64))?,
        board: BoardContract::GenuinePico2W,
    };
    let request = FlashRequest {
        artifact_id: ArtifactId::new("e".repeat(64))?,
        device_id,
        editor_revision: 1,
        project_sha256: Sha256::new("f".repeat(64))?,
        config_sha256: Sha256::new("0".repeat(64))?,
        expected_options: BuildOptions::default(),
        retry_of: None,
        board_acknowledgement,
    };
    request.validate()
});
assert_eq!(
    admitted,
    Err(Error::Schema),
    "consent for a different device is invalid"
);
```
