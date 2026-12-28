//! Cross-core messages contain owned bytes or exclusive framebuffer references.
use core::cell::Cell;
use core::sync::atomic::{AtomicBool, AtomicU32};

use dashboard_core::discovery::ScanDiagnostics;
use dashboard_core::display::FrameBuffer;
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel;
#[cfg(feature = "ngm-collector")]
use embassy_sync::signal::Signal;

/// Queue-backed lossless radio events. Senders retain each event until accepted.
#[path = "event_delivery.rs"]
mod event_delivery;
pub(crate) use self::event_delivery::{EVENTS, emit_event};

/// Cross-core operation leases and terminal radio admission.
#[path = "operation_gate.rs"]
mod operation_gate;
pub(crate) use self::operation_gate::{OPERATION_GATE, RADIO_FATAL, RADIO_READY, latch_radio_fault};

/// Generation-bound intent and cancellation for the selected operation.
#[path = "request_state.rs"]
pub(crate) mod request_state;
pub(crate) use self::request_state::{cancel_collection, request, set_request};

/// Lossy advertisements with an atomic saturation counter and status latch.
#[path = "report_delivery.rs"]
mod report_delivery;
pub(crate) use self::report_delivery::{DROPPED_REPORTS, REPORTS, STATUS, emit_report};

/// Semantic controls from onboard buttons or the retained rotary encoder.
pub(crate) enum Control {
    /// Signed selection movement, normalized by the physical input adapter.
    Rotate(
        /// Positive advances selection; negative moves backward.
        i32,
    ),
    /// Explicit selected-peer inspection or capture-screen confirmation.
    Click,
    /// Collector-only B hold opens a local confirmation, never directly sends CAN.
    Collect,
    /// Navigate back or request a live operation stop.
    Back,
    /// Protected two-second Y recovery request.
    Recover,
    /// Short X gesture interpreted by the capture/live UI state.
    XShort,
    /// Held X gesture for capture workflow entry/confirmation.
    XHold,
}
/// Bounded onboard/encoder controls, drained ahead of advertisements.
pub(crate) static INPUTS: Channel<CriticalSectionRawMutex, InputEvent, 16> = Channel::new();
/// Input edge and its observation time, retained through queue backpressure.
pub(crate) struct InputEvent {
    /// Original debounced gesture, never reinterpreted from elapsed queue time.
    pub(crate) control: Control,
    /// Boot-relative gesture observation milliseconds, before awaiting queue capacity.
    pub(crate) at_ms: u64,
}
/// Queues `control` with its original `at_ms` observation; cancellation may drop an unqueued edge.
/// Returns a lazy future completing on queue acceptance, not on model application.
pub(crate) fn emit_control(
    control: Control,
    at_ms: u64,
) -> impl Future<Output = ()> {
    INPUTS.send(InputEvent { control, at_ms })
}
/// Latest collector revision requesting worst-case capture capacity admission on core1.
/// Signals carry no payload/command bytes and never themselves authorize a radio write.
#[cfg(feature = "ngm-collector")]
pub(crate) static COLLECTION_ADMISSION: Signal<CriticalSectionRawMutex, u32> = Signal::new();
/// Core1's matching revision/capacity decision. Stale replies cannot authorize another run.
#[cfg(feature = "ngm-collector")]
pub(crate) static COLLECTION_ADMITTED: Signal<CriticalSectionRawMutex, (u32, bool)> = Signal::new();
// Filled once before core1 starts; keeps the UI task future argument-free.
/// One immutable boot-evidence message populated before core1 starts.
pub(crate) static BOOT: Channel<CriticalSectionRawMutex, dashboard_core::health::reset::BootEvidence, 1> =
    Channel::new();
/// Exclusive framebuffers available to the core1 renderer; exactly two circulate.
pub(crate) static FREE: Channel<CriticalSectionRawMutex, &'static mut FrameBuffer, 2> = Channel::new();
/// Rendered exclusive framebuffers awaiting core0 SPI transfer.
pub(crate) static READY: Channel<CriticalSectionRawMutex, ReadyFrame, 2> = Channel::new();
/// Exclusive pixels plus immutable confirmation identity; no third framebuffer is allocated.
pub(crate) struct ReadyFrame {
    /// Sole owned pixels, retained by the display until valid completion.
    pub(crate) pixels: &'static mut FrameBuffer,
    /// Prompt instance drawn into these pixels, or None for other screens.
    pub(crate) prompt_id: Option<u32>,
}
/// Latest completed frame's prompt/time; short lock avoids torn 64-bit timestamps across cores.
static PRESENTED_PROMPT: Mutex<CriticalSectionRawMutex, Cell<Option<(u32, u64)>>> = Mutex::new(Cell::new(None));
/// Records `prompt_id` at actual HAL completion `at_ms`; None invalidates prior displayed consent.
/// This records software transfer completion, not LCD scanout or operator comprehension.
pub(crate) fn frame_presented(
    prompt_id: Option<u32>,
    at_ms: u64,
) {
    PRESENTED_PROMPT.lock(|c| c.set(prompt_id.map(|id| (id, at_ms))));
}
/// Returns the latest exact completed prompt instance and boot-relative milliseconds.
pub(crate) fn presented_prompt() -> Option<(u32, u64)> { PRESENTED_PROMPT.lock(Cell::get) }
/// Wrapping complete-radio-bus-boundary progress sequence.
pub(crate) static RADIO_PROGRESS: AtomicU32 = AtomicU32::new(0);
/// Coherent bounded malformed-report evidence from the radio owner.
pub(crate) static SCAN_DIAGNOSTICS: Mutex<CriticalSectionRawMutex, Cell<ScanDiagnostics>> =
    Mutex::new(Cell::new(ScanDiagnostics::new()));
/// Wrapping useful UI-loop progress sequence, independent of rendered frames.
pub(crate) static UI_PROGRESS: AtomicU32 = AtomicU32::new(0);
/// Wrapping completed onboard-button polling sequence.
pub(crate) static INPUT_PROGRESS: AtomicU32 = AtomicU32::new(0);
/// Wrapping completed encoder iteration sequence, including ordinary I2C errors.
pub(crate) static ENCODER_PROGRESS: AtomicU32 = AtomicU32::new(0);
/// Last encoder initialization/iteration connectivity state.
pub(crate) static ENCODER_CONNECTED: AtomicBool = AtomicBool::new(false);
/// Display initialization/transfer owns SPI; sequentially consistent for flash admission.
pub(crate) static DISPLAY_ACTIVE: AtomicBool = AtomicBool::new(false);
/// Latched panel failure; its framebuffer stays quarantined until reset.
pub(crate) static DISPLAY_FATAL: AtomicBool = AtomicBool::new(false);
/// Explicit recovery from a terminal radio fault requests watchdog expiry.
pub(crate) static RESET_REQUESTED: AtomicBool = AtomicBool::new(false);

/// Publish one more completed unit on a single-writer liveness `counter`.
/// Readers compare changes only. Wrap is intentional. This is not a multi-writer counter.
pub(crate) fn progress(counter: &AtomicU32) {
    use core::sync::atomic::Ordering;
    let previous = counter.load(Ordering::Relaxed);
    counter.store(previous.wrapping_add(1), Ordering::Relaxed);
}
