# Examples

Synthetic build identities illustrate matching. A missing stack gate is stale even when the artifact digest matches.

```rust
use dashboard_configurator::editor::Editor;
use dashboard_configurator::resources::{
    ArtifactEvidence,
    ArtifactEvidenceState,
    CapturedAttempt,
    CurrentEvidence,
    GateEvidence,
    IdentityView,
    TargetMeasurements,
    match_artifact,
};
let initial = Editor::try_default();
assert!(initial.is_ok(), "default editor admitted");
if let Ok(editor) = initial {
    assert_eq!(editor.revision().get(), 0, "fresh editor");
    let identities = IdentityView {
        source_inventory: Some("source-a"),
        compiler: Some("compiler-a"),
        toolchain: Some("toolchain-a"),
        tools: Some("tools-a"),
    };
    let revision = editor.accepted_revision().get();
    let selection = 7_u8;
    let options = 150_u16;
    let current = CurrentEvidence {
        selection: Some(&selection),
        digest: Some("digest-a"),
        identities,
        options: Some(&options),
    };
    let captured = CapturedAttempt {
        stamp: editor.stamp(),
        selection: &selection,
        digest: "digest-a",
        revision,
        identities,
        options: &options,
    };
    let measurements = TargetMeasurements {
        static_ram_bytes: Some(1024),
        flash_bytes: Some(8192),
        core0_stack_bytes: Some(256),
        core1_stack_bytes: Some(512),
    };
    let gates = GateEvidence {
        elf: Some(true),
        flash_layout: Some(true),
        static_ram: Some(true),
        stack: Some(true),
        other_required: Some(true),
    };
    let mut artifact = ArtifactEvidence {
        digest: Some("digest-a"),
        revision: Some(revision),
        identities,
        options: Some(&options),
        measurements,
        gates,
    };
    assert_eq!(
        match_artifact(&editor, &current, &captured, None),
        ArtifactEvidenceState::NotMeasured,
        "no evidence"
    );
    assert_eq!(
        match_artifact(&editor, &current, &captured, Some(&artifact)),
        ArtifactEvidenceState::Matching,
        "all gates present"
    );
    artifact.gates.stack = None;
    assert_eq!(
        match_artifact(&editor, &current, &captured, Some(&artifact)),
        ArtifactEvidenceState::Stale,
        "missing gate"
    );
}
```
