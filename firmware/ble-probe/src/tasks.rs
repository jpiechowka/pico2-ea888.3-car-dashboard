//! Permanent task wrappers with one concrete instrumented future per hardware owner.
use core::future::{pending, poll_fn};
use core::pin::pin;
use core::sync::atomic::Ordering;

use dashboard_core::ble::runtime::Liveness;
use dashboard_core::display::damage::DamagePlan;
use dashboard_core::display::transfer::flush_plan;
use dashboard_core::health::reset::RecoveryCause;
use dashboard_core::health::{Progress, ProgressMonitor};
use dashboard_core::input_model::{DebouncedButton, DeferredButton, Gesture};
use dashboard_pico2::panel::St7789Flusher;
use dashboard_pico2::recovery_watchdog::RecoveryWatchdog;
use dashboard_pico2::{seesaw, supervision};
use embassy_rp::Peri;
use embassy_rp::gpio::{Input, Level, Output, Pull};
use embassy_rp::i2c::{Async as I2cAsync, I2c};
use embassy_rp::peripherals::{
    I2C0,
    PIN_12,
    PIN_13,
    PIN_14,
    PIN_15,
    PIN_16,
    PIN_17,
    PIN_20,
    PIN_26,
    PIN_27,
    PIN_28,
    SPI0,
};
use embassy_rp::spi::{Async, Spi};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel;
use embassy_time::{Instant, Timer};

pub(crate) use self::radio_owner::probe_radio_task;
use crate::bridge::Control as UiInput;
use crate::{bridge, maintenance, metrics, radio, ui};

// CLIPPY-LOCAL P004 — The bus and host share one executor.
#[expect(clippy::future_not_send, reason = "The CYW runner owns core0-local ioctl state")]
/// Runs the radio on the same core as its host stack.
mod radio_owner {
    use super::{metrics, pin, poll_fn, radio};

    #[embassy_executor::task]
    /// Owns radio `resources` on core0 indefinitely, measuring actual owner polls.
    /// Radio failures retain the bus owner until watchdog recovery; never cancel it.
    pub(crate) async fn probe_radio_task(resources: radio::Resources) {
        let mut owner = pin!(radio::run(resources));
        metrics::measure(0, poll_fn(|cx| radio::poll_owner(owner.as_mut(), cx))).await;
    }
}

#[embassy_executor::task]
/// Returns the single core1 UI future wrapped in polling-work instrumentation;
/// avoids constructing a second large async future on the startup stack.
pub(crate) fn probe_ui_task() -> impl Future<Output = !> {
    // Own the future once; an outer async wrapper materializes another full
    // UI future on the stack before its first poll on the pinned compiler.
    metrics::measure(1, ui::probe_ui_task_run())
}

#[embassy_executor::task]
/// Owns SPI0 `spi`, command/data `dc`, chip-select `cs` and backlight `bl`.
///
/// Initializes with backlight off, then transfers each READY frame in full and
/// returns it to FREE only after HAL success/CS high. Failure latches fatal state
/// and retains the framebuffer forever until watchdog reset; never cancel SPI.
pub(crate) async fn probe_display_task(
    spi: Spi<'static, SPI0, Async>,
    dc: Peri<'static, PIN_16>,
    cs: Peri<'static, PIN_17>,
    bl: Peri<'static, PIN_20>,
) -> ! {
    metrics::measure(0, pin!(display_loop(spi, dc, cs, bl))).await
}

/// Initializes `spi`, `dc` and `cs`, enabling `bl` after the first completed frame.
/// Never returns or recycles a buffer whose transfer failed.
async fn display_loop(
    spi: Spi<'static, SPI0, Async>,
    dc: Peri<'static, PIN_16>,
    cs: Peri<'static, PIN_17>,
    bl: Peri<'static, PIN_20>,
) -> ! {
    let mut light = Output::new(bl, Level::Low);
    let mut display = St7789Flusher::new(spi, Output::new(dc, Level::Low), Output::new(cs, Level::High));
    bridge::DISPLAY_ACTIVE.store(true, Ordering::SeqCst);
    if display.init().await.is_err() {
        probe_log!(error, "Probe display init failed; watchdog recovery");
        bridge::DISPLAY_FATAL.store(true, Ordering::Relaxed);
        pending::<()>().await;
    }
    bridge::DISPLAY_ACTIVE.store(false, Ordering::SeqCst);
    loop {
        let frame = bridge::READY.receive().await;
        bridge::DISPLAY_ACTIVE.store(true, Ordering::SeqCst);
        // Never timeout/drop the SPI future or return its buffer on failure.
        if flush_plan(&mut display, frame.pixels, &DamagePlan::full(), || {})
            .await
            .is_err()
        {
            probe_log!(error, "Probe display transfer failed; buffer quarantined");
            bridge::DISPLAY_FATAL.store(true, Ordering::Relaxed);
            pending::<()>().await;
        }
        light.set_high();
        bridge::DISPLAY_ACTIVE.store(false, Ordering::SeqCst);
        metrics::frame_completed();
        bridge::frame_presented(frame.prompt_id, Instant::now().as_millis());
        bridge::FREE.send(frame.pixels).await;
    }
}

#[embassy_executor::task]
/// Owns active-low buttons `button_a`, `button_b`, `button_x`, `button_y` on core0 and sends bounded controls.
/// Never returns. Polls every 10 ms after handling; queue backpressure can extend the interval.
///
/// A hold inspects, X distinguishes short/hold, and Y hold requests recovery.
/// Collector-only B uses deferred short/hold: next peer on release, or a local
/// ECU-read confirmation after two seconds; the hold never confirms or transmits.
/// This permanent task does not directly start BLE or mutate capture storage.
pub(crate) async fn probe_inputs_task(
    button_a: Peri<'static, PIN_12>,
    button_b: Peri<'static, PIN_13>,
    button_x: Peri<'static, PIN_14>,
    button_y: Peri<'static, PIN_15>,
) -> ! {
    metrics::measure(0, pin!(inputs_loop(button_a, button_b, button_x, button_y))).await
}

/// Samples active-low `button_a`, `button_b`, `button_x` and `button_y` every 10 ms plus backpressure.
/// Never returns. Only collector mode defers B for the collection hold.
async fn inputs_loop(
    button_a: Peri<'static, PIN_12>,
    button_b: Peri<'static, PIN_13>,
    button_x: Peri<'static, PIN_14>,
    button_y: Peri<'static, PIN_15>,
) -> ! {
    let buttons = [
        Input::new(button_a, Pull::Up),
        Input::new(button_b, Pull::Up),
        Input::new(button_x, Pull::Up),
        Input::new(button_y, Pull::Up),
    ];
    let mut deferred = [const { DeferredButton::new() }; 4];
    let mut next = DebouncedButton::new();
    loop {
        let now = Instant::now().as_millis();
        for (index, (button, gesture)) in buttons.iter().zip(&mut deferred).enumerate() {
            if index == 1 && crate::tool_kind() != crate::ToolKind::NgmCollector {
                if next.update(button.is_low(), now) {
                    bridge::emit_control(UiInput::Rotate(1), now).await;
                }
                continue;
            }
            let edges = gesture.update(button.is_low(), now);
            if edges.gesture == Gesture::Short {
                bridge::emit_control(
                    match index {
                        0 => UiInput::Rotate(-1),
                        1 => UiInput::Rotate(1),
                        2 => UiInput::XShort,
                        _ => UiInput::Back,
                    },
                    now,
                )
                .await;
            }
            if edges.gesture == Gesture::Hold {
                bridge::emit_control(
                    match index {
                        0 => UiInput::Click,
                        1 => UiInput::Collect,
                        2 => UiInput::XHold,
                        _ => UiInput::Recover,
                    },
                    now,
                )
                .await;
            }
        }
        bridge::progress(&bridge::INPUT_PROGRESS);
        Timer::after_millis(10).await;
    }
}

#[embassy_executor::task]
/// Owns exclusive I2C0 `bus` indefinitely, initializes/reads the retained encoder,
/// and parks only between complete iterations. Normal failure retries after 200 ms;
/// success waits 20 ms.
///
/// Never returns or cancels I2C: a stall remains owned for supervision.
pub(crate) async fn probe_encoder_task(bus: I2c<'static, I2C0, I2cAsync>) -> ! {
    metrics::measure(0, pin!(encoder_loop(bus))).await
}

/// Never returns. The sole `bus` owner drains old movement after detection and
/// retries failed devices after 200 ms. Never drops an in-flight bus transaction.
async fn encoder_loop(mut bus: I2c<'static, I2C0, I2cAsync>) -> ! {
    Timer::after_millis(50).await;
    let mut connected = false;
    let mut button = DebouncedButton::new();
    let mut last_resume = None;
    loop {
        maintenance::input_boundary(&mut last_resume).await;
        // Shared driver does not cancel I2C. Supervisor resets a stalled owner.
        let result = async {
            if !connected {
                seesaw::init_encoder(&mut bus).await?;
                // Drain any pre-connection movement, propagating transport errors.
                let _initial_movement = seesaw::read_delta(&mut bus).await?;
                button = DebouncedButton::new();
                connected = true;
                bridge::ENCODER_CONNECTED.store(true, Ordering::Relaxed);
                probe_log!(info, "Probe encoder connected");
            }
            if let Some(delta) = seesaw::read_delta(&mut bus).await?
                && delta != 0_i32
            {
                bridge::emit_control(UiInput::Rotate(delta), Instant::now().as_millis()).await;
            }
            if button.update(seesaw::read_button(&mut bus).await?, Instant::now().as_millis()) {
                bridge::emit_control(UiInput::Click, Instant::now().as_millis()).await;
            }
            Ok::<(), seesaw::EncoderError>(())
        }
        .await;
        bridge::progress(&bridge::ENCODER_PROGRESS);
        if result.is_err() {
            bridge::STATUS.encoder_failed(connected);
            if connected {
                probe_log!(warn, "Probe encoder lost; onboard controls remain");
            }
            connected = false;
            bridge::ENCODER_CONNECTED.store(false, Ordering::Relaxed);
            Timer::after_millis(200).await;
        } else {
            Timer::after_millis(20).await;
        }
    }
}

/// Watchdog and PIM715 RGB pin ownership transferred once from boot to supervisor.
pub(crate) struct SupervisorResources {
    /// Sole feeding and retained-failure-record owner.
    pub watchdog: RecoveryWatchdog,
    /// Active-low PIM715 red output on GP26.
    pub red: Peri<'static, PIN_26>,
    /// Active-low PIM715 green output on GP27.
    pub green: Peri<'static, PIN_27>,
    /// Active-low PIM715 blue output on GP28.
    pub blue: Peri<'static, PIN_28>,
}
// Main transfers the sole owner before spawning. Argument-free task creation
// avoids materializing a second complete supervisor future on the stack.
/// One boot-filled mailbox avoiding a duplicated large supervisor task argument.
pub(crate) static SUPERVISOR: Channel<CriticalSectionRawMutex, SupervisorResources, 1> = Channel::new();

#[embassy_executor::task]
/// Returns the permanent core0 supervisor future with per-poll work accounting.
pub(crate) fn probe_supervisor_task() -> impl Future<Output = !> { metrics::measure(0, probe_supervisor_task_run()) }

/// Never returns. Owns watchdog and RGB pins. Checks health every 50 ms and
/// on maintenance requests. Early requests cannot advance routine feeds or LEDs.
///
/// Requires encoder/UI/buttons/display and actual radio bus progress, with a
/// 12-second host-start deadline. First failure records retained cause, latches
/// fatal RGB, and stops feeding; no later healthy observation clears that failure.
async fn probe_supervisor_task_run() -> ! {
    let SupervisorResources {
        mut watchdog,
        red: red_pin,
        green: green_pin,
        blue: blue_pin,
    } = SUPERVISOR.receive().await;
    let mut red = Output::new(red_pin, Level::High);
    let mut green = Output::new(green_pin, Level::High);
    let mut blue = Output::new(blue_pin, Level::High);
    let mut deadline = Instant::now();
    let start = deadline.as_millis();
    let mut monitor = ProgressMonitor::new(start, progress());
    let mut radio = Liveness::new(start);
    let mut failed = false;
    loop {
        let sample = Instant::now();
        let periodic = supervision::periodic(sample, &mut deadline);
        let now = sample.as_millis();
        let progress_result = monitor.observe(now, progress());
        let radio_alive = radio.observe(
            bridge::RADIO_PROGRESS.load(Ordering::Relaxed),
            now,
            !monitor.feeding_allowed(),
        );
        let radio_ready = bridge::RADIO_READY.load(Ordering::Relaxed);
        let radio_fatal = bridge::RADIO_FATAL.load(Ordering::Relaxed);
        let display_fatal = bridge::DISPLAY_FATAL.load(Ordering::Relaxed);
        let requested = bridge::RESET_REQUESTED.load(Ordering::Relaxed);
        let startup_expired = !radio_ready && now.saturating_sub(start) >= 12_000;
        let healthy = !failed
            && progress_result.is_ok()
            && radio_alive
            && !startup_expired
            && !radio_fatal
            && !display_fatal
            && !requested;
        if !healthy && !failed {
            watchdog.record_failure(if let Err(fault) = progress_result {
                fault.into()
            } else if radio_fatal {
                RecoveryCause::RadioFatal
            } else if display_fatal {
                RecoveryCause::DisplayFatal
            } else if requested {
                RecoveryCause::RecoveryRequested
            } else if startup_expired {
                RecoveryCause::RadioStartup
            } else {
                RecoveryCause::RadioStalled
            });
            probe_log!(
                error,
                "Probe watchdog recovery: progress_ok={} progress_fault={=str} radio_alive={} radio_ready={} \
                 radio_fatal={} display_fatal={} requested={}",
                progress_result.is_ok(),
                progress_result.err().map_or("None", |fault| fault.label()),
                radio_alive,
                radio_ready,
                radio_fatal,
                display_fatal,
                requested
            );
            failed = true;
        }
        if healthy {
            use crate::maintenance::{HealthReply, HealthRequest};
            let result = match maintenance::HEALTH_REQUEST.try_receive() {
                Ok(HealthRequest::Begin) => {
                    monitor.begin_maintenance(now, progress()).map(|ticket| {
                        watchdog.feed();
                        maintenance::reply(HealthReply::Begun(ticket));
                    })
                }
                Ok(HealthRequest::End(ticket)) => {
                    monitor.end_maintenance(ticket, now, progress()).map(|()| {
                        maintenance::reply(HealthReply::Ended);
                    })
                }
                Err(_) => Ok(()),
            };
            if let Err(error) = result {
                watchdog.record_failure(error.into());
                probe_log!(error, "probe.flash health {=str}; watchdog recovery", error.label());
                failed = true;
            }
            if periodic && !failed && monitor.feeding_allowed() {
                watchdog.feed();
            }
        }
        // A rejected maintenance ticket must override activity on this sample,
        // even when normal progress passed at the start of the same iteration.
        if periodic || failed {
            let [red_high, green_high, blue_high] = bridge::STATUS.levels(now, failed);
            red.set_level(if red_high { Level::High } else { Level::Low });
            green.set_level(if green_high { Level::High } else { Level::Low });
            blue.set_level(if blue_high { Level::High } else { Level::Low });
        }
        supervision::wait(&maintenance::HEALTH_REQUEST, deadline, failed).await;
    }
}

/// Returns independent wrapping task counters plus display-active state;
/// successful HAL completions supply the display count, never render attempts.
fn progress() -> Progress {
    // The utility's acquisition owner is the encoder. Display tracks actual
    // transfer activity/completion; it does not publish dashboard generations.
    Progress {
        acquisition: bridge::ENCODER_PROGRESS.load(Ordering::Relaxed),
        rendering: bridge::UI_PROGRESS.load(Ordering::Relaxed),
        input: bridge::INPUT_PROGRESS.load(Ordering::Relaxed),
        completed: metrics::completed(),
        submitted: 0,
        display_pending: bridge::DISPLAY_ACTIVE.load(Ordering::Relaxed),
    }
}
