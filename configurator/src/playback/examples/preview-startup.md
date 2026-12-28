# Examples

The custom splash requires an admitted image even with reduced motion.

```rust
use dashboard_configurator::editor::Editor;
use dashboard_configurator::preview::{Preview, PreviewError};
use dashboard_core::startup::{StartupProfile, StartupTheme};
let mut preview = Preview::new();
let initial = Editor::try_default();
assert!(initial.is_ok(), "default editor admitted");
if let Ok(editor) = initial {
    assert_eq!(editor.revision().get(), 0, "fresh editor");
    let config = editor.preview();
    let view = config.config().boot_view;
    let profile = StartupProfile::default();
    assert_eq!(
        preview
            .render_startup(config, view, profile, 0, true)
            .map(<[u8]>::len),
        Ok(307_200),
        "initial status"
    );
    let custom = StartupProfile {
        theme: StartupTheme::Custom,
        ..profile
    };
    let at = custom.status_duration();
    assert_eq!(
        preview.render_startup(config, view, custom, at, true),
        Err(PreviewError::StartupAsset),
        "missing artwork"
    );
    assert_eq!(
        preview.render_startup_asset(config, view, custom, at, true, Some(b"bad")),
        Err(PreviewError::StartupAsset),
        "invalid bytes"
    );
    assert_eq!(
        preview.render_startup_validated(config, view, custom, at, true, None),
        Err(PreviewError::StartupAsset),
        "missing proof"
    );
}
```
