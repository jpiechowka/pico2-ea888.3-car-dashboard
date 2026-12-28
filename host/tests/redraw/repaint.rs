//! Independent repaint invariants common to retained-frame pixel tests.

use dashboard_host_validation::dashboard::{DashboardScene, Redraw};

/// Check that the executed `redraw` can restore the visible content of `scene`.
///
/// A clear discards the header and every occupied widget. A repaint under an
/// opaque popup must also restore that popup before transmission.
///
/// # Panics
///
/// Fail if a clear omits content, an absent popup is painted or a repaint
/// under an active popup fails to include the final overlay pass.
pub(crate) fn check(
    redraw: Redraw,
    scene: &DashboardScene<'_>,
) {
    if redraw.clear {
        assert!(redraw.header, "a cleared framebuffer needs a fresh header");
        let occupied = scene
            .layout
            .as_ref()
            .map_or(8, dashboard_host_validation::configured_scene::Layout::count);
        for slot in 0..occupied {
            assert_ne!(redraw.cells & (1 << slot), 0, "clear omitted widget {slot}");
        }
    }
    let has_popup = scene.overlay.is_some()
        || (scene.layout.is_none() && scene.measurements.alerts_at(scene.now_ms).priority().is_some());
    if !has_popup || redraw.clear || redraw.cells != 0 {
        assert_eq!(
            redraw.overlay, has_popup,
            "overlay restoration differs from the visible scene"
        );
    }
}
