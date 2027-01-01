//! Git-defined source scope, inherited build settings and reviewed upstream identity.
use alloc::collections::{BTreeMap, BTreeSet};
use core::time::Duration;
use std::env;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;

use dashboard_config_tools::hex_bytes;
use dashboard_runner::{Options, run_bounded};
use sha2::{Digest as _, Sha256};

use super::{flags, inspect, read, registry};

/// Limit on NUL-delimited input from Git.
const LIST_LIMIT: usize = 8 * 1024 * 1024;

/// Every reviewed upstream crate's exact digest of path and content for all files containing findings.
/// The inputs come from archive comparisons. New or changed sites still require explicit review.
pub(crate) const VENDOR_DIGESTS: [(&str, &str); 4] = [
    (
        "bt-hci",
        "d3b2efd43d81ba6513f7a3be789448082054ffc1dff65ddf5f3c44d0c4562982",
    ),
    (
        "cyw43",
        // Contiguous TX changed bluetooth.rs. Both upstream unused-method
        // annotations still attach to bt_set_awake and bt_set_intr.
        "bc9da8d568bdcaf18b305d26977b1a3227d2c202745abc2a69c3a69517aae92d",
    ),
    (
        "embassy-rp",
        "d53f31012c3ffd5c86ed2e2e34ae3f2f7dd7bb3ffdc71a02ab009918dabdd769",
    ),
    (
        "trouble-host",
        "b66215f0a239fe24a201d6710bd3e3590c1e732b7979ce6c70dcd88ec525a865",
    ),
];

/// Return whether the filename `base` must be inspected. Include extensionless scripts and editor configuration.
///
/// Extra Rust files in nested and vendor directories enter the same audit.
/// See [`suppressions::tests::discovery`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
fn selected(base: &str) -> bool {
    let lowercase = base.to_lowercase();
    Path::new(base).extension().is_none_or(OsStr::is_empty)
        || [
            "rs",
            "toml",
            "toml.orig",
            "md",
            "mdx",
            "markdown",
            "py",
            "ps1",
            "psm1",
            "yml",
            "yaml",
            "sh",
            "bash",
            "zsh",
            "fish",
            "cmd",
            "bat",
            "in",
            "txt",
            "tmpl",
            "template",
            "jinja",
            "jinja2",
            "j2",
            "hbs",
            "tera",
            "inc",
            "env",
            "mk",
            "cmake",
            "js",
            "cjs",
            "mjs",
            "ts",
            "code-workspace",
        ]
        .iter()
        .any(|suffix| {
            lowercase
                .strip_suffix(suffix)
                .is_some_and(|prefix| prefix.ends_with('.'))
        })
        || matches!(base, "settings.json" | "tasks.json" | "package.json")
}

/// Return canonical in-tree source paths from Git's `listing` relative to canonical `root`.
///
/// Traversal, missing files and incomplete Git records fail before the source scan.
/// See [`suppressions::tests::discovery`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
///
/// # Errors
/// Reject malformed, oversized, missing, linked, nonportable or escaping paths and incomplete scope.
pub(super) fn select(
    root: &Path,
    listing: &[u8],
) -> Result<BTreeSet<PathBuf>, String> {
    if listing.len() > LIST_LIMIT {
        return Err("oversized suppression inventory".into());
    }
    let bytes = listing.strip_suffix(&[0]).ok_or("invalid suppression inventory")?;
    let text = str::from_utf8(bytes).map_err(|error| error.to_string())?;
    let mut files = BTreeSet::new();
    for (index, name) in text.split('\0').enumerate() {
        if index >= 0x0001_0000 {
            return Err("suppression inventory exceeds 65536 paths".into());
        }
        if name.contains(['\\', ':'])
            || name.bytes().any(|byte| byte < 32)
            || name.split('/').any(|part| matches!(part, "" | "." | ".."))
        {
            return Err("invalid source path".into());
        }
        let base = name.rsplit('/').next().ok_or("missing source path")?;
        if !selected(base) {
            continue;
        }
        let path = root.join(name);
        if !path.symlink_metadata().is_ok_and(|info| info.is_file())
            || !path.canonicalize().is_ok_and(|absolute| absolute.starts_with(root))
        {
            return Err(format!("source is missing or outside the repository: {name}"));
        }
        let _added = files.insert(path);
    }
    if !files.contains(&root.join("Cargo.toml"))
        || !files
            .iter()
            .any(|path| path.extension().is_some_and(|suffix| suffix == "rs"))
    {
        return Err("missing Rust or Cargo inventory".into());
    }
    Ok(files)
}

/// Return inherited settings affecting the selected `files`, workspace `root` and Cargo `home`.
///
/// Workspace ancestors and a separate Cargo home can both supply inherited settings.
/// See [`suppressions::tests::discovery`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
///
/// # Errors
/// Reject inaccessible candidate files rather than reporting them absent.
pub(super) fn inherited(
    root: &Path,
    files: &BTreeSet<PathBuf>,
    home: &Path,
) -> Result<BTreeSet<PathBuf>, String> {
    let mut ancestors: BTreeSet<_> = root.ancestors().collect();
    for path in files
        .iter()
        .filter(|path| path.file_name().is_some_and(|name| name == "Cargo.toml"))
    {
        ancestors.extend(path.ancestors().skip(1));
    }
    let mut candidates = BTreeSet::new();
    for directory in ancestors {
        for name in [
            ".cargo/config",
            ".cargo/config.toml",
            "clippy.toml",
            ".clippy.toml",
            "rustfmt.toml",
            ".rustfmt.toml",
        ] {
            let _new = candidates.insert(directory.join(name));
        }
    }
    for name in ["config", "config.toml"] {
        let _new = candidates.insert(home.join(name));
    }
    let mut found = BTreeSet::new();
    for path in candidates {
        if path
            .try_exists()
            .map_err(|error| format!("inherited config: {}", error.kind()))?
            && path.is_file()
        {
            let _new = found.insert(path);
        }
    }
    Ok(found)
}

/// Resolve the POSIX name of `path` under `root`, redacting inherited paths. Return whether it is internal.
///
/// An external Cargo warning setting still reports its policy violation.
/// See [`suppressions::tests::discovery`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
///
/// # Errors
/// Reject configuration names that cannot be represented in UTF-8.
fn display(
    root: &Path,
    path: &Path,
) -> Result<(String, bool), String> {
    if let Ok(relative) = path.strip_prefix(root) {
        Ok((relative.to_str().ok_or("non-UTF8 input")?.replace('\\', "/"), true))
    } else {
        let key = path
            .file_name()
            .and_then(OsStr::to_str)
            .ok_or("invalid inherited filename")?;
        Ok((format!("inherited {key}"), false))
    }
}

/// Return per-site failures from `files` under `root`, consuming `reviewed` exactly once per authorized site.
///
/// A new upstream finding invalidates the previously reviewed aggregate.
/// See [`suppressions::tests::vendor_changes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
///
/// # Errors
/// Return invalid path metadata or internal ownership errors. Individual file failures stay visible in the report.
pub(super) fn check(
    root: &Path,
    files: &BTreeSet<PathBuf>,
    mut reviewed: BTreeMap<String, String>,
) -> Result<Vec<String>, String> {
    let mut report = Vec::new();
    if !files.contains(&root.join("LINT_POLICY.md")) {
        report.push("LINT_POLICY.md: missing exception registry".to_owned());
    }
    let mut hashes = BTreeMap::from(VENDOR_DIGESTS.map(|(name, _)| (name, (Sha256::new(), Vec::new()))));
    let mut ordered: Vec<_> = files.iter().collect();
    ordered.sort_by_cached_key(|path| path.to_string_lossy().replace('\\', "/"));
    for path in ordered {
        let (name, internal) = display(root, path)?;
        let result = read(path).and_then(|text| {
            let mut issues = inspect(path, &text)?;
            if internal && super::is_rust(&name) {
                registry::review(&name, &text, &mut issues, &mut reviewed)?;
            }
            Ok((text, issues))
        });
        let (text, issues) = match result {
            Ok(data) => data,
            Err(error) => {
                let reason = if internal {
                    error.as_str()
                } else {
                    "configuration error"
                };
                report.push(format!("{name}: audit failed: {reason}"));
                continue;
            }
        };
        if issues.is_empty() {
            continue;
        }
        let entries = issues
            .into_iter()
            .map(|issue| format!("{name}:{}: {}", issue.line, issue.message));
        if let Some((package, _)) = name
            .strip_prefix("firmware/vendor/")
            .and_then(|tail| tail.split_once('/'))
            && let Some(state) = hashes.get_mut(package)
        {
            state.0.update(name.as_bytes());
            state.0.update([0_u8]);
            state.0.update(Sha256::digest(text.as_bytes()));
            state.1.extend(entries);
        } else {
            report.extend(entries);
        }
    }
    for ident in reviewed.keys() {
        report.push(format!("{ident}: stale registered Clippy expectation"));
    }
    for (package, expected) in VENDOR_DIGESTS {
        let (hash, records) = hashes.remove(package).ok_or("missing vendor aggregate")?;
        if hex_bytes(&hash.finalize()) != expected
            && root
                .join("firmware/vendor")
                .join(package)
                .try_exists()
                .map_err(|error| error.to_string())?
        {
            report.push(format!(
                "firmware/vendor/{package}: upstream attribute evidence changed"
            ));
            report.extend(records);
        }
    }
    Ok(report)
}

/// Return all suppression findings for `root`, including new files, inherited settings and ambient environment.
///
/// A fresh Git repository exposes an untracked violation while both reviewed sites remain valid.
/// See [`suppressions::tests::untracked_mutation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
///
/// # Errors
/// Reject Git enumeration failures, invalid policy records, uninspectable inputs and partial inventories.
pub(crate) fn audit(root: &Path) -> Result<Vec<String>, String> {
    let canonical = root.canonicalize().map_err(|error| error.to_string())?;
    let listing = run_bounded(
        Command::new("git").current_dir(&canonical).args([
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ]),
        Options {
            timeout: Duration::from_secs(30),
            stdout_limit: LIST_LIMIT,
            stderr_limit: 0x0001_0000,
            ..Options::default()
        },
    )
    .map_err(|error| format!("cannot enumerate suppression audit inputs: {error}"))?;
    if !listing.status.success() {
        return Err("cannot enumerate suppression audit inputs".into());
    }
    let mut files = select(&canonical, &listing.stdout)?;
    let home = env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| env::home_dir().map(|path| path.join(".cargo")))
        .ok_or("missing Cargo home")?;
    let controls = inherited(&canonical, &files, &home)?;
    files.extend(controls);
    let mut report = Vec::new();
    for (key, value) in env::vars_os() {
        if let Some(name) = key.to_str() {
            report.extend(flags::environment(name, &value.to_string_lossy())?);
        }
    }
    report.extend(check(&canonical, &files, registry::approvals(&canonical)?)?);
    Ok(report)
}
