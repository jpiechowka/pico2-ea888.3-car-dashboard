//! Standalone utility compilation and admission in a fresh, retained attempt. No device action.
use alloc::collections::BTreeMap;
use core::sync::atomic::Ordering;
use core::time::Duration;
use std::env::current_dir;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Command;

use dashboard_config_tools::clocks::{CUSTOM_KEYS, generate, selection};
use serde_json::{Value, json};

use super::{GATE, TARGET, TOOLS, full, source};
use crate::build_tools::{self, ARM_FLAGS, CONVERTER_SHA256, ordinary_directory};
use crate::image::{Elf, read_uf2};
use crate::{bench, event, evidence, files, sha};

#[cfg(test)]
mod tests;

/// Stable diagnostic category for command and build events.
const LABEL: &str = "probe-build";
/// Explicitly selected, owner-requested clock option only.
const OVERCLOCK: &str = "cpu280-spi70-1v30";
/// Binary-only inlining. Never pass these options to shared dependencies.
const BINARY_FLAGS: [&str; 2] = ["-C", "llvm-args=--inline-threshold=100000"];
/// Logging kept compatible with the measured standalone image family.
const FILTER: &str = "info,trouble_host=warn,cyw43=warn,cyw43_pio=warn";
/// Maximum serialized evidence and verification JSON size in bytes.
const RECORD_LIMIT: usize = 8 * 1024 * 1024;
/// CLI grammar without reflecting private argument values.
const USAGE: &str =
    "probe-build NAME [--tool ble-probe|ngm-identity|ngm-collector] [--profile stock|280-70] [--expert]";

/// Admission request after validation. The expert clock cannot be selected without explicit consent.
#[derive(Clone, Copy)]
struct Request<'args> {
    /// Fresh single directory component of 1-64 ASCII bytes starting with a letter or digit.
    name: &'args str,
    /// Exact linked utility identifier, also the Cargo binary selector.
    tool: &'args str,
    /// Stock or approved 280-70 profile, independent of the utility discriminator.
    profile: &'args str,
}

/// Return true for a portable attempt `name`, rejecting path traversal and Windows device names.
///
/// The boundary test admits 64 characters and rejects reserved Windows names.
/// See [`probe::build::tests::cli`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/probe/build/tests.rs).
fn valid_name(name: &str) -> bool { name.len() <= 64 && bench::simple(name).is_ok() }

/// Return a complete validated build request parsed from `args` before creating any files.
///
/// A nonstock clock selection requires explicit Expert consent.
/// See [`probe::build::tests::cli`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/probe/build/tests.rs).
///
/// # Errors
/// Reject malformed names, unknown or duplicate options, unrecognized profiles and implicit overclocks.
fn parse(args: &[OsString]) -> Result<Request<'_>, String> {
    let mut words = args.iter().map(|arg| arg.to_str().ok_or(USAGE));
    let name = words.next().ok_or(USAGE)??;
    if !valid_name(name) {
        return Err("invalid or reserved utility attempt name".into());
    }
    let mut profile = None;
    let mut tool = None;
    let mut expert = false;
    while let Some(option) = words.next() {
        match option? {
            "--expert" if !expert => expert = true,
            "--tool" if tool.is_none() => tool = Some(words.next().ok_or(USAGE)??),
            "--profile" if profile.is_none() => profile = Some(words.next().ok_or(USAGE)??),
            _ => return Err(USAGE.into()),
        }
    }
    let request = Request {
        name,
        tool: tool.unwrap_or("ble-probe"),
        profile: profile.unwrap_or("stock"),
    };
    if !TOOLS.contains(&request.tool) || !matches!(request.profile, "stock" | "280-70") {
        return Err(USAGE.into());
    }
    if request.profile != "stock" && !expert {
        return Err("280-70 requires explicit --expert".into());
    }
    Ok(request)
}

/// Return Cargo arguments for `request` with explicit target, binary, utility features and binary-only flags.
///
/// The complete argument sequence is checked for all six binary and profile combinations.
/// See [`probe::build::tests::command`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/probe/build/tests.rs).
fn build_command(request: Request<'_>) -> Vec<String> {
    let mut words = [
        "cargo",
        "rustc",
        "--locked",
        "--release",
        "-p",
        "dashboard-ble-probe",
        "--bin",
        request.tool,
        "--target",
        TARGET,
    ]
    .map(str::to_owned)
    .to_vec();
    let mut features = Vec::new();
    if request.tool != "ble-probe" {
        features.push(request.tool);
    }
    if request.profile == "280-70" {
        features.push(OVERCLOCK);
    }
    if !features.is_empty() {
        words.extend(["--features".to_owned(), features.join(",")]);
    }
    words.push("--".to_owned());
    words.extend(BINARY_FLAGS.map(str::to_owned));
    words
}

/// Return the unique attempt directory under `firmware` for `name`.
///
/// A duplicate attempt fails without replacing the existing directory.
/// See [`probe::build::tests::exclusive_attempt`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/probe/build/tests.rs).
///
/// # Errors
/// Reject nonportable or reused directory names and unsafe output parents.
fn reserve(
    firmware: &Path,
    name: &str,
) -> Result<PathBuf, String> {
    if !valid_name(name) {
        return Err("invalid utility attempt name".into());
    }
    build_tools::reserve(firmware, name, "ble-probe-captures")
}

/// Move `stage` into an unused `retained` path only after resolving both parents under `scratch`.
///
/// A second staged tree cannot replace a retained build.
/// See [`probe::build::tests::short_staging_preserves_long_attempt`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/probe/build/tests.rs).
///
/// # Errors
/// Return an unexpected path, stale destination, link, or failed rename, retaining original bytes.
fn retain(
    scratch: &Path,
    stage: &Path,
    retained: &Path,
) -> Result<(), String> {
    let parent = retained.parent().ok_or("missing attempt for retained build")?;
    if stage.parent() != Some(scratch)
        || !stage
            .file_name()
            .and_then(|part| part.to_str())
            .is_some_and(|name| name.starts_with("bp-"))
        || retained.file_name().is_none_or(|name| name != "build")
        || parent.parent() != Some(scratch.join("ble-probe-captures").as_path())
        || !ordinary_directory(stage)?
        || fs::canonicalize(stage).map_err(|error| error.to_string())? != stage
        || fs::canonicalize(parent).map_err(|error| error.to_string())? != parent
        || !retained
            .symlink_metadata()
            .is_err_and(|error| error.kind() == ErrorKind::NotFound)
    {
        return Err("untrusted or reused utility build path".into());
    }
    fs::rename(stage, retained).map_err(|error| format!("retain utility build from {}: {error}", stage.display()))
}

/// Return the only clock sidecar in `root`. Accept the flat and nested Cargo package-hash directory layouts.
///
/// Two valid Cargo layout candidates must fail as ambiguous.
/// See [`probe::build::tests::clock_layouts`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/probe/build/tests.rs).
///
/// # Errors
/// Reject missing or duplicate matches, links, non-files and excessive directory depth or entry counts.
fn find_clock(root: &Path) -> Result<PathBuf, String> {
    let mut found = None;
    let mut count = 0_usize;
    let mut pending = vec![root.to_owned()];
    while let Some(directory) = pending.pop() {
        if !ordinary_directory(&directory)?
            || directory
                .strip_prefix(root)
                .map_err(|error| error.to_string())?
                .components()
                .count()
                > 32
        {
            return Err("invalid utility build directory".into());
        }
        for item in fs::read_dir(directory).map_err(|error| format!("clock listing: {error}"))? {
            count = count.saturating_add(1);
            if count > 20_000 {
                return Err("generated clock search exceeds entry bound".into());
            }
            let entry = item.map_err(|error| error.to_string())?;
            let path = entry.path();
            let metadata = path.symlink_metadata().map_err(|error| error.to_string())?;
            if metadata.is_dir() {
                pending.push(path);
                continue;
            }
            if !metadata.is_file() {
                return Err("unexpected utility build entry".into());
            }
            if entry.file_name() == "clock_profile.json" && found.replace(path).is_some() {
                return Err("ambiguous generated clock metadata".into());
            }
        }
    }
    found.ok_or_else(|| "missing generated clock metadata".into())
}

/// Validate generated clocks under `build` against the shared `profile` resolver and persist copies to `attempt`.
/// Return the decoded metadata and exact source hash.
///
/// A one-byte metadata change blocks copying the generated clock pair.
/// See [`probe::build::tests::clock_identity`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/probe/build/tests.rs).
///
/// # Errors
/// Reject mismatched frequencies, voltages, features, optimization, generated source or missing sidecars.
fn clocks(
    build: &Path,
    profile: &str,
    attempt: &Path,
) -> Result<(Value, String), String> {
    let features = match profile {
        "stock" => Vec::new(),
        "280-70" => vec![OVERCLOCK.to_owned()],
        _ => return Err("unknown clock profile".into()),
    };
    let selected = selection(&features, &CUSTOM_KEYS.map(|_| None))?;
    let (source, metadata) = generate(selected, "3", features)?;
    let generated = find_clock(build)?;
    if files::read(&generated, 4096, "clock metadata")? != metadata
        || files::read(&generated.with_extension("rs"), source.len(), "clock source")? != source
    {
        return Err("generated clock profile differs from requested utility build".into());
    }
    files::create(&attempt.join("clock_profile.rs"), &source)?;
    files::create(&attempt.join("clock_profile.json"), &metadata)?;
    Ok((evidence::parse(&metadata, "clock metadata")?, sha(&source)))
}

/// Parameters retained across each bounded host process for one attempt.
struct Attempt {
    /// Canonical repository root.
    repo: PathBuf,
    /// Absolute workspace containing the Cortex-M33 Cargo configuration.
    firmware: PathBuf,
    /// New attempt directory holding both failed and admitted evidence.
    out: PathBuf,
    /// Exact runtime and compiled toolchain channel.
    pin: &'static str,
    /// Immutable snapshot of watched inputs before compilation.
    sources: BTreeMap<String, String>,
    /// Canonical source marker embedded by the utility build script.
    digest: String,
    /// Fresh append-only command and child output evidence.
    log: File,
}

impl Attempt {
    /// Return a fresh `name` attempt below `repo` with immutable source evidence and the pinned channel.
    ///
    /// An incomplete source tree leaves a single reserved attempt without an image receipt.
    /// See [`probe::build::tests::retained_preflight_failure`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/probe/build/tests.rs).
    ///
    /// # Errors
    /// Return any reservation, pin, source enumeration or evidence write error.
    fn new(
        repo: PathBuf,
        name: &str,
    ) -> Result<Self, String> {
        let firmware = repo.join("firmware");
        let pin = build_tools::toolchain(&repo)?;
        let out = reserve(&firmware, name)?;
        let log = File::create_new(out.join("commands.log")).map_err(|error| format!("command log: {error}"))?;
        let sources = source::snapshot(&repo)?;
        files::json(&out.join("sources-before.json"), &sources, RECORD_LIMIT)?;
        let digest = source::digest(&sources)?;
        event(
            LABEL,
            "sources",
            format_args!("attempt={name} count={} sha256={digest}", sources.len()),
        )?;
        Ok(Self {
            repo,
            firmware,
            out,
            pin,
            sources,
            digest,
            log,
        })
    }

    /// Run `args` under `stage` and `timeout`, with Cargo output in `target`. Return trimmed standard output.
    ///
    /// The isolated preflight records pinned compiler and Cargo version output.
    /// See [`probe::build::tests::retained_preflight_failure`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/probe/build/tests.rs).
    ///
    /// # Errors
    /// Reject empty commands, setup errors, child failures and logging errors.
    fn command(
        &mut self,
        stage: &'static str,
        args: &[String],
        target: &Path,
        timeout: Duration,
    ) -> Result<String, String> {
        let (program, words) = args.split_first().ok_or("missing build command")?;
        let mut command = Command::new(program);
        let prepared = build_tools::configure(&mut command, &self.firmware, self.pin, target, 2, FILTER)
            .env("BLE_PROBE_SOURCE_DIGEST", &self.digest)
            .args(words);
        build_tools::run(prepared, timeout, &mut self.log, LABEL, stage)
    }

    /// Compile `args` outside the potentially long attempt name, then return the retained build tree.
    ///
    /// This keeps MSVC intermediate object paths short without sharing an existing target directory.
    ///
    /// A real compiler error preserves the short staging tree under the attempt.
    /// See [`probe::build::tests::retained_preflight_failure`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/probe/build/tests.rs).
    ///
    /// # Errors
    /// Return staging, compilation and retention failures. Preserve the short directory on a move failure.
    fn compile(
        &mut self,
        args: &[String],
    ) -> Result<PathBuf, String> {
        let scratch = self.firmware.join("target");
        let stage = tempfile::Builder::new()
            .prefix("bp-")
            .tempdir_in(&scratch)
            .map_err(|error| format!("utility build staging: {error}"))?
            .keep();
        let result = self.command("compile", args, &stage, Duration::from_mins(20));
        let retained = self.out.join("build");
        let moved = retain(&scratch, &stage, &retained);
        match (result, moved) {
            (Ok(_), Ok(())) => Ok(retained),
            (Err(error), Ok(())) | (Ok(_), Err(error)) => Err(error),
            (Err(error), Err(other)) => Err(format!("{error}, {other}")),
        }
    }

    /// Build `request` and return the new checked image receipt after independent source and UF2 verification.
    ///
    /// A missing trusted converter stops the build before any firmware compilation.
    /// See [`probe::build::tests::retained_preflight_failure`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/probe/build/tests.rs).
    ///
    /// # Errors
    /// Return compiler, vendor, converter, source drift, artifact or image-admission failures.
    fn build(
        &mut self,
        request: Request<'_>,
    ) -> Result<Value, String> {
        let target = self.out.join("build");
        let rustc = self.command(
            "compiler",
            &["rustc", "--version", "--verbose"].map(str::to_owned),
            &target,
            Duration::from_secs(120),
        )?;
        let cargo = self.command(
            "cargo",
            &["cargo", "--version"].map(str::to_owned),
            &target,
            Duration::from_secs(120),
        )?;
        event(
            LABEL,
            "toolchain",
            format_args!(
                "pin={} rustc={rustc} cargo={cargo} flags={}",
                self.pin,
                ARM_FLAGS.join(" ")
            ),
        )?;
        build_tools::check_converter(&self.repo, &mut self.log, LABEL)?;
        let vendor = self.firmware.join("vendor");
        let hal = dashboard_provenance::check_hal(&vendor, None)?;
        event(LABEL, "hal", format_args!("{hal}"))?;
        let radio = dashboard_provenance::check_radio(&vendor)?;
        event(LABEL, "radio", format_args!("{radio}"))?;
        let args = build_command(request);
        let compiled = self.compile(&args)?;
        if source::snapshot(&self.repo)? != self.sources {
            return Err("source changed during utility compilation".into());
        }
        let release = compiled.join(TARGET).join("release");
        let (clock, clock_hash) = clocks(&release.join("build"), request.profile, &self.out)?;
        let elf = self.out.join(format!("{}.elf", request.tool));
        let uf2 = self.out.join(format!("{}.uf2", request.tool));
        let linked = Elf::read(&release.join(request.tool))?;
        files::create(&elf, &linked.data)?;
        build_tools::convert(&self.repo, &elf, &uf2, &mut self.log, LABEL)?;
        let manifest = json!({
            "schema":2_u8, "tool":request.tool, "gate":GATE,
            "sources":self.sources, "source_digest":self.digest,
            "rustc":rustc, "cargo":cargo, "target":TARGET, "target_cpu":"cortex-m33",
            "flags":ARM_FLAGS, "bin_rustc_flags":BINARY_FLAGS, "profile":request.profile,
            "command":args, "build_jobs":2_u8, "defmt_log":FILTER, "incremental":false,
            "strip":"none", "toolchain":self.pin, "converter_sha256":CONVERTER_SHA256,
            "clock_metadata":clock, "clock_source_sha256":clock_hash,
            "elf_sha256":sha(&linked.data), "uf2_sha256":sha(&read_uf2(&uf2)?)
        });
        let path = self.out.join("manifest.json");
        files::json(&path, &manifest, RECORD_LIMIT)?;
        full(&self.repo, &elf, &uf2, &path)
    }
}

/// Parse `args` and return success only after publishing the complete checked receipt for a new attempt.
///
/// Implicit overclock selection fails before a build directory is created.
/// See [`probe::build::tests::cli`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/probe/build/tests.rs).
///
/// # Errors
/// Return usage, cancellation, compilation or admission failures. Partial attempt directories are retained.
pub(crate) fn run(args: &[OsString]) -> Result<(), String> {
    let request = parse(args)?;
    let cancelled = dashboard_runner::cancellation()?;
    let repo = files::repo(&current_dir().map_err(|error| error.to_string())?)?;
    event(
        LABEL,
        "start",
        format_args!(
            "attempt={} tool={} profile={} device_access=false",
            request.name, request.tool, request.profile
        ),
    )?;
    let mut attempt = Attempt::new(repo, request.name)?;
    let result = attempt.build(request)?;
    if cancelled.load(Ordering::Acquire) {
        return Err("utility build cancelled before admission".into());
    }
    files::json(&attempt.out.join("image-result.json"), &result, RECORD_LIMIT)?;
    event(
        LABEL,
        "complete",
        format_args!(
            "status=STATIC_IMAGE_CHECKS_PASS elf={}/{}.elf uf2={}.uf2 hardware_qualified=false",
            attempt.out.display(),
            request.tool,
            request.tool
        ),
    )
}
