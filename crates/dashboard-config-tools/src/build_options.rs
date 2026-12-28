//! Fixed local CLI adapters. The protocol owns all build option policy.
//!
//! # Examples
//!
//! ```
//! use dashboard_config_tools::build_options::{build_options, normalized_json};
//! let options = build_options(&[])?;
//! let json = normalized_json(&options)?;
//! assert!(json.starts_with(b"{"), "normalized JSON object");
//! # Ok::<(), String>(())
//! ```
use alloc::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;

use dashboard_build_profiles::{ClockSelection, Profile, ProfileId, ResolvedClock, catalogue, resolve};
use dashboard_helper_protocol::{BuildOptions, Mode, NormalizedBuildOptions, Optimization, decode, encode, normalize};
use serde::{Deserialize, Serialize};

use crate::clocks::{custom_clock, voltage_mv};

/// Maximum serialized profile catalogue bytes accepted by the CLI.
pub const PROFILES_LIMIT: usize = 0x0001_0000;
/// Maximum serialized capture-options bytes accepted by the CLI.
pub const CAPTURE_LIMIT: usize = 8192;

/// Catalogue identity paired with freshly resolved divider metadata.
#[derive(Serialize)]
struct ProfileRow {
    /// Canonical shared profile; labels and owner observations retain their provenance.
    profile: &'static Profile,
    /// Resolved requested/actual rates and register divisors for that profile.
    clock: ResolvedClock,
}
/// Versioned CLI profile-list envelope.
#[derive(Serialize)]
struct Profiles {
    /// Wire format version, currently 1.
    schema_version: u16,
    /// All catalogue rows in shared UI order.
    profiles: Vec<ProfileRow>,
}

/// Return bounded JSON for every profile and its freshly resolved clock recipe.
/// Any resolver/serialization/length failure rejects the entire output.
///
/// # Errors
///
/// Report clock resolution failure, serialization failure or a catalogue over 65536 bytes.
///
/// # Examples
///
/// ```
/// use dashboard_config_tools::build_options::profiles_json;
/// let bytes = profiles_json()?;
/// assert!(
///     bytes.starts_with(b"{\"schema_version\":1,"),
///     "catalogue version"
/// );
/// # Ok::<(), String>(())
/// ```
#[inline]
pub fn profiles_json() -> Result<Vec<u8>, String> {
    let profiles = catalogue()
        .iter()
        .map(|profile| {
            Ok(ProfileRow {
                profile,
                clock: resolve(ClockSelection::named(profile.id)).map_err(|error| format!("{error:?}"))?,
            })
        })
        .collect::<Result<_, String>>()?;
    bounded_json(
        &Profiles {
            schema_version: 1,
            profiles,
        },
        PROFILES_LIMIT,
    )
}

/// Serialize `value`; return UTF-8 JSON bytes only when their length is at most `limit`.
///
/// The limit is checked after serialization and is not an allocation-time bound;
/// callers must supply already bounded typed data. Serializer errors propagate.
///
/// # Errors
///
/// Reject serialization failure or a result longer than `limit` bytes.
///
/// # Examples
///
/// ```
/// use dashboard_config_tools::build_options::bounded_json;
/// assert_eq!(bounded_json(&true, 4)?, b"true", "exact fit");
/// assert!(bounded_json(&true, 3).is_err(), "over budget");
/// # Ok::<(), String>(())
/// ```
#[inline]
pub fn bounded_json<T>(
    value: &T,
    limit: usize,
) -> Result<Vec<u8>, String>
where
    T: Serialize,
{
    let bytes = serde_json::to_vec(value).map_err(|error| error.to_string())?;
    if bytes.len() > limit {
        return Err("JSON output exceeds bound".into());
    }
    Ok(bytes)
}

/// Parse `args` as key/value pairs restricted to `allowed`; return a sorted owned map.
///
/// Reject odd counts, non-Unicode text, unknown/duplicate keys and values over
/// 4096 UTF-8 bytes. Empty values remain available for option-specific validation.
///
/// # Errors
///
/// Reject missing values, invalid text, duplicate or unrecognized keys and oversized values.
fn pairs(
    args: &[OsString],
    allowed: &[&str],
) -> Result<BTreeMap<String, String>, String> {
    if !args.len().is_multiple_of(2) {
        return Err("every option requires one value".into());
    }
    let mut values = BTreeMap::new();
    for pair in args.as_chunks::<2>().0 {
        let key = pair[0].to_str().ok_or("non-Unicode option")?;
        let value = pair[1].to_str().ok_or("non-Unicode value")?;
        if !allowed.contains(&key) || values.insert(key.into(), value.into()).is_some() {
            return Err("unknown or duplicate option".into());
        }
        if value.len() > 4096 {
            return Err("option exceeds bound".into());
        }
    }
    Ok(values)
}
/// Read `key` from `values`; return `default` when absent or exact lowercase booleans.
/// Other spellings, including empty strings and numeric booleans, return an error.
///
/// # Errors
///
/// Reject any supplied value except lowercase `true` or `false`.
fn boolean(
    values: &BTreeMap<String, String>,
    key: &str,
    default: bool,
) -> Result<bool, String> {
    match values.get(key).map(String::as_str) {
        None => Ok(default),
        Some("true") => Ok(true),
        Some("false") => Ok(false),
        _ => Err(format!("{key} requires true or false")),
    }
}
/// Return `--optimization` from `values`, defaulting to 3; reject anything but 3/2/s/z.
///
/// # Errors
///
/// Reject values outside the four supported Cargo spellings.
fn optimization(values: &BTreeMap<String, String>) -> Result<Optimization, String> {
    match values.get("--optimization").map_or("3", String::as_str) {
        "3" => Ok(Optimization::Speed3),
        "2" => Ok(Optimization::Speed2),
        "s" => Ok(Optimization::SizeS),
        "z" => Ok(Optimization::SizeZ),
        _ => Err("optimization requires 3, 2, s or z".into()),
    }
}
/// Return the all-or-none custom clock triple in `values`; defer ranges to normalization.
///
/// # Errors
///
/// Reject incomplete, nondecimal and unsupported voltage selections.
fn custom(values: &BTreeMap<String, String>) -> Result<Option<ClockSelection>, String> {
    let raw = ["--cpu-hz", "--spi-hz", "--vsel-mv"].map(|key| values.get(key).map(OsString::from));
    custom_clock(&raw)
}

/// Parse fixed CLI `args`; return a normalized recipe or a rejection diagnostic.
///
/// Defaults come from the shared protocol. Only catalogue aliases, typed modes,
/// optimization and explicit booleans are admitted; named/custom conflicts and
/// missing Expert acknowledgement fail. Arbitrary environment/features are excluded.
///
/// # Errors
///
/// Reject malformed options, incompatible requests and missing Expert acknowledgement.
///
/// # Examples
///
/// ```
/// use dashboard_config_tools::build_options::build_options;
/// let options = build_options(&[])?;
/// assert_eq!(options.clock.actual_cpu_hz, 150_000_000, "stock default");
/// assert!(build_options(&["--mode".into()]).is_err(), "missing mode");
/// # Ok::<(), String>(())
/// ```
#[inline]
pub fn build_options(args: &[OsString]) -> Result<NormalizedBuildOptions, String> {
    let values = pairs(
        args,
        &[
            "--mode",
            "--profile",
            "--cpu-hz",
            "--spi-hz",
            "--vsel-mv",
            "--optimization",
            "--simple-outline",
            "--serial-display",
            "--full-frame",
            "--frame-trace",
            "--te-trace",
            "--expert",
        ],
    )?;
    let mut requested = BuildOptions::default();
    if let Some(mode) = values.get("--mode") {
        requested.mode = match mode.as_str() {
            "demo" => Mode::Demo,
            "vehicle" => Mode::Vehicle,
            _ => return Err("mode requires demo or vehicle".into()),
        };
    }
    let clock = custom(&values)?;
    if let Some(profile) = values.get("--profile") {
        if clock.is_some() {
            return Err("named profile cannot be combined with custom clock".into());
        }
        let known = catalogue()
            .iter()
            .find(|entry| entry.aliases.contains(&profile.as_str()))
            .ok_or("unknown catalogue profile")?;
        requested.clock = ClockSelection::named(known.id);
    } else {
        requested.clock = clock.unwrap_or(requested.clock);
    }
    requested.optimization = optimization(&values)?;
    requested.simple_outline = boolean(&values, "--simple-outline", bool::from(requested.simple_outline))?.into();
    requested.serial_display = boolean(&values, "--serial-display", bool::from(requested.serial_display))?.into();
    requested.full_frame = boolean(&values, "--full-frame", bool::from(requested.full_frame))?.into();
    requested.frame_trace = boolean(&values, "--frame-trace", requested.frame_trace)?;
    requested.te_trace = boolean(&values, "--te-trace", requested.te_trace)?;
    requested.expert = boolean(&values, "--expert", false)?;
    normalize(&requested).map_err(|error| format!("invalid build options: {error:?}"))
}

/// Decimal environment values derived from an admitted custom clock recipe.
///
/// # Examples
///
/// ```
/// use dashboard_config_tools::build_options::capture_options;
/// let args = [
///     "--features",
///     "demo",
///     "--cpu-hz",
///     "50000000",
///     "--spi-hz",
///     "25000000",
///     "--vsel-mv",
///     "1100",
///     "--expert",
///     "true",
/// ]
/// .map(Into::into);
/// let record = capture_options(&args)?;
/// assert!(
///     record
///         .custom_clock
///         .is_some_and(|clock| clock.vsel_mv == "1100"),
///     "millivolts"
/// );
/// # Ok::<(), String>(())
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CustomEnvironment {
    /// Core frequency in ASCII decimal Hz.
    pub cpu_hz: String,
    /// SPI maximum request in ASCII decimal Hz, not the quantized actual rate.
    pub spi_hz: String,
    /// Regulator setpoint in ASCII decimal mV.
    pub vsel_mv: String,
}
/// State of one historical acquisition switch in a serialized capture.
///
/// # Examples
///
/// ```
/// use dashboard_config_tools::build_options::LegacySwitch;
/// assert_eq!(
///     LegacySwitch::from(true),
///     LegacySwitch::Enabled,
///     "explicit switch"
/// );
/// assert!(!bool::from(LegacySwitch::Disabled), "wire false");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "bool", into = "bool")]
pub enum LegacySwitch {
    /// Preserve the normal acquisition route.
    Disabled,
    /// Apply this explicit legacy substitution.
    Enabled,
}

impl From<bool> for LegacySwitch {
    /// Return the historical switch selected by the recorded boolean `value`.
    #[inline]
    fn from(value: bool) -> Self { if value { Self::Enabled } else { Self::Disabled } }
}

impl From<LegacySwitch> for bool {
    /// Return the original wire boolean for `value`.
    #[inline]
    fn from(value: LegacySwitch) -> Self { matches!(value, LegacySwitch::Enabled) }
}

/// Mutually exclusive capture backend adaptations.
#[derive(Clone, Copy)]
enum Backend {
    /// Keep the normalized acquisition backend.
    Normal,
    /// Restore the historical unavailable backend.
    Unavailable,
    /// Restore the historical wired acquisition backend.
    Longan,
}

/// Versioned capture/build replay options; raw legacy capture flags stay explicit.
///
/// Deserialization checks shape only; obtain admitted values via [`capture_options`].
///
/// # Examples
///
/// ```
/// use dashboard_config_tools::build_options::capture_options;
/// let args = ["--features", "longan-rx12"].map(Into::into);
/// let recorded = capture_options(&args)?;
/// assert_eq!(recorded.schema_version, 2, "capture version");
/// assert!(
///     recorded.features.iter().any(|name| name == "longan-rx12"),
///     "wired backend"
/// );
/// # Ok::<(), String>(())
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaptureOptions {
    /// Capture-options schema, currently 2.
    pub schema_version: u16,
    /// Shared normalized recipe, before explicit legacy/benchmark feature adaptation.
    pub normalized: NormalizedBuildOptions,
    /// Sorted actual Cargo feature list, including any recorded capture adaptations.
    pub features: Vec<String>,
    /// Always true for generated options: defaults are expanded into explicit features.
    pub no_default_features: bool,
    /// Cargo optimization spelling: 3, 2, s or z.
    pub optimization: String,
    /// Custom clock environment triple; absent for named selections.
    pub custom_clock: Option<CustomEnvironment>,
    /// Capture adds `target-bench`; it is not a normal Studio build feature.
    pub benchmark: bool,
    /// Raw capture omitted a clock feature/custom triple; explicit stock feature is omitted.
    pub legacy_stock: bool,
    /// Raw capture selected no acquisition backend; do not silently enable BLE.
    pub legacy_unavailable_backend: LegacySwitch,
    /// Raw capture explicitly selected historical `longan-rx12` instead of BLE.
    pub legacy_longan_backend: LegacySwitch,
    /// Regulator setpoint in mV, derived from the normalized clock.
    pub voltage_mv: u32,
}
/// Return replay options from `normalized` plus explicitly identified capture exceptions.
///
/// `benchmark` adds target measurements and `legacy_stock` omits the stock
/// feature. `backend` selects at most one historical acquisition substitution.
fn capture(
    normalized: NormalizedBuildOptions,
    benchmark: bool,
    legacy_stock: bool,
    backend: Backend,
) -> CaptureOptions {
    let legacy_unavailable_backend = matches!(backend, Backend::Unavailable);
    let legacy_longan_backend = matches!(backend, Backend::Longan);
    let mut features: Vec<String> = normalized.feature_names().into_iter().map(str::to_owned).collect();
    if legacy_stock {
        features.retain(|feature| feature != "cpu150-spi62-1v10");
    }
    if legacy_unavailable_backend {
        features.retain(|feature| feature != "ble-obd");
    }
    if legacy_longan_backend {
        features.retain(|feature| feature != "ble-obd");
        features.push("longan-rx12".into());
    }
    if benchmark {
        features.push("target-bench".into());
    }
    features.sort();
    let selection = normalized.requested.clock;
    let custom_clock = selection.profile_id().is_none().then(|| {
        let request = selection.requested();
        CustomEnvironment {
            cpu_hz: request.cpu_hz.to_string(),
            spi_hz: request.spi_max_hz.to_string(),
            vsel_mv: voltage_mv(request.voltage).to_string(),
        }
    });
    let optimization = normalized.requested.optimization.cargo_value().to_owned();
    let voltage_mv = voltage_mv(normalized.clock.voltage);
    CaptureOptions {
        schema_version: 2,
        normalized,
        features,
        no_default_features: true,
        optimization,
        custom_clock,
        benchmark,
        legacy_stock,
        legacy_unavailable_backend: legacy_unavailable_backend.into(),
        legacy_longan_backend: legacy_longan_backend.into(),
        voltage_mv,
    }
}
/// Return checked capture options from fixed CLI `args`, or a diagnostic error.
///
/// Either accept one normalized JSON argument through protocol validation, or
/// reconstruct a recipe from a closed raw feature set. Reject mixed input forms,
/// duplicate/unknown features, backend conflicts and unacknowledged Expert clocks.
/// Preserve historical absent/Longan backends instead of inventing a BLE selection.
///
/// # Errors
///
/// Reject mixed modes, malformed options, backend conflicts and failed normalization.
///
/// # Examples
///
/// ```
/// use dashboard_config_tools::build_options::capture_options;
/// let args = ["--features", "longan-rx12"].map(Into::into);
/// let recorded = capture_options(&args)?;
/// assert!(
///     bool::from(recorded.legacy_longan_backend),
///     "historical transport"
/// );
/// assert!(capture_options(&[]).is_err(), "capture needs a selection");
/// # Ok::<(), String>(())
/// ```
#[inline]
pub fn capture_options(args: &[OsString]) -> Result<CaptureOptions, String> {
    let values = pairs(
        args,
        &[
            "--normalized-json",
            "--features",
            "--no-default-features",
            "--optimization",
            "--expert",
            "--cpu-hz",
            "--spi-hz",
            "--vsel-mv",
        ],
    )?;
    if let Some(json) = values.get("--normalized-json") {
        if values.len() != 1 {
            return Err("normalized options cannot be combined with raw capture options".into());
        }
        let normalized = decode::<NormalizedBuildOptions>(json.as_bytes())
            .map_err(|error| format!("invalid normalized options: {error:?}"))?;
        return Ok(capture(normalized, false, false, Backend::Normal));
    }
    let raw = values
        .get("--features")
        .ok_or("capture requires features or normalized-json")?;
    let mut features = BTreeSet::new();
    if !raw.is_empty() {
        for feature in raw.split(',') {
            if feature.is_empty() || !features.insert(feature) {
                return Err("empty or duplicate capture feature".into());
            }
        }
    }
    let benchmark = features.remove("target-bench");
    let mut selected = None;
    for profile in catalogue() {
        if features.remove(profile.feature) && selected.replace(profile.id).is_some() {
            return Err("Only one clock profile feature can be enabled".into());
        }
    }
    let custom = custom(&values)?;
    if selected.is_some() && custom.is_some() {
        return Err("named profile cannot be combined with custom clock".into());
    }
    let legacy_stock = selected.is_none() && custom.is_none();
    let demo = features.remove("demo");
    let vehicle = features.remove("ble-obd");
    let legacy_longan = features.remove("longan-rx12");
    if [demo, vehicle, legacy_longan]
        .into_iter()
        .filter(|enabled| *enabled)
        .count()
        > 1
    {
        return Err("Select exactly one acquisition backend: demo, ble-obd or longan-rx12".into());
    }
    let no_default = boolean(&values, "--no-default-features", false)?;
    let requested = BuildOptions {
        mode: if demo { Mode::Demo } else { Mode::Vehicle },
        clock: custom.unwrap_or_else(|| ClockSelection::named(selected.unwrap_or(ProfileId::Stock))),
        optimization: optimization(&values)?,
        simple_outline: (features.remove("simple-outline") || !no_default).into(),
        serial_display: features.remove("serial-display").into(),
        full_frame: features.remove("full-frame").into(),
        frame_trace: features.remove("frame-trace"),
        te_trace: features.remove("te-trace"),
        expert: boolean(&values, "--expert", false)?,
    };
    if !features.is_empty() {
        return Err("unknown capture feature".into());
    }
    Ok(capture(
        normalize(&requested).map_err(|error| format!("invalid build options: {error:?}"))?,
        benchmark,
        legacy_stock,
        if legacy_longan {
            Backend::Longan
        } else if demo || vehicle {
            Backend::Normal
        } else {
            Backend::Unavailable
        },
    ))
}
/// Validate and encode `options`; return bounded protocol JSON or its rejection diagnostic.
///
/// # Errors
///
/// Reject an invalid normalized recipe or oversized encoded output.
///
/// # Examples
///
/// ```
/// use dashboard_config_tools::build_options::{build_options, normalized_json};
/// let mut options = build_options(&[])?;
/// assert!(
///     normalized_json(&options)?.starts_with(b"{"),
///     "JSON envelope"
/// );
/// options.clock.actual_cpu_hz = 1;
/// assert!(normalized_json(&options).is_err(), "stale derived clock");
/// # Ok::<(), String>(())
/// ```
#[inline]
pub fn normalized_json(options: &NormalizedBuildOptions) -> Result<Vec<u8>, String> {
    encode(options).map_err(|error| format!("{error:?}"))
}
