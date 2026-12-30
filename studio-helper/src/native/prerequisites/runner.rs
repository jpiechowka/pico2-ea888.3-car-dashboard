//! Independent read-only verification of the dashboard-tools installation written by Setup.
//!
//! The local receipt detects accidental drift. It cannot authenticate a publisher or protect against
//! a user who can replace both executable and receipt.

use core::slice::from_ref;
use std::fs::{self, File};
use std::io::Read as _;
use std::path::{Path, PathBuf};

use dashboard_config_tools::hex_bytes;
use sha2::{Digest as _, Sha256};

use super::{ProcessContext, Value, Version, row, version};
use crate::native::{file_locks, process};

/// Maximum package and source directory entries visited in one check.
const MAX_ENTRIES: usize = 4096;
/// Maximum bytes read per source file.
const FILE_LIMIT: u64 = 4 * 1024 * 1024;
/// Maximum combined bytes of local workspace inputs.
const SOURCE_LIMIT: u64 = 64 * 1024 * 1024;
/// Maximum installed executable bytes.
const TOOL_LIMIT: u64 = 128 * 1024 * 1024;

/// Return the lowercase SHA-256 and length of `file`, reading at most `limit` bytes plus one bounded probe.
///
/// The executable may be much larger than its receipt. See [`receipt_rejects_source_or_binary_drift`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/prerequisites/runner.rs).
///
/// # Errors
/// Return cancellation, read or length failure without publishing a partial digest.
fn digest(
    file: &mut File,
    limit: u64,
) -> Result<(String, u64), String> {
    let mut buffer = [0_u8; 8192];
    let mut count = 0_u64;
    let mut hash = Sha256::new();
    let mut reader = file.take(limit.saturating_add(1));
    loop {
        if process::cancelled() {
            return Err("Installation check cancelled".into());
        }
        let length = reader.read(&mut buffer).map_err(|error| error.to_string())?;
        if length == 0 {
            return Ok((hex_bytes(&hash.finalize()), count));
        }
        count = count.saturating_add(u64::try_from(length).map_err(|error| error.to_string())?);
        if count > limit {
            return Err("Studio tool file exceeds its byte limit".into());
        }
        hash.update(buffer.get(..length).ok_or("Invalid installation read length")?);
    }
}

/// Return every crate input path under `repo`, including non-Rust build inputs and fixtures.
///
/// An added source changes the generated list even when the receipt is untouched. See [`receipt_rejects_source_or_binary_drift`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/prerequisites/runner.rs).
///
/// # Errors
/// Reject unreadable directories, links, non-files and an excessive entry count.
fn inputs(repo: &Path) -> Result<Vec<PathBuf>, String> {
    let mut paths: Vec<_> = [".cargo/config.toml", "Cargo.lock", "Cargo.toml", "rust-toolchain.toml"]
        .map(|name| repo.join(name))
        .into();
    let mut pending = vec![repo.join("crates")];
    let mut count = 0_usize;
    while let Some(folder) = pending.pop() {
        let _owned = file_locks::ancestors(&[folder.join("sentinel")])?;
        for entry in fs::read_dir(&folder).map_err(|error| error.to_string())? {
            let item = entry.map_err(|error| error.to_string())?;
            if matches!(item.file_name().to_str(), Some("target" | ".git" | "__pycache__")) {
                continue;
            }
            count = count.saturating_add(1);
            if count > MAX_ENTRIES || process::cancelled() {
                return Err("Studio source enumeration cancelled or over budget".into());
            }
            let path = item.path();
            let metadata = fs::symlink_metadata(&path).map_err(|error| error.to_string())?;
            if metadata.is_dir() {
                pending.push(path);
            } else if metadata.is_file() {
                paths.push(path);
            } else {
                return Err("Invalid Studio tool source entry".into());
            }
        }
    }
    Ok(paths)
}

/// Return the digest of sorted UTF-8 rows for `repo`, each containing lowercase hash, two spaces, path and LF.
///
/// Relative paths use forward slashes and ordinal UTF-16 order, matching Setup's Windows sort. See [`receipt_rejects_source_or_binary_drift`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/prerequisites/runner.rs).
///
/// # Errors
/// Reject missing inputs, encoding errors, reparse points, cancellation or excessive source data.
fn source_identity(repo: &Path) -> Result<String, String> {
    let paths = inputs(repo)?;
    let _owned = file_locks::ancestors(&paths)?;
    let mut rows = Vec::new();
    let mut total = 0_u64;
    for path in paths {
        let name = path
            .strip_prefix(repo)
            .map_err(|error| error.to_string())?
            .to_str()
            .ok_or("Invalid Studio tool source name")?
            .replace('\\', "/");
        let (hash, size) = digest(&mut file_locks::read_file(&path)?, FILE_LIMIT)?;
        total = total.saturating_add(size);
        if total > SOURCE_LIMIT {
            return Err("Studio source size exceeds its bound".into());
        }
        rows.push((name, hash));
    }
    rows.sort_unstable_by(|left, right| left.0.encode_utf16().cmp(right.0.encode_utf16()));
    let mut manifest = Sha256::new();
    for (name, hash) in rows {
        manifest.update(format!("{hash}  {name}\n"));
    }
    Ok(hex_bytes(&manifest.finalize()))
}

/// Return retained executable and receipt handles for `path` after checking `repo` and the executable bytes.
///
/// The caller pins ancestor directories across this check and the probe. See [`receipt_rejects_source_or_binary_drift`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/prerequisites/runner.rs).
///
/// # Errors
/// Reject malformed receipts, changed sources, empty or changed executables and I/O failures.
fn verified(
    repo: &Path,
    path: &Path,
) -> Result<[File; 2], String> {
    let mut runner = file_locks::read_file(path)?;
    let (binary, length) = digest(&mut runner, TOOL_LIMIT)?;
    if length == 0 {
        return Err("Empty dashboard-tools executable".into());
    }
    let source = source_identity(repo)?;
    let expected = format!("dashboard-tools-v1\n{source}\n{binary}\n");
    let record = file_locks::read_file(&path.with_extension("sha256"))?;
    let actual = file_locks::read_bounded(&record, expected.len(), "Oversize dashboard-tools receipt")?;
    if actual != expected.as_bytes() {
        return Err("Stale or changed dashboard-tools".into());
    }
    Ok([runner, record])
}

/// Pin the installed executable under `repo` and match its receipt against `frozen` sources.
///
/// Return the executable path and extend `locks` with its file, receipt and ancestor handles through admission.
/// See [`snapshot_is_independent_and_detects_input_mutation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/build_input.rs).
///
/// # Errors
/// Reject missing, stale, oversized or relocated inputs before any build subprocess starts.
pub(in crate::native) fn bind(
    repo: &Path,
    frozen: &Path,
    locks: &mut Vec<File>,
) -> Result<PathBuf, String> {
    let path = repo.join("target/configurator-tools/bin/dashboard-tools.exe");
    let parents = file_locks::ancestors(from_ref(&path))?;
    let held = verified(frozen, &path)
        .map_err(|error| format!("Run Studio.ps1 -Setup to refresh dashboard-tools ({error})"))?;
    locks.extend(parents);
    locks.extend(held);
    Ok(path)
}

/// Write a non-executable installation fixture in `repo` and return its path for hold and drift checks.
///
/// # Errors
/// Return fixture I/O and source identity failures without starting a subprocess.
#[cfg(all(test, windows))]
pub(in crate::native) fn fixture(repo: &Path) -> Result<PathBuf, String> {
    use crate::native::build_input;
    let bin = repo.join("target/configurator-tools/bin");
    fs::create_dir_all(&bin).map_err(|error| error.to_string())?;
    let program = bin.join("dashboard-tools.exe");
    let bytes = b"immutable fixture, never executed";
    let source = source_identity(repo)?;
    let binary = build_input::digest(bytes);
    fs::write(&program, bytes).map_err(|error| error.to_string())?;
    fs::write(
        program.with_extension("sha256"),
        format!("dashboard-tools-v1\n{source}\n{binary}\n"),
    )
    .map_err(|error| error.to_string())?;
    Ok(program)
}

/// Append the required dashboard-tools row to `rows` for `repo`, using `process` only for a verified executable.
///
/// Missing tools trigger no launch. See [`missing_tools_are_individually_reported`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/tests/prerequisites_cli.rs).
pub(super) fn check(
    process: &mut ProcessContext,
    rows: &mut Vec<Value>,
    repo: &Path,
) {
    let path = repo.join("target/configurator-tools/bin/dashboard-tools.exe");
    let spec = Version {
        id: "dashboard_tools",
        args: &["--version"],
        expected: r#"{"dashboard-tools":"0.1.0"}"#,
        setup: "Run configurator/Studio.ps1 -Setup to rebuild dashboard-tools and its receipt",
    };
    if !path.is_file() {
        version(process, rows, spec, None, repo);
        return;
    }
    let evidence =
        file_locks::ancestors(from_ref(&path)).and_then(|parents| verified(repo, &path).map(|file| (parents, file)));
    match evidence {
        Ok(_held) => version(process, rows, spec, Some(&path), repo),
        Err(error) => row(rows, spec.id, "incompatible", error, spec.setup, true),
    }
}

#[cfg(test)]
mod tests {
    //! Installation receipts must track the actual files, independent of modification times.
    use std::env::temp_dir;
    use std::fs;

    use super::{file_locks, source_identity, verified};
    use crate::fixture_checks::{Checked as _, check};
    use crate::native::build_input::digest;
    use crate::native::random_hex;

    /// Same-size edits, missing or additional sources and malformed receipts must fail before execution.
    ///
    /// # Errors
    /// Return fixture, digest, drift detection or cleanup failures.
    #[test]
    fn receipt_rejects_source_or_binary_drift() -> Result<(), String> {
        let root = temp_dir().join(format!("studio-tools-{}", random_hex::<12>()?));
        let directories = [
            root.clone(),
            root.join(".cargo"),
            root.join("crates"),
            root.join("crates/tool"),
            root.join("crates/tool/src"),
        ];
        for directory in &directories {
            file_locks::create_exclusive(directory).checked()?;
        }
        let files = [
            ".cargo/config.toml",
            "Cargo.lock",
            "Cargo.toml",
            "rust-toolchain.toml",
            "crates/tool/Cargo.toml",
            "crates/tool/build.rs",
            "crates/tool/lookup.bin",
            "crates/tool/src/palette.json",
            "crates/tool/src/main.rs",
        ]
        .map(|name| root.join(name));
        for file in &files {
            fs::write(file, b"original").checked()?;
        }
        let program = root.join("dashboard-tools.exe");
        let record = program.with_extension("sha256");
        fs::write(&program, b"original").checked()?;
        let source = source_identity(&root)?;
        let binary = digest(b"original");
        fs::write(&record, format!("dashboard-tools-v1\n{source}\n{binary}\n")).checked()?;
        drop(verified(&root, &program)?);
        for file in files.iter().chain([&program]) {
            fs::write(file, b"modified").checked()?;
            check!(verified(&root, &program).is_err());
            fs::write(file, b"original").checked()?;
        }
        let added = root.join("crates/tool/src/new.rs");
        fs::write(&added, b"new").checked()?;
        check!(verified(&root, &program).is_err());
        fs::remove_file(added).checked()?;
        drop(verified(&root, &program)?);
        fs::write(&record, b"invalid").checked()?;
        check!(verified(&root, &program).is_err());
        for file in files.into_iter().chain([program, record]) {
            fs::remove_file(file).checked()?;
        }
        for directory in directories.into_iter().rev() {
            fs::remove_dir(directory).checked()?;
        }
        Ok(())
    }
}
