//! Build and freeze a dashboard attempt. The manifest is issued only after a separate
//! child image check, a fresh in-process replay and a byte-for-byte source archive readback.
use alloc::collections::BTreeMap;
use core::fmt::Display;
use core::mem;
use core::sync::atomic::Ordering;
use core::time::Duration;
use std::env;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

use dashboard_config_tools::build_options;
use dashboard_config_tools::clocks::CUSTOM_KEYS;
use dashboard_runner::{Options, run_stream};
use serde_json::{Value, json};

use self::inputs::{Project, Request};
use crate::bench::{archive, environment, sources};
use crate::image::Elf;
use crate::source_context::SourceContext;
use crate::{build_tools, event, evidence, files, image, output, practical, sha};

mod cargo;
mod inputs;

#[cfg(test)]
mod tests;

/// Required hard-float target. The effective configuration also binds the M33 CPU.
const ARM: &str = "thumbv8m.main-none-eabihf";
/// Terminal and structured event category.
const TOOL: &str = "dashboard-build";

/// Return the operating system failure `error` as a contextual build diagnostic.
///
/// The inventory includes unselected firmware siblings and radio binaries. See
/// [`dashboard::tests::snapshot_boundaries`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard/tests.rs).
fn io<Problem>(error: Problem) -> String
where
    Problem: Display,
{
    format!("dashboard capture: {error}")
}

/// Return stable UTF-8 for `path` without lossy conversion.
///
/// An occupied or misplaced scratch directory must fail. See
/// [`dashboard::tests::private_target`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard/tests.rs).
///
/// # Errors
/// Return a path encoding error.
fn path_text(path: &Path) -> Result<&str, String> { path.to_str().ok_or_else(|| "non-UTF8 capture path".into()) }

/// Resolve an existing `path` for external Cargo and MSVC use. Return the ordinary
/// path only when resolving it preserves the original filesystem identity.
///
/// An occupied or misplaced scratch directory must fail. See
/// [`dashboard::tests::private_target`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard/tests.rs).
///
/// # Errors
/// Reject unsupported Windows device namespaces and identity changes.
fn external(path: &Path) -> Result<PathBuf, String> {
    let resolved = path.canonicalize().map_err(io)?;
    #[cfg(windows)]
    if let Some(tail) = path_text(&resolved)?.strip_prefix(r"\\?\") {
        let ordinary = if let Some(unc) = tail.strip_prefix(r"UNC\") {
            PathBuf::from(format!(r"\\{unc}"))
        } else if matches!(tail.as_bytes(), [b'A'..=b'Z' | b'a'..=b'z', b':', b'\\', ..]) {
            PathBuf::from(tail)
        } else {
            return Err("unsupported Windows tool namespace".into());
        };
        if ordinary.canonicalize().map_err(io)? != resolved {
            return Err("external tool identity changed".into());
        }
        return Ok(ordinary);
    }
    Ok(resolved)
}

/// Return the verified source set under `root`. Include all firmware workspace members,
/// build scripts, radio binaries and shared crate inputs even when not selected.
///
/// The inventory includes unselected firmware siblings and radio binaries. See
/// [`dashboard::tests::snapshot_boundaries`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard/tests.rs).
///
/// # Errors
/// Return any incomplete inventory, ambiguous or nonportable path or size failure.
fn snapshot(root: &Path) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let mut names = sources::shared_inputs(root)?;
    for item in [
        "firmware/Cargo.toml",
        "firmware/Cargo.lock",
        "firmware/rust-toolchain.toml",
        "firmware/.cargo/config.toml",
    ] {
        if !names.insert(item.to_owned()) {
            return Err("duplicate workspace input".into());
        }
    }
    for tree in [
        "firmware/pico2",
        "firmware/ble-probe",
        "firmware/vendor",
        "firmware/scripts",
        "host/scripts",
    ] {
        let mut pending = vec![root.join(tree)];
        let mut remaining = 100_000_usize;
        while let Some(dir) = pending.pop() {
            if !build_tools::ordinary_directory(&dir)? {
                return Err("linked firmware source directory".into());
            }
            for path in sources::entries(&dir)? {
                remaining = remaining.checked_sub(1).ok_or("source traversal bound")?;
                if path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|part| matches!(part, "target" | ".git" | "__pycache__"))
                {
                    continue;
                }
                let key = sources::key(root, &path)?;
                if key.split('/').count() > 64 {
                    return Err("source depth bound".into());
                }
                let meta = path.symlink_metadata().map_err(io)?;
                if meta.is_dir() {
                    pending.push(path);
                    continue;
                }
                if !meta.is_file() || names.len() >= dashboard_provenance::ENTRY_LIMIT || !names.insert(key) {
                    return Err("unsupported or duplicate firmware source".into());
                }
            }
        }
    }
    sources::load(root, names)
}

/// Reject ambient selectors in `names` by presence, including empty values.
/// Return success for configuration chosen by the typed command only.
///
/// A present but empty override must still be rejected. See
/// [`dashboard::tests::inherited`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard/tests.rs).
///
/// # Errors
/// Return the first forbidden override family without logging inherited values.
fn clean<Names>(names: Names) -> Result<(), String>
where
    Names: IntoIterator<Item = OsString>,
{
    for name in names {
        let key = name.to_string_lossy().to_ascii_uppercase();
        if key.starts_with("DEFMT_")
            || key.starts_with("CARGO_FEATURE_")
            || (key.starts_with("DASHBOARD_") && key != "DASHBOARD_CONFIG")
            || environment::ENV_PREFIXES.iter().any(|prefix| key.starts_with(prefix))
        {
            return Err("unset compiler, Cargo, startup, DEFMT and clock overrides before building".into());
        }
    }
    Ok(())
}

/// Return the observed Cargo settings for `firmware`, binding each section to the checked-in file.
///
/// Partial snapshots and invalid image receipts must not admit a build. See
/// [`dashboard::tests::worktree_guard`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard/tests.rs).
///
/// # Errors
/// Reject changed flags, inherited settings, unavailable tools and unrecognized error output.
fn configuration(firmware: &Path) -> Result<Value, String> {
    let raw = files::read(
        &firmware.join(".cargo/config.toml"),
        practical::RECORD_LIMIT,
        "Cargo configuration",
    )?;
    let settings: Value = toml::from_str(str::from_utf8(&raw).map_err(|error| error.to_string())?)
        .map_err(|_syntax| "firmware Cargo configuration")?;
    if settings.pointer("/build/target").and_then(Value::as_str) != Some(ARM)
        || settings.pointer("/target/thumbv8m.main-none-eabihf/rustflags") != Some(&json!(build_tools::ARM_FLAGS))
    {
        return Err("unreviewed ARM target flags".into());
    }
    let mut checked = BTreeMap::new();
    for key in environment::CONFIG_KEYS {
        let output = run_stream(
            Command::new("cargo").current_dir(firmware).args([
                "-Z",
                "unstable-options",
                "config",
                "get",
                key,
                "--format",
                "json",
            ]),
            Options::default(),
            &mut |_, _| Ok(()),
        )
        .map_err(|error| error.to_string())?;
        if let Some(expected) = settings.get(key) {
            if !output.status.success()
                || evidence::parse(&output.stdout, "effective Cargo config")? != json!({(key):expected})
            {
                return Err(format!("effective Cargo section {key} differs from repository"));
            }
        } else {
            let missing = !output.status.success()
                && str::from_utf8(&output.stderr)
                    .is_ok_and(|message| message.contains(&format!("config value `{key}` is not set")));
            if !missing {
                return Err(format!("unexpected Cargo configuration for {key}"));
            }
        }
        let _previous = checked.insert(key, settings.get(key));
    }
    serde_json::to_value(checked).map_err(|error| error.to_string())
}

/// Frozen input authority for a single build. All outputs live under a fresh attempt.
struct Attempt {
    /// Checkout root in ordinary external-tool spelling.
    root: PathBuf,
    /// Dedicated ARM Cargo workspace.
    firmware: PathBuf,
    /// Reserved capture directory, never resumed or overwritten.
    out: PathBuf,
    /// Parsed selections.
    request: Request,
    /// Immutable original and current project bytes.
    project: Project,
    /// Canonical recipe JSON.
    recipe: Vec<u8>,
    /// Pre-build source closure within the reviewed inventory.
    sources: BTreeMap<String, Vec<u8>>,
    /// Executable path and measured rustc verbose version.
    compiler: (String, String),
    /// Effective Cargo configuration.
    settings: Value,
}

impl Attempt {
    /// Return the checked attempt for `request`, having reserved all destination names.
    ///
    /// Partial snapshots and invalid image receipts must not admit a build. See
    /// [`dashboard::tests::worktree_guard`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard/tests.rs).
    ///
    /// # Errors
    /// Return invalid configuration, toolchain, inventory or filesystem failures.
    fn open(request: Request) -> Result<Self, String> {
        clean(env::vars_os().map(|(key, _)| key))?;
        let root = external(&files::repo(&env::current_dir().map_err(io)?)?)?;
        let firmware = root.join("firmware");
        let pin = build_tools::toolchain(&root)?;
        if env::var_os("RUSTUP_TOOLCHAIN")
            .is_some_and(|value| value != pin && !value.to_string_lossy().starts_with(&format!("{pin}-")))
        {
            return Err("toolchain override differs from pin".into());
        }
        let project = Project::read(&firmware, &request)?;
        let sources = snapshot(&root)?;
        let compiler = environment::compiler(&firmware)?;
        let settings = configuration(&firmware)?;
        let selected = serde_json::to_value(&request.options).map_err(|error| error.to_string())?;
        let recipe = build_options::bounded_json(&selected, build_options::CAPTURE_LIMIT)?;
        let out = build_tools::reserve(&firmware, &request.name, "bench-captures")?;
        files::create(&out.join("build-options.json"), &recipe)?;
        for (name, data) in project.members() {
            files::create(&out.join(name), &data)?;
        }
        event(
            TOOL,
            "frozen",
            format_args!(
                "attempt={} source_count={} eav_bytes={} options_sha256={}",
                request.name,
                sources.len(),
                project.eav.len(),
                sha(&recipe)
            ),
        )?;
        Ok(Self {
            root,
            firmware,
            out,
            request,
            project,
            recipe,
            sources,
            compiler,
            settings,
        })
    }

    /// Return explicit compiler variables for this attempt. All custom clock values come from the normalized request.
    ///
    /// Partial snapshots and invalid image receipts must not admit a build. See
    /// [`dashboard::tests::worktree_guard`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard/tests.rs).
    ///
    /// # Errors
    /// Return path encoding errors.
    fn variables(&self) -> Result<BTreeMap<String, String>, String> {
        let mut vars = self.project.variables(&self.out)?;
        vars.extend([
            ("RUSTC".to_owned(), self.compiler.0.clone()),
            ("CARGO_PROFILE_RELEASE_STRIP".to_owned(), "none".to_owned()),
            (
                "CARGO_PROFILE_RELEASE_OPT_LEVEL".to_owned(),
                self.request.options.optimization.clone(),
            ),
        ]);
        if let Some(custom) = self.request.options.custom_clock.as_ref() {
            vars.extend(CUSTOM_KEYS.map(str::to_owned).into_iter().zip([
                custom.cpu_hz.clone(),
                custom.spi_hz.clone(),
                custom.vsel_mv.clone(),
            ]));
        }
        Ok(vars)
    }

    /// Return success after rereading the entire preflight inventory and generated `members`.
    ///
    /// Partial snapshots and invalid image receipts must not admit a build. See
    /// [`dashboard::tests::worktree_guard`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard/tests.rs).
    ///
    /// # Errors
    /// Reject changes during compilation or independent validation.
    fn stable(
        &self,
        members: &BTreeMap<String, Vec<u8>>,
    ) -> Result<(), String> {
        clean(env::vars_os().map(|(key, _)| key))?;
        if self.sources != snapshot(&self.root)?
            || self.settings != configuration(&self.firmware)?
            || self.compiler != environment::compiler(&self.firmware)?
            || self.project != Project::read(&self.firmware, &self.request)?
        {
            return Err("sources, build settings, compiler or accepted inputs changed".into());
        }
        for (name, expected) in members {
            if files::read(&self.out.join(name), expected.len(), name)? != *expected {
                return Err(format!("changed capture member {name}"));
            }
        }
        Ok(())
    }

    /// Run the same installed binary against the frozen files and return the exact receipt bytes.
    ///
    /// Partial snapshots and invalid image receipts must not admit a build. See
    /// [`dashboard::tests::worktree_guard`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard/tests.rs).
    ///
    /// # Errors
    /// Reject nonzero, interrupted, reused, missing or oversized child evidence.
    fn independent(&self) -> Result<Vec<u8>, String> {
        let path = self.out.join("memory-layout.json");
        let output = run_stream(
            Command::new(env::current_exe().map_err(io)?)
                .current_dir(&self.out)
                .args([
                    "dashboard-image",
                    "pico2.elf",
                    "--source-context",
                    "source-context.json",
                    "--result",
                    "memory-layout.json",
                    "--config",
                    "dashboard.eav",
                ]),
            Options {
                timeout: Duration::from_secs(120),
                ..Options::default()
            },
            &mut |_, _| Ok(()),
        )
        .map_err(|error| error.to_string())?;
        if !output.status.success() || !output.stdout.is_empty() {
            files::create(&self.out.join("image-check.log"), &output.stderr)?;
            return Err(format!(
                "image checker failed ({}) inspect image-check.log",
                output.status
            ));
        }
        files::read(&path, practical::RECORD_LIMIT, "memory layout")
    }

    /// Validate `elf` against `sidecar` and the child `receipt`. Return the verified program and memory pair.
    ///
    /// Partial snapshots and invalid image receipts must not admit a build. See
    /// [`dashboard::tests::worktree_guard`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard/tests.rs).
    ///
    /// # Errors
    /// Reject changed source identity, mismatched memory evidence, embedded configuration or startup bytes.
    fn replay(
        &self,
        elf: &Elf,
        sidecar: &[u8],
        receipt: &[u8],
    ) -> Result<(image::ProgramRecord, Value), String> {
        let context = SourceContext::parse(sidecar, elf, Some((&self.request.name, &self.recipe)))?;
        let mut checked = practical::check(elf, &context, Some(&self.project.eav))?;
        if evidence::parse(receipt, "child image receipt")? != checked.memory {
            return Err("independent image results disagree".into());
        }
        checked.program.linked_startup = Some(image::linked_startup(elf, &self.project.profile, &self.project.asset)?);
        Ok((checked.program, checked.memory))
    }
}

/// Compile, inspect and seal the one frozen `attempt`. Return success only after manifest readback.
///
/// Malformed operations fail before writing evidence or opening a device. See
/// [`tests::invalid_dispatch`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/main.rs).
///
/// # Errors
/// Preserve partial files under a failed attempt name. Never publish a success from stale inputs.
fn build(mut attempt: Attempt) -> Result<(), String> {
    let target = inputs::target(&attempt.root, &attempt.out, &attempt.request)?;
    let args = cargo::arguments(&attempt.request, &target)?;
    let variables = attempt.variables()?;
    event(
        TOOL,
        "compile",
        format_args!(
            "target={ARM} cpu=cortex-m33 features={} optimization={}",
            attempt.request.options.features.join(","),
            attempt.request.options.optimization
        ),
    )?;
    let raw = cargo::execute(&attempt.firmware, &args, &variables, &attempt.out)?;
    let products = cargo::products(&raw, &attempt.firmware, &target)?;
    let (clock, source, metadata) = products.verify_all(&attempt.project, &attempt.request.options)?;
    let mut members = attempt.project.members();
    let elf = Elf::read(&products.executable)?;
    let context = SourceContext::capture(&elf, &attempt.request.name, &attempt.recipe, &attempt.sources)?;
    let sidecar = context.bytes()?;
    files::create(&attempt.out.join("pico2.elf"), &elf.data)?;
    for (name, data) in [
        ("source-context.json", &sidecar),
        ("clock_profile.rs", &source),
        ("clock_profile.json", &metadata),
    ] {
        files::create(&attempt.out.join(name), data)?;
        let _old = members.insert(name.to_owned(), data.clone());
    }
    let _old = members.insert("build-options.json".to_owned(), attempt.recipe.clone());
    let receipt = attempt.independent()?;
    let frozen = attempt.out.join("pico2.elf");
    image::mutations::exercise(&[frozen.clone().into_os_string()])?;
    let identities = archive::hashes(&attempt.sources);
    let mut snapshot = mem::take(&mut attempt.sources);
    for (name, bytes) in &members {
        if snapshot.insert(format!("build-config/{name}"), bytes.clone()).is_some() {
            return Err("source archive collision".into());
        }
    }
    archive::save_checked(&attempt.out, &snapshot, &archive::hashes(&snapshot))?;
    snapshot.retain(|name, _| !name.starts_with("build-config/"));
    attempt.sources = snapshot;
    attempt.stable(&members)?;
    let emitted = Elf::read(&frozen)?;
    if emitted.data != elf.data
        || Elf::read(&products.executable)?.data != elf.data
        || products.verify_all(&attempt.project, &attempt.request.options)? != (clock.clone(), source, metadata)
        || files::read(
            &attempt.out.join("memory-layout.json"),
            practical::RECORD_LIMIT,
            "memory replay",
        )? != receipt
    {
        return Err("generated evidence changed after admission".into());
    }
    let (program, memory) = attempt.replay(&emitted, &sidecar, &receipt)?;
    // These are reproducible equivalents for the in-process typed parser.
    let mut option_command = vec!["dashboard-config-tools", "capture-options"];
    for item in &attempt.request.arguments {
        option_command.push(item.to_str().ok_or("invalid option encoding")?);
    }
    let manifest = json!({
        "schema":2_u8,"image_gate":"practical","scope":"Build artifact only; hardware not executed",
        "rustc":attempt.compiler.1,"rustc_path":attempt.compiler.0,"command":args,"emitted_executable":products.executable,
        "cargo_config":attempt.settings,"explicit_environment":variables,
        "options_command":option_command,"normalization_mode":"in_process_dashboard_config_tools",
        "build_options":attempt.request.options,"build_options_sha256":sha(&attempt.recipe),"generated_clock":clock,"program_image":program,
        "startup":attempt.project.startup(),"dashboard_config":attempt.project.config(),
        "source_context":{"path":"source-context.json","sha256":sha(&sidecar),"binding":context.binding()},
        "memory_layout":memory,"memory_layout_json_sha256":sha(&receipt),"sha256":identities,"elf_sha256":sha(&elf.data)
    });
    if dashboard_runner::cancellation()?.load(Ordering::Acquire) {
        return Err("cancelled before manifest publication".into());
    }
    files::json(&attempt.out.join("manifest.json"), &manifest, 4 * 1024 * 1024)?;
    event(
        TOOL,
        "complete",
        format_args!(
            "attempt={} elf_sha256={} hardware_qualified=false",
            attempt.request.name,
            sha(&elf.data)
        ),
    )
}

/// Dispatch `args` for a new hardware-free dashboard build. Return success after admission.
///
/// Malformed operations fail before writing evidence or opening a device. See
/// [`tests::invalid_dispatch`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/main.rs).
///
/// # Errors
/// Return invalid input, compilation, drift, image, publication or cancellation failures.
pub(crate) fn run(args: &[OsString]) -> Result<(), String> {
    let _cancel = dashboard_runner::cancellation()?;
    build(Attempt::open(inputs::parse(args)?)?)
}

/// Return success after writing the normalized selection from `args` to stdout.
/// No directories or subprocesses are created by this command.
///
/// Malformed operations fail before writing evidence or opening a device. See
/// [`tests::invalid_dispatch`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/main.rs).
///
/// # Errors
/// Return a rejected selection, encoding error or failed output write.
pub(crate) fn selection(args: &[OsString]) -> Result<(), String> {
    let options = build_options::build_options(args)?;
    output(&build_options::normalized_json(&options)?)
}
