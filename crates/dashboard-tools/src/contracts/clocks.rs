//! Clock catalogue, Cargo alias and real compiler acceptance checks.
//! Alias commands are inspected as tokens. Firmware is checked but never run.
use alloc::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;

use serde::Deserialize;
use serde::de::DeserializeOwned;

use super::{ARM, CHANNEL_LIMIT, SHORT_LIMIT, execute, success, text};
use crate::{event, evidence};

/// Clock selectors are removed from every named build's child environment.
pub(super) const KEYS: [&str; 3] = ["DASHBOARD_CPU_HZ", "DASHBOARD_SPI_HZ", "DASHBOARD_VSEL_MV"];
/// Reviewed custom control in CPU hertz, SPI hertz and VSEL millivolts.
pub(super) const CUSTOM: [&str; 3] = ["50000000", "25000000", "1100"];
/// Full timeout in seconds for each Cargo check, including Rust dependencies.
pub(super) const SECONDS: u64 = 600;
/// Named profile conflict diagnostic emitted by the build script.
const CLOCK_ERROR: &str = "Only one clock profile feature can be enabled";
/// Acquisition backends must be selected independently of the clock.
const BACKEND_ERROR: &str = "Select exactly one acquisition backend: demo, ble-obd or longan-rx12";
/// Explicitly supplying custom clocks cannot override a named selection.
const CUSTOM_ERROR: &str = "named profile cannot be combined with custom clock";
/// The one additional clock shared with BLE utilities.
const FAST: &str = "cpu280-spi70-1v30";
/// Explicit stock clock selected by dashboard BLE aliases.
const STOCK: &str = "cpu150-spi62-1v10";

/// Machine-readable host catalogue.
#[derive(Deserialize)]
struct Catalogue {
    /// Exactly eight distinct profiles.
    profiles: [Row; 8],
}
/// Catalogue entry. The compiler independently owns the resolved clock values.
#[derive(Deserialize)]
struct Row {
    /// Public feature and alias metadata for one profile.
    profile: Profile,
}
/// Accepted catalogue feature and CLI alias spellings.
#[derive(Deserialize)]
pub(super) struct Profile {
    /// Individual feature name, never a comma-separated selection.
    pub feature: String,
    /// Profile shorthand and all applicable Cargo aliases.
    pub aliases: Vec<String>,
}
/// Target-specific Cargo build settings.
#[derive(Deserialize)]
struct Target {
    /// Compiler flags in argument order.
    rustflags: Vec<String>,
}
/// Default firmware target selection.
#[derive(Deserialize)]
struct Build {
    /// ARM hard-float target triple.
    target: String,
}
/// Checked subset of the firmware Cargo configuration.
#[derive(Deserialize)]
struct Config {
    /// Exact Cargo command strings.
    alias: BTreeMap<String, String>,
    /// Default target for all firmware checks.
    build: Build,
    /// Per-target code generation flags.
    target: BTreeMap<String, Target>,
}
/// Required feature selection for one standalone binary.
#[derive(Deserialize)]
struct Binary {
    /// Cargo binary target.
    name: String,
    /// Absent for the standard probe, one exact feature for either NGM target.
    #[serde(rename = "required-features")]
    required: Option<Vec<String>>,
}
/// Relevant Cargo manifest entries.
#[derive(Deserialize)]
struct Manifest {
    /// Cargo features, including defaults and dependency forwarding.
    features: BTreeMap<String, Vec<String>>,
    /// Explicit binaries, checked for the standalone utility only.
    #[serde(default)]
    bin: Vec<Binary>,
}

/// Parse a bounded host catalogue from JSON `bytes` and return eight ordered rows.
///
/// Repeated feature names or a short catalogue make the export invalid. See
/// [`contracts::tests::profile_inventory`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/contracts/tests.rs).
///
/// # Errors
/// Reject malformed types, duplicate keys and duplicate or multi-feature selections.
pub(super) fn profiles(bytes: &[u8]) -> Result<[Profile; 8], String> {
    if bytes.len() > SHORT_LIMIT {
        return Err("catalogue export exceeds bound".into());
    }
    let data = evidence::parse(bytes, "profile catalogue")?;
    let rows: Catalogue = serde_json::from_value(data).map_err(|_shape| "invalid clock catalogue inventory")?;
    let result = rows.profiles.map(|row| row.profile);
    let mut names = BTreeSet::new();
    if result.iter().any(|entry| {
        entry.feature.is_empty()
            || !entry
                .feature
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
            || !names.insert(&entry.feature)
    }) {
        return Err("invalid or duplicate clock profile feature".into());
    }
    Ok(result)
}

/// Parse bounded TOML at `path` as `Record`.
///
/// The exported profiles are compared with the checked-in board manifests. See
/// [`contracts::clocks::tests::clock_consumers`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/contracts/clocks.rs).
///
/// # Errors
/// Return a read or structure error without exposing source content.
fn manifest<Record>(path: &Path) -> Result<Record, String>
where
    Record: DeserializeOwned,
{
    toml::from_str(&text(path)?).map_err(|_schema| "invalid firmware manifest or Cargo configuration".into())
}

/// Validate all probe and NGM binaries, forwarding and build-only aliases in `probe` and
/// `aliases`. Remove each matched alias so extra unreviewed entries can be detected.
///
/// Return success when the utility matrix agrees.
///
/// Changing a probe alias to a run command must fail before execution. See
/// [`contracts::clocks::tests::clock_consumers`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/contracts/clocks.rs).
///
/// # Errors
/// Reject changed defaults, binaries or feature mappings and any unexpected command token.
fn utilities(
    probe: &Manifest,
    aliases: &mut BTreeMap<String, String>,
) -> Result<(), String> {
    if !probe.features.get("default").is_some_and(Vec::is_empty)
        || probe
            .features
            .get("ngm-collector")
            .is_none_or(|items| items != &["ngm-identity"])
        || probe
            .features
            .get(FAST)
            .is_none_or(|items| items != &["dashboard-pico2/cpu280-spi70-1v30"])
        || probe.bin.len() != 3
    {
        return Err("invalid probe defaults or forwarded features".into());
    }
    for tool in ["ble-probe", "ngm-identity", "ngm-collector"] {
        let binary = probe
            .bin
            .iter()
            .find(|binary| binary.name == tool)
            .ok_or("missing standalone binary")?;
        let standard = tool == "ble-probe";
        if (standard && binary.required.is_some())
            || (!standard && binary.required.as_ref().is_none_or(|items| items != &[tool]))
        {
            return Err(format!("invalid required features for {tool}"));
        }
        for suffix in ["", "-280-70-1v30"] {
            let alias = format!("{tool}{suffix}");
            let source = aliases.remove(&alias).ok_or_else(|| format!("missing {alias}"))?;
            let mut features = Vec::new();
            if !standard {
                features.push(tool);
            }
            if !suffix.is_empty() {
                features.push(FAST);
            }
            let mut expected = vec!["build", "-p", "dashboard-ble-probe", "--bin", tool, "--release"];
            let flags = features.join(",");
            if !flags.is_empty() {
                expected.extend(["--features", flags.as_str()]);
            }
            if !source.split_whitespace().eq(expected) {
                return Err(format!("wrong build-only command for {alias}"));
            }
        }
    }
    Ok(())
}

/// Remove one verified dashboard `alias` from `aliases`, checking exact action,
/// package, profile and the unordered selected `features`.
///
/// The checked-in dashboard aliases select the exact features of each named row. See
/// [`contracts::clocks::tests::clock_consumers`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/contracts/clocks.rs).
///
/// # Errors
/// Return a missing or changed alias, extra argument or duplicate feature.
fn dashboard(
    aliases: &mut BTreeMap<String, String>,
    alias: &str,
    features: &[&str],
) -> Result<(), String> {
    let source = aliases
        .remove(alias)
        .ok_or_else(|| format!("missing dashboard alias {alias}"))?;
    let mut tokens = source.split_whitespace();
    let action = if alias.ends_with("-run") { "run" } else { "build" };
    if !tokens
        .by_ref()
        .take(4)
        .eq([action, "-p", "dashboard-pico2", "--release"])
    {
        return Err(format!("dashboard command changed for {alias}"));
    }
    if !features.is_empty() {
        if tokens.next() != Some("--features") {
            return Err(format!("missing features for {alias}"));
        }
        let flags = tokens.next().ok_or("empty dashboard alias features")?;
        if flags.split(',').count() != features.len()
            || flags.split(',').collect::<BTreeSet<_>>() != features.iter().copied().collect()
        {
            return Err(format!("changed features for {alias}"));
        }
    }
    if tokens.next().is_some() {
        return Err(format!("extra arguments for {alias}"));
    }
    Ok(())
}

/// Compare `rows` with the selected `firmware` manifests, defaults, alias inventory and M33 flags.
///
/// Return success for an exact match.
///
/// A changed utility action invalidates the combined catalogue and alias check. See
/// [`contracts::clocks::tests::clock_consumers`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/contracts/clocks.rs).
///
/// # Errors
/// Reject target drift, missing or surplus commands and unsupported feature defaults.
fn aliases(
    firmware: &Path,
    rows: &[Profile],
) -> Result<(), String> {
    let config: Config = manifest(&firmware.join(".cargo/config.toml"))?;
    if config.build.target != ARM
        || !config.target.get(ARM).is_some_and(|target| {
            target
                .rustflags
                .windows(2)
                .any(|pair| pair == ["-C", "target-cpu=cortex-m33"])
        })
    {
        return Err("missing ARM hard-float target or Cortex-M33 flag".into());
    }
    let mut commands = config.alias;
    utilities(&manifest(&firmware.join("ble-probe/Cargo.toml"))?, &mut commands)?;
    for (profile, clock) in [("", STOCK), ("-280-70-1v30", FAST)] {
        for action in ["", "-run"] {
            dashboard(
                &mut commands,
                &format!("pico2-ble{profile}{action}"),
                &["simple-outline", "ble-obd", clock],
            )?;
        }
    }
    let package: Manifest = manifest(&firmware.join("pico2/Cargo.toml"))?;
    let defaults = package.features.get("default").ok_or("missing dashboard defaults")?;
    if commands.len() != 20 {
        return Err("unexpected dashboard alias count".into());
    }
    for row in rows {
        if !package.features.contains_key(&row.feature) || defaults.contains(&row.feature) {
            return Err(format!("missing or default clock feature {}", row.feature));
        }
        for alias in row.aliases.iter().filter(|alias| alias.starts_with("pico2")) {
            let features: &[&str] = match alias.as_str() {
                "pico2" | "pico2-run" => &[],
                "pico2-fast" | "pico2-fast-run" => &["simple-outline"],
                _ => &["simple-outline", &row.feature],
            };
            dashboard(&mut commands, alias, features)?;
        }
    }
    if !commands.is_empty() {
        return Err("unexpected Cargo alias".into());
    }
    Ok(())
}

/// Check clock adapter, entry point and display source under `firmware`.
///
/// Return success for the reviewed source bindings.
///
/// An extra PLL override is rejected even with the reviewed setup still present. See
/// [`contracts::clocks::tests::clock_consumers`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/contracts/clocks.rs).
///
/// # Errors
/// Reject missing clock setup, unintended PLL or voltage overrides, and clock-specific display paths.
fn adapter(firmware: &Path) -> Result<(), String> {
    let src = firmware.join("pico2/src");
    let clock = text(&src.join("clock_profile.rs"))?;
    for token in [
        "ClockConfig::crystal(12_000_000)",
        "PLL.is_valid(12_000_000)",
        "xosc.sys_pll = Some(PLL)",
        "clocks.core_voltage = CORE_VOLTAGE",
    ] {
        if !clock.contains(token) {
            return Err(format!("clock adapter missing {token}"));
        }
    }
    for token in [
        "system_freq(",
        "manual_pll(",
        "with_custom_pll(",
        "disable_voltage",
        "usb_pll =",
        "peri_clk_src =",
    ] {
        if clock.contains(token) {
            return Err(format!("unexpected clock override {token}"));
        }
    }
    if text(&src.join("main.rs"))?.contains("requested_cpu_mhz")
        || text(&src.join("drivers/display.rs"))?.contains("cfg(feature = \"cpu")
    {
        return Err("clock selection escaped into application or display logic".into());
    }
    Ok(())
}

/// Build a compile-only command in `firmware` for `features`. Clear custom selectors
/// before applying the optional CPU, SPI and voltage `custom` tuple.
/// Return the unexecuted command.
///
/// The named build clears all inherited custom values and the custom build sets all three. See
/// [`contracts::tests::profile_compiler_inputs`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/contracts/tests.rs).
pub(super) fn command(
    firmware: &Path,
    features: &str,
    custom: Option<[&str; 3]>,
) -> Command {
    let mut cargo = Command::new("cargo");
    let prepared =
        cargo
            .current_dir(firmware)
            .args(["check", "--locked", "-p", "dashboard-pico2", "--features", features]);
    for key in KEYS {
        let _updated = prepared.env_remove(key);
    }
    if let Some(values) = custom {
        let _configured = prepared.envs(KEYS.into_iter().zip(values));
    }
    cargo
}

/// Match `success` and UTF-8 `stderr` to an optional `expected` compiler rejection.
///
/// A successful compile cannot pass a negative control even with matching stderr. See
/// [`contracts::tests::profile_compiler_inputs`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/contracts/tests.rs).
///
/// # Errors
/// Return failure for an unrelated error, an accepted conflict or a rejected positive.
pub(super) fn accepted(
    success: bool,
    stderr: &[u8],
    expected: Option<&str>,
) -> Result<(), String> {
    if let Some(reason) = expected
        && (success
            || !str::from_utf8(stderr)
                .map_err(|_encoding| "invalid compiler diagnostic encoding")?
                .contains(reason))
    {
        return Err(format!("expected rejection containing {reason}"));
    }
    if expected.is_none() && !success {
        return Err("positive clock profile did not compile".into());
    }
    Ok(())
}

/// Run a `features` check in `firmware` with optional `custom` clock selectors.
/// `expected` is the diagnostic required for a negative control.
///
/// Return success for the expected outcome.
///
/// An unavailable firmware directory stops the initial positive control. See
/// [`contracts::clocks::tests::clock_consumers`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/contracts/clocks.rs).
///
/// # Errors
/// Propagate supervisor, diagnostic and logging failures with selection context.
fn compile(
    firmware: &Path,
    features: &str,
    custom: Option<[&str; 3]>,
    expected: Option<&str>,
) -> Result<(), String> {
    let result = execute(
        &mut command(firmware, features, custom),
        "profiles",
        SECONDS,
        CHANNEL_LIMIT,
        CHANNEL_LIMIT,
    )?;
    accepted(result.status.success(), &result.stderr, expected).map_err(|error| {
        format!(
            "features={features} custom={} exit={} {error}",
            custom.is_some(),
            result.status
        )
    })?;
    event(
        "contracts",
        "profiles",
        format_args!(
            "features={features} custom={} expected_rejection={} exit={}",
            custom.is_some(),
            expected.is_some(),
            result.status
        ),
    )
}

/// Require all positive controls, 28 named conflicts, four backend conflicts and eight
/// named/custom conflicts for the `rows` selected in `firmware`.
///
/// Return success for all 50 outcomes.
///
/// The complete series stops if the control build cannot start. See
/// [`contracts::clocks::tests::clock_consumers`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/contracts/clocks.rs).
///
/// # Errors
/// Stop at the first incorrect compiler outcome.
fn matrix(
    firmware: &Path,
    rows: &[Profile],
) -> Result<(), String> {
    let control = "ble-obd,frame-trace,te-trace";
    compile(firmware, control, None, None)?;
    for row in rows {
        compile(firmware, &format!("{},{control}", row.feature), None, None)?;
    }
    compile(firmware, "demo", Some(CUSTOM), None)?;
    let mut pending = rows;
    while let Some((first, rest)) = pending.split_first() {
        for next in rest {
            compile(
                firmware,
                &format!("{},{}", first.feature, next.feature),
                None,
                Some(CLOCK_ERROR),
            )?;
        }
        pending = rest;
    }
    for features in [
        "demo,ble-obd",
        "demo,longan-rx12",
        "ble-obd,longan-rx12",
        "demo,ble-obd,longan-rx12",
    ] {
        compile(firmware, features, None, Some(BACKEND_ERROR))?;
    }
    for row in rows {
        compile(firmware, &row.feature, Some(CUSTOM), Some(CUSTOM_ERROR))?;
    }
    event(
        "contracts",
        "profiles",
        format_args!("verified 10 positive builds, 28 clock pairs, 4 backend conflicts and 8 named/custom conflicts"),
    )
}

/// Verify the catalogue exported at `root` and all consumers, including the compiler
/// matrix when `full` is requested. Host tools run in the repository root.
///
/// Failure to launch the profile exporter prevents acceptance of the firmware catalogue. See
/// [`contracts::tests::unavailable_contract_inputs`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/contracts/tests.rs).
///
/// # Errors
/// Return the first export, input, alias, configuration or compile failure.
pub(super) fn check(
    root: &Path,
    full: bool,
) -> Result<(), String> {
    event(
        "contracts",
        "clock-aliases",
        format_args!("checking host catalogue and firmware consumers"),
    )?;
    let result = execute(
        Command::new("cargo").current_dir(root).args([
            "run",
            "--quiet",
            "--locked",
            "--offline",
            "-p",
            "dashboard-config-tools",
            "--",
            "profiles",
        ]),
        "clock catalogue",
        300,
        SHORT_LIMIT,
        CHANNEL_LIMIT,
    )?;
    let rows = profiles(&success(result, "clock catalogue")?)?;
    let firmware = root.join("firmware");
    aliases(&firmware, &rows)?;
    adapter(&firmware)?;
    event(
        "contracts",
        "clock-aliases",
        format_args!("verified 8 named profiles, 30 Cargo aliases and Cortex-M33 routing"),
    )?;
    if full {
        matrix(&firmware, &rows)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    //! Catalogue and alias consistency across build consumers.
    use std::fs;
    use std::path::Path;

    use dashboard_config_tools::build_options::profiles_json;
    use tempfile::tempdir;

    use super::{adapter, aliases, matrix, profiles};
    use crate::checks::{Checked as _, check};

    /// Validate the exported clock rows against both actual firmware manifests.
    /// A utility alias changing from build to run and an unintended PLL override
    /// must each invalidate the reviewed source contracts.
    ///
    /// # Errors
    /// Return missing inputs, rejected reference files or an accepted mutation.
    #[test]
    fn clock_consumers() -> Result<(), String> {
        let firmware = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../firmware");
        let rows = profiles(&profiles_json()?)?;
        aliases(&firmware, &rows)?;
        adapter(&firmware)?;
        let dir = tempdir().checked()?;
        let root = dir.path();
        for path in [
            ".cargo/config.toml",
            "pico2/Cargo.toml",
            "ble-probe/Cargo.toml",
            "pico2/src/clock_profile.rs",
            "pico2/src/main.rs",
            "pico2/src/drivers/display.rs",
        ] {
            let copy = root.join(path);
            fs::create_dir_all(copy.parent().checked()?).checked()?;
            let _bytes = fs::copy(firmware.join(path), copy).checked()?;
        }
        let config = root.join(".cargo/config.toml");
        let before = fs::read_to_string(&config).checked()?;
        let run = before.replacen("build -p dashboard-ble-probe", "run -p dashboard-ble-probe", 1);
        check!(before != run);
        fs::write(&config, run).checked()?;
        check!(aliases(root, &rows).err().checked()?.contains("build-only"));
        fs::write(config, before).checked()?;
        aliases(root, &rows)?;
        let clock = root.join("pico2/src/clock_profile.rs");
        let source = fs::read_to_string(&clock).checked()?;
        fs::write(clock, format!("{source}\nmanual_pll();\n")).checked()?;
        check!(adapter(root).err().checked()?.contains("override"));
        check!(matrix(&root.join("missing-firmware"), &rows).is_err());
        dir.close().checked()
    }
}
