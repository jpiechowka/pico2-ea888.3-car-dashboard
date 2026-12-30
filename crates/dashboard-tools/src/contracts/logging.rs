//! Offline RTT policy at Cargo resolution and application source boundaries.
//! Comments and grouped aliases are checked conservatively, without parsing Rust macros.
use alloc::collections::BTreeMap;
use std::path::Path;
use std::process::Command;
use std::{fs, io};

use regex::Regex;
use serde::Deserialize;

use super::{ARM, CHANNEL_LIMIT, execute, success, text};
use crate::{event, evidence};

/// A manifest identity resolved by Cargo.
#[derive(Deserialize)]
struct Package {
    /// Opaque package key.
    id: String,
    /// Cargo package name.
    name: String,
    /// Exact resolved version, including any build metadata.
    version: String,
}
/// Effective Cargo feature selection for one package.
#[derive(Deserialize)]
struct Node {
    /// Key in the package table.
    id: String,
    /// Enabled features including additive dependency selections.
    features: Vec<String>,
}
/// Resolved dependency graph.
#[derive(Deserialize)]
struct Resolution {
    /// Effective feature nodes.
    nodes: Vec<Node>,
}
/// Relevant fields of version 1 Cargo metadata.
#[derive(Deserialize)]
struct Graph {
    /// Complete package inventory.
    packages: Vec<Package>,
    /// Non-null resolution, required even for offline operation.
    resolve: Resolution,
}

/// Check the resolved RTT package, version and cumulative features from metadata `bytes`.
///
/// Return success for the reviewed graph.
///
/// A change in dependency features can introduce blocking RTT behavior. See
/// [`contracts::tests::logging_graph`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/contracts/tests.rs).
///
/// # Errors
/// Reject malformed graphs, missing or ambiguous RTT implementations and unsafe feature combinations.
pub(super) fn metadata(bytes: &[u8]) -> Result<(), String> {
    let value = evidence::parse(bytes, "Cargo metadata")?;
    let graph: Graph = serde_json::from_value(value).map_err(|_shape| "invalid Cargo package graph")?;
    let mut packages = BTreeMap::new();
    for package in graph.packages {
        if packages.insert(package.id, (package.name, package.version)).is_some() {
            return Err("duplicate Cargo package identity".into());
        }
    }
    let mut found = false;
    for node in graph.resolve.nodes {
        let package = packages
            .get(&node.id)
            .ok_or("Cargo node refers to an unknown package")?;
        if package.0 != "defmt-rtt" {
            continue;
        }
        if found {
            return Err("ambiguous RTT implementation".into());
        }
        found = true;
        if package.1 != "1.3.1" {
            return Err("review the changed RTT source before updating the approved version".into());
        }
        if !node.features.iter().any(|name| name == "disable-blocking-mode") {
            return Err("ordinary RTT writes must ignore probe blocking flags".into());
        }
        if node.features.iter().any(|name| name == "drop-on-contention") {
            return Err("IPSR-only ownership is unsafe across cores".into());
        }
    }
    if !found {
        return Err("missing reviewed RTT implementation".into());
    }
    Ok(())
}

/// Conservative Rust source patterns, compiled once for all checked paths.
pub(super) struct Rules {
    /// Explicit potentially blocking call.
    flush: Regex,
    /// Direct or grouped aliases and re-exports.
    import: Regex,
    /// Crate aliases that obscure later operations.
    external: Regex,
}
impl Rules {
    /// Prepare all source guards for one scan.
    ///
    /// The same compiled rules cover qualified calls and disguised imports. See
    /// [`contracts::tests::logging_scan`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/contracts/tests.rs).
    ///
    /// # Errors
    /// Return a parser error for an invalid internal expression.
    pub(super) fn new() -> Result<Self, String> {
        let compile = |expression: &str| Regex::new(expression).map_err(|error| error.to_string());
        Ok(Self {
            flush: compile(r"\bdefmt\s*::\s*flush\b")?,
            import: compile(r"\buse\b[^;]*\bdefmt\b[^;]*;")?,
            external: compile(r"\bextern\s+crate\s+defmt\b")?,
        })
    }

    /// Check one complete UTF-8 Rust `source`.
    /// Return success if no forbidden logging pattern matches.
    ///
    /// Importing the logging crate by alias must fail even without a direct call. See
    /// [`contracts::tests::logging_scan`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/contracts/tests.rs).
    ///
    /// # Errors
    /// Reject explicit blocking calls and imports that could obscure later calls.
    pub(super) fn inspect(
        &self,
        source: &str,
    ) -> Result<(), String> {
        if self.flush.is_match(source) {
            return Err("blocking RTT flush".into());
        }
        if self.import.is_match(source) {
            return Err("expected explicit defmt macro paths".into());
        }
        if self.external.is_match(source) {
            return Err("defmt crate alias".into());
        }
        Ok(())
    }
}

/// Inspect the dashboard, standalone probe and every shared crate under `root`.
///
/// Return the number of Rust source files visited, including tests in source trees.
///
/// A checked source tree spans the firmware and its shared crates. See
/// [`contracts::tests::logging_scan`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/contracts/tests.rs).
///
/// # Errors
/// Reject missing sources, read errors, linked entries, invalid UTF-8 and policy failures.
pub(super) fn sources(root: &Path) -> Result<usize, String> {
    let rules = Rules::new()?;
    let mut directories = vec![root.join("firmware/pico2/src"), root.join("firmware/ble-probe/src")];
    let failure = |error: io::Error| format!("inspect firmware sources: {error}");
    for entry in fs::read_dir(root.join("crates")).map_err(failure)? {
        let path = entry.map_err(failure)?.path();
        if path.join("Cargo.toml").is_file() {
            directories.push(path.join("src"));
        }
    }
    let mut count = 0_usize;
    while let Some(directory) = directories.pop() {
        let metadata = directory.symlink_metadata().map_err(failure)?;
        if !metadata.is_dir() {
            return Err("expected a real source directory".into());
        }
        for item in fs::read_dir(directory).map_err(failure)? {
            let entry = item.map_err(failure)?;
            let kind = entry.file_type().map_err(failure)?;
            let file = entry.path();
            if kind.is_symlink() {
                return Err("linked entry in source policy scan".into());
            }
            if kind.is_dir() {
                directories.push(file);
                continue;
            }
            if file.extension().is_some_and(|suffix| suffix == "rs") {
                let label = file.strip_prefix(root).map_err(|error| error.to_string())?;
                rules
                    .inspect(&text(&file)?)
                    .map_err(|error| format!("{error} in {}", label.display()))?;
                count = count.checked_add(1).ok_or("source count overflow")?;
            }
        }
    }
    Ok(count)
}

/// Verify the firmware graph and source tree at the current repository `root`.
///
/// Return success if both source and resolution checks pass.
///
/// Missing firmware metadata must stop the source and graph check. See
/// [`contracts::tests::unavailable_contract_inputs`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/contracts/tests.rs).
///
/// # Errors
/// Propagate compiler, metadata, source and logging failures.
pub(super) fn check(root: &Path) -> Result<(), String> {
    event(
        "contracts",
        "logging",
        format_args!("resolving all features offline for {ARM}"),
    )?;
    let result = execute(
        Command::new("cargo").current_dir(root.join("firmware")).args([
            "metadata",
            "--locked",
            "--offline",
            "--format-version",
            "1",
            "--all-features",
            "--filter-platform",
            ARM,
        ]),
        "logging",
        120,
        CHANNEL_LIMIT,
        CHANNEL_LIMIT,
    )?;
    metadata(&success(result, "cargo metadata")?)?;
    let count = sources(root)?;
    event(
        "contracts",
        "logging",
        format_args!("verified nonblocking RTT 1.3.1 and multicore ownership across {count} Rust sources"),
    )
}
