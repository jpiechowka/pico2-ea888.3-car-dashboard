//! Core1 model and two affine byte/framebuffer leases. Flash is owned by core0.
use core::sync::atomic::Ordering;

use dashboard_core::ble::runtime::radio_bus_hz;
use dashboard_core::discovery::capture_store::PAYLOAD_MAX;
use dashboard_core::discovery::{self, Input, Probe, RadioPhase, capture, capture_ui as cap};
use dashboard_core::display::St7789Renderer;
use dashboard_core::display::telemetry::CompletionRate;
use dashboard_pico2::clock_profile::ACTUAL_SPI_HZ;
use embassy_rp::clocks::clk_sys_freq;
use embassy_sync::channel::TrySendError;
use embassy_time::{Instant, Timer};
use static_cell::StaticCell;

use crate::status::Fault;
use crate::{bridge, maintenance, metrics, storage};

/// Compile-time live event capabilities follow the linked binary even in mixed-feature builds.
const IDENTITY: bool = !matches!(crate::tool_kind(), crate::ToolKind::StandardProbe);
/// Only the collector can publish live ECU results. Saved slots remain readable in every image.
const COLLECTION: bool = matches!(crate::tool_kind(), crate::ToolKind::NgmCollector);

// Preserve the task identity in the concrete future for named stack admission.
/// Runs the core1 catalogue/capture UI indefinitely with one model, decoder and
/// affine byte lease.
///
/// Reliable evidence precedes controls/save decisions; controls
/// update generations before lossy scan reports. Renders at most every 50 ms using
/// a FREE framebuffer, returns stale reply leases, and parks before acquisition
/// during flash maintenance. Never cancel an outstanding affine exchange.
///
/// # Panics
/// Repeated owner initialization or receiving a second byte lease violates exclusive ownership.
pub(crate) async fn probe_ui_task_run() -> ! {
    /// Sole resident model; inactive collection capacity has no initialized row array to construct.
    /// The linked image gate still checks initializer stack use; `init_with` alone is not a guarantee.
    static MODEL: StaticCell<Probe> = StaticCell::new();
    // Sole UI-owner state lives in place, like MODEL. Keeping these larger
    // values out of the async future avoids whole-future construction copies.
    /// Sole in-place saved-slot workflow, confirmations and request identities.
    static CAPTURES: StaticCell<cap::CaptureUi> = StaticCell::new();
    /// Reusable bounded capture codec workspace; no duplicate payload allocation.
    static DECODER: StaticCell<capture::Decoder> = StaticCell::new();
    let model = MODEL.init_with(Probe::new);
    model.state_mut().boot = Some(bridge::BOOT.receive().await);
    model.state_mut().identity_mode = IDENTITY;
    model.state_mut().collection_enabled = COLLECTION;
    model.state_mut().radio_bus_hz = radio_bus_hz(clk_sys_freq());
    let captures = CAPTURES.init_with(cap::CaptureUi::new);
    let decoder = DECODER.init_with(capture::Decoder::new);
    let mut bytes = Some(storage::ui_buffer());
    let mut length = 0;
    let mut last_frame = 0;
    let start = metrics::snapshot_into(&mut model.state_mut().diagnostics);
    let mut fps = CompletionRate::new(start.at_us, start.completed);
    let mut last_resume = None;
    #[cfg(feature = "ngm-collector")]
    let mut collection_admission = None;
    loop {
        maintenance::UI_QUIET.store(maintenance::FRAME_INHIBIT.load(Ordering::SeqCst), Ordering::SeqCst);
        maintenance::ui_boundary(&mut last_resume).await;
        let snapshot = metrics::snapshot_into(&mut model.state_mut().diagnostics);
        let now = snapshot.at_us.div_euclid(1_000);
        if fps.sample(snapshot.at_us, snapshot.completed).is_err() {
            bridge::STATUS.record(Fault::Timing);
            probe_log!(warn, "probe.metrics completion timeline reset");
            fps = CompletionRate::new(snapshot.at_us, snapshot.completed);
        }
        model.state_mut().diagnostics.fps = fps.latest(snapshot.at_us);
        update(
            model,
            captures,
            &mut bytes,
            &mut length,
            decoder,
            now,
            #[cfg(feature = "ngm-collector")]
            &mut collection_admission,
        );
        if !maintenance::FRAME_INHIBIT.load(Ordering::SeqCst)
            && now.saturating_sub(last_frame) >= 50
            && let Ok(frame) = bridge::FREE.try_receive()
        {
            maintenance::UI_QUIET.store(false, Ordering::SeqCst);
            let mut renderer = St7789Renderer::new(frame);
            match captures.screen() {
                cap::Screen::Live => {
                    let Ok(()) = discovery::render(&mut renderer, model, now);
                }
                cap::Screen::Saved => {
                    if let Some(view) = bytes
                        .as_deref()
                        .and_then(|buffer| buffer.get(..length))
                        .and_then(|payload| decoder.decode(payload).ok())
                    {
                        let Ok(()) = discovery::render_saved(
                            &mut renderer,
                            &view,
                            captures.selected(),
                            captures.page(),
                            model.state().diagnostics,
                        );
                    } else {
                        bridge::STATUS.record(Fault::Storage);
                        let Ok(()) = discovery::render_slots(&mut renderer, captures, model.state().diagnostics);
                    }
                }
                cap::Screen::Slots
                | cap::Screen::Busy(_)
                | cap::Screen::ConfirmOverwrite
                | cap::Screen::ConfirmReset
                | cap::Screen::Error(_) => {
                    let Ok(()) = discovery::render_slots(&mut renderer, captures, model.state().diagnostics);
                }
            }
            let ready = bridge::ReadyFrame {
                pixels: frame,
                prompt_id: if captures.screen() == cap::Screen::Live {
                    model.collection_prompt_id()
                } else {
                    None
                },
            };
            if let Err(TrySendError::Full(rejected)) = bridge::READY.try_send(ready) {
                bridge::FREE.send(rejected.pixels).await;
            }
            last_frame = now;
        }
        bridge::progress(&bridge::UI_PROGRESS);
        Timer::after_millis(5).await;
    }
}
/// Updates `model` and `captures` at boot-relative `now` ms before rendering the next frame.
///
/// Restores returned `bytes` and payload `length` before applying controls that may
/// reuse the lease and `decoder`. A pending `collection_admission` needs fresh
/// evidence from the same generation and a fully drained reliable queue.
///
/// # Panics
/// A second returned byte lease violates storage ownership.
fn update(
    model: &mut Probe,
    captures: &mut cap::CaptureUi,
    bytes: &mut Option<&'static mut [u8; PAYLOAD_MAX]>,
    length: &mut usize,
    decoder: &mut capture::Decoder,
    now: u64,
    #[cfg(feature = "ngm-collector")] collection_admission: &mut Option<u32>,
) {
    // Expiry wins at the deadline even if the same tick also returns the byte lease.
    bridge::STATUS.check_owner(captures, now);
    let consumed = storage::UI_REPLY.consume(|reply| {
        if let Some(returned) = reply.buffer.take() {
            assert!(bytes.is_none(), "storage returned a second byte lease");
            *bytes = Some(returned);
            *length = reply.length;
        }
        bridge::STATUS.capture_complete(captures, reply.id, &reply.completion);
    });
    if consumed && bytes.is_none() {
        // Every byte operation returns the lease even on failure. A reset
        // never takes it. Missing ownership forbids future buffer reuse.
        bridge::STATUS.record(Fault::Storage);
    }
    // Take admission before draining its preceding events. Signals published
    // later wait for another loop, avoiding an empty-queue/Start publication race.
    #[cfg(feature = "ngm-collector")]
    if let Some(revision) = bridge::COLLECTION_ADMISSION.try_take() {
        *collection_admission = Some(revision);
    }
    // Drain reliable evidence before input can authorize a save.
    bridge::STATUS.drain::<IDENTITY, COLLECTION, _>(model, &bridge::EVENTS);
    if let Some((id, at)) = bridge::presented_prompt() {
        model.collection_presented(id, at);
    }
    for _ in 0..bridge::INPUTS.capacity() {
        let Ok(edge) = bridge::INPUTS.try_receive() else {
            break;
        };
        let control = edge.control;
        let context = context(model);
        let live = captures.screen() == cap::Screen::Live;
        if !live
            || matches!(
                control,
                bridge::Control::XShort | bridge::Control::XHold | bridge::Control::Recover
            )
        {
            model.dismiss_collection();
        }
        let (capture_input, live_input) = match control {
            bridge::Control::Collect if live && COLLECTION => (None, Some(Input::Collect)),
            bridge::Control::Collect => (None, None),
            bridge::Control::XShort => (Some(cap::Input::XShort), None),
            bridge::Control::XHold => (Some(cap::Input::XHold), None),
            bridge::Control::Recover => (Some(cap::Input::Recover), None),
            bridge::Control::Rotate(delta) if live => (None, Some(Input::Rotate(delta))),
            bridge::Control::Click if live => (None, Some(Input::Click)),
            bridge::Control::Back if live => (Some(cap::Input::Back), Some(Input::Back)),
            bridge::Control::Rotate(delta) => {
                (
                    Some(cap::Input::Turn(i16::try_from(delta).unwrap_or_else(|_| {
                        if delta.is_negative() { i16::MIN } else { i16::MAX }
                    }))),
                    None,
                )
            }
            bridge::Control::Click => (Some(cap::Input::Click), None),
            bridge::Control::Back => (Some(cap::Input::Back), None),
        };
        if let Some(input) = live_input {
            live_input_observed(model, input, edge.at_ms, Instant::now().as_millis());
        }
        if let Some(input) = capture_input
            && let Some(action) = bridge::STATUS.capture_input(captures, input, now, context)
        {
            action_apply(action, captures, model, bytes, decoder, now);
        }
        model.state_mut().page = model.state().page.min(discovery::page_count(model).saturating_sub(1));
    }
    // Inputs use fresh observations; the earlier diagnostic snapshot can
    // precede a newly opened prompt and must not look like time reversal.
    model.expire_collection(Instant::now().as_millis());
    // A signal can arrive after its preceding queue send but before core1
    // applies that event. Only answer after draining the reliable queue;
    // the producer is then parked awaiting this generation-bound reply.
    #[cfg(feature = "ngm-collector")]
    if bridge::EVENTS.is_empty()
        && let Some(revision) = collection_admission.take()
    {
        // A feature-unified standard binary must never authorize a reservation,
        // even with a matching stale signal and an inconsistent model.
        let accepted = COLLECTION
            && revision == model.state().request.revision
            && model.state().inspection.collection.is_some()
            && !model.cancel_collection()
            && capture::collection_fits(model, build_identity(), Instant::now().as_millis());
        bridge::COLLECTION_ADMITTED.signal((revision, accepted));
    }
    if let Some(action) = bridge::STATUS.capture_tick(captures, now) {
        action_apply(action, captures, model, bytes, decoder, now);
    }
    // The controls above can revoke scan admission for an older generation.
    bridge::STATUS.drain::<IDENTITY, COLLECTION, _>(model, &bridge::REPORTS);
    model.state_mut().dropped_reports = bridge::DROPPED_REPORTS.load(Ordering::Relaxed);
    model.state_mut().scan_diagnostics = bridge::SCAN_DIAGNOSTICS.lock(|cell| cell.get());
    model.state_mut().malformed_reports = model.state().scan_diagnostics.total;
    model.state_mut().encoder_connected = bridge::ENCODER_CONNECTED.load(Ordering::Relaxed);
    bridge::STATUS.publish(model, captures);
    model.state_mut().fault_latch = bridge::STATUS.fault_latch();
}

/// Returns save eligibility from `model`: a selected peer and paused radio are
/// required; the revision binds any confirmation to that exact live generation.
fn context(model: &Probe) -> cap::Context {
    cap::Context {
        revision: model.state().request.revision,
        save: if model.selected_device().is_none() {
            cap::SaveAvailability::NoPeer
        } else if model.state().phase != RadioPhase::Paused {
            cap::SaveAvailability::Busy
        } else {
            cap::SaveAvailability::Ready
        },
    }
}
/// Applies `input` to live `model` at boot-relative `now`, publishing a new radio
/// request when produced. Recover from terminal Fault also requests watchdog reset.
fn live_input_apply(
    model: &mut Probe,
    input: Input,
    now: u64,
) {
    live_input_observed(model, input, now, now);
}
/// Applies an edge `input` observed at `observed_at` using current `now`, both boot milliseconds.
///
/// A queued pre-presentation click cannot confirm active traffic; only checked requests reach core0.
/// `model` receives the edge and supplies the current revision for cancellation/reset publication.
fn live_input_observed(
    model: &mut Probe,
    input: Input,
    observed_at: u64,
    now: u64,
) {
    if matches!(input, Input::Recover) && model.state().phase == RadioPhase::Fault {
        bridge::RESET_REQUESTED.store(true, Ordering::Relaxed);
    }
    if let Some(request) = bridge::STATUS.input_observed(model, input, observed_at, now) {
        bridge::set_request(request);
    }
    if model.cancel_collection() {
        bridge::cancel_collection(model.state().request.revision);
    }
}
/// Applies confirmed capture `action` using `captures`, live `model`, affine
/// `bytes`, reusable `decoder` and boot-relative `now` ms.
///
/// Save freezes current latch
/// and revision before queuing; failure restores any unsent lease and completes
/// Busy/Changed instead. Local storage actions never initiate inspection traffic.
fn action_apply(
    action: cap::Action,
    captures: &mut cap::CaptureUi,
    model: &mut Probe,
    bytes: &mut Option<&'static mut [u8; PAYLOAD_MAX]>,
    decoder: &mut capture::Decoder,
    now: u64,
) {
    let (id, operation, needs_bytes) = match action {
        cap::Action::LiveDetails => {
            live_input_apply(model, Input::Details, now);
            return;
        }
        cap::Action::Recover => {
            live_input_apply(model, Input::Recover, now);
            return;
        }
        cap::Action::Refresh { id } => {
            if model.state().screen == discovery::Screen::List && model.selected_device().is_some() {
                live_input_apply(model, Input::Details, now);
            }
            (id, storage::UiOperation::List, true)
        }
        cap::Action::Load { id, slot } => (id, storage::UiOperation::Load(slot), true),
        cap::Action::Reset { id, slot } => {
            if !matches!(model.state().phase, RadioPhase::Paused | RadioPhase::Scanning) {
                bridge::STATUS.capture_complete(captures, id, &cap::Completion::failed(cap::UiError::Busy));
                return;
            }
            (id, storage::UiOperation::Reset(slot), false)
        }
        cap::Action::Save {
            id,
            slot,
            revision,
            overwrite,
        } => {
            if model.state().request.revision != revision || context(model).save != cap::SaveAvailability::Ready {
                bridge::STATUS.capture_complete(captures, id, &cap::Completion::failed(cap::UiError::Changed));
                return;
            }
            // Freeze the current atomic latch, not the previous rendered frame.
            model.state_mut().fault_latch = bridge::STATUS.fault_latch();
            let result = bytes
                .as_deref_mut()
                .ok_or(capture::CaptureError::InvalidState)
                .and_then(|buffer| decoder.encode(model, build_identity(), Instant::now().as_millis(), buffer));
            match result {
                Ok(encoded) => {
                    let Ok(length) = u16::try_from(encoded) else {
                        bridge::STATUS.capture_complete(captures, id, &cap::Completion::failed(cap::UiError::Storage));
                        return;
                    };
                    let operation = if overwrite {
                        storage::UiOperation::Replace { slot, length }
                    } else {
                        storage::UiOperation::Save { slot, length }
                    };
                    (id, operation, true)
                }
                Err(error) => {
                    probe_log!(warn, "probe.capture encode {=str}", error.label());
                    bridge::STATUS.capture_complete(captures, id, &cap::Completion::failed(cap::UiError::Changed));
                    return;
                }
            }
        }
    };
    let buffer = if needs_bytes { bytes.take() } else { None };
    if needs_bytes && buffer.is_none() {
        bridge::STATUS.record(Fault::Storage);
        bridge::STATUS.capture_complete(captures, id, &cap::Completion::failed(cap::UiError::Busy));
        return;
    }
    if let Err(TrySendError::Full(request)) = storage::UI_REQUEST.try_send(storage::UiRequest { id, operation, buffer })
    {
        if let Some(returned) = request.buffer {
            *bytes = Some(returned);
        }
        bridge::STATUS.record(Fault::Storage);
        bridge::STATUS.capture_complete(captures, id, &cap::Completion::failed(cap::UiError::Busy));
    }
}
/// Returns current build digest/availability and configured clock/profile metadata
/// for capture provenance; no clock, hardware capacity or RF behavior is measured.
fn build_identity() -> capture::BuildIdentity {
    capture::BuildIdentity {
        source_digest: crate::BLE_PROBE_SOURCE_DIGEST,
        source_identity_available: crate::SOURCE_IDENTITY_AVAILABLE,
        cpu_hz: clk_sys_freq(),
        spi_hz: ACTUAL_SPI_HZ,
        profile: if cfg!(feature = "cpu280-spi70-1v30") {
            capture::BuildProfile::Expert280
        } else {
            capture::BuildProfile::Stock
        },
    }
}
