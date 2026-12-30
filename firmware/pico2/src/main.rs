#![feature(
    marked_unchecked_type_aliases,
    multiple_supertrait_upcastable,
    must_not_suspend,
    non_exhaustive_omitted_patterns_lint,
    strict_provenance_lints,
    supertrait_item_shadowing,
    unqualified_local_imports
)]
#![cfg_attr(doc, feature(rustdoc_missing_doc_code_examples))]
#![cfg_attr(doc, deny(rustdoc::missing_doc_code_examples))]
#![doc(test(attr(deny(warnings))))]
#![deny(clippy::print_stderr, clippy::print_stdout)]
//! Pico 2 W dashboard boot and core0 control/render integration.
//! Two affine framebuffers cross a capacity-one SPI task boundary; all UI/LED
//! completion effects use the matching transfer token. Core1 owns acquisition.
//! Flash saves drain display ownership and park participating owners before ROM
//! mutation; receive timeouts never cancel DMA. Hardware faults retain owners
//! until watchdog recovery. Default vehicle channels remain unavailable.
#![no_std]
#![no_main]

/// Once-per-boot reporting of bounded cache identity exhaustion.
pub mod cache_reporting;
/// Exclusive hardware adapters for panel, LEDs, flash and watchdog.
pub mod drivers;
/// Optional encoder polling and bounded event publication.
pub mod peripherals;
/// Cycle/stack/log observations and optional diagnostic exports.
pub mod profiling;
/// Incremental Debug and Logs rendering from coherent snapshots.
pub mod screens;
/// Shared page and application-state compatibility exports.
pub mod state;
/// Cross-core acquisition, display and finite maintenance supervision.
pub mod tasks;
/// Shared visual constants and UI compatibility exports.
pub mod ui;
/// One-time embedded configuration parsing before task startup.
mod view_config;

/// Shared configuration constants used by the hardware adapters.
pub mod config {
    pub(crate) use dashboard_pico2::config::*;
}
use defmt_rtt as _;
use embassy_executor::{Executor, SpawnError, SpawnToken, Spawner};
use embassy_rp::dma::InterruptHandler as DmaInterruptHandler;
use embassy_rp::i2c::InterruptHandler as I2cInterruptHandler;
#[cfg(feature = "ble-obd")]
use embassy_rp::pio;
use embassy_rp::{binary_info, bind_interrupts, peripherals as rp_pins};
use panic_probe as _;

use crate::drivers::{display_spi_config, get_actual_spi_freq};
pub(crate) use crate::profiling::log_buffer::{log_fault, log_info};
use crate::tasks::{EXECUTOR_CORE1, acquisition_task};

// These exact arrays are consumed at runtime and independently checked in the ELF.
#[used]
#[unsafe(no_mangle)]
#[unsafe(link_section = ".startup_profile")]
/// Exact encoded startup policy retained for independent linked-image admission.
static DASHBOARD_STARTUP_PROFILE: [u8; 16] = *include_bytes!(concat!(env!("OUT_DIR"), "/startup_profile.bin"));
/// Original converted-asset byte length, excluding the retained sentinel.
const STARTUP_ASSET_LENGTH: usize = include_bytes!(concat!(env!("OUT_DIR"), "/startup_asset.bin")).len();
#[used]
#[unsafe(no_mangle)]
#[unsafe(link_section = ".startup_asset")]
/// Converted bounded artwork plus one zero sentinel; parsers exclude the sentinel.
static DASHBOARD_STARTUP_ASSET: [u8; STARTUP_ASSET_LENGTH + 1] = {
    // A retained zero sentinel gives even an absent asset a concrete linked object.
    // The runtime parser receives only the original asset bytes.
    let source = include_bytes!(concat!(env!("OUT_DIR"), "/startup_asset.bin"));
    let mut bytes = [0; STARTUP_ASSET_LENGTH + 1];
    bytes.split_at_mut(STARTUP_ASSET_LENGTH).0.copy_from_slice(source);
    bytes
};

#[unsafe(link_section = ".bi_entries")]
#[used]
/// Read-only picotool name/description/version/build metadata; no runtime authority.
pub(crate) static PICOTOOL_ENTRIES: [binary_info::EntryAddr; 4] = [
    binary_info::rp_program_name!(c"pico2-dashboard"),
    binary_info::rp_program_description!(c"OBD-II Dashboard for EA888.3 on PIM715 Display"),
    binary_info::rp_cargo_version!(),
    binary_info::rp_program_build_attribute!(),
];

/// Core0 indicator control and boot diagnostics.
pub mod indicators;
use self::indicators::{apply_backlight, apply_indicator, data_mode, log_settings_error, vreg_setting_mv};

#[cfg(any(
    all(feature = "demo", feature = "longan-rx12"),
    all(feature = "demo", feature = "ble-obd"),
    all(feature = "longan-rx12", feature = "ble-obd")
))]
compile_error!("Select exactly one acquisition backend: demo, ble-obd or longan-rx12");

/// Starts core1 DWT profiling at `cpu_freq_hz` and runs acquisition forever.
///
/// `stack_bottom`/`stack_top` bound stack observations, and
/// `resources` transfers uninitialized source ownership. Panics on executor/task allocation failure; no
/// return path releases owners.
fn core1_main(
    cpu_freq_hz: u32,
    stack_bottom: u32,
    stack_top: u32,
    resources: tasks::acquisition::Resources,
) -> ! {
    profiling::init(cpu_freq_hz);
    let executor = EXECUTOR_CORE1.init(Executor::new());
    executor.run(|spawner| {
        spawn_owner(spawner, acquisition_task(stack_bottom, stack_top, resources));
    })
}

bind_interrupts!(
/// Core0 DMA0 display, optional DMA1/PIO0 radio, and I2C0 interrupt bindings.
struct Irqs {
    DMA_IRQ_0 => DmaInterruptHandler<rp_pins::DMA_CH0>,
        #[cfg(feature = "ble-obd")] DmaInterruptHandler<rp_pins::DMA_CH1>;
    I2C0_IRQ => I2cInterruptHandler<rp_pins::I2C0>;
    #[cfg(feature = "ble-obd")]
    PIO0_IRQ_0 => pio::InterruptHandler<rp_pins::PIO0>;
});

/// Enqueues an exclusive owner from its allocated `task` on the current core's `spawner`.
///
/// # Panics
/// A busy task slot indicates a second launch of a single-owner task.
fn spawn_owner<S>(
    spawner: Spawner,
    task: Result<SpawnToken<S>, SpawnError>,
) {
    let started = match task {
        Ok(token) => {
            spawner.spawn(token);
            true
        }
        Err(SpawnError::Busy) => false,
    };
    assert!(started, "dashboard owner task already started");
}

// CLIPPY-LOCAL D003 — The boot shim only runs on core0.
#[expect(clippy::future_not_send, reason = "The Embassy entrypoint retains the core0 Spawner")]
/// Single entrypoint for parsing before the render task becomes resident.
mod boot {
    use super::{Spawner, dashboard_task, spawn_owner, view_config};
    #[embassy_executor::main]
    /// Parses configuration once, then uses `spawner` to enqueue the large dashboard
    /// task so its poll frame is absent during parsing. Returns after enqueue; panics
    /// on task allocation failure. No hardware is initialized by this boot shim.
    async fn main(spawner: Spawner) {
        // Configuration parsing must finish before the large dashboard poll frame
        // becomes resident. spawn only enqueues; Embassy polls this task after the
        // boot task returns. Do not replace this boundary with an async await.
        let configuration = view_config::initialize();
        spawn_owner(spawner, dashboard_task(spawner, configuration));
    }
}

/// Core0 input, startup, rendering and transfer phases.
pub mod runtime;
pub(crate) use self::owner::dashboard_task;
// CLIPPY-LOCAL D004 — Embassy emits two functions for this single owner.
#[expect(
    clippy::future_not_send,
    reason = "The dashboard owns a core0 Spawner and local Watch receivers"
)]
/// Local executor task and its generated allocation entrypoint.
pub mod owner {

    use core::sync::atomic::Ordering;

    use dashboard_pico2::view_config as views;
    use embassy_executor::Spawner;
    use embassy_time::{Instant, Timer};

    use crate::drivers::St7789Renderer;
    use crate::{profiling, runtime, tasks};
    #[embassy_executor::task]
    /// Owns core0 hardware/control/render state after boot admission and never returns.
    ///
    /// `spawner` launches sole peripheral owners; immutable `dashboard_configuration` supplies accepted
    /// settings and explicit fallback evidence. Boot qualifies flash before core1, initializes
    /// panel/encoder, then renders token-bound presentations. Errors retain prior valid settings or exit
    /// startup where supported; ownership, timing and transfer invariant violations panic for independent
    /// watchdog recovery. Never cancel this future: it may own buffers or a maintenance ticket.
    ///
    /// # Panics
    /// Hardware initialization, task allocation, invalid boot data or violated frame and save invariants prevent
    /// continued operation.
    pub(crate) async fn dashboard_task(
        spawner: Spawner,
        dashboard_configuration: &'static views::BootConfig,
    ) -> ! {
        let mut pending = runtime::prepare(dashboard_configuration);
        pending.initialize_panel().await;
        let [mut render_frame, second_frame] = runtime::leases();
        #[cfg(feature = "target-bench")]
        profiling::target_bench::run(render_frame.buffer());
        let mut spare_frame = Some(second_frame);
        let mut state = pending.launch(spawner);
        let mut streams = runtime::Streams::claim();
        let mut flush_in_progress = None;
        loop {
            let frame_start = Instant::now();
            // Give the SAVING state one normal presentation before maintenance.
            let save_this_frame = state.save_due();
            let mut input_work = profiling::RenderWork::new(state.cpu_hz());
            let observation = state.observe(&mut streams);
            let scene = state.scene(&observation, &mut input_work).await;
            let render_start = Instant::now();
            let input_cycles = input_work.finish();
            let mut render_work = profiling::RenderWork::new(state.cpu_hz());
            let (token, orientation) = state.begin(&render_frame);
            let mut display = St7789Renderer::with_geometry(render_frame.buffer(), orientation.geometry());
            if state.starting() {
                if !state
                    .draw_startup(&mut display, token, &observation, &mut render_work)
                    .await
                {
                    continue;
                }
            } else {
                state
                    .draw_page(&mut display, token, &scene, &observation, &mut render_work)
                    .await;
            }
            state.overlay(&mut display, &scene);
            let render_end = Instant::now();
            let render_cycles = render_work.finish();
            let work_cycles = input_cycles
                .zip(render_cycles)
                .and_then(|(input_count, render)| input_count.checked_add(render));

            state.ready(token);
            let wait_start = Instant::now();
            let next_frame = if let Some(expected) = flush_in_progress.take() {
                state.complete(expected).await
            } else {
                // CLIPPY-LOCAL D029 — Both leases must exist before a new display submission.
                #[expect(
                    clippy::expect_used,
                    reason = "A lost lease must halt without releasing the other framebuffer."
                )]
                {
                    spare_frame.take().expect("missing spare framebuffer")
                }
            };
            let blocked_us = wait_start.elapsed().as_micros();
            tasks::recovery::DISPLAY_PENDING.store(false, Ordering::Relaxed);
            if save_this_frame {
                // Keep both leases during the maintenance barrier.
                state.save(token).await;
                spare_frame = Some(next_frame);
                continue;
            }
            let damage = state.damage(orientation, &render_frame, &next_frame, &scene);
            let idle = damage.0.is_empty();
            let trace = state.trace(render_start, render_end, blocked_us, render_cycles, idle);
            if idle {
                state.idle(token, &scene);
                spare_frame = Some(next_frame);
                tasks::recovery::DISPLAY_PENDING.store(false, Ordering::Relaxed);
                Timer::after_millis(16).await;
            } else {
                state
                    .submit(render_frame, token, orientation, trace, &scene, damage)
                    .await;
                if cfg!(feature = "serial-display") {
                    spare_frame = Some(state.complete(token).await);
                    tasks::recovery::DISPLAY_PENDING.store(false, Ordering::Relaxed);
                } else {
                    flush_in_progress = Some(token);
                }
                render_frame = next_frame;
            }
            state.finish_frame(
                frame_start,
                work_cycles,
                observation.current_fps(),
                #[cfg(feature = "frame-trace")]
                &mut streams,
            );
        }
    }
}
