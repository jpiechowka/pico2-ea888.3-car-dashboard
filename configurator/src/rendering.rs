//! Exact shared framebuffer rendering with explicitly synthetic inputs.

#![cfg_attr(doc, doc = include_str!("playback/examples/preview-storage.md"))]
use core::fmt;

use dashboard_config::startup_asset::Asset;
use dashboard_config::{
    CacheIdentityStatus,
    Channel,
    Config,
    ControlMap,
    ControlPage,
    DefinitionId,
    Geometry,
    Orientation,
    PixelRect,
    ReferenceMode,
    ValidatedConfig,
    Widget,
    WidgetChannel,
    validate,
};
use dashboard_core::acquisition::{AcquisitionModel, DashboardSnapshot};
use dashboard_core::cache_diagnostics::CacheExhaustionStatus;
use dashboard_core::colors::{BLACK, RED};
use dashboard_core::configured_scene::{Layout, draw_diagnostic_widget, portrait_content_layout};
use dashboard_core::control_session::ControlSession;
use dashboard_core::dashboard::{DashboardScene, Overlay};
use dashboard_core::debug_view::{DebugData, DebugPage};
use dashboard_core::display::pipeline::FrameToken;
use dashboard_core::display::{FrameBuffer, St7789Renderer};
pub use dashboard_core::display::{HEIGHT, WIDTH};
use dashboard_core::ignition::Cylinder;
use dashboard_core::presentation::PresentationState;
use dashboard_core::render::FpsMode;
use dashboard_core::sensor_state::{GRAPH_HISTORY_SIZE, GRAPH_SAMPLE_PERIOD_MS};
use dashboard_core::startup::{
    Phase,
    Startup,
    StartupFacts,
    StartupProfile,
    StartupTheme,
    draw,
    draw_custom_in,
    screen_orientation,
};
use dashboard_core::ui::CENTERED;
use dashboard_core::vehicle_status::VehicleStatus;
use dashboard_core::view_state::{WarningPage, WarningPager};
use dashboard_core::widgets::draw_warning_page;
use dashboard_core::widgets::primitives::ValueOutline;
use dashboard_core::{animations, demo};
use dashboard_helper_protocol::OutlineStyle;
use embedded_graphics::pixelcolor::raw::RawU16;

use crate::json_input::{JsonPreviewProof, inspection_view};
use crate::playback::{ControlSimulator, SourceSessionKey};
use crate::rejections::{Draft, isolated_widget_in};

/// Illustrative canonical values, never recommended vehicle operating limits.
pub const WARNING_VALUES: [f32; 8] = [3.0, 150.0, 120.0, 130.0, 80.0, 1100.0, 10.0, 1.3];
/// Returns the fixed synthetic history duration in milliseconds, independent of the configured window.
///
/// A longer configured duration still requires bounded work. See
/// [`appearance_history_stays_fixed_work_for_every_duration_and_has_its_own_origin`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/preview.rs).
///
/// # Errors
/// Rejects unsupported history dimensions or period overflow.
fn history_window_ms() -> Result<u64, PreviewError> {
    u64::try_from(GRAPH_HISTORY_SIZE)
        .ok()
        .and_then(|size| size.checked_sub(1))
        .and_then(|intervals| intervals.checked_mul(GRAPH_SAMPLE_PERIOD_MS))
        .ok_or(PreviewError::TimeOverflow)
}

/// Explicit synthetic inspection modes. Firmware demo always uses the shared
/// elapsed-time generator; these deliberate stress inputs are preview-only.
#[cfg_attr(doc, doc = include_str!("playback/examples/appearance-samples.md"))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SampleSet {
    #[default]
    /// Shared elapsed-time demo generator rather than a fixed value override.
    Demo,
    /// Shared canonical channel-domain lower bounds.
    Minimum,
    /// Shared canonical channel-domain upper bounds.
    Maximum,
    /// Alternating signs at the accepted one-million magnitude bound to stress text widths.
    WidthStress,
    /// Valid numeric zero for every channel, not missing/unavailable samples.
    Zero,
}

impl SampleSet {
    /// Returns signed-degree cylinder fixtures in display order, or `None` for shared elapsed-time Demo values.
    /// Stress extremes stay inside the group representation bounds; zero is a valid reading, not absence.
    #[cfg_attr(doc, doc = include_str!("playback/examples/appearance-samples.md"))]
    #[must_use = "Use the fixture in cylinder order."]
    #[inline]
    pub const fn ignition_values(self) -> Option<[f32; 4]> {
        let (min, max) = WidgetChannel::IgnitionRetard.domain();
        match self {
            Self::Demo => None,
            Self::Minimum => Some([min; 4]),
            Self::Maximum => Some([max; 4]),
            Self::WidthStress => Some([min, max, min, max]),
            Self::Zero => Some([0.0; 4]),
        }
    }

    /// Returns canonical values in `Channel::ALL` order, or None to select the shared elapsed-time demo generator.
    #[cfg_attr(doc, doc = include_str!("playback/examples/appearance-samples.md"))]
    #[must_use = "Use the fixture in canonical channel order."]
    #[inline]
    pub fn values(self) -> Option<[f32; 8]> {
        match self {
            Self::Demo => None,
            Self::Minimum => Some(Channel::ALL.map(|channel| channel.domain().0)),
            Self::Maximum => Some(Channel::ALL.map(|channel| channel.domain().1)),
            Self::WidthStress => {
                Some([
                    1_000_000.0,
                    -1_000_000.0,
                    1_000_000.0,
                    -1_000_000.0,
                    -1_000_000.0,
                    1_000_000.0,
                    1_000_000.0,
                    1_000_000.0,
                ])
            }
            Self::Zero => Some([0.0; 8]),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
/// Synthetic appearance rendering options, separate from live simulation state and accepted configuration.
#[cfg_attr(doc, doc = include_str!("playback/examples/preview-appearance.md"))]
pub struct PreviewOptions {
    /// Advances the synthetic history and warning-page clock. The generated
    /// timeline includes a fixed history window before the final rendered time.
    pub sample_ms: u64,
    /// Physical-equivalent unit toggle affecting `FollowBoost` display only; input values remain canonical.
    pub boost_psi: bool,
    /// Demonstrate warning appearance with activation dwell compressed to 1 ms
    /// in a private simulation copy. This is not a firmware alarm timing test.
    pub warnings: bool,
    /// Optional canonical channel values in `Channel::ALL` order. Always Demo.
    pub values: Option<[f32; 8]>,
    /// Optional four signed-degree values in cylinder order, finite and within shared representation bounds.
    /// Always synthetic; `None` uses the shared elapsed-time Demo generator.
    pub ignition_values: Option<[f32; 4]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Preview admission/rendering failure; none implies device or scanout evidence.
#[cfg_attr(doc, doc = include_str!("playback/examples/rgb.md"))]
pub enum PreviewError {
    /// Required custom splash asset is absent, malformed, incompatible with geometry or undecodable.
    StartupAsset,
    /// No valid layout/resolved orientation exists for the requested view.
    UnknownView(
        /// Requested configuration view ID.
        u8,
    ),
    /// Synthetic override is nonfinite or exceeds the accepted magnitude bound.
    InvalidSample(
        /// First invalid channel in canonical channel order.
        Channel,
    ),
    /// Synthetic signed-degree override is nonfinite or outside the group representation bounds.
    InvalidIgnitionSample(
        /// First invalid cylinder in display order.
        Cylinder,
    ),
    /// Synthetic timeline or source identity cannot be represented.
    TimeOverflow,
    /// RGB565/RGBA byte lengths disagree or input has an incomplete word.
    BufferLength,
    /// A retained frame prevents scratch reuse, or token cannot be submitted.
    PendingFrame,
    /// Compatibility error for a page unsupported by a caller's rendering route.
    UnsupportedPage(
        /// Requested logical control page.
        ControlPage,
    ),
    /// Scratch lacks an admitted policy, submitted inspection authority or matching candidate proof.
    InspectionOnly,
}

/// Appearance reconstructs synthetic history; Simulation borrows the live owner.
#[cfg_attr(doc, doc = include_str!("playback/examples/preview-storage.md"))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PreviewMode {
    #[default]
    /// Reconstructed bounded synthetic history for visual inspection.
    Appearance,
    /// Borrowed persistent simulator acquisition/presentation state.
    Simulation,
}

/// Reused RGB565/RGBA scratch and presentation caches; pending submission retains exact bytes until ownership is
/// released.
#[cfg_attr(doc, doc = include_str!("playback/examples/preview-storage.md"))]
pub struct Preview {
    /// Build-selected glyph treatment for future draws. A pending frame retains its original pixels.
    outline: ValueOutline,
    /// Last appearance or simulation rendering family.
    mode: PreviewMode,
    /// Shared smoothing/range presentation cache, reset when continuity is not proven.
    presentation: PresentationState,
    /// Last simulator visibility epoch; None prohibits continuity reuse.
    simulation_epoch: Option<u64>,
    /// One fixed 153600-byte panel-order big-endian RGB565 surface.
    framebuffer: Box<FrameBuffer>,
    /// Logical shape of current pixels, including submitted but uncompleted frames.
    geometry: Geometry,
    /// Current scalar portrait widgets whose measured content lanes do not fit.
    fit_issues: Vec<u16>,
    /// Reused opaque RGBA surface, 320*240*4 bytes in current logical row order.
    rgba: Vec<u8>,
    /// Last prepared synthetic acquisition snapshot; startup/debug draw-only routes may retain older metadata.
    snapshot: Option<DashboardSnapshot>,
    /// Last prepared warning page; not proof it was consumed by a canvas or physical display.
    warning: Option<WarningPage>,
    /// Appearance-only warning rotation state.
    pager: WarningPager,
    /// Previous appearance configuration for continuity/extrema decisions; cleared on simulation/startup paths.
    configuration: Option<Box<Config>>,
    /// Previous appearance settings; None after live projection.
    options: Option<PreviewOptions>,
    /// Last prepared acquisition timestamp; independent of browser paint or scanout time.
    rendered_at: Option<u64>,
    /// Cache exhaustion observed during the last preparation, including isolated diagnostic widgets.
    prepared_status: CacheExhaustionStatus,
    /// Submitted frame token and exact simulator source key protecting current bytes.
    pending: Option<(FrameToken, SourceSessionKey)>,
}

impl fmt::Debug for Preview {
    /// Write frame state without pixels or model data to `f`.
    ///
    /// # Errors
    ///
    /// Return the first formatting error from `f`.
    ///
    /// A fresh preview has no samples or pending display transfer. See
    /// [`preview_defaults_isolate_invalid_drafts`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/state_contracts.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("Preview")
            .field("geometry", &self.geometry)
            .field("rendered_at", &self.rendered_at)
            .field("has_pending", &self.pending.is_some())
            .finish_non_exhaustive()
    }
}

impl Default for Preview {
    /// Returns a newly allocated empty appearance preview.
    ///
    /// A fresh preview has no samples or pending display transfer. See
    /// [`preview_defaults_isolate_invalid_drafts`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/state_contracts.rs).
    #[inline]
    fn default() -> Self { Self::new() }
}

impl Preview {
    /// Returns empty landscape scratch with fixed RGB565/RGBA allocation, no snapshot and no pending frame authority.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preview-storage.md"))]
    #[must_use = "Keep the independent preview scratch and presentation state."]
    #[inline]
    pub fn new() -> Self {
        Self {
            outline: ValueOutline::default(),
            mode: PreviewMode::Appearance,
            presentation: PresentationState::new(),
            simulation_epoch: None,
            framebuffer: Box::new(FrameBuffer::new()),
            geometry: Geometry::Landscape,
            fit_issues: Vec::new(),
            rgba: vec![0; WIDTH * HEIGHT * 4],
            snapshot: None,
            warning: None,
            pager: WarningPager::new(),
            configuration: None,
            options: None,
            rendered_at: None,
            prepared_status: CacheExhaustionStatus::EMPTY,
            pending: None,
        }
    }

    /// Select `style` for the next projection. Pending pixels, timing and accepted bytes stay intact.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_configurator::preview::Preview;
    /// use dashboard_helper_protocol::OutlineStyle;
    /// let mut preview = Preview::new();
    /// preview.select_outline(OutlineStyle::Detailed);
    /// assert_eq!(preview.pending_frame(), None, "selection does not submit");
    /// ```
    #[inline]
    pub const fn select_outline(
        &mut self,
        style: OutlineStyle,
    ) {
        self.outline = match style {
            OutlineStyle::Simple => ValueOutline::Simple,
            OutlineStyle::Detailed => ValueOutline::Detailed,
        };
    }

    /// Returns the most recently selected rendering family; startup/debug draw-only routes do not necessarily change
    /// it.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preview-storage.md"))]
    #[must_use = "Check which presentation path prepared the image."]
    #[inline]
    pub const fn mode(&self) -> PreviewMode { self.mode }

    /// Returns logical dimensions of current pixels, including submitted frames not yet consumed.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preview-storage.md"))]
    #[must_use = "Match canvas dimensions to the current panel."]
    #[inline]
    pub const fn geometry(&self) -> Geometry { self.geometry }

    /// Returns current scalar portrait fit advisories using sampled strings and reserved warning space; future widths
    /// may differ.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preview-storage.md"))]
    #[must_use = "Show the affected widget IDs to the editor."]
    #[inline]
    pub fn fit_issues(&self) -> &[u16] { &self.fit_issues }

    /// Returns shared startup RGBA for `config`, eventual dashboard `view`, `profile` and `elapsed` milliseconds with
    /// `reduced_motion`; no custom asset is supplied. Returns pending-frame/view/time/required-asset errors.
    /// Seeking is synthetic and does not acknowledge presentation or establish scanout timing.
    ///
    /// # Errors
    /// Rejects occupied scratch, missing custom artwork and failed dashboard preparation.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preview-startup.md"))]
    #[inline]
    pub fn render_startup(
        &mut self,
        config: &ValidatedConfig,
        view: u8,
        profile: StartupProfile,
        elapsed: u64,
        reduced_motion: bool,
    ) -> Result<&[u8], PreviewError> {
        self.render_startup_asset(config, view, profile, elapsed, reduced_motion, None)
    }

    /// Returns startup RGBA for `config`, dashboard `view`, `profile`, `elapsed` milliseconds and `reduced_motion`.
    /// Parses optional encoded `asset` only for an active custom splash; missing/malformed/mismatched required artwork
    /// fails. Returns `PendingFrame` before parsing; other errors follow validated startup rendering, without device
    /// side effects.
    ///
    /// # Errors
    /// Rejects occupied scratch, unusable custom artwork and failed dashboard preparation.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preview-startup.md"))]
    #[inline]
    pub fn render_startup_asset(
        &mut self,
        config: &ValidatedConfig,
        view: u8,
        profile: StartupProfile,
        elapsed: u64,
        reduced_motion: bool,
        asset: Option<&[u8]>,
    ) -> Result<&[u8], PreviewError> {
        if self.pending.is_some() {
            return Err(PreviewError::PendingFrame);
        }
        let needs_asset =
            profile.theme == StartupTheme::Custom && Startup::preview(profile, elapsed).0 == Phase::Splash;
        self.render_startup_validated(
            config,
            view,
            profile,
            elapsed,
            reduced_motion,
            asset.filter(|_| needs_asset).and_then(|bytes| Asset::parse(bytes).ok()),
        )
    }

    /// Returns startup RGBA using `config`, eventual `view`, `profile`, `elapsed` milliseconds, `reduced_motion` and
    /// parsed `asset`. Checks custom Splash geometry even for previously admitted assets; Dashboard delegates to
    /// synthetic appearance rendering. Returns pending-frame/asset/view/time errors. Does not advance acquisition
    /// or complete a submitted frame.
    ///
    /// # Errors
    /// Rejects occupied scratch, mismatched artwork and failed dashboard preparation.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preview-startup.md"))]
    #[inline]
    pub fn render_startup_validated(
        &mut self,
        config: &ValidatedConfig,
        view: u8,
        profile: StartupProfile,
        elapsed: u64,
        reduced_motion: bool,
        asset: Option<Asset<'_>>,
    ) -> Result<&[u8], PreviewError> {
        if self.pending.is_some() {
            return Err(PreviewError::PendingFrame);
        }
        let (phase, time) = Startup::preview(profile, elapsed);
        if phase == Phase::Dashboard {
            return self.render(
                config,
                view,
                PreviewOptions {
                    sample_ms: elapsed,
                    ..PreviewOptions::default()
                },
            );
        }
        self.draw_startup_phase(config, profile, (phase, time), reduced_motion, asset)
    }

    /// Returns RGBA for `frame` phase/elapsed milliseconds using `config`, `profile`, `reduced_motion` and optional
    /// parsed `asset`. Returns `StartupAsset` for missing/incompatible/undecodable custom artwork; caller must
    /// exclude pending submissions. Clears appearance continuity after success; draw-only metadata may retain the
    /// previous snapshot/timestamp.
    ///
    /// Pending pixels retain their original dimensions across startup. See
    /// [`pending_pixels_keep_shape_through_startup_transition`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/orientation.rs).
    ///
    /// # Errors
    /// Rejects invalid artwork, an unrepresentable source count or inconsistent buffer lengths.
    fn draw_startup_phase(
        &mut self,
        config: &ValidatedConfig,
        profile: StartupProfile,
        frame: (Phase, u64),
        reduced_motion: bool,
        asset: Option<Asset<'_>>,
    ) -> Result<&[u8], PreviewError> {
        let (phase, time) = frame;
        let geometry = screen_orientation(
            config.config(),
            profile,
            phase,
            ControlPage::Dashboard,
            config.config().boot_view,
        )
        .geometry();
        if phase == Phase::Splash && profile.theme == StartupTheme::Custom {
            let custom = asset.ok_or(PreviewError::StartupAsset)?;
            if custom.geometry() != geometry {
                return Err(PreviewError::StartupAsset);
            }
            draw_custom_in(
                custom,
                time,
                profile.loop_animation,
                reduced_motion,
                geometry,
                &mut self.framebuffer,
            )
            .map_err(|_invalid| PreviewError::StartupAsset)?;
            self.geometry = geometry;
            self.fit_issues.clear();
            rgb565_to_rgba(&self.framebuffer[..], &mut self.rgba)?;
            self.configuration = None;
            self.presentation.reset();
            return Ok(&self.rgba);
        }
        self.geometry = geometry;
        self.fit_issues.clear();
        draw(
            &mut St7789Renderer::with_geometry(&mut self.framebuffer, geometry),
            phase,
            profile,
            time,
            reduced_motion,
            StartupFacts {
                vehicle: VehicleStatus::Demo,
                config_ok: true,
                settings_loaded: false,
                configured_sources: u8::try_from(
                    config
                        .config()
                        .sources
                        .iter()
                        .filter(|source| source.definition != DefinitionId::Disabled)
                        .count(),
                )
                .map_err(|_overflow| PreviewError::InspectionOnly)?,
            },
        );
        rgb565_to_rgba(&self.framebuffer[..], &mut self.rgba)?;
        // Appearance caches must never retain assumptions about startup pixels.
        self.configuration = None;
        self.presentation.reset();
        Ok(&self.rgba)
    }

    /// Returns landscape Debug RGBA drawn from borrowed `data` and actual control `map`, without advancing/submitting
    /// simulation. If a frame is pending, returns its unchanged bytes instead; snapshot/timing metadata is not
    /// refreshed by this adapter.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preview-debug.md"))]
    #[inline]
    pub fn render_debug(
        &mut self,
        data: &DebugData<'_>,
        map: &ControlMap,
    ) -> &[u8] {
        if self.pending.is_some() {
            return &self.rgba;
        }
        self.geometry = Geometry::Landscape;
        self.fit_issues.clear();
        DebugPage::new(data, map).draw(&mut St7789Renderer::with_geometry(&mut self.framebuffer, self.geometry));
        expand_pixels(self.framebuffer.as_chunks::<2>().0, self.rgba.as_chunks_mut::<4>().0);
        &self.rgba
    }

    /// Returns synthetic appearance RGBA for validated `config`, `view` ID and canonical `options`; delegates all
    /// errors/state rules.
    ///
    /// # Errors
    /// Propagates appearance admission, sample, view, time and scratch errors.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preview-appearance.md"))]
    #[inline]
    pub fn render(
        &mut self,
        config: &ValidatedConfig,
        view: u8,
        options: PreviewOptions,
    ) -> Result<&[u8], PreviewError> {
        self.render_appearance(config, view, options)
    }

    /// Returns rendered RGBA retained under exact `token` and `simulation` source identity after synthetic submission.
    /// Returns `TimeOverflow` for missing source identity, `InspectionOnly` for invalid state, `PendingFrame` for
    /// occupied/rejected submission, or rendering errors. Synchronization may retire an old source first;
    /// submission failure may leave fresh scratch. Consumer acceptance must precede `complete_frame`; LED duty
    /// remains tied to the previous completed scene until then.
    ///
    /// # Errors
    /// Rejects invalid inspection, expired sources, overlapping submissions and rendering errors.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preview-frame.md"))]
    #[inline]
    pub fn render_simulation_submitted(
        &mut self,
        simulation: &mut ControlSimulator,
        token: FrameToken,
    ) -> Result<&[u8], PreviewError> {
        self.synchronize_source(simulation);
        let source_key = simulation.source_key().ok_or(PreviewError::TimeOverflow)?;
        if simulation.invalid() {
            return Err(PreviewError::InspectionOnly);
        }
        if self.pending.is_some() {
            return Err(PreviewError::PendingFrame);
        }
        if !simulation.can_accept_rendered(token) {
            return Err(PreviewError::PendingFrame);
        }
        self.render_simulation(simulation).map(|_prepared| ())?;
        if !simulation.accept_rendered(token) {
            return Err(PreviewError::PendingFrame);
        }
        self.pending = Some((token, source_key));
        Ok(&self.rgba)
    }

    /// Returns shared startup/Dashboard/Debug/Logs RGBA from borrowed `simulation` without advancing its acquisition.
    /// Retires completed/replaced-source ownership first, then rejects a still-pending frame; returns layout/asset
    /// errors otherwise. Rendering alone neither submits nor completes the displayed scene.
    ///
    /// # Errors
    /// Rejects occupied scratch, unknown views or unusable startup artwork.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preview-frame.md"))]
    #[inline]
    pub fn render_simulation(
        &mut self,
        simulation: &ControlSimulator,
    ) -> Result<&[u8], PreviewError> {
        self.synchronize_source(simulation);
        if self.pending.is_some() {
            return Err(PreviewError::PendingFrame);
        }
        if let Some((profile, phase, time, asset)) = simulation.startup_frame() {
            self.draw_startup_phase(
                simulation.config(),
                profile,
                (phase, time),
                simulation.config().config().reduced_motion,
                asset,
            )
            .map(|_prepared| ())?;
            self.mode = PreviewMode::Simulation;
            self.simulation_epoch = simulation.presentation_epoch();
            return Ok(&self.rgba);
        }
        self.render_projection(simulation, false, None)
    }

    /// Retires pending ownership when `simulation` has a different source or confirms that token completed.
    /// Resets presentation continuity when replacement has no completed frame; never writes pixels or completes the
    /// simulator.
    ///
    /// A replacement owner cannot consume the old submission. See
    /// [`same_content_new_simulator_cannot_consume_previous_owners_pending_pixels`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/preview.rs).
    fn synchronize_source(
        &mut self,
        simulation: &ControlSimulator,
    ) {
        if self.pending.is_some_and(|(token, epoch)| {
            simulation.source_key() != Some(epoch) || simulation.completed_frame() == Some(token)
        }) {
            self.pending = None;
            if simulation.completed_frame().is_none() {
                self.presentation.reset();
            }
        }
    }

    /// Returns retained submission token, or None; source compatibility must still be checked with `pending_pixels`.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preview-frame.md"))]
    #[must_use = "Do not reuse scratch before the pending token retires."]
    #[inline]
    pub fn pending_frame(&self) -> Option<FrameToken> { self.pending.map(|(token, _)| token) }

    /// Returns inspection-only RGBA for `simulation` using exact installed `candidate` projection proof.
    /// Returns `PendingFrame` for protected scratch, `InspectionOnly` for missing/mismatched proof, or projection
    /// errors. Samples remain borrowed accepted data; candidate rules do not acquire accepted warning identity or
    /// completion authority.
    ///
    /// # Errors
    /// Rejects pending work, absent or mismatched proof and unrenderable views.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preview-proof.md"))]
    #[inline]
    pub fn render_candidate_simulation(
        &mut self,
        simulation: &ControlSimulator,
        candidate: &JsonPreviewProof,
    ) -> Result<&[u8], PreviewError> {
        if self.pending.is_some() {
            return Err(PreviewError::PendingFrame);
        }
        let installed = simulation.inspection_candidate().ok_or(PreviewError::InspectionOnly)?;
        if installed.projection() != candidate.projection() {
            return Err(PreviewError::InspectionOnly);
        }
        self.render_projection(simulation, true, Some(installed.config()))
    }

    /// Returns retained RGBA only for exact pending `token` and live `simulation` source; None covers
    /// missing/exhausted/replaced authority. An absent pending frame never authorizes scratch, even when the
    /// simulator source identity is also absent.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preview-frame.md"))]
    #[inline]
    pub fn pending_pixels(
        &self,
        simulation: &ControlSimulator,
        token: FrameToken,
    ) -> Option<&[u8]> {
        let source = simulation.source_key()?;
        (self.pending == Some((token, source))).then_some(self.rgba.as_slice())
    }

    /// Releases matching pending `token` and returns true; false leaves other/no submission unchanged.
    /// Caller must already have confirmed consumer acceptance and simulator completion; this method checks only local
    /// token identity.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preview-frame.md"))]
    #[inline]
    pub fn finish_pending(
        &mut self,
        token: FrameToken,
    ) -> bool {
        if self.pending_frame() != Some(token) {
            return false;
        }
        self.pending = None;
        true
    }

    /// Returns default-geometry projection of `simulation`, using inspection session when `inspection` and optional
    /// `candidate` config. Delegates layout errors and cache/pixel effects; private caller must exclude pending
    /// scratch.
    ///
    /// Switching owners invalidates the previous filter. See
    /// [`simulation_owner_replacement_and_mode_config_view_reset_never_adopt_old_filters`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/preview.rs).
    ///
    /// # Errors
    /// Rejects a missing view or inconsistent buffer dimensions.
    fn render_projection(
        &mut self,
        simulation: &ControlSimulator,
        inspection: bool,
        candidate: Option<&ValidatedConfig>,
    ) -> Result<&[u8], PreviewError> {
        self.render_projection_in(simulation, inspection, candidate, None)
    }

    /// Returns RGBA from `simulation`; `inspection` selects isolated controls/time, `candidate` replaces visual config
    /// without accepted rule identity, and `geometry_override` optionally replaces resolved shape. None preserves
    /// accepted config/geometry. Returns `UnknownView` before drawing if no layout exists; resets continuity for
    /// mode/epoch/page changes and refreshes metadata. Caller must exclude pending scratch; drawing does not
    /// advance acquisition or authorize completion.
    ///
    /// A return to Dashboard matches a fresh full render. See
    /// [`all_page_round_trips_equal_fresh_full_raster_and_inspection_reads_live_samples`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/preview.rs).
    ///
    /// # Errors
    /// Rejects a missing view or inconsistent buffer dimensions.
    fn render_projection_in(
        &mut self,
        simulation: &ControlSimulator,
        inspection: bool,
        candidate: Option<&ValidatedConfig>,
        geometry_override: Option<Geometry>,
    ) -> Result<&[u8], PreviewError> {
        let config = candidate.unwrap_or_else(|| simulation.config());
        let session = if inspection {
            simulation.display_session()
        } else {
            simulation.session()
        };
        let view = if candidate.is_some() {
            inspection_view(config.config(), session.view_id())
                .ok_or_else(|| PreviewError::UnknownView(session.view_id()))?
        } else {
            session.view_id()
        };
        let layout = Layout::new(config, view, false)
            .ok_or(PreviewError::UnknownView(view))?
            .with_outline(self.outline);
        let snapshot = simulation.snapshot();
        let now = if inspection {
            simulation.display_now_ms()
        } else {
            simulation.now_ms()
        };
        let warning = if inspection { None } else { simulation.warning_page() };
        let epoch = simulation.presentation_epoch();
        if self.mode != PreviewMode::Simulation
            || epoch.is_none()
            || self.simulation_epoch != epoch
            || session.page() != ControlPage::Dashboard
        {
            self.presentation.reset();
        }
        self.simulation_epoch = epoch;
        let prepared = self
            .presentation
            .prepare_layout(layout, &snapshot, now, session.boost_psi());
        let readings = if candidate.is_some() {
            prepared.without_rule_state()
        } else {
            prepared
        };
        let user_overlay = session.overlay(config);
        let scene = DashboardScene {
            readings: Some(&readings),
            layout: Some(layout),
            measurements: &snapshot,
            status: VehicleStatus::Demo,
            now_ms: now,
            blink_on: if inspection {
                animations::blink_on(now)
            } else {
                simulation.blink_on()
            },
            boost_psi: session.boost_psi(),
            fps_mode: session.fps(),
            // Synthetic presentation has no HAL transfer-rate observation.
            fps_instant: f32::NAN,
            fps_average: f32::NAN,
            backgrounds: [BLACK; 8],
            overlay: if inspection {
                Overlay::configured_for_page(session.page(), user_overlay, None)
            } else {
                simulation.presented_scene().overlay
            },
        };
        self.geometry = screen_orientation(
            config.config(),
            StartupProfile::default(),
            Phase::Dashboard,
            session.page(),
            view,
        )
        .geometry();
        self.geometry = geometry_override.unwrap_or(self.geometry);
        self.fit_issues = if session.page() == ControlPage::Dashboard {
            portrait_fit_issues(&scene, config, view)
        } else {
            Vec::new()
        };
        draw_projection_page(
            &mut St7789Renderer::with_geometry(&mut self.framebuffer, self.geometry),
            simulation,
            session,
            &scene,
            inspection,
            candidate.is_some(),
        );
        rgb565_to_rgba(&self.framebuffer[..], &mut self.rgba)?;
        self.mode = PreviewMode::Simulation;
        self.prepared_status = simulation
            .cache_exhaustion_status()
            .union(CacheExhaustionStatus::from_config(config.cache_identity_status()));
        self.snapshot = Some(snapshot);
        self.warning = warning;
        self.rendered_at = Some(now);
        self.options = None;
        self.configuration = None;
        self.pager = WarningPager::new();
        Ok(&self.rgba)
    }

    /// Returns synthetic RGBA for validated `config`, `view` and `options` through shared acquisition/layout/rendering.
    /// Rebuilds a fixed history plus one sample; scalar overrides must be finite with magnitude at most 1,000,000,
    /// and cylinder overrides must be finite signed degrees within the shared ignition representation bounds.
    /// Returns pending/view/sample/time errors before replacing complete pixels/paging. Warning demonstration
    /// compresses only private activation dwell, and source-compatible extrema persist across nonrewinding sample
    /// options. No physical completion is asserted.
    ///
    /// # Errors
    /// Rejects occupied scratch, invalid samples, absent views, clock overflow and any unvalidated demonstration
    /// policy.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preview-appearance.md"))]
    #[inline]
    pub fn render_appearance(
        &mut self,
        config: &ValidatedConfig,
        view: u8,
        options: PreviewOptions,
    ) -> Result<&[u8], PreviewError> {
        if self.pending.is_some() {
            return Err(PreviewError::PendingFrame);
        }
        let layout = Layout::new(config, view, false)
            .ok_or(PreviewError::UnknownView(view))?
            .with_outline(self.outline);
        let now = appearance_time(options)?;
        self.prepared_status = CacheExhaustionStatus::from_config(config.cache_identity_status());

        let mut snapshot = appearance_snapshot(config, options, now)?;
        self.prepared_status = self.prepared_status.union(snapshot.cache_exhaustion_status());
        let same_run = self.options.is_some_and(|previous| {
            previous.warnings == options.warnings
                && previous.values == options.values
                && options.sample_ms >= previous.sample_ms
        });
        if same_run && let (Some(previous), Some(configuration)) = (self.snapshot.as_ref(), self.configuration.as_ref())
        {
            for ((before, current), (retained, new)) in configuration
                .sources
                .iter()
                .zip(&config.config().sources)
                .zip(previous.sensors().iter().zip(snapshot.sensors_mut()))
            {
                if before == current {
                    new.retain_extrema_from(retained);
                }
            }
        }

        let changed_config = self.configuration.as_deref() != Some(config.config());
        if changed_config
            || self.options.is_none_or(|previous| {
                previous.warnings != options.warnings
                    || previous.values != options.values
                    || previous.ignition_values != options.ignition_values
                    || options.sample_ms < previous.sample_ms
            })
        {
            self.pager = WarningPager::new();
        }
        let blink = options.warnings && animations::blink_on(options.sample_ms);
        let warning = if options.warnings {
            self.pager.select_appearance(config, &snapshot, view, now, blink)
        } else {
            self.pager.pause(now);
            None
        };
        if self.mode != PreviewMode::Appearance
            || changed_config
            || self
                .options
                .is_none_or(|old| old.warnings != options.warnings || options.sample_ms < old.sample_ms)
        {
            self.presentation.reset();
        }
        let readings = self
            .presentation
            .prepare_appearance_layout(layout, &snapshot, now, options.boost_psi);
        let scene = DashboardScene {
            readings: Some(&readings),
            layout: Some(layout),
            measurements: &snapshot,
            status: VehicleStatus::Demo,
            now_ms: now,
            blink_on: blink,
            boost_psi: options.boost_psi,
            fps_mode: FpsMode::Off,
            fps_instant: f32::NAN,
            fps_average: f32::NAN,
            backgrounds: [BLACK; 8], // Configured renderer resolves palettes itself.
            overlay: warning.map(Overlay::warnings),
        };
        self.geometry = config
            .config()
            .view_orientation(view)
            .ok_or(PreviewError::UnknownView(view))?
            .geometry();
        self.fit_issues = portrait_fit_issues(&scene, config, view);
        scene.draw_full(&mut St7789Renderer::with_geometry(&mut self.framebuffer, self.geometry));
        rgb565_to_rgba(&self.framebuffer[..], &mut self.rgba)?;
        self.mode = PreviewMode::Appearance;
        self.snapshot = Some(snapshot);
        self.warning = warning;
        self.options = Some(options);
        self.rendered_at = Some(now);
        if changed_config {
            self.configuration = Some(Box::new(config.config().clone()));
        }
        Ok(&self.rgba)
    }

    /// Returns current big-endian RGB565 scratch bytes; use `pending_pixels` for token-authorized transport
    /// consumption.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preview-storage.md"))]
    #[must_use = "Read panel-order pixels before the next render."]
    #[inline]
    pub fn rgb565(&self) -> &[u8] { &self.framebuffer[..] }

    /// Returns current opaque RGBA scratch bytes without granting submission/completion authority.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preview-storage.md"))]
    #[must_use = "Read canvas bytes before the next render."]
    #[inline]
    pub fn rgba(&self) -> &[u8] { &self.rgba }

    /// Returns cache-identity exhaustion observed by the last preparation; draw-only startup/debug can retain prior
    /// status.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preview-storage.md"))]
    #[must_use = "Check whether cache identity was exhausted."]
    #[inline]
    pub const fn cache_exhaustion_status(&self) -> CacheExhaustionStatus { self.prepared_status }

    /// Returns last prepared acquisition snapshot, or None before preparation; draw-only startup/debug may retain older
    /// data.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preview-storage.md"))]
    #[must_use = "Inspect the latest acquisition-backed preview."]
    #[inline]
    pub const fn snapshot(&self) -> Option<&DashboardSnapshot> { self.snapshot.as_ref() }

    /// Returns last prepared warning page, or None; this is not necessarily the last consumed scene.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preview-storage.md"))]
    #[must_use = "Distinguish prepared warnings from completed presentation."]
    #[inline]
    pub const fn warning_page(&self) -> Option<WarningPage> { self.warning }

    /// Returns last acquisition-backed preparation time in synthetic milliseconds, or None; not browser draw duration.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preview-storage.md"))]
    #[must_use = "Check the synthetic sample time."]
    #[inline]
    pub const fn rendered_at_ms(&self) -> Option<u64> { self.rendered_at }

    /// Returns watermarked inspection RGBA of rejected `draft`/`view`, using `accepted` acquisition seed and canonical
    /// `options`. Independently validates bounded widget fallbacks, disables warning simulation and never admits
    /// the rejected document. Returns seed-render/buffer errors; errors before seed success retain old pixels,
    /// later work may modify scratch.
    ///
    /// # Errors
    /// Propagates seed preparation and diagnostic drawing failures. Scratch may contain a partial image.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preview-draft.md"))]
    #[inline]
    pub fn render_diagnostic(
        &mut self,
        accepted: &ValidatedConfig,
        draft: &Draft,
        view: u8,
        options: PreviewOptions,
    ) -> Result<&[u8], PreviewError> {
        self.render_diagnostic_with_status(accepted, draft, view, options, ValidatedConfig::cache_identity_status)
    }

    /// Returns separate inspection scratch for `simulation` with optional rejected `draft`, borrowing accepted
    /// acquisition only. Returns `PendingFrame` before reuse or projection/seed errors. Dashboard draft pixels carry
    /// INVALID PREVIEW unless Off masks all pixels; Debug/Logs use inspection controls and optional draft
    /// orientation. Never submits/completes accepted pixels.
    ///
    /// # Errors
    /// Rejects pending work or a failed inspection projection, seed or draw.
    #[cfg_attr(doc, doc = include_str!("playback/examples/preview-draft.md"))]
    #[inline]
    pub fn render_inspection(
        &mut self,
        simulation: &ControlSimulator,
        draft: Option<&Draft>,
    ) -> Result<&[u8], PreviewError> {
        if self.pending.is_some() {
            return Err(PreviewError::PendingFrame);
        }
        let Some(rejected) = draft.filter(|_| simulation.display_session().page() == ControlPage::Dashboard) else {
            return self.render_projection_in(
                simulation,
                true,
                None,
                draft.map(|doc| doc.config.orientation.geometry()),
            );
        };
        let view = simulation.display_session().view_id();
        let options = PreviewOptions {
            sample_ms: simulation.display_now_ms(),
            boost_psi: simulation.display_session().boost_psi(),
            ..Default::default()
        };
        self.render_diagnostic_source(
            simulation.config(),
            rejected,
            view,
            options,
            ValidatedConfig::cache_identity_status,
            Some(simulation),
        )
    }

    /// Returns diagnostic pixels for `accepted`, `draft`, `view` and `options`, observing each isolated config through
    /// `status`. Private injection exercises cache-publication evidence without fabricating identity proofs;
    /// delegates seed/buffer errors.
    ///
    /// Each diagnostic preparation sees its isolated publication. See
    /// [`diagnostic_preparation_observes_each_isolated_publication`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/src/rendering.rs).
    ///
    /// # Errors
    /// Reports failed seed or diagnostic rendering. Preparation can update cache diagnostics.
    ///
    /// # Panics
    /// If `status` panics, it can leave the scratch buffer partially drawn.
    fn render_diagnostic_with_status(
        &mut self,
        accepted: &ValidatedConfig,
        draft: &Draft,
        view: u8,
        options: PreviewOptions,
        status: impl FnMut(&ValidatedConfig) -> CacheIdentityStatus,
    ) -> Result<&[u8], PreviewError> {
        self.render_diagnostic_source(accepted, draft, view, options, status, None)
    }

    /// Returns bounded diagnostic RGBA for `draft`/`view`, with `accepted` seed, canonical `options`,
    /// per-isolated-config `status` observer and optional `live` accepted simulator. None rebuilds fixed synthetic
    /// history; warnings are disabled either way. Draws at most 64 widgets with bounded labels, safe validated
    /// fallbacks and explicit watermark; candidate Off masks all. An observer failure cannot publish acceptance.
    ///
    /// An overlapping draft marks both cells. See
    /// [`rejected_overlap_shows_attempt_and_marks_both_cells_then_discard_restores_pixels`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/diagnostic.rs).
    ///
    /// # Errors
    /// Rejects failed preparation, absent metadata, invalid isolated geometry or buffer mismatch.
    ///
    /// # Panics
    /// If `status` panics, it can leave the scratch buffer partially drawn.
    fn render_diagnostic_source(
        &mut self,
        accepted: &ValidatedConfig,
        draft: &Draft,
        view: u8,
        mut options: PreviewOptions,
        mut status: impl FnMut(&ValidatedConfig) -> CacheIdentityStatus,
        live: Option<&ControlSimulator>,
    ) -> Result<&[u8], PreviewError> {
        use embedded_graphics::prelude::*;
        use embedded_graphics::primitives::{PrimitiveStyle, Rectangle};

        // Accepted acquisition needs an accepted seed, but presentation follows
        // the inspected candidate even when it introduced or renamed its view.
        let selected_view = inspection_view(&draft.config, view).unwrap_or(view);
        let seed_view =
            inspection_view(accepted.config(), selected_view).unwrap_or_else(|| accepted.config().boot_view);
        options.warnings = false;
        let seed = if let Some(simulation) = live {
            self.render_projection(simulation, true, None)
        } else {
            self.render(accepted, seed_view, options)
        };
        seed.map(|_prepared| ())?;
        let snapshot = self.snapshot.as_ref().ok_or(PreviewError::InspectionOnly)?;
        let now = self.rendered_at.ok_or(PreviewError::TimeOverflow)?;
        self.geometry = draft
            .config
            .view_orientation(selected_view)
            .unwrap_or(draft.config.orientation)
            .geometry();
        let geometry = self.geometry;
        self.fit_issues.clear();
        let mut display = St7789Renderer::with_geometry(&mut self.framebuffer, geometry);
        let Ok(()) = Rectangle::new(
            Point::new(0, 26),
            Size::new(u32::from(geometry.width()), u32::from(geometry.height().strict_sub(26))),
        )
        .into_styled(PrimitiveStyle::with_fill(BLACK))
        .draw(&mut display);
        for widget in draft.config.widgets.iter().take(64).filter(|w| w.view == selected_view) {
            let Some(config) = isolated_widget_in(accepted, widget, geometry) else {
                continue;
            };
            self.prepared_status = self
                .prepared_status
                .union(CacheExhaustionStatus::from_config(status(&config)));
            let mut presentation = PresentationState::new();
            let Some(projection) = Layout::new(&config, selected_view, false) else {
                continue;
            };
            let layout = projection.with_outline(self.outline);
            let readings = presentation
                .prepare_layout(layout, snapshot, now, options.boost_psi)
                .without_rule_state();
            let scene = DashboardScene {
                readings: Some(&readings),
                layout: Some(layout),
                measurements: snapshot,
                status: VehicleStatus::Demo,
                now_ms: now,
                blink_on: false,
                boost_psi: options.boost_psi,
                fps_mode: FpsMode::Off,
                fps_instant: f32::NAN,
                fps_average: f32::NAN,
                backgrounds: [BLACK; 8],
                overlay: None,
            };
            let band_colors: Vec<_> = widget.advanced.bands().iter().map(|band| band.color).collect();
            draw_diagnostic_widget(&mut display, &scene, 0, widget.colors, &band_colors);
            let rect = config
                .config()
                .widgets
                .first()
                .and_then(|entry| entry.placement.rect_in(geometry))
                .ok_or(PreviewError::UnknownView(selected_view))?;
            draw_rejected_label(&mut display, draft, widget, rect);
        }
        draw_rejected_header(
            &mut display,
            geometry,
            draft,
            accepted,
            selected_view,
            options.sample_ms,
        );
        // Candidate Off masks every diagnostic layer, including the watermark.
        // Invalid status and protected recovery remain in the browser controls.
        if live.is_some_and(|simulation| simulation.display_session().backlight().compare() == 0) {
            let Ok(()) = display.clear(BLACK);
        }
        rgb565_to_rgba(&self.framebuffer[..], &mut self.rgba)?;
        Ok(&self.rgba)
    }
}

/// Rebuilds bounded history from `options` under `config`, ending at the checked
/// synthetic millisecond `now`. Returns the last sample with its history and warning state.
///
/// A warning demo compresses dwell only in the temporary policy. See
/// [`immediate_warning_demo_compresses_dwell_without_changing_the_export_document`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/preview.rs).
///
/// # Errors
/// Rejects an unrepresentable sample index or unvalidated demonstration policy.
fn appearance_snapshot(
    config: &ValidatedConfig,
    options: PreviewOptions,
    now: u64,
) -> Result<DashboardSnapshot, PreviewError> {
    // Appearance demonstration only: avoid unbounded work proportional to
    // dwell/freshness. The original thresholds, context gates and order stay
    // intact, while the edited document is never changed by this simulation.
    let simulation = if options.warnings {
        let mut copy = config.config().clone();
        for widget in &mut copy.widgets {
            widget.warning.on_ms = 1;
        }
        Some(validate(copy).map_err(|_invalid_policy| PreviewError::InspectionOnly)?)
    } else {
        None
    };
    let mut model = AcquisitionModel::demo_configured(simulation.as_ref().unwrap_or(config));
    let values_at = |at| {
        options.values.unwrap_or_else(|| {
            if options.warnings {
                WARNING_VALUES
            } else {
                demo::values(at)
            }
        })
    };
    for index in 0..GRAPH_HISTORY_SIZE {
        let step = u64::try_from(index).map_err(|_overflow| PreviewError::TimeOverflow)?;
        let at = options.sample_ms.strict_add(step.strict_mul(GRAPH_SAMPLE_PERIOD_MS));
        let accepted = model.ingest_batch(values_at(at), at);
        debug_assert!(accepted, "bounded finite synthetic sample");
        let cylinders =
            model.ingest_ignition_demo(options.ignition_values.unwrap_or_else(|| demo::ignition_values(at)), at);
        debug_assert!(cylinders, "bounded four-cylinder synthetic sample");
    }
    let accepted = model.ingest_batch(values_at(now), now);
    debug_assert!(accepted, "one final sample advances the visual demo dwell");
    let cylinders = model.ingest_ignition_demo(
        options.ignition_values.unwrap_or_else(|| demo::ignition_values(now)),
        now,
    );
    debug_assert!(cylinders, "final cylinder sample stays fresh after history replay");
    Ok(model.snapshot())
}
/// Clips the raw `widget` label from `draft` to the admitted panel `rect` on `display`.
/// Unsupported glyphs are replaced only in the rendered copy.
///
/// A rejected label is drawn at the projected position. See
/// [`rejected_label_and_placement_pixels_match_independent_geometry`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/diagnostic.rs).
fn draw_rejected_label(
    display: &mut St7789Renderer<'_>,
    draft: &Draft,
    widget: &Widget,
    rect: PixelRect,
) {
    use embedded_graphics::mono_font::MonoTextStyle;
    use embedded_graphics::mono_font::ascii::FONT_6X10;
    use embedded_graphics::prelude::*;
    use embedded_graphics::primitives::Rectangle;
    use embedded_graphics::text::Text;
    let label = Rectangle::new(
        Point::new(i32::from(rect.x).strict_add(2), i32::from(rect.y).strict_add(2)),
        Size::new(u32::from(rect.width).strict_sub(4), 12),
    );
    let mut clipped = display.clipped(&label);
    let Ok(()) = clipped.clear(RawU16::new(widget.colors.background.0).into());
    // Bound work to one screen-width line. Controls/unsupported glyphs
    // are shown as '?'; the exact original text is listed outside canvas.
    let text: String = draft
        .label(widget)
        .chars()
        .take(54)
        .map(|letter| {
            if letter.is_ascii() && !letter.is_ascii_control() {
                letter
            } else {
                '?'
            }
        })
        .collect();
    let Ok(_) = Text::with_text_style(
        &text,
        Point::new(
            i32::from(rect.x.strict_add(rect.width.strict_div(2))),
            i32::from(rect.y).strict_add(11),
        ),
        MonoTextStyle::new(&FONT_6X10, RawU16::new(widget.colors.label.0).into()),
        CENTERED,
    )
    .draw(&mut clipped);
}
/// Draws into `display` the active `session` page using `scene` or synthetic diagnostics and
/// logs from `simulation`.
///
/// The `inspection` and `has_candidate` flags distinguish
/// accepted, invalid and unapplied controls. Off clears every layer last.
///
/// Debug and Logs use their own raster instead of Dashboard. See
/// [`diagnostic_pages_submit_real_shared_rasters_instead_of_dashboard_pixels`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/simulator.rs).
fn draw_projection_page(
    display: &mut St7789Renderer<'_>,
    simulation: &ControlSimulator,
    session: &ControlSession,
    scene: &DashboardScene<'_>,
    inspection: bool,
    has_candidate: bool,
) {
    match session.page() {
        ControlPage::Dashboard => scene.draw_full(display),
        ControlPage::Debug => {
            let data = DebugData {
                source_status: Some("SYNTHETIC DEMO"),
                config_fault: Some(inspection && !has_candidate),
                brightness: Some(session.backlight().brightness()),
                settings_status: Some(if has_candidate {
                    "UNAPPLIED JSON"
                } else if inspection {
                    "INSPECTION ONLY"
                } else {
                    "ACCEPTED CONFIG"
                }),
                ..Default::default()
            };
            DebugPage::new(&data, simulation.display_map()).draw(display);
        }
        ControlPage::Logs => {
            let page = simulation.log_page_at(session.log_anchor());
            page.draw_full(display);
            page.draw_hint(display, simulation.display_map());
        }
    }
    if session.page() != ControlPage::Dashboard
        && let Some(overlay) = scene.overlay
    {
        overlay.draw(display);
    }
    if session.backlight().compare() == 0 {
        use embedded_graphics::prelude::DrawTarget as _;
        let Ok(()) = display.clear(BLACK);
    }
}

/// Returns the final synthetic millisecond for `options` after bounded history replay.
///
/// Invalid elapsed time cannot replace the last preview. See
/// [`invalid_view_samples_and_time_preserve_the_last_complete_preview`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/preview.rs).
///
/// # Errors
/// Rejects clock overflow, nonfinite or overlarge scalars and invalid cylinder values.
fn appearance_time(options: PreviewOptions) -> Result<u64, PreviewError> {
    let now = options
        .sample_ms
        .checked_add(history_window_ms()?.strict_add(1))
        .ok_or(PreviewError::TimeOverflow)?;
    if let Some(values) = options.values {
        for (channel, value) in Channel::ALL.into_iter().zip(values) {
            // Same finite magnitude bound as SensorState's sample gate.
            if !value.is_finite() || value.abs() > 1_000_000.0 {
                return Err(PreviewError::InvalidSample(channel));
            }
        }
    }
    if let Some(values) = options.ignition_values {
        let (min, max) = WidgetChannel::IgnitionRetard.domain();
        for (cylinder, value) in Cylinder::ALL.into_iter().zip(values) {
            if !value.is_finite() || !(min..=max).contains(&value) {
                return Err(PreviewError::InvalidIgnitionSample(cylinder));
            }
        }
    }

    Ok(now)
}

/// Paints a changed warning palette at `sample_ms` and the invalid banner on `display`.
/// Uses `geometry` for clipping and compares the `selected_view` in `draft` against `accepted`.
///
/// A rejected colour pair remains visible under the invalid banner. See
/// [`invisible_widget_and_warning_colours_remain_inspectable_under_invalid_banner`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/diagnostic.rs).
fn draw_rejected_header(
    display: &mut St7789Renderer<'_>,
    geometry: Geometry,
    draft: &Draft,
    accepted: &ValidatedConfig,
    selected_view: u8,
    sample_ms: u64,
) {
    use dashboard_core::colors::WHITE;
    use embedded_graphics::mono_font::MonoTextStyle;
    use embedded_graphics::mono_font::ascii::FONT_6X10;
    use embedded_graphics::prelude::*;
    use embedded_graphics::primitives::{PrimitiveStyle, Rectangle};
    use embedded_graphics::text::Text;
    // Inspect even an unreadable rejected warning pair, under the explicit
    // invalid banner. Geometry/message are fixed; raw hex is listed in UI.
    let palette = if draft.config.warning_colors == accepted.config().warning_colors {
        draft
            .config
            .widgets
            .iter()
            .filter(|w| w.view == selected_view)
            .find_map(|w| {
                accepted
                    .config()
                    .widgets
                    .iter()
                    .find(|old| old.id == w.id)
                    .filter(|old| old.colors.warning != w.colors.warning)
                    .map(|_| w.colors.warning)
            })
    } else {
        Some(draft.config.warning_colors)
    };
    if let Some(colors) = palette {
        draw_warning_page(
            display,
            WarningPage::palette_sample(colors, animations::blink_on(sample_ms)),
        );
    }
    // This watermark is part of the pixels as well as the browser chrome,
    // so even a copied canvas cannot be mistaken for an accepted preview.
    let Ok(()) = Rectangle::new(Point::zero(), Size::new(u32::from(geometry.width()), 26))
        .into_styled(PrimitiveStyle::with_fill(RED))
        .draw(display);
    let Ok(_) = Text::new(
        "INVALID PREVIEW",
        Point::new(7, 17),
        MonoTextStyle::new(&FONT_6X10, WHITE),
    )
    .draw(display);
    let header = Rectangle::new(
        Point::new(107, 0),
        Size::new(u32::from(geometry.width()).strict_sub(114), 26),
    );
    let name: String = draft
        .name(selected_view)
        .chars()
        .take(34)
        .map(|letter| {
            if letter.is_ascii() && !letter.is_ascii_control() {
                letter
            } else {
                '?'
            }
        })
        .collect();
    let Ok(_) = Text::new(&name, Point::new(108, 17), MonoTextStyle::new(&FONT_6X10, WHITE))
        .draw(&mut display.clipped(&header));
}

/// Returns scalar IDs in portrait `config`/`view` whose current `scene` strings do not fit shared content lanes,
/// reserving warning space.
///
/// Nonportrait/missing orientation returns empty; unresolved rectangles/text are skipped.
///
/// Cylinder groups use a separate cross layout, not these six scalar lanes: their admitted sixteen-byte strings,
/// quality labels and two badge rows fit the smallest native geometry using the renderer's measured4x6 fallback.
/// The shared renderer's minimum-lane tests enforce that bound; metadata lanes must never be measured as text here.
/// This is advisory for current scalar strings only.
///
/// A portrait ignition group should not trigger a scalar width advisory. See
/// [`portrait_ignition_extremes_fit_actual_pixels_and_have_no_scalar_advisory`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/ignition_widget.rs).
fn portrait_fit_issues(
    scene: &DashboardScene<'_>,
    config: &ValidatedConfig,
    view: u8,
) -> Vec<u16> {
    use embedded_graphics::prelude::{Point, Size};
    use embedded_graphics::primitives::Rectangle;
    if config.config().view_orientation(view).map(Orientation::geometry) != Some(Geometry::Portrait) {
        return Vec::new();
    }
    config
        .config()
        .widgets
        .iter()
        .filter(|w| w.view == view)
        .enumerate()
        .filter(|entry| entry.1.channel.scalar().is_some())
        .filter_map(|(slot, w)| {
            let rect = w.placement.rect_in(Geometry::Portrait)?;
            let text = scene.configured_text(slot)?;
            let caps = w.capabilities();
            let markers = u32::from(caps.markers() && w.advanced.reference_mode != ReferenceMode::Off);
            let legend = if caps.band_labels() {
                markers.saturating_add(u32::try_from(w.advanced.bands().len()).unwrap_or(u32::MAX))
            } else {
                markers
            };
            let lanes = portrait_content_layout(
                Rectangle::new(
                    Point::new(i32::from(rect.x).strict_add(2), i32::from(rect.y).strict_add(2)),
                    Size::new(
                        u32::from(rect.width).strict_sub(4),
                        u32::from(rect.height).strict_sub(4),
                    ),
                ),
                text.0.each_ref().map(heapless::String::as_str),
                if w.warning.enabled { 2 } else { 0 },
                w.shows_graph(),
                w.gauge.kind.is_numeric(),
                legend,
                w.shows_trend(),
            );
            (!lanes.fits).then_some(w.id)
        })
        .collect()
}

/// Converts big-endian `rgb565` words into opaque `rgba`, replicating channel bits to full eight-bit range.
///
/// Returns `BufferLength` before any writes for odd input or output length other than twice input; empty buffers
/// succeed.
///
/// # Errors
/// Rejects partial words and mismatched output sizes before touching the destination.
#[cfg_attr(doc, doc = include_str!("playback/examples/rgb.md"))]
#[inline]
pub fn rgb565_to_rgba(
    rgb565: &[u8],
    rgba: &mut [u8],
) -> Result<(), PreviewError> {
    if !rgb565.len().is_multiple_of(2) || rgb565.len().checked_mul(2) != Some(rgba.len()) {
        return Err(PreviewError::BufferLength);
    }
    expand_pixels(rgb565.as_chunks::<2>().0, rgba.as_chunks_mut::<4>().0);
    Ok(())
}

/// Expands paired panel-order `words` to opaque `pixels` using bit replication.
/// The fixed internal buffers and the public length check each guarantee equal counts.
///
/// A maximal channel expands to full intensity. See
/// [`rgb565_is_big_endian_and_expands_every_channel_to_full_rgba_range`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/preview.rs).
fn expand_pixels(
    words: &[[u8; 2]],
    pixels: &mut [[u8; 4]],
) {
    for (&[high, low], pixel) in words.iter().zip(pixels) {
        let red = high >> 3_u32;
        let green = ((high & 7) << 3_u32) | (low >> 5_u32);
        let blue = low & 31;
        *pixel = [
            (red << 3_u32) | (red >> 2_u32),
            (green << 2_u32) | (green >> 4_u32),
            (blue << 3_u32) | (blue >> 2_u32),
            255,
        ];
    }
}

#[cfg(test)]
/// Diagnostic isolated configurations contribute cache-publication evidence without admitting rejected documents.
mod cache_tests {
    use alloc::format;

    use dashboard_config::default_config;
    use dashboard_core::cache_diagnostics::CacheExhaustionCause;

    use super::*;
    use crate::fixture_checks::{Checked as _, check, check_eq};
    use crate::transactions::EditorError;

    /// Every isolated widget is observed, exhaustion remains visible, and invalid geometry is bounded before renderer
    /// admission.
    ///
    /// # Errors
    /// Returns an error for an invalid default, missing fallback or incorrect exhaustion report.
    #[test]
    fn diagnostic_preparation_observes_each_isolated_publication() -> Result<(), String> {
        let accepted = validate(default_config()).checked()?;
        let view = accepted.config().boot_view;
        let mut draft = Draft {
            config: accepted.config().clone(),
            raw: Vec::new(),
            error: EditorError::InvalidDraft,
        };
        let expected = draft.config.widgets.iter().filter(|widget| widget.view == view).count();
        check!(expected > 1);
        let mut preview = Preview::new();
        let mut calls = 0;
        check_eq!(
            preview
                .render_diagnostic_with_status(&accepted, &draft, view, PreviewOptions::default(), |_| {
                    calls += 1;
                    if calls == 1 {
                        CacheIdentityStatus::Exhausted
                    } else {
                        CacheIdentityStatus::Tracked
                    }
                })
                .checked()?
                .len(),
            320 * 240 * 4
        );
        check_eq!(calls, expected);
        check_eq!(
            preview.cache_exhaustion_status(),
            CacheExhaustionStatus::from_cause(CacheExhaustionCause::ConfigIssuer)
        );

        check_eq!(
            preview
                .render_diagnostic_with_status(&accepted, &draft, view, PreviewOptions::default(), |_| {
                    CacheIdentityStatus::Untracked
                })
                .checked()?
                .len(),
            320 * 240 * 4
        );
        check_eq!(preview.cache_exhaustion_status(), CacheExhaustionStatus::EMPTY);

        let mut all_fit = true;
        // Outside-grid geometry now publishes an explicitly bounded validated
        // diagnostic projection, never the rejected configuration itself.
        for widget in &mut draft.config.widgets {
            widget.placement.column = u8::MAX;
        }
        check_eq!(
            preview
                .render_diagnostic_with_status(&accepted, &draft, view, PreviewOptions::default(), |safe| {
                    all_fit &= safe
                        .config()
                        .widgets
                        .first()
                        .is_some_and(|entry| entry.placement.rect().is_some());
                    CacheIdentityStatus::Tracked
                })
                .checked()?
                .len(),
            320 * 240 * 4
        );
        check_eq!(preview.cache_exhaustion_status(), CacheExhaustionStatus::EMPTY);

        check!(all_fit, "all isolated fallbacks must have valid geometry");
        Ok(())
    }
}
