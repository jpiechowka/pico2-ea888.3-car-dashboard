//! Deterministic workspace, feature and target selection for the strict Rust matrix.
use alloc::collections::{BTreeMap, BTreeSet};
use core::iter::once;
use std::path::Path;

use glob::Pattern;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use super::{ARM, PICO, PROBE, WASM, WORKSPACES};
use crate::evidence;

/// Shared crates that must also compile on ARM.
const EMBEDDED: &[&str] = &["dashboard-build-profiles", "dashboard-config", "dashboard-core"];
/// Additional crates in the browser feature graph.
const BROWSER: &[&str] = &[
    "dashboard-helper-protocol",
    "dashboard-config-tools",
    "dashboard-startup-tools",
    "dashboard-configurator",
];
/// Mutually exclusive acquisition backends in stable enumeration order.
const BACKENDS: [&str; 3] = ["demo", "ble-obd", "longan-rx12"];
/// Independently selectable dashboard switches.
const SWITCHES: [&str; 5] = [
    "frame-trace",
    "te-trace",
    "target-bench",
    "serial-display",
    "full-frame",
];
/// Named clock also available on the standalone tools.
const CLOCK: &str = "cpu280-spi70-1v30";

/// Reviewed Cargo target, preserving all opt-ins for policy and release receipts.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Target {
    /// Single target kind, including custom build scripts.
    pub kind: String,
    /// Exact Cargo target name.
    pub name: String,
    /// Repository-relative source with forward slashes.
    pub path: String,
    /// Features that must all be active for this target.
    pub required: Vec<String>,
    /// Cargo documentation opt-in.
    pub doc: bool,
    /// Runnable doctest opt-in.
    pub doctest: bool,
    /// Test harness opt-in.
    pub test: bool,
}
impl Target {
    /// Return the exact Cargo selector for this target kind.
    ///
    /// The library, test, example, benchmark and binary receive separate documentation selectors. See
    /// [`matrix::tests::host_targets`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests.rs).
    fn selector(&self) -> Vec<String> {
        if self.kind == "lib" {
            return vec!["--lib".into()];
        }
        vec![format!("--{}", self.kind), self.name.clone()]
    }
}

/// One workspace package, preserving its original target order and local feature graph.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Package {
    /// Relative Cargo workspace directory.
    pub cwd: String,
    /// Package name from metadata.
    pub name: String,
    /// Exact edition attached to the package.
    pub edition: String,
    /// Repository-relative Cargo manifest.
    pub manifest: String,
    /// Named features and ordered activations, including defaults.
    pub features: BTreeMap<String, Vec<String>>,
    /// Declared source targets, including default-off entries.
    pub targets: Vec<Target>,
}

/// Raw target record, before path and kind checks.
#[derive(Deserialize)]
struct Declared {
    /// Exactly one kind is accepted.
    kind: [String; 1],
    /// Logical target name.
    name: String,
    /// Absolute file emitted by Cargo.
    src_path: String,
    /// Optional explicit feature list.
    #[serde(default, rename = "required-features")]
    required: Vec<String>,
    /// Required boolean opt-in fields.
    doc: bool,
    /// Whether Cargo runs doctests.
    doctest: bool,
    /// Whether Cargo runs the ordinary harness.
    test: bool,
}
/// Raw workspace package before validation.
#[derive(Deserialize)]
struct Member {
    /// Opaque package identifier.
    id: String,
    /// Actual crate package name.
    name: String,
    /// Package edition string.
    edition: String,
    /// Absolute manifest filename.
    manifest_path: String,
    /// Local named activations.
    features: BTreeMap<String, Vec<String>>,
    /// Complete target list.
    targets: Vec<Declared>,
}
/// Required fields of a version 1 no-dependencies Cargo query.
#[derive(Deserialize)]
struct Metadata {
    /// Canonical workspace path.
    workspace_root: String,
    /// Supported metadata schema.
    version: u8,
    /// All selected workspace IDs.
    workspace_members: Vec<String>,
    /// Default IDs, excluding the separately built BLE utilities.
    workspace_default_members: Vec<String>,
    /// Full no-dependency package list.
    packages: Vec<Member>,
}

/// Convert required file or directory `path` to slash spelling within canonical `root`.
///
/// Return the repository-relative UTF-8 string.
///
/// Cargo source paths are resolved relative to the selected workspace. See
/// [`matrix::tests::metadata_inventory`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests.rs).
///
/// # Errors
/// Reject missing paths, non-UTF-8 and escapes, including indirect links.
fn relative(
    root: &Path,
    path: &str,
) -> Result<String, String> {
    let resolved = Path::new(path)
        .canonicalize()
        .map_err(|error| format!("metadata path: {error}"))?;
    let suffix = resolved
        .strip_prefix(root)
        .map_err(|_escape| "metadata path outside repository")?;
    if suffix.as_os_str().is_empty() {
        return Ok(".".into());
    }
    Ok(suffix.to_str().ok_or("non-UTF-8 metadata path")?.replace('\\', "/"))
}

/// Resolve the locked metadata `data` for `cwd` inside the repository `root`.
/// Return packages sorted by name and retain declaration order within each one.
///
/// A changed firmware default member invalidates the captured package inventory. See
/// [`matrix::tests::metadata_inventory`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests.rs).
///
/// # Errors
/// Reject inconsistent membership, unknown target kinds, invalid opt-ins and missing sources.
pub(super) fn metadata(
    root: &Path,
    cwd: &str,
    data: &[u8],
) -> Result<Vec<Package>, String> {
    let directory = root.canonicalize().map_err(|error| error.to_string())?;
    let raw = evidence::parse(data, "workspace metadata")?;
    let workspace: Metadata = serde_json::from_value(raw).map_err(|_invalid| "invalid Cargo metadata fields")?;
    if workspace.version != 1 || relative(&directory, &workspace.workspace_root)? != cwd {
        return Err(format!("wrong metadata root or version for {cwd}"));
    }
    let mut ids: BTreeSet<_> = workspace.workspace_members.iter().collect();
    let defaults: BTreeSet<_> = workspace.workspace_default_members.iter().collect();
    if ids.len() != workspace.workspace_members.len()
        || defaults.len() != workspace.workspace_default_members.len()
        || !defaults.is_subset(&ids)
    {
        return Err("unreviewed or duplicate workspace member".into());
    }
    let mut packages = Vec::new();
    for member in workspace.packages {
        if !ids.remove(&member.id) || defaults.contains(&member.id) != (cwd != "firmware" || member.name == PICO) {
            return Err(format!("changed workspace membership for {}", member.name));
        }
        let mut targets = Vec::new();
        for entry in member.targets {
            let [kind] = entry.kind;
            if !matches!(
                kind.as_str(),
                "lib" | "bin" | "custom-build" | "example" | "bench" | "test"
            ) || entry.required.iter().any(|name| !member.features.contains_key(name))
            {
                return Err(format!("unreviewed target kind or required feature for {}", entry.name));
            }
            targets.push(Target {
                kind,
                name: entry.name,
                path: relative(&directory, &entry.src_path)?,
                required: entry.required,
                doc: entry.doc,
                doctest: entry.doctest,
                test: entry.test,
            });
        }
        if targets.is_empty() {
            return Err(format!("missing targets for {}", member.name));
        }
        packages.push(Package {
            cwd: cwd.into(),
            name: member.name,
            edition: member.edition,
            manifest: relative(&directory, &member.manifest_path)?,
            features: member.features,
            targets,
        });
    }
    if !ids.is_empty() || packages.is_empty() {
        return Err(format!("missing workspace members for {cwd}"));
    }
    packages.sort_by(|first, last| first.name.cmp(&last.name));
    Ok(packages)
}

/// A concrete feature selection. Multi-feature sets preserve declaration order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Features {
    /// Explicit local features, independent of default alias expansion.
    pub enabled: Vec<String>,
    /// Disable default features for this build.
    pub no_default: bool,
    /// Supply the controlled custom clock as child environment values.
    pub custom: bool,
    /// Select all features only for a compatible host workspace.
    pub all: bool,
}
impl Features {
    /// Return a stable variant label used in plans and execution receipts.
    ///
    /// Distinct feature subsets retain independent labels during selection. See
    /// [`matrix::tests::selection`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests.rs).
    fn name(&self) -> String {
        if self.all {
            return "all".into();
        }
        let mut parts = vec![if self.no_default { "no-default" } else { "default" }];
        parts.extend(self.enabled.iter().map(String::as_str));
        if self.custom {
            parts.push("custom");
        }
        parts.join("+")
    }

    /// Return Cargo arguments in reproducible order, excluding profile and selector flags.
    ///
    /// The release flag appears only for the corresponding profile. See
    /// [`matrix::tests::host_targets`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests.rs).
    fn flags(&self) -> Vec<String> {
        if self.all {
            return vec!["--all-features".into()];
        }
        let mut result = Vec::new();
        if self.no_default {
            result.push("--no-default-features".into());
        }
        if !self.enabled.is_empty() {
            result.extend(["--features".to_owned(), self.enabled.join(",")]);
        }
        result
    }

    /// Close over local aliases in `package` and return whether `target` is eligible.
    ///
    /// The identity and collector binaries require their respective activation features. See
    /// [`matrix::tests::firmware_variants`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests.rs).
    pub(super) fn permits(
        &self,
        package: &Package,
        target: &Target,
    ) -> bool {
        let mut active: BTreeSet<&str> = if self.all {
            package.features.keys().map(String::as_str).collect()
        } else {
            self.enabled.iter().map(String::as_str).collect()
        };
        if !self.no_default {
            let _added = active.insert("default");
        }
        let mut pending: Vec<_> = active.iter().copied().collect();
        while let Some(name) = pending.pop() {
            if let Some(aliases) = package.features.get(name) {
                for alias in aliases {
                    if package.features.contains_key(alias) && active.insert(alias) {
                        pending.push(alias);
                    }
                }
            }
        }
        target.required.iter().all(|feature| active.contains(feature.as_str()))
    }
}

/// All subsequences of `names` by increasing cardinality and then input index.
///
/// Return owned vectors of borrowed names, including the empty subset.
///
/// Feature enumeration keeps valid combinations unique across all dashboard variants. See
/// [`matrix::tests::firmware_variants`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests.rs).
fn subsets<'names>(names: &[&'names str]) -> Vec<Vec<&'names str>> {
    let mut groups = vec![Vec::<&str>::new()];
    for &name in names {
        let more = groups
            .iter()
            .map(|prior| {
                let mut selected = prior.clone();
                selected.push(name);
                selected
            })
            .collect::<Vec<_>>();
        groups.extend(more);
    }
    groups.sort_by_cached_key(|group| {
        (
            group.len(),
            group
                .iter()
                .map(|name| names.iter().position(|item| item == name))
                .collect::<Vec<_>>(),
        )
    });
    groups
}

/// Own the literal `values` of a command-line or feature list.
///
/// Return the strings in the given order.
///
/// Exact option strings select a private document and its required all-target check. See
/// [`matrix::tests::selection`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests.rs).
pub(super) fn strings(values: &[&str]) -> Vec<String> { values.iter().copied().map(String::from).collect() }

/// Return the compatible clock, backend and display combinations for dashboard `package`.
/// Existing CI controls precede the remaining Cartesian product.
///
/// An unreviewed feature invalidates the complete dashboard combination set. See
/// [`matrix::tests::firmware_variants`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests.rs).
///
/// # Errors
/// Reject a changed clock count, backend set, default or unknown switch.
pub(super) fn dashboard(package: &Package) -> Result<Vec<Features>, String> {
    let clocks: Vec<_> = package
        .features
        .keys()
        .map(String::as_str)
        .filter(|name| name.starts_with("cpu"))
        .collect();
    let known: BTreeSet<_> = clocks
        .iter()
        .copied()
        .chain(BACKENDS)
        .chain(SWITCHES)
        .chain(["simple-outline", "default"])
        .collect();
    if clocks.len() != 8
        || package.features.keys().map(String::as_str).ne(known.iter().copied())
        || package
            .features
            .get("default")
            .is_none_or(|items| items != &["simple-outline"])
    {
        return Err("review dashboard clock, backend and outline constraints".into());
    }
    let feature = |names: &[&str]| {
        Features {
            enabled: strings(names),
            ..Features::default()
        }
    };
    let mut first = vec![Features::default()];
    first.extend(
        BACKENDS
            .into_iter()
            .chain(clocks.iter().copied())
            .map(|name| feature(&[name])),
    );
    first.extend(BACKENDS.map(|name| feature(&[name, "frame-trace", "te-trace"])));
    first.extend([
        feature(&["ble-obd", "frame-trace", "te-trace", "target-bench"]),
        feature(&["ble-obd", CLOCK, "frame-trace", "te-trace"]),
        feature(&["demo", "cpu300-spi75-1v30", "frame-trace", "te-trace"]),
        feature(&["serial-display", "full-frame"]),
        Features {
            no_default: true,
            ..feature(&["demo", "frame-trace", "te-trace"])
        },
        Features {
            custom: true,
            ..feature(&["demo"])
        },
    ]);
    if first
        .iter()
        .flat_map(|row| &row.enabled)
        .any(|name| !known.contains(name.as_str()))
    {
        return Err("CI feature no longer present".into());
    }
    let mut result = first.clone();
    let combinations = subsets(&SWITCHES);
    for backend in once("").chain(BACKENDS) {
        for clock in once("").chain(clocks.iter().copied()).chain(["custom"]) {
            for options in &combinations {
                for no_default in [false, true] {
                    let enabled = [backend, clock]
                        .into_iter()
                        .chain(options.iter().copied())
                        .filter(|name| !matches!(*name, "" | "custom"))
                        .map(String::from)
                        .collect();
                    let row = Features {
                        enabled,
                        no_default,
                        custom: clock == "custom",
                        all: false,
                    };
                    if !first.contains(&row) {
                        result.push(row);
                    }
                }
            }
        }
    }
    Ok(result)
}

/// Return feature combinations for `package` on `platform`, keeping BLE security families separate.
///
/// The dashboard and separate probe keep their own valid clock selections. See
/// [`matrix::tests::firmware_variants`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests.rs).
///
/// # Errors
/// Reject unexpected utility graphs and unreviewed shared ARM JSON features.
pub(super) fn variants(
    package: &Package,
    platform: &str,
) -> Result<Vec<Features>, String> {
    if package.name == PICO {
        return dashboard(package);
    }
    let graph = &package.features;
    let mut result = Vec::new();
    if package.name == PROBE {
        let expected = BTreeSet::from(["default", "ngm-identity", "ngm-collector", CLOCK]);
        if graph.keys().map(String::as_str).ne(expected)
            || graph
                .get("ngm-collector")
                .is_none_or(|items| items != &["ngm-identity"])
            || !graph.get("default").is_some_and(Vec::is_empty)
        {
            return Err("review discovery/identity/collector feature graph".into());
        }
        for tool in ["", "ngm-identity", "ngm-collector"] {
            for clock in ["", CLOCK] {
                result.push(Features {
                    enabled: [tool, clock]
                        .into_iter()
                        .filter(|name| !name.is_empty())
                        .map(String::from)
                        .collect(),
                    ..Features::default()
                });
            }
        }
        return Ok(result);
    }
    let defaults = graph.get("default").map_or(&[][..], Vec::as_slice);
    let mut names: BTreeSet<_> = graph
        .keys()
        .filter(|name| name.as_str() != "default" && !defaults.contains(name))
        .map(String::as_str)
        .collect();
    if platform == ARM && package.name == "dashboard-config" && !names.remove("json") {
        return Err("review ARM configuration features".into());
    }
    let selected = names.into_iter().collect::<Vec<_>>();
    for set in subsets(&selected) {
        result.push(Features {
            enabled: strings(&set),
            ..Features::default()
        });
        if !defaults.is_empty() {
            result.push(Features {
                enabled: strings(&set),
                no_default: true,
                ..Features::default()
            });
        }
    }
    Ok(result)
}

/// Exact executable selection and assertions. Only locally generated jobs may run.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub(crate) struct Job {
    /// Unique human-readable key including profile and action.
    pub label: String,
    /// Working directory relative to the selected repository.
    pub cwd: String,
    /// Concrete package or workspace group.
    pub package: String,
    /// Compiler target triple.
    pub target: String,
    /// Stable feature-set identifier.
    pub variant: String,
    /// Cargo profile, dev or release.
    pub profile: String,
    /// Named evidence-producing action.
    pub action: String,
    /// Complete argument vector before fresh runtime paths are added.
    pub argv: Vec<String>,
    /// Child-only compiler settings.
    pub env: BTreeMap<String, String>,
    /// Dedicated output pool within a fresh run.
    pub pool: String,
    /// Required repository-relative artifact sources.
    pub expected: Vec<String>,
    /// Specific linked firmware binary names for offline inspection.
    pub images: Vec<String>,
    /// Local package manifest for test and benchmark documentation, otherwise empty.
    pub extern_manifest: String,
}
impl Job {
    /// Return the action-independent configuration key, retaining the selected profile.
    ///
    /// A private document and its prerequisites stay in the same partition. See
    /// [`matrix::tests::selection`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests.rs).
    pub(crate) fn configuration(&self) -> &str { self.label.rsplit_once('/').map_or(&self.label, |pair| pair.0) }

    /// Create a reviewed `action` for `package` under `cwd` on `target`, with the
    /// exact `variant` and `profile`. Callers attach action-specific arguments.
    ///
    /// Return the complete job specification without starting a process.
    ///
    /// The planned command preserves the selected target and release profile. See
    /// [`matrix::tests::host_targets`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests.rs).
    pub(crate) fn new(
        cwd: &str,
        package: &str,
        target: &str,
        variant: &str,
        profile: &str,
        action: &str,
    ) -> Self {
        let workspace = if cwd == "." { "root" } else { cwd };
        Self {
            label: [workspace, package, target, variant, profile, action].join("/"),
            cwd: cwd.into(),
            package: package.into(),
            target: target.into(),
            variant: variant.into(),
            profile: profile.into(),
            action: action.into(),
            argv: Vec::new(),
            env: BTreeMap::new(),
            pool: "build".into(),
            expected: Vec::new(),
            images: Vec::new(),
            extern_manifest: String::new(),
        }
    }
}

/// Configuration inputs shared by all Cargo actions in one profile.
struct Selection<'row> {
    /// Dated compiler.
    pin: &'row str,
    /// First package, providing the workspace directory and manifest.
    member: &'row Package,
    /// Package name or workspace group.
    package: &'row str,
    /// Selected platform triple.
    target: &'row str,
    /// Feature flags.
    features: &'row Features,
    /// Profile being enumerated.
    profile: &'row str,
    /// Environment shared by this combination only.
    env: &'row BTreeMap<String, String>,
}

impl Selection<'_> {
    /// Build a Cargo `action` with `command`, ordered `options` and required `targets`.
    ///
    /// Return the job bound to the current target, profile and feature set.
    ///
    /// Each native test command retains its harness and target flags. See
    /// [`matrix::tests::host_targets`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests.rs).
    fn job(
        &self,
        action: &str,
        command: &str,
        options: &[String],
        targets: &[&Target],
    ) -> Job {
        let mut job = Job::new(
            &self.member.cwd,
            self.package,
            self.target,
            &self.features.name(),
            self.profile,
            action,
        );
        let keep = if command == "test" {
            "--no-fail-fast"
        } else {
            "--keep-going"
        };
        let mut argv = strings(&[
            "cargo",
            &format!("+{}", self.pin),
            command,
            "--locked",
            keep,
            "--message-format=json",
        ]);
        if self.package == "workspace" {
            argv.push("--workspace".into());
        } else {
            argv.extend(strings(&["-p", self.package]));
        }
        argv.extend(strings(&["--target", self.target]));
        argv.extend(self.features.flags());
        if self.profile == "release" {
            argv.push("--release".into());
        }
        argv.extend_from_slice(options);
        job.argv = argv;
        job.env.clone_from(self.env);
        job.expected = targets
            .iter()
            .filter(|item| item.kind != "custom-build")
            .map(|item| item.path.clone())
            .collect();
        job
    }

    /// Append documentation and optional `examples` checks for the `eligible` targets to `jobs`.
    /// Public and private library and binary outputs never share a pool.
    ///
    /// Public and private documentation use separate output pools for each target. See
    /// [`matrix::tests::host_targets`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests.rs).
    fn documents(
        &self,
        jobs: &mut Vec<Job>,
        eligible: &[&Target],
        examples: bool,
    ) {
        for visibility in ["public", "private"] {
            let private = if visibility == "private" {
                strings(&["--document-private-items"])
            } else {
                Vec::new()
            };
            for (kind, selector) in [("lib", "--lib"), ("bin", "--bins"), ("example", "--examples")] {
                let selected: Vec<_> = eligible.iter().copied().filter(|target| target.kind == kind).collect();
                if selected.is_empty() {
                    continue;
                }
                let label = format!("doc-{visibility}-{kind}");
                let mut options = strings(&["--no-deps", selector]);
                options.extend_from_slice(&private);
                let mut job = self.job(&label, "doc", &options, &selected);
                job.pool = label;
                jobs.push(job);
            }
            if self.package != "workspace" {
                for target in eligible
                    .iter()
                    .copied()
                    .filter(|target| matches!(target.kind.as_str(), "test" | "bench"))
                {
                    let label = format!("doc-{visibility}-{}", target.kind);
                    let mut flags = target.selector();
                    flags.extend(strings(&["--", "--cfg", "test"]));
                    flags.extend_from_slice(&private);
                    let mut job = self.job(&format!("{label}-{}", target.name), "rustdoc", &flags, &[target]);
                    job.pool = label;
                    job.extern_manifest.clone_from(&self.member.manifest);
                    jobs.push(job);
                }
            }
        }
        if examples && self.package != "workspace" {
            for target in eligible.iter().copied().filter(|target| target.kind != "custom-build") {
                let mut job = Job::new(
                    &self.member.cwd,
                    self.package,
                    self.target,
                    &self.features.name(),
                    self.profile,
                    &format!("examples-{}-{}", target.kind, target.name),
                );
                job.argv = strings(&[
                    "dashboard-tools",
                    "examples",
                    "--package",
                    self.package,
                    "--target",
                    self.target,
                ]);
                job.argv.extend(self.features.flags());
                if self.profile == "release" {
                    job.argv.push("--release".into());
                }
                job.argv.extend(target.selector());
                job.pool = "examples".into();
                job.env.clone_from(self.env);
                jobs.push(job);
            }
        }
    }

    /// Append checks, builds, tests and documentation for `normal` and all `eligible`
    /// targets to `jobs`. Only native harnesses can run. `examples` controls snippet checks.
    ///
    /// Both profiles include all-target checks, tests, Clippy and documentation. See
    /// [`matrix::tests::host_targets`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests.rs).
    fn append(
        &self,
        jobs: &mut Vec<Job>,
        normal: &[&Target],
        eligible: &[&Target],
        examples: bool,
    ) {
        let native = !matches!(self.target, ARM | WASM);
        let selection = if native {
            strings(&["--all-targets"])
        } else {
            Vec::new()
        };
        jobs.push(self.job("check", "check", &[], normal));
        if native {
            jobs.push(self.job("check-all", "check", &selection, eligible));
        }
        let mut clippy = selection.clone();
        clippy.extend(strings(&["--", "-D", "warnings"]));
        jobs.push(self.job("clippy", "clippy", &clippy, eligible));
        if self.package == PROBE {
            for &binary in normal {
                let mut options = binary.selector();
                let release = self.profile == "release";
                if release {
                    options.extend(strings(&["--", "-C", "llvm-args=--inline-threshold=100000"]));
                }
                let mut job = self.job(
                    &format!("build-{}", binary.name),
                    if release { "rustc" } else { "build" },
                    &options,
                    &[binary],
                );
                job.images.push(binary.name.clone());
                jobs.push(job);
            }
        } else {
            let mut job = self.job("build", "build", &selection, eligible);
            if self.package == PICO {
                job.images.push("pico2".into());
            }
            jobs.push(job);
        }
        if native {
            jobs.push(self.job("test", "test", &selection, eligible));
            let libraries: Vec<_> = normal
                .iter()
                .copied()
                .filter(|item| item.kind == "lib" && item.doctest)
                .collect();
            if !libraries.is_empty() {
                jobs.push(self.job("doctest", "test", &strings(&["--doc"]), &libraries));
            }
        }
        self.documents(jobs, eligible, examples);
    }
}

/// Append the dev and release actions for `packages`, `target`, `features` and compiler
/// `pin` to `jobs`. `workspace` selects a group. `examples` selects strict snippet checks.
///
/// Return success after recording both profiles.
///
/// The standalone utilities build for ARM without selecting a hardware runner. See
/// [`matrix::tests::firmware_variants`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests.rs).
///
/// # Errors
/// Reject an empty package group or a configuration without buildable default targets.
pub(super) fn configuration(
    jobs: &mut Vec<Job>,
    pin: &str,
    packages: &[&Package],
    target: &str,
    features: &Features,
    workspace: bool,
    examples: bool,
) -> Result<(), String> {
    let member = *packages.first().ok_or("missing workspace group")?;
    let cwd = member.cwd.as_str();
    let package = if workspace { "workspace" } else { member.name.as_str() };
    let native = !matches!(target, ARM | WASM);
    let eligible: Vec<_> = packages
        .iter()
        .flat_map(|item| {
            item.targets.iter().filter(move |entry| {
                features.permits(item, entry)
                    && (native
                        || entry.kind == "lib"
                        || (entry.kind == "bin" && matches!(cwd, "firmware" | "configurator")))
            })
        })
        .collect();
    let normal: Vec<_> = eligible
        .iter()
        .copied()
        .filter(|entry| matches!(entry.kind.as_str(), "lib" | "bin"))
        .collect();
    if normal.is_empty() {
        return Err(format!("no default target for {package}"));
    }
    let mut env = BTreeMap::new();
    let doc = if target == ARM {
        "-D warnings -C target-cpu=cortex-m33"
    } else {
        "-D warnings"
    };
    let _doc = env.insert("RUSTDOCFLAGS".into(), doc.into());
    if target == ARM && cwd != "firmware" {
        let _flags = env.insert("RUSTFLAGS".into(), "-C target-cpu=cortex-m33".into());
    }
    if features.custom {
        env.extend([
            ("DASHBOARD_CPU_HZ".into(), "50000000".into()),
            ("DASHBOARD_SPI_HZ".into(), "25000000".into()),
            ("DASHBOARD_VSEL_MV".into(), "1100".into()),
        ]);
    }
    if cwd == "firmware" {
        let _strip = env.insert("CARGO_PROFILE_RELEASE_STRIP".into(), "none".into());
        if package == PROBE {
            env.extend([
                ("CARGO_BUILD_JOBS".into(), "2".into()),
                (
                    "DEFMT_LOG".into(),
                    "info,trouble_host=warn,cyw43=warn,cyw43_pio=warn".into(),
                ),
            ]);
        }
    }
    for profile in ["dev", "release"] {
        Selection {
            pin,
            member,
            package,
            target,
            features,
            profile,
            env: &env,
        }
        .append(jobs, &normal, &eligible, examples);
    }
    Ok(())
}

/// Enumerate the complete ordered matrix using compiler `pin`, native `host` and
/// validated `members`. `examples` includes the explicit source-level tests.
///
/// Return the ordered commands including every selected feature configuration.
///
/// An unexpected firmware package must not enter the normal workspace inventory. See
/// [`matrix::tests::inventory_completeness`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests.rs).
///
/// # Errors
/// Reject unknown firmware families, incomplete groups and incompatible feature graphs.
pub(super) fn enumerate(
    pin: &str,
    host: &str,
    members: &[Package],
    examples: bool,
) -> Result<Vec<Job>, String> {
    let mut jobs = Vec::new();
    for cwd in WORKSPACES {
        let mut job = Job::new(cwd, "workspace", host, "default", "dev", "fmt");
        job.argv = strings(&["cargo", &format!("+{pin}"), "fmt", "--all", "--", "--check"]);
        jobs.push(job);
    }
    for package in members {
        if package.cwd == "firmware" {
            if !matches!(package.name.as_str(), PICO | PROBE) {
                return Err("unreviewed firmware package".into());
            }
            continue;
        }
        let mut platforms = vec![host];
        let embedded = EMBEDDED.contains(&package.name.as_str());
        if embedded {
            platforms.push(ARM);
        }
        if embedded || BROWSER.contains(&package.name.as_str()) {
            platforms.push(WASM);
        }
        for platform in platforms {
            for features in variants(package, platform)? {
                configuration(&mut jobs, pin, &[package], platform, &features, false, examples)?;
            }
        }
    }
    for cwd in WORKSPACES.into_iter().filter(|&value| value != "firmware") {
        let group: Vec<_> = members.iter().filter(|member| member.cwd == cwd).collect();
        configuration(&mut jobs, pin, &group, host, &Features::default(), true, examples)?;
        if cwd == "." {
            for features in [
                Features {
                    no_default: true,
                    ..Features::default()
                },
                Features {
                    all: true,
                    ..Features::default()
                },
            ] {
                configuration(&mut jobs, pin, &group, host, &features, true, examples)?;
            }
        }
    }
    for name in [PROBE, PICO] {
        let mut selected = members
            .iter()
            .filter(|item| item.cwd == "firmware" && item.name == name);
        let device = selected.next().ok_or("missing firmware package")?;
        if selected.next().is_some() {
            return Err("ambiguous device package".into());
        }
        for features in variants(device, ARM)? {
            configuration(&mut jobs, pin, &[device], ARM, &features, false, examples)?;
        }
    }
    Ok(jobs)
}

/// Return the numerical shard of `key` using the full big-endian digest modulo `count`.
///
/// Sharding keeps every dependent action within its configuration. See
/// [`matrix::tests::selection`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests.rs).
///
/// # Errors
/// Reject zero shard counts and arithmetic overflow.
fn partition(
    key: &str,
    count: u64,
) -> Result<u64, String> {
    if count == 1 {
        return Ok(0);
    }
    let mut residue = 0_u128;
    for byte in Sha256::digest(key.as_bytes()) {
        residue = residue
            .checked_mul(256)
            .and_then(|value| value.checked_add(u128::from(byte)))
            .and_then(|value| value.checked_rem(u128::from(count)))
            .ok_or("invalid shard modulus")?;
    }
    u64::try_from(residue).map_err(|error| error.to_string())
}

/// Select `jobs` by case-sensitive `patterns` and one-based `shard`, retaining selector prerequisites.
///
/// Return the matching commands in execution order.
///
/// A missing selector must fail even if another pattern matches every job. See
/// [`matrix::tests::selection`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests.rs).
///
/// # Errors
/// Reject duplicate labels, invalid shards and empty or partially unmatched selections.
pub(super) fn select(
    jobs: Vec<Job>,
    patterns: &[String],
    shard: &str,
) -> Result<Vec<Job>, String> {
    let (left, right) = shard.split_once('/').ok_or("expected shard I/N")?;
    let index = left
        .parse::<u64>()
        .map_err(|error| error.to_string())?
        .checked_sub(1)
        .ok_or("one-based shard index required")?;
    let count = right.parse::<u64>().map_err(|error| error.to_string())?;
    if index >= count {
        return Err("shard index exceeds total".into());
    }
    let filters = patterns
        .iter()
        .map(|item| Pattern::new(item).map_err(|error| error.to_string()))
        .collect::<Result<Vec<_>, _>>()?;
    let mut labels = BTreeSet::new();
    let mut pending = BTreeMap::new();
    let mut found = BTreeSet::new();
    let mut result = Vec::new();
    for job in jobs {
        if !labels.insert(job.label.clone()) {
            return Err(format!("duplicate job {}", job.label));
        }
        let key = job.configuration().rsplit_once('/').ok_or("incomplete job label")?.0;
        if partition(key, count)? != index {
            continue;
        }
        let mut matched = filters.is_empty();
        for pattern in filters.iter().filter(|pattern| pattern.matches(&job.label)) {
            matched = true;
            let _seen = found.insert(pattern.as_str());
        }
        if matched {
            if !job.extern_manifest.is_empty()
                && let Some(check) = pending.remove(job.configuration())
            {
                result.push(check);
            }
            result.push(job);
            continue;
        }
        if job.action == "check-all" {
            let _check = pending.insert(job.configuration().to_owned(), job);
        }
    }
    if result.is_empty() || patterns.iter().any(|item| !found.contains(item.as_str())) {
        return Err("no jobs for shard or selectors".into());
    }
    Ok(result)
}

/// Return every job for `pin`, `host` and `members`, then one final Markdown pass.
///
/// A missing workspace prevents the final Markdown action from being planned. See
/// [`matrix::tests::inventory_completeness`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/matrix/tests.rs).
///
/// # Errors
/// Reject any malformed inventory or duplicate job key.
pub(crate) fn complete_plan(
    pin: &str,
    host: &str,
    members: &[Package],
) -> Result<Vec<Job>, String> {
    let mut jobs = select(enumerate(pin, host, members, true)?, &[], "1/1")?;
    let mut markdown = Job::new(".", "workspace", host, "default", "dev", "markdown");
    markdown.argv = strings(&["dashboard-tools", "examples", "--markdown"]);
    markdown.pool = "examples".into();
    jobs.push(markdown);
    Ok(jobs)
}
