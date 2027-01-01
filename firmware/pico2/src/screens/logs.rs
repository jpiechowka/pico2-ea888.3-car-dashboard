//! Incremental shared Logs rendering with stable sequence snapshots.
use core::convert;

use dashboard_pico2::logging::VISIBLE_LINES;
use dashboard_pico2::logging_view::LogPage;
use dashboard_pico2::view_config as views;
use embedded_graphics::pixelcolor::Rgb565;
use embedded_graphics::prelude::*;

use crate::profiling;

/// Draws a stable log snapshot into `display` using optional sequence `anchor` and current control
/// `map`.
///
/// The header clears the entire previous page. Each bounded section updates `work` around a yield.
/// Source locks end before drawing. Cancellation
/// may leave a partial framebuffer, which must not be submitted as a completed scene. This requires an
/// infallible software surface. The flusher owns transfer errors after submission.
pub(crate) async fn draw_logs_page<D>(
    display: &mut D,
    anchor: Option<u64>,
    map: &views::ControlMap,
    work: &mut profiling::RenderWork,
) where
    D: DrawTarget<Color = Rgb565, Error = convert::Infallible>,
{
    let page = LogPage::capture(&profiling::LOGS, anchor);
    page.draw_header(display);
    work.checkpoint().await;
    for row in 0..=VISIBLE_LINES {
        page.draw_row(display, row);
        work.checkpoint().await;
    }
    page.draw_hint(display, map);
    work.checkpoint().await;
    page.draw_footer(display);
}
