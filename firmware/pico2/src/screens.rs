//! Shared-renderer adapters for hardware Debug and Logs pages.
/// Incremental shared log-page drawing with short synchronous borrows.
pub mod logs;
/// Immutable diagnostic snapshots rendered by the shared Debug page.
pub mod profiling;

pub(crate) use self::logs::draw_logs_page;
pub(crate) use self::profiling::{ProfilingData, draw_profiling_page};
