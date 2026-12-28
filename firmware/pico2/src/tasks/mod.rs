//! Acquisition/display/maintenance owners and coherent cross-core observations.
use core::cell::Cell;

use dashboard_pico2::diagnostic_values::WorkObservation;
use embassy_executor::Executor;
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use static_cell::StaticCell;

/// Core1 sample publication and source-specific acquisition state.
pub(crate) mod acquisition;
#[cfg(feature = "ble-obd")]
/// Optional radio/host ownership and adapter-identification prototype.
pub(crate) mod ble;
/// Affine framebuffer request/start/completion handoff.
pub(crate) mod flush;
/// Generation-checked park/write/resume coordinator.
pub(crate) mod maintenance;
/// Independent progress supervision and finite watchdog maintenance tickets.
pub(crate) mod recovery;
#[cfg(feature = "te-trace")]
/// Optional software-timestamped panel TE observations.
pub(crate) mod te;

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

/// One-time allocation for the core1 thread-mode executor.
pub(crate) static EXECUTOR_CORE1: StaticCell<Executor> = StaticCell::new();
/// Fixed 32 KiB core1 stack, including the HAL stack-guard reservation.
pub(crate) static CORE1_STACK: StaticCell<embassy_rp::multicore::Stack<{ CORE1_STACK_BYTES as usize }>> =
    StaticCell::new();
/// Coherent work/cycle/time observation published under one cross-core lock.
pub(crate) static CORE1_OBSERVATION: Mutex<CriticalSectionRawMutex, Cell<WorkObservation>> =
    Mutex::new(Cell::new(WorkObservation::EMPTY));
/// Bytes in the actual core1 stack allocation and linked admission policy.
pub(crate) const CORE1_STACK_BYTES: u32 = dashboard_pico2::memory::CORE1_STACK_BYTES;
// Keep the linked frame-admission policy synchronized with the actual stack.
/// Compile-time agreement with the externally reviewed 32 KiB admission bound.
const _: () = assert!(CORE1_STACK_BYTES == 32768);

/// Publish the next wrapping value of a single-writer liveness or display `counter`.
///
/// Each counter has one producer task and starts at zero. No other task stores
/// or resets it, even during maintenance. Readers need only the count, never
/// synchronization with the producer's payload. This is not a shared increment.
pub(crate) fn advance_owned(counter: &core::sync::atomic::AtomicU32) {
    use core::sync::atomic::Ordering;
    let previous = counter.load(Ordering::Relaxed);
    counter.store(previous.wrapping_add(1), Ordering::Relaxed);
}
