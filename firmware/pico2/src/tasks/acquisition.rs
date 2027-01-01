//! Core1 source owner, bounded sample publication and maintenance-aware liveness.

#[cfg(feature = "longan-rx12")]
use core::{future::poll_fn, task::Poll};

use dashboard_pico2::acquisition::DashboardSnapshot;
use dashboard_pico2::config::vehicle;
use dashboard_pico2::cpu_math::CycleWindow;
use dashboard_pico2::diagnostic_values::WorkObservation;
#[cfg(feature = "longan-rx12")]
use dashboard_pico2::diagnostics::service::{LinkSnapshot, LinkState, Vehicle};
#[cfg(all(feature = "longan-rx12", feature = "frame-trace"))]
use dashboard_pico2::diagnostics::session::Telemetry;
use dashboard_pico2::maintenance::{Command, Owner};
use dashboard_pico2::stack_samples::StackSamples;
use dashboard_pico2::{acquisition, cpu_cycles, maintenance, memory, view_config as views, warning_state};
#[cfg(not(feature = "longan-rx12"))]
use dashboard_pico2::{acquisition::AcquisitionModel, demo};
use embassy_rp::clocks;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel;
use embassy_sync::signal::Signal;
use embassy_sync::watch;
use embassy_sync::watch::Watch;
use embassy_time::{Duration, Instant, Timer};

#[cfg(feature = "longan-rx12")]
use crate::drivers::longan;
use crate::tasks::{CORE1_OBSERVATION, recovery};
use crate::{log_info, profiling};

/// Latest coherent sample/statistics/reset-ack snapshot; intermediate publications coalesce.
pub(crate) static DASHBOARD_VALUES: Watch<CriticalSectionRawMutex, DashboardSnapshot, 1> = Watch::new();
// Only the newest requested generation matters. The acquisition owner echoes
// its acknowledgement in the same snapshot as the reset statistics.
/// Capacity-one explicit warning acknowledgement command; producer retries identical pending requests.
pub(crate) static WARNING_COMMANDS: Channel<CriticalSectionRawMutex, warning_state::WarningCommand, 1> = Channel::new();
/// Latest requested reset generation; newer requests replace earlier unconsumed ones.
pub(crate) static RESET_STATISTICS: Signal<CriticalSectionRawMutex, u64> = Signal::new();
#[cfg(feature = "longan-rx12")]
/// Latest optional wired transport state; independent from measurement freshness.
pub(crate) static VEHICLE_LINK: Watch<CriticalSectionRawMutex, LinkSnapshot, 1> = Watch::new();
#[cfg(all(feature = "longan-rx12", feature = "frame-trace"))]
/// Latest diagnostic export sequence, publication milliseconds and bounded session telemetry.
pub(crate) static VEHICLE_DIAGNOSTICS: Watch<CriticalSectionRawMutex, (u64, u64, Telemetry), 1> = Watch::new();

/// Immutable shared configuration and optional uninitialized core1 UART tokens.
pub(crate) struct Resources {
    #[cfg(not(feature = "longan-rx12"))]
    /// Core0 sample taken before core1 startup, anchoring demo elapsed time.
    pub start_time: Instant,
    /// Boot-admitted config whose immutable storage outlives both cores.
    pub configuration: &'static views::ValidatedConfig,
    #[cfg(feature = "longan-rx12")]
    /// UART/pin ownership moved to core1 before constructing its IRQ-bound driver.
    pub uart: longan::Resources,
}

// Return the unwrapped owner directly into the future's storage. Unwrapping a
// fallible preparation inside this boundary keeps a Result<Vehicle> carrier out
// of the async poll. Review every linked caller-plus-constructor frame.
#[cfg(feature = "longan-rx12")]
#[inline(never)]
/// Consumes `resources` on core1 and returns the prepared wired-source owner.
///
/// # Panics
/// Panics on invalid profile or wrong hardware context; the non-inlined boundary
/// avoids retaining a large fallible constructor carrier in every async poll.
fn configured_vehicle(resources: Resources) -> Vehicle<'static, longan::HardwarePort> {
    // CLIPPY-LOCAL D034 — The UART owner cannot switch to another transport on initialization failure.
    #[expect(
        clippy::expect_used,
        reason = "A rejected wired profile cannot release UART ownership or switch data sources."
    )]
    let prepared = Vehicle::prepare_configured(
        longan::HardwarePort::new(resources.uart),
        vehicle::PROFILE,
        Instant::now().as_millis(),
        resources.configuration,
    )
    .expect("invalid vehicle profile");
    prepared.assemble()
}

// Isolate one-time construction from the frame used by every resumed poll.
// This boundary also covers the historical unavailable acquisition backend.
#[cfg(not(feature = "longan-rx12"))]
#[inline(never)]
/// Borrows `resources` and returns demo-configured acquisition only for demo;
/// all other builds retain unavailable vehicle channels with the configured responder.
fn configured_model(resources: &Resources) -> AcquisitionModel<&'static views::ValidatedConfig> {
    if cfg!(feature = "demo") {
        AcquisitionModel::demo_configured(resources.configuration)
    } else {
        AcquisitionModel::configured(resources.configuration, vehicle::PROFILE.responder)
    }
}

// Publication owns the by-value Watch copies in a separate call frame. Keeping
// them in the async poll also reserves them during Vehicle construction.
#[inline(never)]
/// Publishes `model` through `sender` only when its identity differs from `previous`, or identity is
/// unavailable.
///
/// A missing `previous` forces a copy during maintenance. The caller filters
/// duplicate producer steps before entering this isolated, stack-checked frame.
/// Recheck the snapshot proof and update `previous` only after sending.
fn publish_snapshot(
    #[cfg(feature = "longan-rx12")] model: &Vehicle<'_, longan::HardwarePort>,
    #[cfg(not(feature = "longan-rx12"))] model: &AcquisitionModel<&views::ValidatedConfig>,
    sender: &watch::DynSender<'_, DashboardSnapshot>,
    previous: &mut Option<acquisition::PublicationIdentity>,
) {
    let snapshot = model.snapshot();
    let identity = snapshot.publication_identity();
    if identity.is_none() || *previous != identity {
        sender.send(snapshot);
        *previous = identity;
    }
}

/// Publish `model` to `sender` and refresh `previous` unless both proofs exist
/// and match. Demo changes every tick. Maintenance always takes the forced path.
fn publish_if_changed(
    #[cfg(feature = "longan-rx12")] model: &Vehicle<'_, longan::HardwarePort>,
    #[cfg(not(feature = "longan-rx12"))] model: &AcquisitionModel<&views::ValidatedConfig>,
    sender: &watch::DynSender<'_, DashboardSnapshot>,
    previous: &mut Option<acquisition::PublicationIdentity>,
) {
    if cfg!(feature = "demo") || previous.is_none() || *previous != model.publication_identity() {
        publish_snapshot(model, sender, previous);
    }
}

/// Publishes the elapsed `work_window` and current depth from `stack_samples`.
/// Advances `last_util_calc` only after storing the coherent observation.
fn publish_work(
    last_util_calc: &mut Instant,
    work_window: &mut CycleWindow,
    stack_samples: &mut StackSamples,
) {
    let now = Instant::now();
    let util = work_window.finish(clocks::clk_sys_freq(), now.duration_since(*last_util_calc).as_micros());

    // Sampled depth only; never read live stack memory or claim a HWM.
    let observed = stack_samples.observe(memory::stack_pointer());
    CORE1_OBSERVATION.lock(|slot| {
        slot.set(WorkObservation {
            at_us: Some(now.as_micros()),
            work_tenths: util,
            stack_bytes: observed,
        });
    });
    *last_util_calc = now;
}

#[cfg(not(feature = "longan-rx12"))]
/// Applies optional demo data relative to `start_time`, then pending warnings and expiry to `model`.
///
/// # Panics
/// Debug checks reject divergent demo streams or an inconsistent warning acknowledgement.
fn local_step(
    model: &mut AcquisitionModel<&views::ValidatedConfig>,
    start_time: Instant,
) {
    if cfg!(feature = "demo") {
        let elapsed_ms = start_time.elapsed().as_millis();
        let captured_ms = Instant::now().as_millis();
        let scalar = model.ingest_batch(demo::values(elapsed_ms), captured_ms);
        let ignition = model.ingest_ignition_demo(demo::ignition_values(elapsed_ms), captured_ms);
        // Both synthetic streams share the same sample clock. An equal
        // timestamp rejects both, without advancing either history.
        debug_assert_eq!(scalar, ignition, "demo sample clocks diverged");
    }
    let now = Instant::now().as_millis();
    if let Ok(command) = WARNING_COMMANDS.try_receive() {
        let outcome = model.apply_warning_command(command, now);
        debug_assert_eq!(outcome.request_id, command.request_id, "stale warning response");
        debug_assert_eq!(outcome.accepted & outcome.rejected, 0, "overlapping rule outcomes");
        debug_assert_eq!(
            outcome.accepted | outcome.rejected,
            command.rules,
            "missing rule outcomes"
        );
    }
    model.tick(now);
}

/// Services a fresh maintenance `command` while retaining `model` and its snapshot `sender`.
///
/// Publishes wired invalidation to `link_sender` where enabled. Updates `last_resume` after
/// draining pending transport work. Never cancel during a partially sent UART command.
///
/// # Panics
/// Resuming a paused transport must satisfy its clock and ownership checks.
// CLIPPY-LOCAL D042 — Parking runs only inside the core1 acquisition task.
#[expect(
    clippy::future_not_send,
    reason = "Core1 holds a borrowed dynamic Watch sender across park waits"
)]
async fn maintain(
    command: Command,
    #[cfg(feature = "longan-rx12")] model: &mut Vehicle<'_, longan::HardwarePort>,
    #[cfg(not(feature = "longan-rx12"))] model: &AcquisitionModel<&views::ValidatedConfig>,
    sender: &watch::DynSender<'_, DashboardSnapshot>,
    last_resume: &mut Option<maintenance::Request>,
    #[cfg(feature = "longan-rx12")] link_sender: &watch::DynSender<'_, LinkSnapshot>,
) {
    let request = match command {
        Command::Park(identity) | Command::Resume(identity) => identity,
    };
    if *last_resume != Some(request) {
        if matches!(command, Command::Park(_)) {
            #[cfg(feature = "longan-rx12")]
            let accepted = model.request_pause(Instant::now().as_millis()).is_ok();
            let mut published = false;
            while super::maintenance::command() == Some(Command::Park(request)) {
                let now = Instant::now().as_millis();
                #[cfg(feature = "longan-rx12")]
                let ready = {
                    if accepted {
                        poll_fn(|cx| {
                            model.step(cx, now);
                            Poll::Ready(())
                        })
                        .await;
                    }
                    accepted && model.paused()
                };
                #[cfg(not(feature = "longan-rx12"))]
                let ready = true;
                let in_time = now
                    .checked_sub(request.started_ms())
                    .is_some_and(|ms| ms <= maintenance::PREPARE_MS);
                if ready && !published {
                    // Publish intentional transport invalidation before
                    // acknowledging park; retain original sample ages.
                    publish_snapshot(model, sender, &mut None);
                    #[cfg(feature = "longan-rx12")]
                    link_sender.send(model.link());
                    published = true;
                    super::maintenance::acknowledge(
                        Command::Park(request),
                        Owner::Acquisition,
                        in_time && super::maintenance::core1_ready(),
                    );
                } else if !in_time {
                    super::maintenance::acknowledge(Command::Park(request), Owner::Acquisition, false);
                } else {
                    // Drain while time remains, or wait for release after publication.
                }
                #[cfg(feature = "longan-rx12")]
                if !accepted || model.link().state == LinkState::Quarantined {
                    super::maintenance::acknowledge(Command::Park(request), Owner::Acquisition, false);
                }
                // Keep SIO/UART interrupts enabled. No HAL lockout or
                // progress increment here; recovery has a fixed grant.
                Timer::after_millis(1).await;
            }
        }
        #[cfg(feature = "longan-rx12")]
        {
            // Another owner may reject preparation before our command
            // finishes. Even cancellation must complete the full frame.
            while model.link().state == LinkState::Maintenance && !model.paused() {
                poll_fn(|cx| {
                    model.step(cx, Instant::now().as_millis());
                    Poll::Ready(())
                })
                .await;
                Timer::after_millis(1).await;
            }
            if model.paused() {
                assert_eq!(
                    model.resume(Instant::now().as_millis()),
                    Ok(()),
                    "invalid vehicle resume"
                );
            }
        }
        *last_resume = Some(request);
        super::maintenance::acknowledge(
            Command::Resume(request),
            Owner::Acquisition,
            super::maintenance::core1_ready(),
        );
    }
}

/// Logs the compiled acquisition backend and returns its polling interval in milliseconds.
fn announce_source() -> u64 {
    log_info!(
        "Acquisition: {}",
        if cfg!(feature = "demo") {
            "DEMO"
        } else if cfg!(feature = "longan-rx12") {
            "VEHICLE raw UART, unqualified"
        } else {
            "VEHICLE unavailable"
        }
    );

    if cfg!(feature = "longan-rx12") {
        1
    } else if cfg!(feature = "demo") {
        10
    } else {
        100
    }
}
pub(crate) use self::owner::acquisition_task;
// CLIPPY-LOCAL D005 — Embassy emits two functions for this single owner.
#[expect(
    clippy::future_not_send,
    reason = "Only core1 holds the non-Sync dynamic Watch sender"
)]
/// Local executor task and its generated allocation entrypoint.
pub mod owner {
    #[cfg(all(feature = "longan-rx12", feature = "frame-trace"))]
    use super::VEHICLE_DIAGNOSTICS;
    use super::{
        CycleWindow,
        DASHBOARD_VALUES,
        Duration,
        Instant,
        RESET_STATISTICS,
        Resources,
        StackSamples,
        Timer,
        cpu_cycles,
        log_info,
        maintain,
        profiling,
        publish_if_changed,
        publish_work,
        recovery,
    };
    #[cfg(feature = "longan-rx12")]
    use super::{LinkSnapshot, Poll, VEHICLE_LINK, WARNING_COMMANDS, configured_vehicle, poll_fn};
    #[cfg(not(feature = "longan-rx12"))]
    use super::{configured_model, local_step};
    #[embassy_executor::task]
    /// Owns source `resources` on core1 and never returns.
    ///
    /// The start time in `resources` anchors demo scalar/cylinder generation independently of screen/startup state;
    /// `stack_bottom` and `stack_top` bound stack observations. Publishes samples/statistics coherently,
    /// acknowledges reset generations, and bounds normal publication to 100 Hz. Maintenance drains wired
    /// commands before parking, keeps IRQs available and resumes through fresh protocol qualification. No
    /// catch-up burst or live ECU qualification is inferred; invalid stack/profile invariants panic.
    ///
    /// # Panics
    /// Invalid stack bounds, a rejected wired profile or an invalid transport resume violate startup or park
    /// invariants.
    pub(crate) async fn acquisition_task(
        stack_bottom: u32,
        stack_top: u32,
        resources: Resources,
    ) -> ! {
        let sender = DASHBOARD_VALUES.dyn_sender();
        let interval_ms = super::announce_source();
        let mut last_util_calc = Instant::now();
        let mut work_window = CycleWindow::new();
        #[cfg(not(feature = "longan-rx12"))]
        let mut model = configured_model(&resources);
        #[cfg(feature = "longan-rx12")]
        let mut model = configured_vehicle(resources);
        #[cfg(feature = "longan-rx12")]
        let link_sender = VEHICLE_LINK.dyn_sender();
        #[cfg(feature = "longan-rx12")]
        let mut previous_link = None;
        let mut previous_snapshot = None;
        let mut last_publication = Instant::now();
        // CLIPPY-LOCAL D035 — Stack samples require the range passed by the launching core.
        #[expect(
            clippy::expect_used,
            reason = "Invalid linked stack bounds prevent safe observation on core1."
        )]
        let mut stack_samples = StackSamples::new(stack_bottom, stack_top).expect("invalid core1 stack bounds");
        let mut last_resume = None;
        #[cfg(all(feature = "longan-rx12", feature = "frame-trace"))]
        let mut diagnostic_export = 0_u64;

        loop {
            if let Some(command) = super::super::maintenance::command() {
                maintain(
                    command,
                    #[cfg(feature = "longan-rx12")]
                    &mut model,
                    #[cfg(not(feature = "longan-rx12"))]
                    &model,
                    &sender,
                    &mut last_resume,
                    #[cfg(feature = "longan-rx12")]
                    &link_sender,
                )
                .await;
            }
            // Start useful-work measurement only after cooperative park ends.
            let work_started = Instant::now();
            let work_start = profiling::read();

            if let Some(generation) = RESET_STATISTICS.try_take()
                && !model.reset_statistics(generation)
            {
                log_info!("Stale statistics reset");
            }
            #[cfg(not(feature = "longan-rx12"))]
            local_step(&mut model, resources.start_time);
            #[cfg(feature = "longan-rx12")]
            {
                let now = Instant::now().as_millis();
                // Always Ready: exposes this executor's waker to bounded HAL polls
                // without suspending between the segmented cycle measurements.
                poll_fn(|cx| {
                    model.step_with_warning(cx, now, WARNING_COMMANDS.try_receive().ok());
                    Poll::Ready(())
                })
                .await;
            }
            // Statistics include every accepted sample before Watch can coalesce.
            // At most 100 Hz publication; no repeated bounded snapshot copy
            // when the backend has neither new data, faults nor a reset ack.
            if previous_snapshot.is_none() || last_publication.elapsed() >= Duration::from_millis(10) {
                // Link and clock updates remain independent of measurement delivery.
                publish_if_changed(&model, &sender, &mut previous_snapshot);
                #[cfg(feature = "longan-rx12")]
                {
                    let link = model.link();
                    if let Some(fault) = link.last_fault
                        && previous_link.is_none_or(|previous: LinkSnapshot| {
                            previous.faults != link.faults || previous.last_fault != link.last_fault
                        })
                    {
                        crate::log_fault!("Link: {:?}", fault);
                    }
                    if previous_link != Some(link) {
                        link_sender.send(link);
                        previous_link = Some(link);
                    }
                }
                last_publication = Instant::now();
            }
            super::super::advance_owned(&recovery::ACQUISITION_PROGRESS);

            let util_due = last_util_calc.elapsed() >= Duration::from_secs(1);
            #[cfg(all(feature = "longan-rx12", feature = "frame-trace"))]
            if util_due && let Some(sequence) = diagnostic_export.checked_add(1) {
                // Build outside the critical section; include export work in the
                // segmented core1 cycle count, and keep publish/session time apart.
                let snapshot = model.telemetry();
                VEHICLE_DIAGNOSTICS
                    .dyn_sender()
                    .send((sequence, Instant::now().as_millis(), snapshot));
                diagnostic_export = sequence;
            }
            let work_end = profiling::read();
            work_window.record(
                cpu_cycles::available(1)
                    .then(|| profiling::elapsed(work_start, work_end, work_started.elapsed().as_micros()))
                    .flatten(),
            );

            if util_due {
                publish_work(&mut last_util_calc, &mut work_window, &mut stack_samples);
            }

            // Never run a burst of overdue catch-up ticks after scheduling delays.
            Timer::after_millis(interval_ms).await;
        }
    }
}
