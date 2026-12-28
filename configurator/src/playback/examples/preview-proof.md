# Examples

Rendering an unapplied candidate requires the same installed proof.

```rust
use dashboard_config::to_json;
use dashboard_configurator::editor::Editor;
use dashboard_configurator::preview::{Preview, PreviewError};
use dashboard_configurator::simulator::ControlSimulator;
let mut preview = Preview::new();
let initial = Editor::try_default();
assert!(initial.is_ok(), "default editor admitted");
if let Ok(mut editor) = initial {
    assert_eq!(editor.revision().get(), 0, "fresh editor");
    let mut sim = ControlSimulator::new(editor.preview().clone());
    let text = to_json(editor.preview());
    assert!(text.is_ok(), "default JSON");
    if let Ok(source) = text {
        let parsed = editor
            .open_json()
            .and_then(|handle| editor.set_json_text(handle, source))
            .and_then(|token| editor.finish_json_parse(token));
        assert_eq!(parsed, Ok(()), "valid candidate");
        let candidate = editor
            .json_draft()
            .and_then(|draft| draft.preview_proof().ok());
        assert!(candidate.is_some(), "sealed candidate");
        if let Some(proof) = candidate {
            assert!(sim.inspection_candidate().is_none(), "not installed");
            assert_eq!(
                preview.render_candidate_simulation(&sim, &proof),
                Err(PreviewError::InspectionOnly),
                "missing installation"
            );
            sim.inspect_candidate(proof.clone());
            assert!(sim.inspection_candidate().is_some(), "installed");
            assert_eq!(
                preview
                    .render_candidate_simulation(&sim, &proof)
                    .map(<[u8]>::len),
                Ok(307_200),
                "matching proof"
            );
        }
    }
}
```
