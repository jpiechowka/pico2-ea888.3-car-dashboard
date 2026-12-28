
# Examples

Build requests carry the project identity and digest returned by upload.

```rust
use dashboard_helper_protocol::{
    BuildOptions,
    ProjectBuildRequest,
    ProjectId,
    ProjectUploadResponse,
    SessionId,
    Sha256,
    Wire as _,
};
let admitted = ProjectId::new("a".repeat(32)).and_then(|project_id| {
    let uploaded = ProjectUploadResponse {
        project_id,
        session_id: SessionId::new("b".repeat(32))?,
        project_sha256: Sha256::new("c".repeat(64))?,
        config_sha256: Sha256::new("d".repeat(64))?,
        startup_profile_sha256: Sha256::new("e".repeat(64))?,
        startup_asset_sha256: Sha256::new("f".repeat(64))?,
    };
    let request = ProjectBuildRequest {
        project_id: uploaded.project_id,
        project_sha256: uploaded.project_sha256,
        editor_revision: 3,
        options: BuildOptions::default(),
        retry_of: None,
    };
    request.validate()
});
assert_eq!(
    admitted,
    Ok(()),
    "use the identifier and digest returned by upload"
);
```
