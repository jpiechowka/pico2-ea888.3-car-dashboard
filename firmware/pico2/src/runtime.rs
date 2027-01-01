//! Core0 dashboard preparation, rendering phases and completed-frame effects.
//!
//! The Embassy task retains both leases until a checked submission transfers one to SPI.
use core::sync::atomic::Ordering;

use dashboard_core::sensor_state::SensorSnapshot;
use dashboard_pico2::acquisition::{DashboardSnapshot, ResetRequests};
use dashboard_pico2::cache_diagnostics::{CacheExhaustionSeen, CacheExhaustionStatus};
use dashboard_pico2::configured_scene::Layout;
use dashboard_pico2::control_session::ControlSession;
use dashboard_pico2::controls::ControlGestures;
use dashboard_pico2::dashboard::{DashboardCache, DashboardScene, Overlay};
use dashboard_pico2::diagnostic_values::{FrameWorkObservation, memory_kib, rate_text, work_text};
#[cfg(feature = "longan-rx12")]
use dashboard_pico2::diagnostics::service::LinkSnapshot;
#[cfg(all(feature = "longan-rx12", feature = "frame-trace"))]
use dashboard_pico2::diagnostics::session::Telemetry;
use dashboard_pico2::display::FrameBuffer;
use dashboard_pico2::display::damage::{DamagePlan, PanelHistory};
use dashboard_pico2::display::pipeline::{BufferId, FrameLease, FrameLifecycle, FrameToken};
use dashboard_pico2::display::telemetry::{CompletionRate, FrameTrace, RenderTrace};
#[cfg(feature = "frame-trace")]
use dashboard_pico2::display::window::WindowReport;
use dashboard_pico2::input_trace::InputTracker;
use dashboard_pico2::logging::QualityTransitions;
use dashboard_pico2::presentation::PresentationState;
use dashboard_pico2::settings::Settings;
use dashboard_pico2::settings::policy::{Policy, SaveTicket, Status};
use dashboard_pico2::startup::{Exit, Startup, StartupProfile, StartupTheme};
use dashboard_pico2::status_led::{LedController, PresentedLed, PresentedScene};
use dashboard_pico2::vehicle_status::VehicleStatus;
use dashboard_pico2::view_config::Orientation;
use dashboard_pico2::view_config::startup_asset::{Asset, Validator};
use dashboard_pico2::view_state::WarningPager;
use dashboard_pico2::warning_state::{WarningFeedback, WarningRequests};
use dashboard_pico2::{animations, clock_profile, input_trace, logging, startup, view_config as views};
use embassy_executor::Spawner;
use embassy_rp::config::Config;
use embassy_rp::gpio::{Input, Level, Output, Pull};
use embassy_rp::multicore::Stack;
use embassy_rp::pwm::{Config as PwmConfig, Pwm};
use embassy_rp::spi::Spi;
use embassy_rp::{Peri, clocks, i2c, multicore, peripherals as pins};
use embassy_sync::channel::TrySendError;
use embassy_sync::watch::DynReceiver;
use embassy_time::{Duration, Instant};
use embedded_graphics::prelude::DrawTarget as _;
use static_cell::{ConstStaticCell, StaticCell};

use crate::config::backlight::{PWM_TOP, pwm_divider, pwm_frequency_hz};
use crate::drivers::{St7789Flusher, St7789Renderer};
use crate::peripherals::{ENCODER_EVENTS, encoder_task};
use crate::screens::{ProfilingData, draw_logs_page, draw_profiling_page};
use crate::state::Page;
use crate::tasks::{
    BUFFER_SWAPS,
    BUFFER_WAITS,
    COMPLETED_FRAMES,
    CORE1_STACK,
    DASHBOARD_VALUES,
    FLUSH_BUFFER_IDX,
    FLUSH_REQUESTS,
    display_flush_task,
    wait_completed,
    wait_started,
};
use crate::ui::BLACK;
use crate::{
    DASHBOARD_STARTUP_ASSET,
    DASHBOARD_STARTUP_PROFILE,
    Irqs,
    STARTUP_ASSET_LENGTH,
    apply_backlight,
    apply_indicator,
    cache_reporting,
    core1_main,
    data_mode,
    display_spi_config,
    drivers,
    get_actual_spi_freq,
    log_fault,
    log_info,
    log_settings_error,
    profiling,
    spawn_owner,
    tasks,
    view_config,
    vreg_setting_mv,
};

/// Retained hardware and preferences created before panel initialization.
struct Board {
    /// Immutable admitted configuration, including fallback evidence.
    dashboard_configuration: &'static views::BootConfig,
    /// Configured CPU clock in hertz.
    cpu_freq_hz: u32,
    /// Retained boot classification from the watchdog.
    reset_cause: &'static str,
    /// Visible warning selection and dwell clock.
    warning_pager: WarningPager,
    /// Currently selected admitted view.
    dashboard_layout: Layout<'static>,
    /// Journal owner, never used for writes outside the maintenance barrier.
    settings_flash: drivers::settings_flash::SettingsFlash,
    /// Preference debounce and save generation.
    settings_policy: Policy,
    /// Whether a verified record has been observed.
    has_saved_settings: bool,
    /// Last logged persistence state.
    last_settings_status: Status,
    /// Exclusive RGB PWM owner.
    rgb_led: drivers::rgb_led::RgbLed<'static>,
    /// Configured LED pattern state.
    led_controller: LedController,
    /// Active page, preferences and popup state.
    session: ControlSession,
    /// Exclusive backlight PWM owner.
    backlight_pwm: Pwm<'static>,
    /// Last applied compare and configured divider.
    pwm_config: PwmConfig,
}
/// Tokens that must not be handed to other tasks before panel initialization.
pub(crate) struct Pending {
    /// Sole SPI/DC/CS owner, initialized by the dashboard task before launch.
    panel: St7789Flusher<'static>,
    /// Retained core0 hardware and preferences.
    board: Board,
    /// Started watchdog awaiting its sole supervisor.
    watchdog: drivers::watchdog::RecoveryWatchdog,
    /// Encoder bus before IRQ binding.
    bus: Peri<'static, pins::I2C0>,
    /// Encoder clock pin.
    scl: Peri<'static, pins::PIN_5>,
    /// Encoder data pin.
    sda: Peri<'static, pins::PIN_4>,
    /// Active-low A token.
    button_a: Peri<'static, pins::PIN_12>,
    /// Active-low B token.
    button_b: Peri<'static, pins::PIN_13>,
    /// Active-low X token.
    button_x: Peri<'static, pins::PIN_14>,
    /// Active-low Y token.
    button_y: Peri<'static, pins::PIN_15>,
    #[cfg(feature = "te-trace")]
    /// Optional TE observation input before pull configuration.
    te: Peri<'static, pins::PIN_21>,
    #[cfg(feature = "ble-obd")]
    /// Radio pins and bus resources retained until explicit owner launch.
    radio: tasks::ble::Resources,
}
/// Initializes the selected clocks and returns exclusive peripheral tokens.
///
/// # Panics
/// Repeated hardware initialization violates single ownership.
fn peripherals() -> embassy_rp::Peripherals {
    log_info!("OBD-II Dashboard starting");

    // Pico 2 W: GP23/24/25/29 belong to wireless/VSYS, not LED/VBUS/SMPS.
    // The optional BLE task owns these pins; PIM715 RGB uses GP26/27/28.
    let mut config = Config::default();
    config.clocks = clock_profile::clock_config();
    log_info!(
        "Clock request CPU {} Hz/SPI {} Hz; resolved CPU {} Hz/SPI {} Hz; VSEL {} mV",
        clock_profile::REQUESTED_CPU_HZ,
        clock_profile::REQUESTED_SPI_HZ,
        clock_profile::ACTUAL_CPU_HZ,
        clock_profile::ACTUAL_SPI_HZ,
        clock_profile::VOLTAGE_MV
    );

    embassy_rp::init(config)
}
/// Loads `settings_flash` once and returns normalized boot values, saved-record evidence and write policy.
/// Storage failures retain the diagnostic and disable writes until reboot.
fn load_preferences(settings_flash: &mut drivers::settings_flash::SettingsFlash) -> (Settings, bool, Policy) {
    let (loaded_settings, has_saved_settings, settings_enabled) = match settings_flash.load() {
        Ok(loaded) => (loaded.unwrap_or_default(), loaded.is_some(), true),
        Err(error) => {
            log_settings_error(error);
            (Settings::default(), false, false)
        }
    };
    let initial_settings = loaded_settings.for_boot();
    let settings_policy = if settings_enabled {
        Policy::new(initial_settings, Instant::now().as_millis())
    } else {
        Policy::disabled(initial_settings, Instant::now().as_millis())
    };

    (initial_settings, has_saved_settings, settings_policy)
}
/// Starts acquisition using the exclusive `core` token, `resources` and `cpu_freq_hz` before returning to core0.
///
/// # Panics
/// Invalid stack bounds or a second boot attempt prevent launching the sole acquisition task.
fn launch_acquisition(
    core: Peri<'static, pins::CORE1>,
    cpu_freq_hz: u32,
    resources: tasks::acquisition::Resources,
) {
    let stack = CORE1_STACK.init(Stack::new());
    let stack_bottom = u32::from_le_bytes(stack.mem.as_ptr().addr().to_le_bytes());
    // CLIPPY-LOCAL D017 — The exclusive core1 stack cannot wrap the RP2350 address space.
    #[expect(
        clippy::expect_used,
        reason = "An invalid stack range must halt before core1 receives ownership."
    )]
    let stack_top = stack_bottom
        .checked_add(tasks::CORE1_STACK_BYTES)
        .expect("invalid core1 stack bounds");

    multicore::spawn_core1(core, stack, move || {
        core1_main(cpu_freq_hz, stack_bottom, stack_top, resources);
    });
}
/// Configures the backlight `slice` and `pin` for the boot `session` and `cpu_freq_hz`.
/// Returns the exclusive PWM owner and matching compare cache.
///
/// # Panics
/// A clock incompatible with the required PWM divider prevents launch.
fn backlight(
    slice: Peri<'static, pins::PWM_SLICE2>,
    pin: Peri<'static, pins::PIN_20>,
    session: &ControlSession,
    cpu_freq_hz: u32,
) -> (Pwm<'static>, PwmConfig) {
    // CLIPPY-LOCAL D018 — The backlight needs a valid divider before taking the PWM slice.
    #[expect(
        clippy::expect_used,
        reason = "An unsupported clock must stop boot before PWM ownership transfers."
    )]
    let backlight_divider = pwm_divider(cpu_freq_hz).expect("Unsupported backlight PWM clock");
    let mut pwm_config = PwmConfig::default();
    pwm_config.top = PWM_TOP;
    pwm_config.divider = backlight_divider.into();
    pwm_config.compare_a = session.backlight().compare();
    let backlight_pwm = Pwm::new_output_a(slice, pin, pwm_config.clone());
    log_info!(
        "Configured CPU {} Hz, backlight PWM {} Hz",
        cpu_freq_hz,
        pwm_frequency_hz(cpu_freq_hz, backlight_divider)
    );

    (backlight_pwm, pwm_config)
}
/// Reports `dashboard_configuration` identity and returns the admitted initial layout.
///
/// # Panics
/// The already validated boot view must resolve before core1 starts.
fn boot_layout(dashboard_configuration: &'static views::BootConfig) -> Layout<'static> {
    // CLIPPY-LOCAL D016 — Boot must resolve the validated first view before installing owners.
    #[expect(
        clippy::expect_used,
        reason = "The boot view must be valid while the watchdog is exclusively held."
    )]
    let dashboard_layout = Layout::new(
        &dashboard_configuration.config,
        dashboard_configuration.config.config().boot_view,
        dashboard_configuration.fault.is_some(),
    )
    .expect("validated boot view");
    log_info!("Dashboard config SHA256: {}", view_config::SHA256);
    if let Some(fault) = dashboard_configuration.fault {
        log_fault!("Configuration fallback: {:?}", fault);
    }
    dashboard_layout
}
/// Qualifies flash before core1 starts and prepares panel hardware under `dashboard_configuration`.
/// Returns the uninitialized panel and resources awaiting successful initialization.
///
/// # Panics
/// Repeated startup or rejected layout, clock or stack invariants halt before further handoff.
pub(crate) fn prepare(dashboard_configuration: &'static views::BootConfig) -> Pending {
    let peripherals = peripherals();
    let watchdog = drivers::watchdog::RecoveryWatchdog::start(peripherals.WATCHDOG);
    let reset_cause = watchdog.reset_label();
    log_info!("Previous reset: {}", reset_cause);
    let warning_pager = WarningPager::new();
    let dashboard_layout = boot_layout(dashboard_configuration);
    let cpu_freq_hz = clocks::clk_sys_freq();

    let mut settings_flash = drivers::settings_flash::SettingsFlash::new(peripherals.FLASH);

    let (initial_settings, has_saved_settings, settings_policy) = load_preferences(&mut settings_flash);
    let last_settings_status = settings_policy.status();
    log_info!("Settings: {}", last_settings_status.label(has_saved_settings));

    #[cfg(not(feature = "longan-rx12"))]
    let acquisition_start = Instant::now();
    let acquisition_resources = tasks::acquisition::Resources {
        #[cfg(not(feature = "longan-rx12"))]
        start_time: acquisition_start,
        configuration: &dashboard_configuration.config,
        #[cfg(feature = "longan-rx12")]
        uart: drivers::longan::Resources {
            uart: peripherals.UART0,
            tx: peripherals.PIN_0,
            rx: peripherals.PIN_1,
        },
    };

    launch_acquisition(peripherals.CORE1, cpu_freq_hz, acquisition_resources);
    profiling::init(cpu_freq_hz);

    let mut rgb_led = drivers::rgb_led::RgbLed::new(
        peripherals.PWM_SLICE5,
        peripherals.PIN_26,
        peripherals.PIN_27,
        peripherals.PWM_SLICE6,
        peripherals.PIN_28,
    );
    let mut led_controller = LedController::new();
    rgb_led.apply(led_controller.update(
        &dashboard_configuration.config.config().led,
        PresentedScene::EMPTY,
        true,
        Instant::now().as_millis(),
        dashboard_configuration.config.config().reduced_motion,
    ));

    let cs = Output::new(peripherals.PIN_17, Level::High);
    let dc = Output::new(peripherals.PIN_16, Level::Low);

    // Backlight via PWM for brightness control (GP20 = PWM slice 2, channel A)
    let session = ControlSession::new(
        &dashboard_configuration.config,
        initial_settings.fps(),
        initial_settings.boost_psi(),
    );

    let (backlight_pwm, pwm_config) = backlight(peripherals.PWM_SLICE2, peripherals.PIN_20, &session, cpu_freq_hz);
    let spi = Spi::new_txonly(
        peripherals.SPI0,
        peripherals.PIN_18,
        peripherals.PIN_19,
        peripherals.DMA_CH0,
        Irqs,
        display_spi_config(),
    );

    let panel = St7789Flusher::new(spi, dc, cs);

    Pending {
        panel,
        board: Board {
            dashboard_configuration,
            cpu_freq_hz,
            reset_cause,
            warning_pager,
            dashboard_layout,
            settings_flash,
            settings_policy,
            has_saved_settings,
            last_settings_status,
            rgb_led,
            led_controller,
            session,
            backlight_pwm,
            pwm_config,
        },
        watchdog,
        bus: peripherals.I2C0,
        scl: peripherals.PIN_5,
        sda: peripherals.PIN_4,
        button_a: peripherals.PIN_12,
        button_b: peripherals.PIN_13,
        button_x: peripherals.PIN_14,
        button_y: peripherals.PIN_15,
        #[cfg(feature = "te-trace")]
        te: peripherals.PIN_21,
        #[cfg(feature = "ble-obd")]
        radio: tasks::ble::Resources {
            pio: peripherals.PIO0,
            dma: peripherals.DMA_CH1,
            power: peripherals.PIN_23,
            data: peripherals.PIN_24,
            cs: peripherals.PIN_25,
            clock: peripherals.PIN_29,
        },
    }
}

/// Resides on core0 for the entire dashboard session. Frame leases remain in the task.
pub(crate) struct Runtime {
    /// Hardware and persistent controls.
    board: Board,
    /// Pulled-up physical A.
    btn_a: Input<'static>,
    /// Pulled-up physical B.
    btn_b: Input<'static>,
    /// Pulled-up physical X.
    btn_x: Input<'static>,
    /// Pulled-up physical Y.
    btn_y: Input<'static>,
    /// Button edge and held-input suppression state.
    gestures: ControlGestures,
    /// Decoded startup policy.
    startup_profile: StartupProfile,
    /// Last completed built-in raster per physical lease, independent of panel completion.
    startup_frames: [Option<startup::StartupFrame>; 2],
    /// Immutable count from the admitted configuration, never a count of working ECU sources.
    configured_sources: u8,
    /// Completed-frame startup timing and phase.
    startup: Startup,
    /// Incremental validation while custom art is pending.
    startup_validation: Option<Validator<'static>>,
    /// Admitted splash artwork only.
    startup_asset: Option<Asset<'static>>,
    /// Wall clock origin for the validation deadline.
    startup_validation_started: Instant,
    /// Observed, consumed and submitted input counters.
    input_tracker: InputTracker,
    /// Pending reset input and consumption time in microseconds.
    reset_input: Option<(input_trace::Observation, u64)>,
    /// Already reported cache identity exhaustion.
    cache_seen: CacheExhaustionSeen,
    /// Per-lease retained cell and header state.
    dashboard_cache: DashboardCache,
    /// Display-only smoothing and peak state.
    presentation: PresentationState,
    /// Successful transfer count window.
    fps_meter: CompletionRate,
    /// Most recent successful transfer, absent before completion.
    last_trace: Option<FrameTrace>,
    /// Queued and completed LED identities.
    led_presentation: PresentedLed,
    /// Single retryable acknowledgement request.
    warning_requests: WarningRequests,
    /// Last periodic diagnostic emission.
    last_profile_log: Instant,
    /// Accepted UI work from the last measured iteration.
    core0_work: FrameWorkObservation,
    /// Coherent accepted sample and statistics snapshot.
    measurements: DashboardSnapshot,
    /// Last reported per-source quality.
    quality_transitions: QualityTransitions,
    /// Pending and acknowledged reset identities.
    reset_requests: ResetRequests,
    /// Elapsed animation origin.
    animation_start: Instant,
    /// Checked ownership states for both leases.
    lifecycle: FrameLifecycle,
    /// Completed native orientation and queued damage generation.
    panel_history: PanelHistory,
    /// Orientation most recently rendered into each lease.
    rendered_orientations: [Option<Orientation>; 2],
    /// Admitted journal ticket waiting for a drained display.
    pending_save: Option<SaveTicket>,
}
/// Single-subscriber watch handles. Only the local executor may poll them.
pub(crate) struct Streams {
    /// Latest coalesced measurements.
    measurement_receiver: DynReceiver<'static, DashboardSnapshot>,
    #[cfg(feature = "longan-rx12")]
    /// Latest link state for the optional UART.
    link_receiver: DynReceiver<'static, LinkSnapshot>,
    #[cfg(feature = "longan-rx12")]
    /// Last observed UART state, absent until publication.
    vehicle_link: Option<LinkSnapshot>,
    #[cfg(all(feature = "longan-rx12", feature = "frame-trace"))]
    /// Wired diagnostic export with sequence and boot milliseconds.
    diagnostic_receiver: DynReceiver<'static, (u64, u64, Telemetry)>,
    #[cfg(feature = "frame-trace")]
    /// Most recent complete frame telemetry report.
    frame_window_receiver: DynReceiver<'static, WindowReport>,
}
impl Streams {
    /// Claims every configured dashboard subscriber exactly once and returns the local handles.
    ///
    /// # Panics
    /// A second receiver on a capacity-one stream violates the owner contract.
    pub(crate) fn claim() -> Self {
        // CLIPPY-LOCAL D019 — Acquisition publishes through a capacity-one Watch.
        #[expect(
            clippy::expect_used,
            reason = "The sole snapshot receiver must remain with the live renderer."
        )]
        let measurement_receiver = DASHBOARD_VALUES.dyn_receiver().expect("exclusive measurement receiver");
        #[cfg(feature = "longan-rx12")]
        // CLIPPY-LOCAL D020 — The wired link has one display subscriber.
        #[expect(
            clippy::expect_used,
            reason = "Wired transport requires the sole link receiver on core0."
        )]
        let link_receiver = tasks::acquisition::VEHICLE_LINK
            .dyn_receiver()
            .expect("exclusive wired link receiver");
        #[cfg(feature = "longan-rx12")]
        let vehicle_link = None;
        #[cfg(all(feature = "longan-rx12", feature = "frame-trace"))]
        // CLIPPY-LOCAL D021 — The diagnostic snapshot stream has one exporter.
        #[expect(
            clippy::expect_used,
            reason = "Diagnostic export owns the sole wired telemetry receiver."
        )]
        let diagnostic_receiver = tasks::acquisition::VEHICLE_DIAGNOSTICS
            .dyn_receiver()
            .expect("exclusive wired diagnostic receiver");
        #[cfg(feature = "frame-trace")]
        // CLIPPY-LOCAL D022 — The display window stream has one exporter.
        #[expect(clippy::expect_used, reason = "Only one live display window receiver is permitted.")]
        let frame_window_receiver = tasks::flush::FRAME_WINDOWS
            .dyn_receiver()
            .expect("exclusive frame telemetry receiver");

        Self {
            measurement_receiver,
            #[cfg(feature = "longan-rx12")]
            link_receiver,
            #[cfg(feature = "longan-rx12")]
            vehicle_link,
            #[cfg(all(feature = "longan-rx12", feature = "frame-trace"))]
            diagnostic_receiver,
            #[cfg(feature = "frame-trace")]
            frame_window_receiver,
        }
    }
}
/// Takes both fixed buffers and returns one exclusive lease per buffer.
///
/// # Panics
/// Claiming either framebuffer twice violates the boot contract.
pub(crate) fn leases() -> [FrameLease<'static>; 2] {
    /// First fixed 153600-byte framebuffer, taken once into an affine lease.
    static FRAME_A: ConstStaticCell<FrameBuffer> = ConstStaticCell::new(FrameBuffer::new());
    /// Second fixed framebuffer; no transpose or third framebuffer is allocated.
    static FRAME_B: ConstStaticCell<FrameBuffer> = ConstStaticCell::new(FrameBuffer::new());

    FrameLease::pair(FRAME_A.take(), FRAME_B.take())
}
impl Pending {
    /// Initializes the panel before the task claims either framebuffer.
    /// Never cancel an active SPI or DMA transfer.
    ///
    /// # Panics
    /// Failure leaves the sole panel owner unavailable for display tasks.
    pub(crate) async fn initialize_panel(&mut self) {
        assert_eq!(self.panel.init().await, Ok(()), "display initialization failed");
        log_info!("Display initialized");
    }

    /// Starts watchdog, optional radio, display and input owners using `spawner`.
    /// Must follow successful panel initialization. Returns core0 state with no outstanding transfer.
    ///
    /// # Panics
    /// Duplicate task or flusher allocation would violate single ownership.
    pub(crate) fn launch(
        self,
        spawner: Spawner,
    ) -> Runtime {
        /// One-time static residence of the sole initialized SPI/DC/CS owner.
        static FLUSHER: StaticCell<St7789Flusher<'static>> = StaticCell::new();

        let board = self.board;
        #[cfg(feature = "te-trace")]
        spawn_owner(spawner, tasks::te::observe_te(Input::new(self.te, Pull::None)));
        spawn_owner(spawner, tasks::recovery::recovery_task(self.watchdog));

        #[cfg(feature = "ble-obd")]
        spawn_owner(
            spawner,
            tasks::ble::radio_task(board.dashboard_configuration.config.config().ble, self.radio),
        );

        let flusher: &'static mut St7789Flusher<'static> = FLUSHER.init(self.panel);

        spawn_owner(spawner, display_flush_task(flusher));
        log_info!("Display flush task spawned");

        // I2C0 for STEMMA QT encoder (GP4=SDA, GP5=SCL, 400kHz)
        let mut i2c_config = i2c::Config::default();
        i2c_config.frequency = 400_000;
        let i2c = i2c::I2c::new_async(self.bus, self.scl, self.sda, Irqs, i2c_config);

        // Spawn encoder task — only starts polling after init is fully complete
        spawn_owner(spawner, encoder_task(i2c));
        log_info!("Encoder task spawned");

        let btn_a = Input::new(self.button_a, Pull::Up);
        let btn_b = Input::new(self.button_b, Pull::Up);
        let btn_x = Input::new(self.button_x, Pull::Up);
        let btn_y = Input::new(self.button_y, Pull::Up);

        Runtime::initialize(board, btn_a, btn_b, btn_x, btn_y)
    }
}
/// A single immutable input observation used by every page of one render.
pub(crate) struct Observation {
    /// Boot-relative input and warning timestamp in milliseconds.
    now_ms: u64,
    /// Animation phase at input sampling.
    blink_on: bool,
    /// Link availability at the frame boundary.
    vehicle_status: VehicleStatus,
    /// Wrapping transfer count at the rate sample.
    frame_count: u32,
    /// Current transfer rate if the sample was admitted.
    current_fps: Option<f32>,
    /// Mean successful transfers per second since the page change.
    average_fps: Option<f32>,
}
impl Observation {
    /// Returns this window's rate in transfers per second, or None before admission.
    pub(crate) const fn current_fps(&self) -> Option<f32> { self.current_fps }
}
/// Exact overlays and light state associated with a render.
pub(crate) struct Scene {
    /// Overlay actually drawn within the frame.
    visible_overlay: Option<Overlay>,
    /// LED identity tied to matching transfer completion.
    presented_scene: PresentedScene,
}
impl Runtime {
    /// Retains `board` and active-low `btn_a`, `btn_b`, `btn_x` and `btn_y`.
    /// Returns the initialized runtime with pending artwork validation and empty transfer history.
    fn initialize(
        board: Board,
        btn_a: Input<'static>,
        btn_b: Input<'static>,
        btn_x: Input<'static>,
        btn_y: Input<'static>,
    ) -> Self {
        let lifecycle = FrameLifecycle::new();
        let panel_history = PanelHistory::new();
        // Each retained render buffer remembers its own orientation, including
        // inverted modes that share geometry but still require a full repaint.
        let rendered_orientations = [None; 2];
        let configured_sources = board
            .dashboard_configuration
            .config
            .config()
            .sources
            .iter()
            .filter(|source| source.definition != views::DefinitionId::Disabled)
            .fold(0_u8, |count, _source| count.strict_add(1));
        let gestures = ControlGestures::new();
        let (startup_profile, mut startup) =
            Startup::from_encoded(&DASHBOARD_STARTUP_PROFILE, Instant::now().as_millis());
        if startup.exit() == Some(Exit::Fault) {
            log_fault!("Startup profile invalid; continuing to dashboard");
        }
        let startup_validation = if startup_profile.theme == StartupTheme::Custom {
            Validator::new(&DASHBOARD_STARTUP_ASSET[..STARTUP_ASSET_LENGTH]).ok()
        } else {
            None
        };
        let startup_asset = None;
        let startup_validation_started = Instant::now();
        if startup_profile.theme == StartupTheme::Custom && startup_validation.is_none() {
            startup.finish_at(Exit::Fault, Instant::now().as_millis());
            log_fault!("Startup asset header invalid");
        }

        log_info!("Buttons initialized");

        let input_tracker = InputTracker::new();
        let reset_input: Option<(input_trace::Observation, u64)> = None;

        let mut cache_seen = CacheExhaustionSeen::new();
        cache_reporting::report(
            &mut cache_seen,
            CacheExhaustionStatus::from_config(board.dashboard_configuration.config.cache_identity_status()),
            |cause| log_info!("{}", cause),
        );
        let dashboard_cache = DashboardCache::new();
        let presentation = PresentationState::new();
        let fps_meter = CompletionRate::new(Instant::now().as_micros(), COMPLETED_FRAMES.load(Ordering::Relaxed));
        let last_trace: Option<FrameTrace> = None;
        let led_presentation = PresentedLed::new();
        let warning_requests = WarningRequests::new();
        let last_profile_log = Instant::now();

        let core0_work = FrameWorkObservation::EMPTY;

        let mut measurements = DashboardSnapshot::EMPTY;
        let quality_transitions = QualityTransitions::new();
        measurements.set_mode(data_mode());
        let reset_requests = ResetRequests::default();

        log_info!("Main loop starting");

        let animation_start = Instant::now();

        let pending_save = None;
        Self {
            board,
            btn_a,
            btn_b,
            btn_x,
            btn_y,
            gestures,
            startup_profile,
            startup_frames: [None; 2],
            configured_sources,
            startup,
            startup_validation,
            startup_asset,
            startup_validation_started,
            input_tracker,
            reset_input,
            cache_seen,
            dashboard_cache,
            presentation,
            fps_meter,
            last_trace,
            led_presentation,
            warning_requests,
            last_profile_log,
            core0_work,
            measurements,
            quality_transitions,
            reset_requests,
            animation_start,
            lifecycle,
            panel_history,
            rendered_orientations,
            pending_save,
        }
    }

    /// Returns the configured CPU clock in hertz used by the cycle accounting.
    pub(crate) const fn cpu_hz(&self) -> u32 { self.board.cpu_freq_hz }

    /// Returns whether a save was admitted during an earlier iteration.
    pub(crate) const fn save_due(&self) -> bool { self.pending_save.is_some() }

    /// Applies buttons and encoder events, using the settled dashboard preferences and active startup policy.
    ///
    /// # Panics
    /// A rejected selected view or incoherent input accounting violates the live session contract.
    fn controls(&mut self) {
        let controls = &self.board.dashboard_configuration.config.config().controls;
        let pressed = [
            self.btn_a.is_low(),
            self.btn_b.is_low(),
            self.btn_x.is_low(),
            self.btn_y.is_low(),
        ];
        let mut encoder = ENCODER_EVENTS.take_observed();
        // Sample after taking the batch: concurrently accepted observations are eligible.
        let input_ms = Instant::now().as_millis();
        let mut buttons = if self.startup.active() {
            self.gestures
                .update_startup(controls, self.board.session.page(), pressed, input_ms)
        } else {
            self.gestures
                .update(controls, self.board.session.page(), pressed, input_ms)
        };
        self.startup
            .consume_inputs(&mut self.gestures, &mut buttons, &mut encoder, input_ms);
        let input = self.board.session.apply(
            &self.board.dashboard_configuration.config,
            controls,
            buttons,
            encoder,
            &profiling::LOGS,
            input_ms,
        );
        let consumed_us = Instant::now().as_micros();
        self.input_tracker.ignore(input.ignored);
        if let Some(observation) = input.observations
            && !self.input_tracker.consume(observation, consumed_us)
        {
            debug_assert_ne!(self.input_tracker.counters().invalid, 0, "unreported input rejection");
        }
        if let Some(observation) = input.reset_observation {
            if let Some(old) = self.reset_input.as_mut() {
                if old.0.merge(observation) {
                    old.1 = consumed_us;
                } else {
                    self.input_tracker.ignore(observation.events);
                }
            } else {
                self.reset_input = Some((observation, consumed_us));
            }
        }

        if input.preferences.fps {
            log_info!("FPS: {}", self.board.session.fps().label());
        }
        if input.preferences.units {
            log_info!("Boost: {}", if self.board.session.boost_psi() { "PSI" } else { "BAR" });
        }
        if input.navigation.page {
            self.fps_meter = CompletionRate::new(Instant::now().as_micros(), COMPLETED_FRAMES.load(Ordering::Relaxed));
            log_info!(
                "Page: {}",
                match self.board.session.page() {
                    Page::Dashboard => "Dashboard",
                    Page::Debug => "Debug",
                    Page::Logs => "Logs",
                }
            );
        }
        if input.navigation.view {
            self.presentation.reset();
            // CLIPPY-LOCAL D023 — The session can only select admitted views.
            #[expect(
                clippy::expect_used,
                reason = "A rejected active view cannot replace the current frame owner."
            )]
            let selected_layout = Layout::new(
                &self.board.dashboard_configuration.config,
                self.board.session.view_id(),
                self.board.dashboard_configuration.fault.is_some(),
            )
            .expect("selected validated view");
            self.board.dashboard_layout = selected_layout;
            self.board.warning_pager.pause(input_ms);
            log_info!("View: {}", self.board.dashboard_layout.name());
        }
        if input.recovered {
            log_info!("Controls recovered: Dashboard Full");
        }
        self.board.session.expire_feedback(input_ms);
        if input.acknowledge_requested {
            let requested = self.warning_requests.request_presented(self.led_presentation.warning());
            self.board
                .session
                .warning_feedback(WarningFeedback::requested(requested), input_ms);
        }
        if input.reset_requested {
            tasks::acquisition::RESET_STATISTICS.signal(self.reset_requests.request());
            log_info!("Stats reset requested");
        }
    }

    /// Accepts coalesced data from `streams` after button actions, preserving reset and warning acknowledgements.
    ///
    /// # Panics
    /// Debug checks reject inconsistent reset accounting or a changed retry identity.
    fn accept(
        &mut self,
        streams: &mut Streams,
    ) {
        if let Some(snapshot) = streams.measurement_receiver.try_changed() {
            // Observe before raw-sample acceptance: metadata may advance alone.
            cache_reporting::report(&mut self.cache_seen, snapshot.cache_exhaustion_status(), |cause| {
                log_info!("{}", cause);
            });
            if self.measurements.accept(snapshot)
                && self.reset_requests.acknowledge(self.measurements.reset_generation())
            {
                log_info!("Stats reset acknowledged");
                if let Some((observation, reset_consumed_us)) = self.reset_input.take() {
                    if self.board.session.page() == Page::Dashboard {
                        if !self
                            .input_tracker
                            .apply(observation, reset_consumed_us, Instant::now().as_micros())
                        {
                            debug_assert_ne!(
                                self.input_tracker.counters().invalid,
                                0,
                                "unreported reset input rejection"
                            );
                        }
                    } else {
                        self.input_tracker.ignore(observation.events);
                    }
                }
                self.board.session.statistics_acknowledged(Instant::now().as_millis());
            }
        }
        if let Some(feedback) = self.warning_requests.observe(&self.measurements) {
            let rejected = logging::log_warning_rejection(&profiling::LOGS, feedback, Instant::now().as_millis());
            debug_assert_eq!(
                rejected,
                feedback == WarningFeedback::Rejected,
                "rejection logging policy"
            );
            self.board
                .session
                .warning_feedback(feedback, Instant::now().as_millis());
        }
        if let Some(command) = self.warning_requests.pending() {
            // Full preserves the one logical request for an identical retry.
            if let Err(TrySendError::Full(unsent)) = tasks::acquisition::WARNING_COMMANDS.try_send(command) {
                debug_assert_eq!(self.warning_requests.pending(), Some(unsent), "lost warning retry");
            }
        }
    }

    /// Updates active PWM duty and the last confirmed indicator, in that order.
    fn apply_outputs(&mut self) {
        apply_backlight(
            &mut self.board.backlight_pwm,
            &mut self.board.pwm_config,
            self.board.session.backlight(),
        );
        apply_indicator(
            &mut self.board.rgb_led,
            &mut self.board.led_controller,
            &self.led_presentation,
            self.board.session.backlight(),
            self.board.dashboard_configuration.config.config(),
        );
    }

    /// Applies canonical journal preferences at `now_ms` without changing a pending ticket.
    ///
    /// # Panics
    /// Invalid preferences, time reversal or rejected policy state cannot admit a write.
    fn preferences(
        &mut self,
        now_ms: u64,
    ) {
        // Brightness is runtime-only. Keep legacy journal fields canonical,
        // preserving saved boost/FPS without writing flash for every click.
        // CLIPPY-LOCAL D024 — Settings always carry the canonical full-brightness placeholders.
        #[expect(
            clippy::expect_used,
            reason = "Invalid live preferences cannot be substituted during rendering."
        )]
        let desired = Settings::new(100, 100, self.board.session.boost_psi(), self.board.session.fps())
            .expect("invalid live preferences");
        assert_eq!(
            self.board.settings_policy.set(desired, now_ms),
            Ok(()),
            "settings clock regressed"
        );
        if self.pending_save.is_none() {
            // CLIPPY-LOCAL D025 — A failed save admission leaves the journal state unresolved.
            #[expect(
                clippy::expect_used,
                reason = "A rejected clock or generation must stop before a save can begin."
            )]
            let next_save = self.board.settings_policy.begin(now_ms).expect("invalid save policy");
            self.pending_save = next_save;
        }
        let settings_status = self.board.settings_policy.status();
        if settings_status != self.board.last_settings_status {
            log_info!("Settings: {}", settings_status.label(self.board.has_saved_settings));
            self.board.last_settings_status = settings_status;
        }
    }

    /// Processes input before consuming `streams`, then samples vehicle and transfer state.
    /// Returns the timestamp, animation phase and values for a single render.
    pub(crate) fn observe(
        &mut self,
        streams: &mut Streams,
    ) -> Observation {
        let elapsed_ms = self.animation_start.elapsed().as_millis();
        let blink_on = animations::blink_on(elapsed_ms);

        self.controls();
        self.accept(streams);
        let now_ms = Instant::now().as_millis();
        self.quality_transitions
            .log(&profiling::LOGS, &self.measurements, now_ms);
        self.apply_outputs();
        self.preferences(now_ms);
        #[cfg(feature = "longan-rx12")]
        if let Some(link) = streams.link_receiver.try_changed() {
            streams.vehicle_link = Some(link);
        }
        #[cfg(feature = "longan-rx12")]
        let vehicle_link = streams.vehicle_link;
        #[cfg(not(any(feature = "ble-obd", feature = "longan-rx12")))]
        let vehicle_link = None;
        #[cfg(not(feature = "ble-obd"))]
        let vehicle_status =
            VehicleStatus::derive(cfg!(feature = "longan-rx12"), vehicle_link, &self.measurements, now_ms);
        #[cfg(feature = "ble-obd")]
        let vehicle_status = VehicleStatus::from_ble(tasks::ble::snapshot().state);

        let frame_count = COMPLETED_FRAMES.load(Ordering::Relaxed);
        let rate_at = Instant::now().as_micros();
        if self.fps_meter.sample(rate_at, frame_count).is_err() {
            log_info!("Invalid FPS window; restarting");
            self.fps_meter = CompletionRate::new(rate_at, frame_count);
        }
        let rate = self.fps_meter.latest(rate_at);
        let current_fps = rate.map(|rate_window| rate_window.current);
        let average_fps = rate.map(|rate_window| rate_window.average);

        Observation {
            now_ms,
            blink_on,
            vehicle_status,
            frame_count,
            current_fps,
            average_fps,
        }
    }

    /// Spends at most one validation slice inside `input_work`, checking the total wall-time deadline.
    /// Partial validation persists until the next iteration. Rejection exits startup.
    async fn validate_asset(
        &mut self,
        input_work: &mut profiling::RenderWork,
    ) {
        if self.startup.active() && self.startup_validation.is_some() {
            let slice_start = Instant::now();
            while slice_start.elapsed().as_millis() < 3
                && let Some(active) = self.startup_validation.as_mut()
            {
                let checked = active.step();
                match checked {
                    Ok(true) => {
                        self.startup_asset = self
                            .startup_validation
                            .as_ref()
                            .and_then(|validator| validator.finish().ok());
                        self.startup_validation = None;
                        break;
                    }
                    Ok(false) => {}
                    Err(_) => {
                        self.startup_validation = None;
                        self.startup.finish_at(Exit::Fault, Instant::now().as_millis());
                        log_fault!("Startup asset corrupt");
                        break;
                    }
                }
                input_work.checkpoint().await;
            }
            if self.startup_validation.is_some() && self.startup_validation_started.elapsed().as_millis() >= 250 {
                self.startup_validation = None;
                self.startup.finish_at(Exit::Fault, Instant::now().as_millis());
                log_fault!("Startup asset validation not ready");
            }
        }
    }

    /// Returns the visible overlay and completed-frame LED candidate for `observation`.
    /// Asset validation checkpoints remain outside the cycle totals accumulated in `input_work`.
    pub(crate) async fn scene(
        &mut self,
        observation: &Observation,
        input_work: &mut profiling::RenderWork,
    ) -> Scene {
        let startup_before = self.startup.active();
        self.validate_asset(input_work).await;
        let startup_scene = if self.startup.active() {
            PresentedScene::capture(
                &self.board.dashboard_configuration.config,
                &self.measurements,
                self.board.session.page(),
                self.board.session.view_id(),
                None,
                observation.now_ms,
            )
        } else {
            PresentedScene::EMPTY
        };
        self.startup.advance(
            self.startup_profile,
            observation.now_ms,
            self.board.dashboard_configuration.fault.is_some()
                || observation.vehicle_status == VehicleStatus::ResetRequired,
            startup_scene.attention,
        );
        if startup_before && !self.startup.active() {
            self.startup_frames = [None; 2];
            self.gestures.suppress_held();
            self.presentation.reset();
        }
        let user_overlay = if self.startup.active() {
            None
        } else {
            self.board.session.overlay(&self.board.dashboard_configuration.config)
        };
        let page = self.board.session.page();
        let presented_scene = if !self.startup.active() && page == Page::Dashboard && user_overlay.is_none() {
            PresentedScene::paged(
                &self.board.dashboard_configuration.config,
                &self.measurements,
                self.board.session.view_id(),
                observation.now_ms,
                observation.blink_on,
                &mut self.board.warning_pager,
            )
        } else {
            self.board.warning_pager.pause(observation.now_ms);
            if self.startup.active() {
                startup_scene.startup(self.startup_profile.warning_led)
            } else {
                PresentedScene::capture(
                    &self.board.dashboard_configuration.config,
                    &self.measurements,
                    page,
                    self.board.session.view_id(),
                    Overlay::configured_for_page(page, user_overlay, None),
                    observation.now_ms,
                )
            }
        };
        let visible_overlay = presented_scene.overlay;
        self.input_tracker
            .exclude_obscured(visible_overlay.and_then(Overlay::warning_phase).is_some());

        Scene {
            visible_overlay,
            presented_scene,
        }
    }

    /// Begins a render into `render_frame`, invalidating orientation-dependent history.
    /// Returns the unique token and resolved orientation to carry through submission.
    ///
    /// # Panics
    /// A busy lease or conflicting generation cannot be rendered safely.
    pub(crate) fn begin(
        &mut self,
        render_frame: &FrameLease<'_>,
    ) -> (FrameToken, Orientation) {
        // Resolve once. The queued request and completed history retain this
        // value even when input selects another view during the old transfer.
        let orientation = startup::screen_orientation(
            self.board.dashboard_configuration.config.config(),
            self.startup_profile,
            self.startup.phase(),
            self.board.session.page(),
            self.board.session.view_id(),
        );

        let render_idx = render_frame.id().index();
        let rendered_orientation = match render_frame.id() {
            BufferId::First => &mut self.rendered_orientations[0],
            BufferId::Second => &mut self.rendered_orientations[1],
        };
        if *rendered_orientation != Some(orientation) || self.panel_history.target_orientation() != Some(orientation) {
            self.dashboard_cache.invalidate(render_idx);
            self.startup_frames = [None; 2];
            *rendered_orientation = Some(orientation);
        }
        // CLIPPY-LOCAL D026 — Rendering requires an exclusive lease.
        #[expect(
            clippy::expect_used,
            reason = "A busy framebuffer cannot be returned or rendered again."
        )]
        let token = self
            .lifecycle
            .begin(render_frame.id())
            .expect("render buffer is not free");
        assert_eq!(
            self.panel_history.begin_render_in(token, orientation),
            Ok(()),
            "invalid render generation"
        );

        (token, orientation)
    }

    /// Draws startup into `display` for `token` at the current `observation`.
    /// Tracks active CPU cycles in `render_work`. Returns false after discarding a failed unsubmitted custom frame.
    ///
    /// # Panics
    /// An impossible row or invalid discard would violate ownership of the render buffer.
    pub(crate) async fn draw_startup(
        &mut self,
        display: &mut St7789Renderer<'_>,
        token: FrameToken,
        observation: &Observation,
        render_work: &mut profiling::RenderWork,
    ) -> bool {
        let render_idx = token.buffer.index();
        let geometry = display.geometry();
        self.presentation.reset();
        self.dashboard_cache.invalidate(render_idx);
        let retained = match token.buffer {
            BufferId::First => &mut self.startup_frames[0],
            BufferId::Second => &mut self.startup_frames[1],
        };
        let previous = retained.take();
        if self.startup.phase() == startup::Phase::Splash && self.startup_profile.theme == StartupTheme::Custom {
            if let Some(asset) = self.startup_asset {
                let frame = asset.frame_at(
                    self.startup.elapsed(observation.now_ms),
                    self.startup_profile.loop_animation,
                    self.board.dashboard_configuration.config.config().reduced_motion,
                );
                let mut rows = frame.rows();
                let mut valid = frame.geometry() == geometry;
                for row in 0..usize::from(geometry.height()) {
                    if !valid {
                        break;
                    }
                    // CLIPPY-LOCAL D027 — The row index comes from this frame's geometry.
                    #[expect(
                        clippy::expect_used,
                        reason = "A missing row violates the geometry of the owned frame."
                    )]
                    let pixels = display.row_bytes_mut(row).expect("bounded startup row");
                    if rows.next(pixels).is_err() {
                        valid = false;
                        break;
                    }
                    if row & 7 == 7 {
                        render_work.checkpoint().await;
                    }
                }
                if !valid {
                    self.startup.finish_at(Exit::Fault, Instant::now().as_millis());
                    log_fault!("Startup frame invalid");
                    self.gestures.suppress_held();
                    assert_eq!(self.lifecycle.ready(token), Ok(()), "invalid failed startup render");
                    assert_eq!(
                        self.lifecycle.discard(token),
                        Ok(()),
                        "invalid unsubmitted startup frame"
                    );
                    return false;
                }
            } else {
                let Ok(()) = display.clear(BLACK);
            }
        } else {
            let phase = self.startup.phase();
            let elapsed = self.startup.elapsed(observation.now_ms);
            let reduced = self.board.dashboard_configuration.config.config().reduced_motion;
            let facts = startup::StartupFacts {
                vehicle: observation.vehicle_status,
                config_ok: self.board.dashboard_configuration.fault.is_none(),
                settings_loaded: self.board.has_saved_settings,
                configured_sources: self.configured_sources,
            };
            let next = startup::StartupFrame::key(geometry, phase, self.startup_profile, elapsed, reduced, facts);
            if next.is_none() || previous != next {
                startup::draw(display, phase, self.startup_profile, elapsed, reduced, facts);
            }
            *retained = next;
        }
        render_work.checkpoint().await;

        true
    }

    /// Draws changed cells of `render_idx` into `display` using its native geometry,
    /// `observation` and optional `visible_overlay`.
    ///
    /// Suspended checkpoints do not count toward `render_work`.
    async fn draw_dashboard(
        &mut self,
        display: &mut St7789Renderer<'_>,
        render_idx: usize,
        observation: &Observation,
        visible_overlay: Option<Overlay>,
        render_work: &mut profiling::RenderWork,
    ) {
        let readings = self.presentation.prepare_layout(
            self.board.dashboard_layout,
            &self.measurements,
            observation.now_ms,
            self.board.session.boost_psi(),
        );
        let scene = DashboardScene {
            readings: Some(&readings),
            layout: Some(self.board.dashboard_layout),
            measurements: &self.measurements,
            status: observation.vehicle_status,
            now_ms: observation.now_ms,
            blink_on: observation.blink_on,
            boost_psi: self.board.session.boost_psi(),
            fps_mode: self.board.session.fps(),
            fps_instant: observation.current_fps.unwrap_or(f32::NAN),
            fps_average: observation.average_fps.unwrap_or(f32::NAN),
            backgrounds: [BLACK; 8], // Shared configured renderer owns warning colours.
            overlay: visible_overlay,
        };
        self.dashboard_cache
            .draw_staged(display, render_idx, &scene, async || {
                render_work.checkpoint().await;
            })
            .await;
    }

    /// Draws a single coherent debug snapshot for `render_idx` and `observation` into the cleared `display`.
    /// Tracks active drawing segments in `render_work`.
    ///
    /// # Panics
    /// Impossible linked RAM bounds cannot be presented as a valid memory observation.
    async fn debug_page(
        &self,
        display: &mut St7789Renderer<'_>,
        render_idx: usize,
        observation: &Observation,
        render_work: &mut profiling::RenderWork,
    ) {
        let controls = &self.board.dashboard_configuration.config.config().controls;
        let settings_status = self.board.last_settings_status;
        let mem_stats = profiling::MemoryStats::collect();
        // CLIPPY-LOCAL D028 — The memory report must fit the linked RAM region.
        #[expect(
            clippy::expect_used,
            reason = "Invalid RAM accounting must halt instead of fabricating a diagnostic."
        )]
        let (static_kib, _) = memory_kib(mem_stats.static_ram, mem_stats.ram_total).expect("valid RAM bounds");
        let core1 = tasks::CORE1_OBSERVATION.lock(|cell| cell.get());
        let observed_at = Instant::now().as_micros();
        let core0_stack = mem_stats
            .stack_used
            .and_then(|used| memory_kib(used, mem_stats.stack_total));
        let core1_stack = core1
            .stack_bytes
            .and_then(|used| memory_kib(used, tasks::CORE1_STACK_BYTES));

        let requested_spi_hz = display_spi_config().frequency;
        let actual_spi_hz = get_actual_spi_freq(clocks::clk_peri_freq());

        draw_profiling_page(
            display,
            &ProfilingData {
                current_fps: observation.current_fps,
                reset_cause: self.board.reset_cause,
                vehicle_status: observation.vehicle_status.label(),
                config_fault: self.board.dashboard_configuration.fault.is_some(),
                average_fps: observation.average_fps,
                frame_count: observation.frame_count,
                trace: self.last_trace,
                brightness: self.board.session.backlight().brightness(),
                settings_status: settings_status.label(self.board.has_saved_settings),
                buffer_swaps: BUFFER_SWAPS.load(Ordering::Relaxed),
                buffer_waits: BUFFER_WAITS.load(Ordering::Relaxed),
                render_buffer_idx: render_idx,
                flush_buffer_idx: match FLUSH_BUFFER_IDX.load(Ordering::Relaxed) {
                    index @ 0..=1 => Some(index),
                    _ => None,
                },
                core0_stack_used_kb: core0_stack.map(|sample| sample.0),
                core0_stack_total_kb: mem_stats.stack_total.div_ceil(1024),
                core1_stack_used_kb: core1_stack.map(|sample| sample.0),
                core1_stack_total_kb: tasks::CORE1_STACK_BYTES >> 10,
                static_ram_kb: static_kib,
                ram_total_kb: mem_stats.ram_total >> 10,
                cpu0_util_percent: self.core0_work.work(observed_at),
                cpu1_util_percent: core1.work(observed_at),
                frame_cycles: self.core0_work.cycles(observed_at),
                requested_cpu_hz: clock_profile::REQUESTED_CPU_HZ,
                configured_cpu_hz: self.board.cpu_freq_hz,
                requested_spi_hz,
                configured_spi_hz: actual_spi_hz,
                requested_voltage_mv: clock_profile::VOLTAGE_MV,
                vreg_setting_mv: vreg_setting_mv(),
            },
            controls,
            render_work,
        )
        .await;
    }

    /// Returns whether startup owns this render instead of the selected page.
    pub(crate) const fn starting(&self) -> bool { self.startup.active() }

    /// Renders the selected `scene` at `observation` into `display` for `token`.
    /// Accounts work in `render_work`. Never cancel during an active render.
    pub(crate) async fn draw_page(
        &mut self,
        display: &mut St7789Renderer<'_>,
        token: FrameToken,
        scene: &Scene,
        observation: &Observation,
        render_work: &mut profiling::RenderWork,
    ) {
        let render_idx = token.buffer.index();
        match self.board.session.page() {
            Page::Dashboard => {
                self.draw_dashboard(display, render_idx, observation, scene.visible_overlay, render_work)
                    .await;
            }
            Page::Debug => {
                self.presentation.reset();
                self.dashboard_cache.invalidate(render_idx);
                let Ok(()) = display.clear(BLACK);
                render_work.checkpoint().await;
                self.debug_page(display, render_idx, observation, render_work).await;
            }
            Page::Logs => {
                self.presentation.reset();
                self.dashboard_cache.invalidate(render_idx);
                // Preserve the yield before capture. The Logs header owns the full clear.
                render_work.checkpoint().await;
                let controls = &self.board.dashboard_configuration.config.config().controls;
                draw_logs_page(display, self.board.session.log_anchor(), controls, render_work).await;
            }
        }
    }

    /// Applies any non-dashboard `scene` overlay to the completed render in `display`.
    pub(crate) fn overlay(
        &self,
        display: &mut St7789Renderer<'_>,
        scene: &Scene,
    ) {
        if self.board.session.page() != Page::Dashboard
            && let Some(overlay) = scene.visible_overlay
        {
            overlay.draw(display);
        }
    }

    /// Marks `token` ready before waiting for the other lease.
    ///
    /// # Panics
    /// The renderer must still own its active token.
    pub(crate) fn ready(
        &mut self,
        token: FrameToken,
    ) {
        assert_eq!(self.lifecycle.ready(token), Ok(()), "render buffer is not owned");
    }

    /// Awaits an exact transfer completion for `expected` and returns its exclusive lease.
    ///
    /// Commits the matching LED, startup, backlight and panel state before reuse. Never cancel this wait.
    ///
    /// # Panics
    /// An invalid completion or generation retains the failed ownership state for watchdog recovery.
    pub(crate) async fn complete(
        &mut self,
        expected: FrameToken,
    ) -> FrameLease<'static> {
        let completed = wait_completed(&mut self.lifecycle, expected).await;
        let indicator_complete = self.led_presentation.complete(expected);
        if cfg!(feature = "serial-display") {
            assert!(indicator_complete, "wrong serial indicator completion");
        } else {
            assert!(indicator_complete, "wrong indicator completion");
        }
        self.startup.completed(expected, Instant::now().as_millis());
        self.board
            .session
            .backlight_mut()
            .frame_completed(expected, Instant::now().as_millis());

        self.apply_outputs();
        let panel_complete = self.panel_history.complete(expected);
        if cfg!(feature = "serial-display") {
            assert_eq!(panel_complete, Ok(()), "invalid serial panel generation");
        } else {
            assert_eq!(panel_complete, Ok(()), "invalid completed panel generation");
        }
        self.last_trace = Some(completed.trace);
        completed.lease
    }

    /// Marks a gap while both leases are owned locally. Saves only the pending ticket and discards `token`.
    /// Never cancel the barrier after it grants permission to mutate flash.
    ///
    /// # Panics
    /// Missing ticket or unpaired completion violates the save and display ownership contract.
    pub(crate) async fn save(
        &mut self,
        token: FrameToken,
    ) {
        self.input_tracker.maintenance_gap();
        self.startup_frames = [None; 2];
        #[cfg(feature = "frame-trace")]
        tasks::flush::publish_input_counts(self.input_tracker.counters());
        // CLIPPY-LOCAL D030 — A drained save frame is bound to the previously admitted ticket.
        #[expect(
            clippy::expect_used,
            reason = "The matched maintenance ticket cannot be recreated after draining DMA."
        )]
        let ticket = self.pending_save.take().expect("missing save ticket");
        // Both affine leases are owned here and the matching completion
        // has returned. Queue no display work until all owners resume.
        tasks::advance_owned(&tasks::recovery::RENDER_PROGRESS);
        let result = tasks::maintenance::run(|permit| self.board.settings_flash.save(ticket.settings(), permit)).await;
        assert_eq!(
            self.board
                .settings_policy
                .finish(ticket, result.is_ok(), Instant::now().as_millis()),
            Ok(()),
            "invalid save completion"
        );
        match result {
            Ok(()) => {
                self.board.has_saved_settings = true;
                log_info!("Settings saved and verified");
            }
            Err(tasks::maintenance::SaveError::Preparation(error)) => {
                log_fault!("Save preparation: {:?}", error);
            }
            Err(tasks::maintenance::SaveError::Operation(error)) => log_settings_error(error),
        }
        self.gestures.reset();
        ENCODER_EVENTS.clear();
        if let Some((observation, _)) = self.reset_input.take() {
            self.input_tracker.ignore(observation.events);
        }
        // Render again with current wall-clock ages and post-park link
        // quality. Never present this pre-maintenance sensor snapshot.
        assert_eq!(
            self.lifecycle.discard(token),
            Ok(()),
            "maintenance retained a live frame"
        );
        self.dashboard_cache.invalidate(token.buffer.index());
    }

    /// Returns whether a submitted frame can start the current startup phase.
    const fn startup_ready(&self) -> bool {
        !matches!(self.startup.phase(), startup::Phase::Splash)
            || !matches!(self.startup_profile.theme, StartupTheme::Custom)
            || self.startup_asset.is_some()
    }

    /// Compares `render_frame` against the completed `next_frame` for this `orientation`.
    /// Returns the damage and optional matching base. Identical pixels may still need a new `scene`.
    pub(crate) fn damage(
        &self,
        orientation: Orientation,
        render_frame: &FrameLease<'_>,
        next_frame: &FrameLease<'_>,
        scene: &Scene,
    ) -> (DamagePlan, Option<FrameToken>) {
        let geometry = orientation.geometry();
        let reference = self
            .panel_history
            .reference_for(orientation)
            .filter(|reference| reference.buffer == next_frame.id());
        let mut plan = if cfg!(feature = "full-frame") || reference.is_none() {
            DamagePlan::full_in(geometry)
        } else {
            DamagePlan::for_completed(geometry, next_frame.pixels(), render_frame.pixels())
        };
        if plan.is_empty() && !self.led_presentation.equivalent(scene.presented_scene) {
            // Identical pixels with a new episode still need completed ownership.
            plan = DamagePlan::full_in(geometry);
        }

        if self.startup.needs_first_frame() && self.startup_ready() {
            plan = DamagePlan::full_in(geometry);
        }
        (plan, reference)
    }

    /// Record `idle` input correlation and return a deferred trace for the render
    /// interval `render_start` to `render_end`. Idle frames drop it without sampling.
    ///
    /// `blocked_us` measures lease waiting. Optional `render_cycles` excludes yields.
    /// Only submission may take the pending input and sample the queue clock.
    pub(crate) fn trace(
        &mut self,
        render_start: Instant,
        render_end: Instant,
        blocked_us: u64,
        render_cycles: Option<u64>,
        idle: bool,
    ) -> impl FnOnce(&mut Self) -> RenderTrace + use<> {
        if idle {
            self.input_tracker.no_damage();
        }
        #[cfg(feature = "frame-trace")]
        tasks::flush::publish_input_counts(self.input_tracker.counters());
        move |owner| {
            RenderTrace {
                start_us: render_start.as_micros(),
                end_us: render_end.as_micros(),
                queued_us: Instant::now().as_micros(),
                blocked_us,
                sample_us: owner
                    .measurements
                    .sensors()
                    .iter()
                    .filter_map(SensorSnapshot::sampled_at_ms)
                    .min()
                    .and_then(|ms| ms.checked_mul(1000)),
                active_cycles: render_cycles,
                input: owner.input_tracker.submitted(),
            }
        }
    }

    /// Discards `token` when the unchanged `scene` needs no transfer and updates immediate output effects.
    ///
    /// # Panics
    /// A missing render lease or pending indicator cannot be discarded.
    pub(crate) fn idle(
        &mut self,
        token: FrameToken,
        scene: &Scene,
    ) {
        assert_eq!(self.lifecycle.discard(token), Ok(()), "cannot discard active frame");
        assert!(
            self.led_presentation.unchanged(scene.presented_scene),
            "pending indicator at idle"
        );
        self.board
            .session
            .backlight_mut()
            .frame_unchanged(Instant::now().as_millis());

        self.apply_outputs();
    }

    /// Materialize `trace` then queue `render_frame` under `token` for `orientation` and `scene`.
    ///
    /// The `damage` tuple carries the plan and completed partial base, if applicable.
    /// Waits for hardware-owner startup without canceling the bus transfer.
    ///
    /// # Panics
    /// Mismatched panel generations, queue ownership or failure to start prevent reuse.
    pub(crate) async fn submit(
        &mut self,
        render_frame: FrameLease<'static>,
        token: FrameToken,
        orientation: Orientation,
        trace: impl FnOnce(&mut Self) -> RenderTrace,
        scene: &Scene,
        damage: (DamagePlan, Option<FrameToken>),
    ) {
        let (plan, reference) = damage;
        let telemetry = trace(self);
        assert_eq!(
            self.panel_history
                .queue(token, if plan.is_full() { None } else { reference }),
            Ok(()),
            "partial update does not match panel generation"
        );
        assert_eq!(self.lifecycle.queue(token), Ok(()), "another frame is still in flight");
        tasks::recovery::DISPLAY_PENDING.store(true, Ordering::Relaxed);
        let request = render_frame.submit_plan_in(token, telemetry, plan, orientation);
        assert!(
            self.led_presentation.submit(token, scene.presented_scene),
            "pending indicator submission"
        );

        if self.startup_ready() {
            self.startup.submitted(token);
        }
        self.board.session.backlight_mut().frame_submitted(token);
        assert!(FLUSH_REQUESTS.try_send(request).is_ok(), "unconsumed frame request");
        tasks::advance_owned(&BUFFER_SWAPS);
        wait_started(&mut self.lifecycle, token).await;
    }

    /// Records measured work from `frame_start` with optional `work_cycles` at the last accepted `current_fps`.
    /// Periodically exports `streams` after transfer work and records progress before the final indicator refresh.
    pub(crate) fn finish_frame(
        &mut self,
        frame_start: Instant,
        work_cycles: Option<u64>,
        current_fps: Option<f32>,
        #[cfg(feature = "frame-trace")] streams: &mut Streams,
    ) {
        let observed_at = Instant::now();
        self.core0_work = FrameWorkObservation::new(
            observed_at.as_micros(),
            self.board.cpu_freq_hz,
            work_cycles,
            observed_at.duration_since(frame_start).as_micros(),
        );

        if self.last_profile_log.elapsed() >= Duration::from_secs(2) {
            #[cfg(feature = "frame-trace")]
            if let Some(report) = streams.frame_window_receiver.try_changed() {
                profiling::telemetry_export::frames(&report);
            }
            #[cfg(all(feature = "longan-rx12", feature = "frame-trace"))]
            if let Some((sequence, published_ms, snapshot)) = streams.diagnostic_receiver.try_changed() {
                profiling::telemetry_export::diagnostics(sequence, published_ms, &snapshot);
            }
            #[cfg(feature = "te-trace")]
            tasks::te::log_status();
            // Two log_info! lines to fit within 40-char message limit
            if let Some(record) = self.last_trace {
                log_info!(
                    "r={}us f={}us t={}us {}fps",
                    record.render_us(),
                    record.transfer_observed_us(),
                    record.total_us(),
                    rate_text(current_fps).as_str(),
                );
            } else {
                log_info!("r=--us f=--us t=--us {}fps", rate_text(current_fps).as_str());
            }
            log_info!(
                "UI:{} Acq:{} sw={} w={}",
                work_text(self.core0_work.work(Instant::now().as_micros())).as_str(),
                work_text(
                    tasks::CORE1_OBSERVATION
                        .lock(|cell| cell.get())
                        .work(Instant::now().as_micros())
                )
                .as_str(),
                BUFFER_SWAPS.load(Ordering::Relaxed),
                BUFFER_WAITS.load(Ordering::Relaxed)
            );
            self.last_profile_log = Instant::now();
        }

        tasks::advance_owned(&tasks::recovery::RENDER_PROGRESS);

        apply_indicator(
            &mut self.board.rgb_led,
            &mut self.board.led_controller,
            &self.led_presentation,
            self.board.session.backlight(),
            self.board.dashboard_configuration.config.config(),
        );
    }
}
