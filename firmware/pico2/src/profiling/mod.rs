//! Hardware diagnostics, bounded logs and opt-in target measurements.
use dashboard_pico2::cpu_cycles;
/// Bounded cross-core application history and latest-fault retention.
mod log_buffer;
use dashboard_pico2::memory;
/// Instrumented UI work excluding cooperative yields.
mod render_work;
#[cfg(feature = "target-bench")]
/// Optional finite device benchmarks with counter/timebase guards.
pub(crate) mod target_bench;
#[cfg(feature = "frame-trace")]
/// Optional bounded defmt protocol encoding for host collection.
pub(crate) mod telemetry_export;
pub(crate) use self::cpu_cycles::{elapsed, init, read};
pub(crate) use self::log_buffer::{LOGS, LogLevel, push_log};
pub(crate) use self::memory::{FRAMEBUFFER_SIZE, MemoryStats};
pub(crate) use self::render_work::RenderWork;
