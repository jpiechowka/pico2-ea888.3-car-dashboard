//! Acquisition/display/maintenance owners and coherent cross-core observations.
/// Core1 storage and per-owner sequence publication.
pub mod owners;
pub(crate) use self::owners::{CORE1_OBSERVATION, CORE1_STACK, CORE1_STACK_BYTES, EXECUTOR_CORE1, advance_owned};
/// Core1 sample publication and source-specific acquisition state.
pub mod acquisition;
#[cfg(feature = "ble-obd")]
/// Optional radio/host ownership and adapter-identification prototype.
pub mod ble;
/// Affine framebuffer request/start/completion handoff.
pub mod flush;
/// Generation-checked park/write/resume coordinator.
pub mod maintenance;
/// Independent progress supervision and finite watchdog maintenance tickets.
pub mod recovery;
#[cfg(feature = "te-trace")]
/// Optional software-timestamped panel TE observations.
pub mod te;

pub(crate) use self::acquisition::{DASHBOARD_VALUES, acquisition_task};
pub(crate) use self::flush::{
    BUFFER_SWAPS,
    BUFFER_WAITS,
    COMPLETED_FRAMES,
    FLUSH_BUFFER_IDX,
    FLUSH_REQUESTS,
    display_flush_task,
    wait_completed,
    wait_started,
};
