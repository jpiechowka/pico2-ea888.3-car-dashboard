//! Shared display conversion and visible-cell presentation. Acquisition stays canonical.
//!
//! # Examples
//!
//! ```
//! use dashboard_core::presentation::Unit;
//! assert_eq!(
//!     Unit::Fahrenheit.value(0.0, 14.7).to_bits(),
//!     32.0_f32.to_bits(),
//!     "freezing point"
//! );
//! assert_eq!(
//!     Unit::Fahrenheit.difference(0.0, 14.7).to_bits(),
//!     0.0_f32.to_bits(),
//!     "unchanged temperature"
//! );
//! ```
use core::fmt;
use core::fmt::Write as _;

use dashboard_config::{ConfigCacheIdentity, Readout, Secondary, ValidatedConfig};
use num_traits::ToPrimitive as _;

use crate::acquisition::DashboardSnapshot;
use crate::alarms::RuleIndex;
#[cfg(feature = "alloc")]
use crate::alarms::Status;
use crate::configured_scene::Layout;
use crate::samples::{SensorId, Source};
use crate::ui::animations::MotionPolicy;
#[cfg(feature = "alloc")]
use crate::warning_state::Attention;
use crate::warning_state::WarningEligibility;
use crate::widgets::cell_text;

/// A resolved primary/secondary unit. `FollowBoost` and paired lambda are resolved
/// once at the formatting boundary, never in acquisition or warning evaluation.
///
/// # Examples
///
/// ```
/// use dashboard_core::presentation::Unit;
/// assert_eq!(Unit::Kpa.suffix(), " kPa", "pressure label");
/// assert_eq!(
///     Unit::Kpa.value(1.0, 14.7).to_bits(),
///     100.0_f32.to_bits(),
///     "one bar"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    /// Canonical degrees Celsius, unchanged.
    Celsius,
    /// Degrees Fahrenheit, canonical Celsius*1.8+32 for absolute values.
    Fahrenheit,
    /// Canonical gauge pressure in bar, unchanged.
    Bar,
    /// Pounds-force per square inch, converted from canonical bar.
    Psi,
    /// Kilopascals, canonical bar*100.
    Kpa,
    /// Canonical volts, unchanged.
    Volts,
    /// Dimensionless canonical lambda, unchanged.
    Lambda,
    /// Equivalent air/fuel mass ratio, lambda times the explicit stoichiometric assumption.
    Afr,
    /// Signed ignition correction in degrees; no temperature conversion.
    Degrees,
}

impl Unit {
    /// Returns concrete unit for `readout`; only `FollowBoost` responds to physical
    /// `boost_psi` (true PSI, false bar). `LambdaAndAfr` uses `Lambda` as its primary unit.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::Readout;
    /// use dashboard_core::presentation::Unit;
    /// assert_eq!(
    ///     Unit::resolve(Readout::FollowBoost, true),
    ///     Unit::Psi,
    ///     "physical toggle"
    /// );
    /// assert_eq!(
    ///     Unit::resolve(Readout::Bar, true),
    ///     Unit::Bar,
    ///     "fixed pressure"
    /// );
    /// ```
    #[inline]
    #[must_use = "apply the resolved display unit"]
    pub const fn resolve(
        readout: Readout,
        boost_psi: bool,
    ) -> Self {
        match readout {
            Readout::Celsius => Self::Celsius,
            Readout::Fahrenheit => Self::Fahrenheit,
            Readout::FollowBoost => {
                if boost_psi {
                    Self::Psi
                } else {
                    Self::Bar
                }
            }
            Readout::Bar => Self::Bar,
            Readout::Psi => Self::Psi,
            Readout::Kpa => Self::Kpa,
            Readout::Volts => Self::Volts,
            Readout::Lambda | Readout::LambdaAndAfr => Self::Lambda,
            Readout::Afr => Self::Afr,
            Readout::IgnitionNumeric | Readout::IgnitionStatus | Readout::IgnitionStatusAndNumber => Self::Degrees,
        }
    }

    /// Returns the requested pressure `secondary` unless None or identical to
    /// resolved `primary`. Caller separately validates channel/widget capabilities.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::Secondary;
    /// use dashboard_core::presentation::Unit;
    /// assert_eq!(
    ///     Unit::secondary(Secondary::Psi, Unit::Bar),
    ///     Some(Unit::Psi),
    ///     "distinct secondary"
    /// );
    /// assert_eq!(
    ///     Unit::secondary(Secondary::Psi, Unit::Psi),
    ///     None,
    ///     "no duplicate label"
    /// );
    /// ```
    #[inline]
    #[must_use = "display the distinct secondary unit if any"]
    pub fn secondary(
        secondary: Secondary,
        primary: Self,
    ) -> Option<Self> {
        let unit = match secondary {
            Secondary::None => return None,
            Secondary::Bar => Self::Bar,
            Secondary::Psi => Self::Psi,
            Secondary::Kpa => Self::Kpa,
        };
        (unit != primary).then_some(unit)
    }

    /// Returns scaled `canonical` difference in this unit, without Fahrenheit offset.
    /// `stoich` is the explicit air/fuel ratio used only for AFR; all other units ignore it.
    /// Inputs are not validated/clamped and nonfinite/overflow results propagate to formatting guards.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::presentation::Unit;
    /// assert_eq!(
    ///     Unit::Fahrenheit.difference(10.0, 14.7).to_bits(),
    ///     18.0_f32.to_bits(),
    ///     "no offset for intervals"
    /// );
    /// ```
    #[inline]
    #[must_use = "use the converted interval"]
    pub fn difference(
        self,
        canonical: f32,
        stoich: f32,
    ) -> f32 {
        canonical
            * match self {
                Self::Fahrenheit => 1.8,
                // Single-precision rounding of 100000 Pa / 6894.757293168 Pa per psi.
                Self::Psi => 14.503_774_f32,
                Self::Kpa => 100.0,
                Self::Afr => stoich,
                Self::Bar | Self::Celsius | Self::Lambda | Self::Volts | Self::Degrees => 1.0,
            }
    }

    /// Returns absolute `canonical` value in this unit, adding 32 for Fahrenheit.
    /// `stoich` supplies only AFR's lambda multiplier. No finite/range admission occurs here.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::presentation::Unit;
    /// assert_eq!(
    ///     Unit::Afr.value(1.0, 14.7).to_bits(),
    ///     14.7_f32.to_bits(),
    ///     "lambda one uses the fuel assumption"
    /// );
    /// ```
    #[inline]
    #[must_use = "use the converted value"]
    pub fn value(
        self,
        canonical: f32,
        stoich: f32,
    ) -> f32 {
        self.difference(canonical, stoich) + if self == Self::Fahrenheit { 32.0 } else { 0.0 }
    }

    /// Returns the fixed UTF-8 unit suffix; degrees uses U+00B0. Lambda/AFR use no
    /// suffix because labels/assumptions are separate. Callers must support the glyph.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::presentation::Unit;
    /// assert_eq!(Unit::Volts.suffix(), "V", "voltage suffix");
    /// assert!(Unit::Lambda.suffix().is_empty(), "dimensionless ratio");
    /// ```
    #[inline]
    #[must_use = "use the unit label"]
    pub const fn suffix(self) -> &'static str {
        match self {
            Self::Celsius => "C",
            Self::Fahrenheit => "F",
            Self::Bar => " BAR",
            Self::Psi => " PSI",
            Self::Kpa => " kPa",
            Self::Volts => "V",
            Self::Lambda | Self::Afr => "",
            Self::Degrees => "\u{b0}",
        }
    }
}

/// Write `prefix`, finite `value` and `suffix` to `out` with at most three
/// fractional digits, clamping `decimals` to that limit.
///
/// A nonfinite value or
/// a result exceeding 16 bytes replaces the entire reading with `--`.
///
/// # Examples
///
/// ```
/// use dashboard_core::presentation::number;
///
/// let mut lane = heapless::String::new();
/// number(&mut lane, "AVG ", 12.5, 1, "V");
/// assert_eq!(lane.as_str(), "AVG 12.5V", "average voltage");
/// number(&mut lane, "MIN ", f32::MIN, 1, "V");
/// assert_eq!(lane.as_str(), "--", "oversized value is unavailable");
/// ```
#[inline]
pub fn number(
    out: &mut heapless::String<16>,
    prefix: &str,
    value: f32,
    decimals: usize,
    suffix: &str,
) {
    out.clear();
    if !value.is_finite() || write!(out, "{prefix}{value:.decimals$}{suffix}", decimals = decimals.min(3)).is_err() {
        *out = cell_text::label("--");
    }
}

/// Replaces `out` with converted `canonical` using `unit`, explicit AFR `stoich`,
/// clamped `decimals`, and caller `prefix`/`suffix`.
///
/// Conversion/format overflow or
/// nonfinite output becomes `--`; conversion never mutates canonical acquisition data.
///
/// # Examples
///
/// ```
/// use dashboard_core::presentation::{Unit, format_value};
/// let mut output = heapless::String::new();
/// format_value(&mut output, 0.0, Unit::Fahrenheit, 14.7, 1, "", "F");
/// assert_eq!(output.as_str(), "32.0F", "converted reading");
/// format_value(
///     &mut output,
///     f32::INFINITY,
///     Unit::Fahrenheit,
///     14.7,
///     1,
///     "",
///     "F",
/// );
/// assert_eq!(output.as_str(), "--", "nonfinite input");
/// ```
#[inline]
pub fn format_value(
    out: &mut heapless::String<16>,
    canonical: f32,
    unit: Unit,
    stoich: f32,
    decimals: usize,
    prefix: &str,
    suffix: &str,
) {
    number(out, prefix, unit.value(canonical, stoich), decimals, suffix);
}

/// Absolute alpha error is tested over `[0, 16]` against host f64 exp. Use explicit
/// UFCS on every platform, so host inherent exp cannot select another algorithm.
///
/// Returns alpha in `0..=1` approximating `1 - exp(-dt_ms / tau_ms)`.
/// Elapsed `dt_ms` and filter time constant `tau_ms` are both in milliseconds.
/// Zero tau or elapsed>=16tau returns 1 exactly. Otherwise zero elapsed returns 0.
/// Uses the locked micromath approximation with a bounded argument, not host libm.
///
/// # Examples
///
/// ```
/// use dashboard_core::presentation::smoothing_alpha;
/// assert_eq!(
///     smoothing_alpha(0, 100).to_bits(),
///     0.0_f32.to_bits(),
///     "same frame time"
/// );
/// assert_eq!(
///     smoothing_alpha(1600, 100).to_bits(),
///     1.0_f32.to_bits(),
///     "long stall snaps"
/// );
/// ```
#[inline]
#[must_use = "apply this coefficient to a display filter"]
pub fn smoothing_alpha(
    dt_ms: u64,
    tau_ms: u16,
) -> f32 {
    if tau_ms == 0 || dt_ms >= u64::from(tau_ms).strict_mul(16) {
        return 1.0;
    }
    if dt_ms == 0 {
        return 0.0;
    }
    // The direct micromath approximation exceeds our 0.001 alpha tolerance
    // near -ln(2). Quarter the bounded argument and square twice; this retains
    // the same locked implementation on ARM/Wasm/host and bounds the measured
    // full-domain absolute error below 0.0006 without a dependency change.
    // After the snap check elapsed is below 16 * 65535, so f32 is exact.
    let Some(elapsed) = dt_ms.to_f32() else {
        return 1.0;
    };
    let quarter = micromath::F32Ext::exp(-(elapsed / f32::from(tau_ms)) * 0.25);
    let half = quarter * quarter;
    (1.0 - half * half).clamp(0.0, 1.0)
}

/// One canonical-unit exponential display filter; raw statistics/warnings never use it.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct SmoothState {
    /// Last filter preparation time in monotonic milliseconds.
    last_ms: u64,
    /// Current canonical display value, meaningful only when valid.
    filtered: f32,
    /// Widget identity occupying this visible slot; change forces a snap.
    widget_id: u16,
    /// Filter has an eligible current source sample.
    valid: bool,
    /// Explicit zero padding for stable compact representation.
    reserved: u8,
}
impl SmoothState {
    /// Invalid zeroed filter, snapping to the first eligible target.
    const EMPTY: Self = Self {
        last_ms: 0,
        filtered: 0.0,
        widget_id: 0,
        valid: false,
        reserved: 0,
    };

    /// Prepares widget `id` toward eligible canonical `target` at `now` milliseconds,
    /// with time constant `tau` milliseconds. None invalidates immediately; new/invalid
    /// identity, reversed time or zero tau snaps. Duplicate time preserves the prior
    /// value; positive elapsed approaches without overshoot. Caller supplies finite targets.
    ///
    /// A missing sample permits a fresh snap at the same tick. See
    /// [`same_tick_gap_and_conversion_precision`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/readouts.rs).
    fn update(
        &mut self,
        id: u16,
        target: Option<f32>,
        now: u64,
        tau: u16,
    ) {
        let Some(current) = target else {
            self.valid = false;
            return;
        };
        if !self.valid || self.widget_id != id || now < self.last_ms || tau == 0 {
            self.filtered = current;
        } else if now != self.last_ms {
            let alpha = smoothing_alpha(now.strict_sub(self.last_ms), tau);
            // Exact saturation selects the target without cancellation error.
            // Values just below one still require the original interpolation.
            self.filtered = if alpha.to_bits() == 1.0_f32.to_bits() {
                current
            } else {
                (self.filtered + alpha * (current - self.filtered))
                    .clamp(self.filtered.min(current), self.filtered.max(current))
            };
        } else {
            // A second draw of this epoch must not advance the filter.
            return;
        }
        self.widget_id = id;
        self.last_ms = now;
        self.valid = true;
    }
}

/// Eight visible cells only. No history, snapshot or configuration copies.
///
/// # Examples
///
/// ```
/// use dashboard_config::{default_config, validate};
/// use dashboard_core::acquisition::AcquisitionOwner;
/// use dashboard_core::presentation::PresentationState;
/// let snapshot = AcquisitionOwner::new().snapshot();
/// let admission = validate(default_config());
/// assert!(admission.is_ok(), "default configuration");
/// if let Ok(config) = admission {
///     let mut state = PresentationState::new();
///     let epoch = state.prepare(&config, &snapshot, 1, 0, false);
///     assert!(epoch.widget(0).is_some(), "first default widget");
/// }
/// ```
#[derive(Clone, Copy, Debug)]
pub struct PresentationState {
    /// Eight visible widget-slot filters, one per visible slot instead of one per configured widget.
    cells: [SmoothState; 8],
    /// Last canonical per-channel source identities, used to invalidate changed sources.
    sources: [Source; 8],
    /// Exact configuration cache identity; None disables retained filtering across prepares.
    config: Option<ConfigCacheIdentity>,
    /// Acquisition warning-owner identity; None forces reset, appearance may ignore changes.
    run: Option<u64>,
    /// Last producer statistics-reset generation; change resets visible smoothing.
    reset: u64,
    /// Last requested named view ID, absent before preparation.
    view: Option<u8>,
    /// Last preparation time in monotonic milliseconds, frozen for all borrowed readings.
    now_ms: u64,
    /// Physical PSI toggle used only to resolve `FollowBoost` display units.
    boost_psi: bool,
    /// Synthetic appearance continuity mode; switching modes clears filters.
    appearance: bool,
}
impl Default for PresentationState {
    /// Returns empty visible filter state, as new.
    #[inline]
    fn default() -> Self { Self::new() }
}
impl PresentationState {
    /// Returns invalid filters with no retained configuration/view/source/run identity.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// use dashboard_core::presentation::PresentationState;
    /// let snapshot = AcquisitionOwner::new().snapshot();
    /// let admission = validate(default_config());
    /// assert!(admission.is_ok(), "default configuration");
    /// if let Ok(config) = admission {
    ///     let mut state = PresentationState::new();
    ///     let epoch = state.prepare(&config, &snapshot, 1, 0, false);
    ///     assert_eq!(
    ///         epoch.widget(0).and_then(|item| item.value),
    ///         None,
    ///         "no data at boot"
    ///     );
    /// }
    /// ```
    #[inline]
    #[must_use = "prepare the filter state before reading cells"]
    pub const fn new() -> Self {
        Self {
            cells: [SmoothState::EMPTY; 8],
            sources: [Source::Unknown; 8],
            config: None,
            run: None,
            reset: 0,
            view: None,
            now_ms: 0,
            boost_psi: false,
            appearance: false,
        }
    }

    /// Explicit hide/mode boundary. Returning to the dashboard snaps.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// use dashboard_core::presentation::PresentationState;
    /// let snapshot = AcquisitionOwner::new().snapshot();
    /// let admission = validate(default_config());
    /// assert!(admission.is_ok(), "default configuration");
    /// if let Ok(config) = admission {
    ///     let mut state = PresentationState::new();
    ///     state.reset();
    ///     let epoch = state.prepare(&config, &snapshot, 1, 0, false);
    ///     assert!(
    ///         epoch.widget(0).is_some_and(|item| item.value.is_none()),
    ///         "no retained reading"
    ///     );
    /// }
    /// ```
    #[inline]
    pub const fn reset(&mut self) { *self = Self::new(); }

    /// Updates visible filters using immutable `config`/`snapshot`, requested `view`,
    /// monotonic `now_ms` and physical `boost_psi`, then returns borrowed immutable
    /// readings for this epoch. Identity/view/reset/source changes or clock reversal
    /// snap eligible values; unavailable/stale values remain None. Invalid view yields no widgets.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// use dashboard_core::presentation::PresentationState;
    /// let snapshot = AcquisitionOwner::new().snapshot();
    /// let admission = validate(default_config());
    /// assert!(admission.is_ok(), "default configuration");
    /// if let Ok(config) = admission {
    ///     let mut state = PresentationState::new();
    ///     let epoch = state.prepare(&config, &snapshot, 1, 0, false);
    ///     assert!(epoch.widget(0).is_some(), "first slot");
    ///     let missing = state.prepare(&config, &snapshot, 0, 1, false);
    ///     assert!(missing.widget(0).is_none(), "no view zero");
    /// }
    /// ```
    #[inline]
    #[must_use = "use the prepared snapshot for rendering"]
    pub fn prepare<'epoch>(
        &'epoch mut self,
        config: &'epoch ValidatedConfig,
        snapshot: &'epoch DashboardSnapshot,
        view: u8,
        now_ms: u64,
        boost_psi: bool,
    ) -> DisplayReadings<'epoch> {
        self.update(
            (config, view, Layout::new(config, view, false)),
            snapshot,
            now_ms,
            boost_psi,
            false,
        )
    }

    /// Return readings like [`Self::prepare`] with the exact `layout` being drawn. Borrow the
    /// snapshot at monotonic `now_ms`, applying `boost_psi` to follow-unit readouts.
    /// The validated view and `snapshot` remain immutable until the readings expire.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// use dashboard_core::configured_scene::Layout;
    /// use dashboard_core::presentation::PresentationState;
    /// let snapshot = AcquisitionOwner::demo().snapshot();
    /// if let Ok(config) = validate(default_config())
    ///     && let Some(layout) = Layout::new(&config, 1, false)
    /// {
    ///     let mut state = PresentationState::new();
    ///     let readings = state.prepare_layout(layout, &snapshot, 1, false);
    ///     assert!(readings.widget(0).is_some(), "first slot");
    /// }
    /// ```
    #[inline]
    #[must_use = "use the prepared snapshot for rendering"]
    pub fn prepare_layout<'epoch>(
        &'epoch mut self,
        layout: Layout<'epoch>,
        snapshot: &'epoch DashboardSnapshot,
        now_ms: u64,
        boost_psi: bool,
    ) -> DisplayReadings<'epoch> {
        self.update(
            (layout.configuration(), layout.id(), Some(layout)),
            snapshot,
            now_ms,
            boost_psi,
            false,
        )
    }

    /// Appearance reconstructs its synthetic acquisition each frame. Its caller
    /// owns continuity and resets on mode/config/sample-program changes. This
    /// never rewrites a snapshot's graph/publication identity or retains history.
    /// `config`, synthetic `snapshot`, selected `view`, monotonic `now_ms` and
    /// physical `boost_psi` define the returned borrowed readings. Reconstructed
    /// nonempty run identities alone do not reset appearance smoothing; all other guards remain.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// use dashboard_core::presentation::PresentationState;
    /// let snapshot = AcquisitionOwner::demo().snapshot();
    /// let admission = validate(default_config());
    /// assert!(admission.is_ok(), "default configuration");
    /// if let Ok(config) = admission {
    ///     let mut state = PresentationState::new();
    ///     let epoch = state.prepare_appearance(&config, &snapshot, 1, 0, false);
    ///     assert!(epoch.widget(0).is_some(), "preview keeps the layout");
    /// }
    /// ```
    #[inline]
    #[must_use = "use the prepared preview for rendering"]
    pub fn prepare_appearance<'epoch>(
        &'epoch mut self,
        config: &'epoch ValidatedConfig,
        snapshot: &'epoch DashboardSnapshot,
        view: u8,
        now_ms: u64,
        boost_psi: bool,
    ) -> DisplayReadings<'epoch> {
        self.update(
            (config, view, Layout::new(config, view, false)),
            snapshot,
            now_ms,
            boost_psi,
            true,
        )
    }

    /// Return readings like [`Self::prepare_appearance`] with the exact `layout` being drawn. Borrow the
    /// preview at monotonic `now_ms`, applying `boost_psi` to follow-unit readouts.
    /// Only use with a synthetic `snapshot` and caller-managed continuity.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// use dashboard_core::configured_scene::Layout;
    /// use dashboard_core::presentation::PresentationState;
    /// let snapshot = AcquisitionOwner::demo().snapshot();
    /// if let Ok(config) = validate(default_config())
    ///     && let Some(layout) = Layout::new(&config, 1, false)
    /// {
    ///     let mut state = PresentationState::new();
    ///     let readings = state.prepare_appearance_layout(layout, &snapshot, 1, false);
    ///     assert!(readings.widget(0).is_some(), "first slot");
    /// }
    /// ```
    #[inline]
    #[must_use = "use the prepared preview for rendering"]
    pub fn prepare_appearance_layout<'epoch>(
        &'epoch mut self,
        layout: Layout<'epoch>,
        snapshot: &'epoch DashboardSnapshot,
        now_ms: u64,
        boost_psi: bool,
    ) -> DisplayReadings<'epoch> {
        self.update(
            (layout.configuration(), layout.id(), Some(layout)),
            snapshot,
            now_ms,
            boost_psi,
            true,
        )
    }

    /// Return readings for `selection` (owner, view ID, optional projection) and `snapshot` at monotonic
    /// `now_ms`, retaining `boost_psi` for unit resolution. `appearance` permits
    /// reconstructed synthetic run identities; normal mode resets on run replacement.
    /// Missing cache/run proof, view/reset/mode change or reversed time clears filters;
    /// per-channel source change clears affected filters, and reduced motion disables smoothing.
    ///
    /// A source change must discard the previous filtered value. See
    /// [`identity_exhaustion_and_source_changes_cannot_reuse_filtered_value`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/presentation.rs).
    fn update<'epoch>(
        &'epoch mut self,
        selection: (&'epoch ValidatedConfig, u8, Option<Layout<'epoch>>),
        snapshot: &'epoch DashboardSnapshot,
        now_ms: u64,
        boost_psi: bool,
        appearance: bool,
    ) -> DisplayReadings<'epoch> {
        let (config, view, layout) = selection;
        let run = snapshot.warning_run_id();
        let sources = snapshot.metadata().map(|meta| meta.source);
        if self.config != config.cache_identity()
            || config.cache_identity().is_none()
            || self.view != Some(view)
            || self.reset != snapshot.reset_generation()
            || self.appearance != appearance
            || now_ms < self.now_ms
            || run.is_none()
            || (!appearance && self.run != run)
        {
            self.cells = [SmoothState::EMPTY; 8];
        }
        self.config = config.cache_identity();
        self.run = run;
        self.reset = snapshot.reset_generation();
        self.view = Some(view);
        self.now_ms = now_ms;
        self.boost_psi = boost_psi;
        self.appearance = appearance;
        let Some(projected) = layout else {
            self.cells = [SmoothState::EMPTY; 8];
            self.sources = sources;
            return self.readings(None, snapshot);
        };
        for (cell, filter) in self.cells.iter_mut().enumerate() {
            let Some(widget) = projected.widget(cell) else {
                *filter = SmoothState::EMPTY;
                continue;
            };
            let Some(channel) = widget.channel.scalar() else {
                *filter = SmoothState::EMPTY;
                continue;
            };
            let id = SensorId::from_channel(channel);
            if id.lane(&sources) != id.lane(&self.sources) {
                filter.valid = false;
            }
            filter.update(
                widget.id,
                snapshot.value_at(id, now_ms),
                now_ms,
                MotionPolicy::new(config.config().reduced_motion).smoothing_ms(widget.advanced.smoothing_ms),
            );
        }
        self.sources = sources;
        self.readings(layout, snapshot)
    }

    /// Immutable projection of the already prepared epoch. Repeated key/draw
    /// access cannot advance time, update targets, or copy acquisition storage.
    /// Return references to this state, the matching `layout` (absent for
    /// unknown views) and the `snapshot` used for this update.
    ///
    /// Repeated text and gauge requests reuse one prepared value. See
    /// [`prepared_text_gauge_and_retained_keys_share_one_filter_epoch`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/presentation.rs).
    const fn readings<'epoch>(
        &'epoch self,
        layout: Option<Layout<'epoch>>,
        snapshot: &'epoch DashboardSnapshot,
    ) -> DisplayReadings<'epoch> {
        DisplayReadings {
            state: self,
            layout,
            snapshot,
            #[cfg(feature = "alloc")]
            rule_state: true,
        }
    }
}

/// Borrowed view over eight prepared filters. A `PresentedWidget` is short-lived
/// synchronous scratch; no second eight-record array survives an async yield.
///
/// # Examples
///
/// ```
/// use dashboard_config::{default_config, validate};
/// use dashboard_core::acquisition::AcquisitionOwner;
/// use dashboard_core::presentation::{DisplayReadings, PresentationState};
/// let snapshot = AcquisitionOwner::new().snapshot();
/// let admission = validate(default_config());
/// assert!(admission.is_ok(), "default configuration");
/// if let Ok(config) = admission {
///     let mut state = PresentationState::new();
///     let epoch = state.prepare(&config, &snapshot, 1, 0, false);
///     assert!(
///         DisplayReadings::widget(&epoch, 0).is_some(),
///         "borrowed visible slot"
///     );
/// }
/// ```
pub struct DisplayReadings<'epoch> {
    /// Immutable prepared filter epoch, time and physical unit selection.
    state: &'epoch PresentationState,
    /// Borrowed validated selected-view lookup, or None for absent view.
    layout: Option<Layout<'epoch>>,
    /// Canonical raw quality/warning/peak state, never copied or smoothed here.
    snapshot: &'epoch DashboardSnapshot,
    #[cfg(feature = "alloc")]
    /// Whether accepted-owner rule/peak indexing is authorized for this ephemeral view.
    rule_state: bool,
}
/// One widget's short-lived prepared reading; numeric values remain canonical until formatting.
///
/// # Examples
///
/// ```
/// use dashboard_config::{default_config, validate};
/// use dashboard_core::acquisition::AcquisitionOwner;
/// use dashboard_core::presentation::{PresentationState, PresentedWidget};
/// let snapshot = AcquisitionOwner::new().snapshot();
/// let admission = validate(default_config());
/// assert!(admission.is_ok(), "default configuration");
/// if let Ok(config) = admission {
///     let mut state = PresentationState::new();
///     let epoch = state.prepare(&config, &snapshot, 1, 0, false);
///     assert!(
///         matches!(
///             epoch.widget(0),
///             Some(PresentedWidget {
///                 value: None,
///                 peak: None,
///                 unit: _,
///                 secondary: _,
///                 warning: _
///             })
///         ),
///         "unmeasured default slot"
///     );
/// }
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PresentedWidget {
    /// Smoothed canonical current value, None for unavailable/invalid filter state.
    pub value: Option<f32>,
    /// Raw canonical producer peak, None when absent/stale or candidate rules disabled.
    pub peak: Option<f32>,
    /// Unsmoothed producer warning eligibility, disabled for unaccepted candidate layout.
    pub warning: WarningEligibility,
    /// Resolved primary display unit, including the physical `FollowBoost` toggle.
    pub unit: Unit,
    /// Distinct supported secondary pressure unit, or None.
    pub secondary: Option<Unit>,
}
impl fmt::Debug for DisplayReadings<'_> {
    /// Summarize the prepared epoch in `f` without logging vehicle samples.
    ///
    /// # Errors
    ///
    /// Return the first write failure without advancing the view or its clock.
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("DisplayReadings")
            .field("view", &self.state.view)
            .field("now_ms", &self.state.now_ms)
            .finish_non_exhaustive()
    }
}
impl DisplayReadings<'_> {
    /// Read-only candidate drawing may use qualified channel observations,
    /// but its widget indices cannot address an accepted owner's rules/peaks.
    /// This changes only the ephemeral readings view, never the snapshot or
    /// presentation owner. Available for alloc-enabled candidate inspection;
    /// normal target readings retain their original layout and rule path.
    /// Returns the consumed readings view with peaks omitted and warning state disabled.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// use dashboard_core::alarms::Status;
    /// use dashboard_core::presentation::PresentationState;
    /// let snapshot = AcquisitionOwner::demo().snapshot();
    /// let admission = validate(default_config());
    /// assert!(admission.is_ok(), "default configuration");
    /// if let Ok(config) = admission {
    ///     let mut state = PresentationState::new();
    ///     let epoch = state
    ///         .prepare_appearance(&config, &snapshot, 1, 0, false)
    ///         .without_rule_state();
    ///     assert!(
    ///         epoch
    ///             .widget(0)
    ///             .is_some_and(|item| item.peak.is_none() && item.warning.status == Status::Disabled),
    ///         "no candidate rule history"
    ///     );
    /// }
    /// ```
    #[cfg(feature = "alloc")]
    #[inline]
    #[must_use = "use the returned readout without active rule data"]
    pub const fn without_rule_state(mut self) -> Self {
        self.rule_state = false;
        self
    }

    /// Returns prepared data for visible slot `cell`, or None for absent layout,
    /// out-of-range slot or invalid rule index. Does not advance filters/time; current
    /// value is smoothed while peak/warning use the raw snapshot at the prepared time.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_core::acquisition::AcquisitionOwner;
    /// use dashboard_core::presentation::PresentationState;
    /// let snapshot = AcquisitionOwner::new().snapshot();
    /// let admission = validate(default_config());
    /// assert!(admission.is_ok(), "default configuration");
    /// if let Ok(config) = admission {
    ///     let mut state = PresentationState::new();
    ///     let epoch = state.prepare(&config, &snapshot, 1, 0, false);
    ///     assert!(epoch.widget(0).is_some(), "first cell");
    ///     assert!(epoch.widget(8).is_none(), "out of range");
    /// }
    /// ```
    #[inline]
    #[must_use = "consume the prepared display values"]
    pub fn widget(
        &self,
        cell: usize,
    ) -> Option<PresentedWidget> {
        let layout = self.layout.as_ref()?;
        let widget = layout.widget(cell)?;
        let filter = self.state.cells.get(cell)?;
        #[cfg(not(feature = "alloc"))]
        let index = RuleIndex::new(layout.rule_index(cell)?)?;
        #[cfg(feature = "alloc")]
        let (peak, warning) = if self.rule_state {
            let index = RuleIndex::new(layout.rule_index(cell)?)?;
            (
                self.snapshot.peak_at(index, self.state.now_ms),
                self.snapshot.warning_eligibility(index, self.state.now_ms),
            )
        } else {
            (
                None,
                WarningEligibility {
                    status: Status::Disabled,
                    latched: false,
                    cleared: false,
                    acknowledged: false,
                    attention_gate: Attention::Enabled,
                },
            )
        };
        let unit = Unit::resolve(widget.advanced.readout, self.state.boost_psi);
        Some(PresentedWidget {
            value: filter.valid.then_some(filter.filtered),
            #[cfg(not(feature = "alloc"))]
            peak: self.snapshot.peak_at(index, self.state.now_ms),
            #[cfg(feature = "alloc")]
            peak,
            #[cfg(not(feature = "alloc"))]
            warning: self.snapshot.warning_eligibility(index, self.state.now_ms),
            #[cfg(feature = "alloc")]
            warning,
            unit,
            secondary: if widget.capabilities().secondary {
                Unit::secondary(widget.advanced.secondary, unit)
            } else {
                None
            },
        })
    }
}

#[cfg(test)]
#[cfg(not(feature = "alloc"))]
/// Target-layout regression for the optional candidate-preview field.
mod layout_tests {
    use super::{DashboardSnapshot, DisplayReadings, Layout, PresentationState};

    #[test]
    /// Verifies the no-alloc readings view keeps its borrowed size, alignment and field offsets.
    ///
    /// # Panics
    /// Panics if storage size, alignment or any field offset changed.
    fn normal_readings_keep_the_original_borrowed_layout() {
        // The normal target path has exactly the original three borrowed fields.
        /// Original three-field representation used as the independent layout comparator.
        struct OriginalReadings<'epoch> {
            /// Prepared filters and frozen presentation time.
            state: &'epoch PresentationState,
            /// Borrowed selected-view lookup.
            layout: Option<Layout<'epoch>>,
            /// Canonical snapshot borrow.
            snapshot: &'epoch DashboardSnapshot,
        }
        assert_eq!(size_of::<DisplayReadings<'_>>(), size_of::<OriginalReadings<'_>>());
        assert_eq!(align_of::<DisplayReadings<'_>>(), align_of::<OriginalReadings<'_>>());
        assert_eq!(
            core::mem::offset_of!(DisplayReadings<'_>, state),
            core::mem::offset_of!(OriginalReadings<'_>, state)
        );
        assert_eq!(
            core::mem::offset_of!(DisplayReadings<'_>, layout),
            core::mem::offset_of!(OriginalReadings<'_>, layout)
        );
        assert_eq!(
            core::mem::offset_of!(DisplayReadings<'_>, snapshot),
            core::mem::offset_of!(OriginalReadings<'_>, snapshot)
        );
    }
}

#[cfg(test)]
/// Filters advance with display time while conversions retain the configured scale.
mod tests {
    use super::{SmoothState, Unit, smoothing_alpha};
    /// A repeated timestamp must not apply a second sample. A source gap
    /// cancels that hold, even when the new sample has the same timestamp.
    ///
    /// # Panics
    /// Panics on duplicate advancement, a lost snap or a changed pressure scale.
    #[test]
    fn same_tick_gap_and_conversion_precision() {
        let mut cell = SmoothState::EMPTY;
        cell.update(3, Some(-0.0), 5, 100);
        cell.update(3, Some(12.0), 5, 100);
        assert_eq!(
            cell.filtered.to_bits(),
            (-0.0_f32).to_bits(),
            "same tick retains signed zero"
        );
        cell.update(3, None, 5, 100);
        assert!(!cell.valid, "gap invalidates output");
        cell.update(3, Some(12.0), 5, 100);
        assert_eq!(
            cell.filtered.to_bits(),
            12.0_f32.to_bits(),
            "new sample snaps after gap"
        );
        assert_eq!(
            smoothing_alpha(u64::MAX, u16::MAX).to_bits(),
            1.0_f32.to_bits(),
            "long stall snaps"
        );
        assert_eq!(
            Unit::Psi.value(1.0, 14.7).to_bits(),
            0x4168_0F75,
            "Pa per psi single-precision conversion"
        );
    }
}
