//! Host admission shared by Cargo and the exact configuration-tool child test.
//!
//! The test `direct_cargo_build_uses_prepared_default_and_explicit_splash_override`
//! in `dashboard-config-tools/tests/project.rs` builds matching and mismatched
//! images. For example, landscape artwork with a portrait override rejects the
//! build before publishing any startup or dashboard snapshots.
use std::io::{self, Error, ErrorKind, Write as _};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs, panic, thread};

use dashboard_build_profiles::catalogue;
use dashboard_config::startup::StartupProfile;
use dashboard_config::startup_asset::{Asset, MAX_ASSET_BYTES};
use dashboard_config::{Orientation, decode};
use dashboard_config_tools::clocks::{CUSTOM_KEYS, generate, selection};
use dashboard_config_tools::project::validate_startup_geometry;
use dashboard_config_tools::{SnapshotError, prepare, read_bounded, sha256_hex};

/// Host-only stack in bytes for the unoptimized configuration migration decoder.
///
/// The Windows main-thread stack can be too small for explicit inputs. Neither
/// device stack is affected by this worker.
const BUILD_STACK_BYTES: usize = 2 * 1024 * 1024;

/// Return the host admission result after the reserved-stack worker completes.
///
/// # Errors
///
/// Propagate spawn failure and all validation, compiler query and I/O errors.
///
/// # Panics
///
/// Resume an unexpected worker panic with the original payload.
pub(super) fn admit() -> io::Result<()> {
    let worker = thread::Builder::new()
        .name("dashboard-build-admission".into())
        .stack_size(BUILD_STACK_BYTES)
        .spawn(run)?;
    match worker.join() {
        Ok(result) => result,
        Err(payload) => panic::resume_unwind(payload),
    }
}

/// Return success after writing clock, startup, configuration and linker inputs to `OUT_DIR`.
///
/// # Errors
///
/// Reject missing Cargo context, invalid inputs, failed benchmark metadata
/// queries or failed output. Writes are sequential, so earlier files may remain
/// in a failed build directory and must never be treated as an admitted image.
/// An invalid built-in default is a configuration error.
fn run() -> io::Result<()> {
    let out = PathBuf::from(required("OUT_DIR")?);
    let mut cargo = io::stdout();
    let features = write_clock(&out)?;
    writeln!(cargo, "cargo:rerun-if-env-changed=DASHBOARD_CONFIG")?;
    let manifest = PathBuf::from(required("CARGO_MANIFEST_DIR")?);
    let config = prepare(env::var_os("DASHBOARD_CONFIG").as_deref(), &manifest).map_err(Error::other)?;
    let configuration = decode(config.bytes())
        .map_err(dashboard_config_tools::Error::Config)
        .map_err(Error::other)?;
    embed_startup(&out, configuration.config().orientation)?;
    for path in [config.source(), config.canonical_source()].into_iter().flatten() {
        watch(path)?;
    }
    config.write_to(&out).map_err(Error::other)?;
    writeln!(cargo, "cargo:rustc-env=DASHBOARD_CONFIG_SHA256={}", config.sha256_hex())?;
    if env::var_os("CARGO_FEATURE_TARGET_BENCH").is_some() {
        benchmark(&features)?;
    }
    writeln!(cargo, "cargo:rustc-link-search={}", out.display())?;
    fs::write(out.join("memory.x"), include_bytes!("memory.x"))?;
    writeln!(cargo, "cargo:rerun-if-changed=memory.x")?;
    fs::write(out.join("rp235x_riscv.x"), include_bytes!("rp235x_riscv.x"))?;
    writeln!(cargo, "cargo:rerun-if-changed=rp235x_riscv.x")?;
    writeln!(cargo, "cargo:rerun-if-changed=build.rs")?;
    writeln!(cargo, "cargo:rerun-if-changed=build_support.rs")
}

/// Return the required Cargo environment value named by `key`.
///
/// # Errors
///
/// Reject missing, empty, non-Unicode or control-containing values. Every
/// value emitted to Cargo must fit on a single line.
fn required(key: &str) -> io::Result<String> {
    let value = env::var(key).map_err(|error| Error::new(ErrorKind::InvalidInput, format!("{key}: {error}")))?;
    if value.is_empty() || value.chars().any(char::is_control) {
        return Err(Error::new(ErrorKind::InvalidInput, format!("invalid {key}")));
    }
    Ok(value)
}

/// Write resolved source and metadata under `out` and return sorted feature names.
///
/// # Errors
///
/// Reject conflicting or invalid clock inputs, missing optimization metadata and
/// failed file or Cargo directive writes. The first file may already exist.
fn write_clock(out: &Path) -> io::Result<Vec<String>> {
    let mut cargo = io::stdout();
    for key in CUSTOM_KEYS {
        writeln!(cargo, "cargo:rerun-if-env-changed={key}")?;
    }
    for profile in catalogue() {
        writeln!(
            cargo,
            "cargo:rerun-if-env-changed=CARGO_FEATURE_{}",
            profile.feature.to_ascii_uppercase().replace('-', "_")
        )?;
    }
    let mut features: Vec<_> = env::vars_os()
        .filter_map(|(key, _)| {
            key.to_str()?
                .strip_prefix("CARGO_FEATURE_")
                .map(|name| name.to_ascii_lowercase().replace('_', "-"))
        })
        .collect();
    features.sort();
    let selected = selection(&features, &CUSTOM_KEYS.map(env::var_os)).map_err(|error| {
        Error::new(
            ErrorKind::InvalidInput,
            format!("Cannot select dashboard clock: {error}"),
        )
    })?;
    let (source, metadata) = generate(selected, &required("OPT_LEVEL")?, features.clone()).map_err(|error| {
        Error::new(
            ErrorKind::InvalidInput,
            format!("Cannot generate dashboard clock: {error}"),
        )
    })?;
    fs::write(out.join("clock_profile.rs"), &source)?;
    fs::write(out.join("clock_profile.json"), &metadata)?;
    writeln!(
        cargo,
        "cargo:rustc-env=DASHBOARD_CLOCK_SOURCE_SHA256={}",
        sha256_hex(&source)
    )?;
    writeln!(
        cargo,
        "cargo:rustc-env=DASHBOARD_CLOCK_METADATA_SHA256={}",
        sha256_hex(&metadata)
    )?;
    Ok(features)
}

/// Emit benchmark compiler, Cargo settings and sorted `features` as build metadata.
///
/// # Errors
///
/// Return compiler lookup, execution, status, encoding and directive failures.
fn benchmark(features: &[String]) -> io::Result<()> {
    let rustc = Command::new(required("RUSTC")?).arg("--version").output()?;
    if !rustc.status.success() {
        return Err(Error::other(format!("rustc --version failed with {}", rustc.status)));
    }
    let version = String::from_utf8(rustc.stdout).map_err(Error::other)?;
    let compiler = version.trim();
    if compiler.is_empty()
        || compiler.chars().any(char::is_control)
        || features.iter().any(|name| name.chars().any(char::is_control))
    {
        return Err(Error::new(ErrorKind::InvalidInput, "invalid benchmark identity"));
    }
    let mut cargo = io::stdout();
    writeln!(cargo, "cargo:rustc-env=BENCH_COMPILER={compiler}")?;
    for key in ["PROFILE", "OPT_LEVEL", "DEBUG", "TARGET"] {
        writeln!(cargo, "cargo:rustc-env=BENCH_{key}={}", required(key)?)?;
    }
    writeln!(cargo, "cargo:rustc-env=BENCH_FEATURES={}", features.join("+"))?;
    // The external capture manifest supplies exact source and ELF hashes.
    writeln!(cargo, "cargo:rerun-if-changed=src")
}

/// Return success after resolving `default_orientation` and writing validated startup files in `out`.
///
/// # Errors
///
/// Missing optional inputs select defaults. Reject malformed or mismatched
/// inputs before writing either startup file. I/O errors may leave partial files.
fn embed_startup(
    out: &Path,
    default_orientation: Orientation,
) -> io::Result<()> {
    let profile = match startup_input("DASHBOARD_STARTUP_PROFILE", 16)? {
        None => StartupProfile::DEFAULT,
        Some(raw) => {
            StartupProfile::decode(&raw)
                .ok_or_else(|| Error::new(ErrorKind::InvalidData, "invalid .easp startup profile"))?
        }
    };
    let bytes = profile
        .encode()
        .ok_or_else(|| Error::new(ErrorKind::InvalidData, "invalid startup profile"))?;
    let asset = startup_input("DASHBOARD_STARTUP_ASSET", MAX_ASSET_BYTES)?;
    let geometry = asset
        .as_deref()
        .map(Asset::parse)
        .transpose()
        .map_err(|error| {
            Error::new(
                ErrorKind::InvalidData,
                format!("invalid .easa startup asset: {error:?}"),
            )
        })?
        .map(Asset::geometry);
    let effective = validate_startup_geometry(default_orientation, profile, geometry).map_err(|error| {
        Error::new(
            ErrorKind::InvalidData,
            format!("startup theme and artwork must match the effective Splash geometry: {error:?}"),
        )
    })?;
    if geometry.is_some_and(|actual| actual != effective) {
        return Err(Error::new(
            ErrorKind::InvalidData,
            "startup artwork geometry changed during admission",
        ));
    }
    let artwork = asset.as_deref().unwrap_or_default();
    let mut cargo = io::stdout();
    fs::write(out.join("startup_asset.bin"), artwork)?;
    writeln!(
        cargo,
        "cargo:rustc-env=DASHBOARD_STARTUP_ASSET_SHA256={}",
        sha256_hex(artwork)
    )?;
    fs::write(out.join("startup_profile.bin"), bytes)?;
    writeln!(cargo, "cargo:rustc-env=DASHBOARD_STARTUP_SHA256={}", sha256_hex(&bytes))
}

/// Return success after registering `path` as one Cargo rebuild dependency.
///
/// # Errors
///
/// Reject empty, non-Unicode or control-containing paths before emitting
/// any part of the directive. Propagate output failures.
fn watch(path: &Path) -> io::Result<()> {
    let text = path
        .to_str()
        .filter(|value| !value.is_empty() && !value.chars().any(char::is_control))
        .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "invalid Cargo dependency path"))?;
    writeln!(io::stdout(), "cargo:rerun-if-changed={text}")
}

/// Read at most `maximum` bytes from the file named by `variable`, or return `None` if absent.
///
/// # Errors
///
/// Reject empty or invalid paths, failed dependency tracking, I/O errors,
/// non-file inputs or a file with even one extra byte. An ordinary FIFO is
/// rejected before open. Concurrent path replacement requires external exclusion.
fn startup_input(
    variable: &str,
    maximum: usize,
) -> io::Result<Option<Vec<u8>>> {
    writeln!(io::stdout(), "cargo:rerun-if-env-changed={variable}")?;
    let Some(value) = env::var_os(variable) else {
        return Ok(None);
    };
    if value.is_empty() {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            format!("{variable} cannot be empty"),
        ));
    }
    let requested = PathBuf::from(value);
    watch(&requested)?;
    let canonical = requested.canonicalize()?;
    if canonical != requested {
        watch(&canonical)?;
    }
    let bytes = read_bounded(&canonical, maximum).map_err(|error| {
        match error {
            SnapshotError::Io(cause) => cause,
            SnapshotError::TooLarge => {
                Error::new(ErrorKind::InvalidData, format!("{variable} exceeds the input limit"))
            }
            SnapshotError::Path => Error::new(ErrorKind::InvalidInput, format!("{variable} must name a regular file")),
            SnapshotError::Config(_) | SnapshotError::EmptySelection => Error::other(error),
        }
    })?;
    Ok(Some(bytes))
}
