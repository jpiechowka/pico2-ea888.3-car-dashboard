//! Select and resolve clock inputs on the host without programming hardware.
//!
//! # Examples
//!
//! ```
//! use dashboard_config_tools::clocks::{CUSTOM_KEYS, generate, selection};
//!
//! let absent = CUSTOM_KEYS.map(|_| None);
//! let stock = selection(&[], &absent)?;
//! let (source, _) = generate(stock, "3", Vec::new())?;
//! let text = String::from_utf8(source).map_err(|error| error.to_string())?;
//! assert!(
//!     text.contains("ACTUAL_SPI_HZ: u32 = 37_500_000;"),
//!     "stock divider"
//! );
//! assert!(
//!     selection(&[], &[Some("1".into()), None, None]).is_err(),
//!     "partial override"
//! );
//! # Ok::<(), String>(())
//! ```

use std::ffi::OsString;

use dashboard_build_profiles::{ClockSelection, CustomClock, ProfileId, ResolvedClock, Voltage, catalogue, resolve};
use serde::{Deserialize, Serialize};

use crate::build_options::bounded_json;

/// Ordered build-environment keys for core Hz, SPI upper-bound Hz and regulator mV.
pub const CUSTOM_KEYS: [&str; 3] = ["DASHBOARD_CPU_HZ", "DASHBOARD_SPI_HZ", "DASHBOARD_VSEL_MV"];

/// Return `value` parsed as an ASCII unsigned decimal integer, accepting leading zeros.
///
/// # Errors
///
/// Reject empty, signed, spaced, non-ASCII and overflowing input. The resolver
/// checks the frequency range separately.
///
/// # Examples
///
/// ```
/// use dashboard_config_tools::clocks::decimal;
///
/// assert_eq!(decimal("001100")?, 1100, "leading zeros are decimal");
/// assert!(decimal("4294967296").is_err(), "one past u32");
/// # Ok::<(), String>(())
/// ```
#[inline]
pub fn decimal(value: &str) -> Result<u32, String> {
    if value.is_empty() || !value.bytes().all(|digit| digit.is_ascii_digit()) {
        return Err("clock inputs require nonempty ASCII decimal integers".into());
    }
    value
        .parse()
        .map_err(|error| format!("clock integer exceeds u32: {error}"))
}

/// Return the regulator setpoint for `voltage` in mV.
///
/// # Examples
///
/// ```
/// use dashboard_build_profiles::Voltage;
/// use dashboard_config_tools::clocks::voltage_mv;
///
/// assert_eq!(voltage_mv(Voltage::V1_25), 1250, "requested millivolts");
/// ```
#[inline]
#[must_use = "use the requested setpoint for the build record"]
pub const fn voltage_mv(voltage: Voltage) -> u32 { voltage.millivolts() }

/// Parse `raw` in [`CUSTOM_KEYS`] order, returning no selection if every key is absent.
///
/// # Errors
///
/// Reject partial triples, non-Unicode or nondecimal text and unsupported voltage
/// setpoints. CPU and SPI representability are checked later by [`resolve`].
///
/// # Examples
///
/// ```
/// use dashboard_config_tools::clocks::custom_clock;
///
/// let raw = ["150000000", "62500000", "1100"].map(|value| Some(value.into()));
/// assert!(custom_clock(&raw)?.is_some(), "complete custom clock");
/// assert!(
///     custom_clock(&[None, None, Some("1100".into())]).is_err(),
///     "voltage alone"
/// );
/// # Ok::<(), String>(())
/// ```
#[inline]
pub fn custom_clock(raw: &[Option<OsString>; 3]) -> Result<Option<ClockSelection>, String> {
    let values = raw.each_ref().map(Option::as_deref);
    let full = match values {
        [None, None, None] => return Ok(None),
        [Some(core), Some(limit), Some(setpoint)] => [core, limit, setpoint],
        _ => {
            return Err(
                "custom clock requires all three DASHBOARD_CPU_HZ/DASHBOARD_SPI_HZ/DASHBOARD_VSEL_MV values".into(),
            );
        }
    };
    let [raw_cpu, raw_spi, raw_voltage] =
        full.map(|value| decimal(value.to_str().ok_or("clock inputs must be Unicode decimal")?));
    let cpu_hz = raw_cpu?;
    let spi_max_hz = raw_spi?;
    let voltage = match raw_voltage? {
        1100 => Voltage::V1_10,
        1150 => Voltage::V1_15,
        1200 => Voltage::V1_20,
        1250 => Voltage::V1_25,
        1300 => Voltage::V1_30,
        _ => return Err("voltage requires 1100, 1150, 1200, 1250 or 1300 mV".into()),
    };
    Ok(Some(ClockSelection::custom(CustomClock {
        cpu_hz,
        spi_max_hz,
        voltage,
    })))
}

/// Return the clock selection from Cargo `features` and ordered custom `raw` values.
///
/// Unrelated features and repeated copies of one named profile are ignored.
/// With all clock inputs absent, select Stock.
///
/// # Errors
///
/// Reject distinct profiles, any named/custom mix and invalid custom triples.
///
/// # Examples
///
/// ```
/// use dashboard_build_profiles::{ClockSelection, ProfileId};
/// use dashboard_config_tools::clocks::selection;
///
/// let features = ["cpu280-spi70-1v30".into(), "demo".into()];
/// assert_eq!(
///     selection(&features, &[None, None, None])?,
///     ClockSelection::named(ProfileId::Cpu280Spi70),
///     "named profile"
/// );
/// assert!(
///     selection(&features, &[None, None, Some("1300".into())]).is_err(),
///     "mixed"
/// );
/// # Ok::<(), String>(())
/// ```
#[inline]
pub fn selection(
    features: &[String],
    raw: &[Option<OsString>; 3],
) -> Result<ClockSelection, String> {
    let mut selected = catalogue()
        .iter()
        .filter(|profile| features.iter().any(|name| name == profile.feature));
    let first = selected.next();
    if selected.next().is_some() {
        return Err("Only one clock profile feature can be enabled".into());
    }
    if first.is_some() && raw.iter().any(Option::is_some) {
        return Err("named profile cannot be combined with custom clock".into());
    }
    Ok(custom_clock(raw)?
        .unwrap_or_else(|| ClockSelection::named(first.map_or(ProfileId::Stock, |profile| profile.id))))
}

/// Build sidecar tying selected and resolved clocks to optimization and features.
///
/// Deserialization enforces shape only. Recompute the selection and compare
/// fields before trusting metadata supplied outside the checked build.
///
/// # Examples
///
/// ```
/// use dashboard_build_profiles::{ClockSelection, ProfileId};
/// use dashboard_config_tools::clocks::{ClockMetadata, generate};
///
/// let request = ClockSelection::named(ProfileId::Legacy290Spi72);
/// let (_, bytes) = generate(request, "3", vec!["demo".into(), "demo".into()])?;
/// let record =
///     serde_json::from_slice::<ClockMetadata>(&bytes).map_err(|error| error.to_string())?;
/// assert_eq!(record.clock.actual_cpu_hz, 290_400_000, "legacy PLL");
/// assert_eq!(record.features, ["demo"], "one entry per feature");
/// # Ok::<(), String>(())
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClockMetadata {
    /// Sidecar format version; generation emits version 1.
    pub schema_version: u16,
    /// Named or explicit custom request before resolution.
    pub selection: ClockSelection,
    /// Resolved actual frequencies and divider registers for that request.
    pub clock: ResolvedClock,
    /// Caller-supplied Cargo optimization description, recorded verbatim.
    pub optimization: String,
    /// Sorted, deduplicated caller feature names, without independent feature admission.
    pub features: Vec<String>,
}

/// Return `hz` as a Rust decimal literal with groups of three ASCII digits.
///
/// For example, the stock SPI rate becomes `37_500_000` as checked by the
/// module example. Insertion proceeds from the right so earlier offsets stay valid.
fn hz_literal(hz: u32) -> String {
    let mut literal = hz.to_string();
    let mut remaining = literal.len();
    while remaining > 3 {
        remaining = remaining.saturating_sub(3);
        literal.insert(remaining, '_');
    }
    literal
}

/// Resolve `selection` and return UTF-8 bytes for the Rust source and JSON sidecar.
///
/// Record `optimization` verbatim and sort and deduplicate `features`. Only
/// numeric values and closed voltage identifiers enter the generated source.
///
/// # Errors
///
/// Reject invalid clocks, JSON serialization failures and metadata over 4096 bytes.
///
/// # Examples
///
/// ```
/// use dashboard_build_profiles::{ClockSelection, ProfileId};
/// use dashboard_config_tools::clocks::generate;
///
/// let stock = ClockSelection::named(ProfileId::Stock);
/// let (source, _) = generate(stock, "3", Vec::new())?;
/// let text = String::from_utf8(source).map_err(|error| error.to_string())?;
/// assert!(
///     text.contains("ACTUAL_CPU_HZ: u32 = 150_000_000;"),
///     "stock CPU"
/// );
/// assert!(
///     generate(stock, &"s".repeat(4096), Vec::new()).is_err(),
///     "metadata limit"
/// );
/// # Ok::<(), String>(())
/// ```
#[inline]
pub fn generate(
    selection: ClockSelection,
    optimization: &str,
    mut features: Vec<String>,
) -> Result<(Vec<u8>, Vec<u8>), String> {
    let resolved = resolve(selection).map_err(|error| format!("{error:?}"))?;
    features.sort();
    features.dedup();
    let voltage = match resolved.voltage {
        Voltage::V1_10 => "V1_10",
        Voltage::V1_15 => "V1_15",
        Voltage::V1_20 => "V1_20",
        Voltage::V1_25 => "V1_25",
        Voltage::V1_30 => "V1_30",
    };
    let source = format!(
        "// Generated from dashboard-build-profiles (grouped Hz); do not edit.
/// Requested core frequency, Hz; legacy rounding may change the actual rate.
pub const REQUESTED_CPU_HZ: u32 = {};
/// Exact resolved PLL/core frequency, Hz; not a runtime measurement.
pub const ACTUAL_CPU_HZ: u32 = {};
/// SPI maximum frequency requested from Embassy, Hz.
pub const REQUESTED_SPI_HZ: u32 = {};
/// Floor of the rational divider-derived SPI rate, Hz; not measured scanout.
pub const ACTUAL_SPI_HZ: u32 = {};
/// Integer core-regulator setpoint, mV; not a measured voltage.
pub const VOLTAGE_MV: u32 = {};
/// Typed HAL regulator selection paired with the admitted clock recipe.
pub const CORE_VOLTAGE: CoreVoltage = CoreVoltage::{};
/// Checked PLL tuple for the board's 12 MHz crystal.
pub const PLL: PllConfig = PllConfig {{ refdiv: {}, fbdiv: {}, post_div1: {}, post_div2: {} }};
/// Expected SPI even prescaler register for the generated request.
pub const CPSDVSR: u8 = {};
/// Expected SPI serial-rate register; effective second divisor is SCR + 1.
pub const SCR: u8 = {};
/// True only for the named legacy 290 MHz request resolved to 290.4 MHz.
pub const LEGACY_ROUNDING: bool = {};
",
        hz_literal(resolved.requested_cpu_hz),
        hz_literal(resolved.actual_cpu_hz),
        hz_literal(resolved.requested_spi_hz),
        hz_literal(resolved.actual_spi_hz),
        voltage_mv(resolved.voltage),
        voltage,
        resolved.pll.refdiv,
        resolved.pll.fbdiv,
        resolved.pll.postdiv1,
        resolved.pll.postdiv2,
        resolved.cpsdvsr,
        resolved.scr,
        resolved.legacy_rounding
    );
    let metadata = ClockMetadata {
        schema_version: 1,
        selection,
        clock: resolved,
        optimization: optimization.into(),
        features,
    };
    Ok((source.into_bytes(), bounded_json(&metadata, 4096)?))
}
