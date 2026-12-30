//! Acquisition/display/maintenance owners and coherent cross-core observations.
use core::cell::Cell;
use core::sync::atomic;

use dashboard_pico2::diagnostic_values::WorkObservation;
use dashboard_pico2::memory;
use embassy_executor::Executor;
use embassy_rp::multicore;
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use static_cell::StaticCell;

/// One-time allocation for the core1 thread-mode executor.
pub(crate) static EXECUTOR_CORE1: StaticCell<Executor> = StaticCell::new();
/// Fixed 32 KiB core1 stack, including the HAL stack-guard reservation.
pub(crate) static CORE1_STACK: StaticCell<multicore::Stack<{ usize::from_le_bytes(CORE1_STACK_BYTES.to_le_bytes()) }>> =
    StaticCell::new();
/// Coherent work/cycle/time observation published under one cross-core lock.
pub(crate) static CORE1_OBSERVATION: Mutex<CriticalSectionRawMutex, Cell<WorkObservation>> =
    Mutex::new(Cell::new(WorkObservation::EMPTY));
/// Bytes in the actual core1 stack allocation and linked admission policy.
pub(crate) const CORE1_STACK_BYTES: u32 = memory::CORE1_STACK_BYTES;
// Keep the linked frame-admission policy synchronized with the actual stack.
/// Compile-time agreement with the externally reviewed 32 KiB admission bound.
const _: () = assert!(CORE1_STACK_BYTES == 0x8000, "core1 stack must reserve 32 KiB");

/// Publish the next wrapping value of a single-writer liveness or display `counter`.
///
/// Each counter has one producer task and starts at zero. No other task stores
/// or resets it, even during maintenance. Readers need only the count, never
/// synchronization with the producer's payload. This is not a shared increment.
pub(crate) fn advance_owned(counter: &atomic::AtomicU32) {
    use core::sync::atomic::Ordering;
    let previous = counter.load(Ordering::Relaxed);
    counter.store(previous.wrapping_add(1), Ordering::Relaxed);
}
