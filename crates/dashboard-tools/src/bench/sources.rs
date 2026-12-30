//! Portable source inventories shared by host and target capture commands.
use alloc::collections::{BTreeMap, BTreeSet};
use core::iter::once;
use std::fs;
use std::path::{Path, PathBuf};

use dashboard_provenance::{ENTRY_LIMIT, TOTAL_LIMIT};

use super::{BENCH, BUILD, NATIVE, read, relative};

/// Return a canonical UTF-8 repository-relative path for `path` beneath `root`.
///
/// A nested non-Rust input must appear under its portable repository-relative name. See
/// [`portable_source_inventory`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/bench/tests.rs).
///
/// # Errors
/// Reject noncanonical or nonportable paths without disclosing their contents.
pub(crate) fn key(
    root: &Path,
    path: &Path,
) -> Result<String, String> {
    let local = path.strip_prefix(root).map_err(|error| error.to_string())?;
    let text = local.to_str().ok_or("non-UTF8 benchmark path")?;
    if !cfg!(windows) && text.contains('\\') {
        return Err("nonportable source separator".into());
    }
    let normalized = text.replace('\\', "/");
    relative(&normalized)?;
    Ok(normalized)
}

/// Return immediate children of `path` under the shared inventory limit.
///
/// A nested non-Rust input must appear under its portable repository-relative name. See
/// [`portable_source_inventory`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/bench/tests.rs).
///
/// # Errors
/// Reject unreadable or linked directories, excessive fanout or failed directory enumeration.
pub(crate) fn entries(path: &Path) -> Result<Vec<PathBuf>, String> {
    let meta = path
        .symlink_metadata()
        .map_err(|error| format!("benchmark directory: {error}"))?;
    if !meta.is_dir() {
        return Err("expected ordinary benchmark directory".into());
    }
    let mut paths = Vec::new();
    for entry in fs::read_dir(path).map_err(|error| format!("benchmark entries: {error}"))? {
        if paths.len() >= ENTRY_LIMIT {
            return Err("benchmark directory entry limit".into());
        }
        paths.push(entry.map_err(|error| format!("benchmark entry: {error}"))?.path());
    }
    Ok(paths)
}

/// Return all ordinary files below `tree` in stable relative order, including non-Rust fixtures.
///
/// A nested non-Rust input must appear under its portable repository-relative name. See
/// [`portable_source_inventory`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/bench/tests.rs).
///
/// # Errors
/// Reject links, special files, filesystem errors and excessive path depth, length or file count.
pub(super) fn tree_files(tree: &Path) -> Result<BTreeSet<String>, String> { matching(tree, "") }

/// Return the regular files under `tree` with `suffix`, traversing unrelated Criterion outputs without retaining them.
///
/// The selected run must include its Criterion samples without taking another run's files. See
/// [`fresh_samples_and_repeat_restore`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/bench/tests.rs).
///
/// # Errors
/// Reject links, excessive depth, more than one million directory entries or excessive matching files.
pub(super) fn matching(
    tree: &Path,
    suffix: &str,
) -> Result<BTreeSet<String>, String> {
    let mut files = BTreeSet::new();
    let mut pending = vec![tree.to_owned()];
    let mut remaining = 1_000_000_usize;
    while let Some(directory) = pending.pop() {
        for path in entries(&directory)? {
            remaining = remaining.checked_sub(1).ok_or("benchmark tree entry limit")?;
            let name = key(tree, &path)?;
            if name.split('/').count() > 64 {
                return Err("benchmark path depth limit".into());
            }
            let meta = path
                .symlink_metadata()
                .map_err(|error| format!("benchmark file type: {error}"))?;
            if meta.is_dir() {
                pending.push(path);
            } else {
                if !meta.is_file() {
                    return Err("unsupported benchmark input".into());
                }
                if name.ends_with(suffix) && (files.len() >= ENTRY_LIMIT || !files.insert(name)) {
                    return Err("duplicate or excessive benchmark input".into());
                }
            }
        }
    }
    Ok(files)
}

/// Add every ordinary source under `name` within `root` to `paths`, preserving directory prefixes.
///
/// A nested non-Rust input must appear under its portable repository-relative name. See
/// [`portable_source_inventory`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/bench/tests.rs).
///
/// # Errors
/// Return invalid path, tree traversal or duplicate-entry errors.
fn add_tree(
    root: &Path,
    name: &str,
    paths: &mut BTreeSet<String>,
) -> Result<(), String> {
    for item in tree_files(&root.join(name))? {
        if paths.len() >= ENTRY_LIMIT || !paths.insert(format!("{name}/{item}")) {
            return Err("duplicate or excessive benchmark source".into());
        }
    }
    Ok(())
}

/// Return canonical POSIX source names under `root`, including root manifests/configuration and each shared
/// crate's root files and complete source tree.
///
/// A nested non-Rust input must appear under its portable repository-relative name. See
/// [`portable_source_inventory`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/bench/tests.rs).
///
/// # Errors
/// Reject missing required inputs, linked or nonportable names, excessive inventories or traversal failures.
pub(crate) fn shared_inputs(root: &Path) -> Result<BTreeSet<String>, String> {
    let mut paths = BTreeSet::new();
    for name in ["Cargo.toml", "Cargo.lock", "rust-toolchain.toml", ".cargo/config.toml"] {
        if !root.join(name).is_file() || !paths.insert(name.to_owned()) {
            return Err(format!("missing shared benchmark input {name}"));
        }
    }
    for directory in entries(&root.join("crates"))? {
        if directory.join("Cargo.toml").is_file() {
            for path in entries(&directory)? {
                let info = path
                    .symlink_metadata()
                    .map_err(|error| format!("crate entry: {error}"))?;
                if !info.is_dir() && (!info.is_file() || !paths.insert(key(root, &path)?)) {
                    return Err("invalid top-level crate input".into());
                }
            }
            let name = key(root, &directory.join("src"))?;
            add_tree(root, &name, &mut paths)?;
        }
    }
    Ok(paths)
}

/// Return the exact pre- or post-run input bytes at `root`, including local patched dependencies.
///
/// All mandatory native producer and workload inputs must retain their exact file contents. See
/// [`native_snapshot_and_host_probes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/bench/tests.rs).
///
/// # Errors
/// Reject missing, oversized or inaccessible inventory members. Callers must compare before and after the run.
pub(super) fn snapshot(root: &Path) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let mut paths = shared_inputs(root)?;
    for name in [
        "host/benches",
        "host/src",
        "firmware/pico2/src",
        "firmware/vendor/embassy-rp/src",
        "firmware/vendor/trouble-host/src",
        "firmware/vendor/bt-hci/src",
    ] {
        add_tree(root, name, &mut paths)?;
    }
    for base in [
        "host",
        "firmware",
        "firmware/pico2",
        "firmware/vendor/embassy-rp",
        "firmware/vendor/trouble-host",
        "firmware/vendor/bt-hci",
    ] {
        for input in [
            "Cargo.toml",
            "Cargo.lock",
            "rust-toolchain.toml",
            "build.rs",
            "build_support.rs",
            "defmt_checks.rs",
            ".cargo/config.toml",
            "memory.x",
        ] {
            let name = format!("{base}/{input}");
            if root
                .join(&name)
                .try_exists()
                .map_err(|error| format!("inspect build input: {error}"))?
                && !paths.insert(name)
            {
                return Err("duplicate benchmark build input".into());
            }
        }
    }
    if paths.len() > ENTRY_LIMIT || once(BENCH).chain(BUILD).chain(NATIVE).any(|name| !paths.contains(name)) {
        return Err("incomplete or excessive benchmark input set".into());
    }
    load(root, paths)
}

/// Return the exact source bytes for the checked relative `paths` below `root`.
///
/// All mandatory native producer and workload inputs must retain their exact file contents. See
/// [`native_snapshot_and_host_probes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/bench/tests.rs).
///
/// # Errors
/// Return size, I/O and identity failures.
pub(crate) fn load(
    root: &Path,
    paths: BTreeSet<String>,
) -> Result<BTreeMap<String, Vec<u8>>, String> {
    if paths.is_empty() || paths.len() > ENTRY_LIMIT {
        return Err("invalid snapshot extent".into());
    }
    let mut sources = BTreeMap::new();
    let mut total = 0_u64;
    for name in paths {
        let contents = read(root, &name)?;
        total = total
            .checked_add(u64::try_from(contents.len()).map_err(|error| error.to_string())?)
            .filter(|&value| value <= TOTAL_LIMIT)
            .ok_or("benchmark input bytes exceed limit")?;
        if sources.insert(name, contents).is_some() {
            return Err("duplicate benchmark input".into());
        }
    }
    Ok(sources)
}
