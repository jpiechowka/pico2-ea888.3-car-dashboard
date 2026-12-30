//! Shared local file boundaries for evidence generation. No device I/O.
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};

use dashboard_config_tools::read_bounded;
use serde::Serialize;

/// Return `path` bytes for `role` within `limit` bytes.
///
/// An oversized report and a second write cannot replace the original bytes. See
/// [`exclusive`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/files.rs).
///
/// # Errors
/// Return a read or extent error without echoing private data.
pub(crate) fn read(
    path: &Path,
    limit: usize,
    role: &str,
) -> Result<Vec<u8>, String> {
    read_bounded(path, limit).map_err(|error| format!("{role} read (limit={limit}): {error}"))
}

/// Exclusively publish `bytes` at `path`, returning success after sync and independent readback.
///
/// An oversized report and a second write cannot replace the original bytes. See
/// [`exclusive`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/files.rs).
///
/// # Errors
/// Return any I/O or content mismatch. Leave existing paths untouched. Failure after creation
/// can leave an incomplete output that must not be trusted or reused as an attempt.
pub(crate) fn create(
    path: &Path,
    bytes: &[u8],
) -> Result<(), String> {
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(path)
        .map_err(|err| format!("create new output: {err}"))?;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|err| format!("persist new output: {err}"))?;
    drop(file);
    if read(path, bytes.len(), "output verification")? != bytes {
        return Err("output changed during publication".into());
    }
    Ok(())
}

/// Serialize `record` within `limit` bytes and return success after publishing at a new `path`.
///
/// An oversized report and a second write cannot replace the original bytes. See
/// [`exclusive`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/files.rs).
///
/// # Errors
/// Return serialization, size or publication failures.
pub(crate) fn json<T>(
    path: &Path,
    record: &T,
    limit: usize,
) -> Result<(), String>
where
    T: Serialize,
{
    let bytes = serde_json::to_vec_pretty(record).map_err(|error| format!("serialize report: {error}"))?;
    if bytes.len() > limit {
        return Err("report exceeds byte limit".into());
    }
    create(path, &bytes)
}

/// Return the verified source root, accepting explicit `root` for a frozen checkout.
///
/// Every mandatory toolchain, manifest and configuration path must be present in the checkout. See
/// [`complete_project_root`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/files.rs).
///
/// # Errors
/// Return an error if the requested checkout is missing, unresolvable or incomplete.
pub(crate) fn repo(root: &Path) -> Result<PathBuf, String> {
    for name in [
        "Cargo.toml",
        "Cargo.lock",
        "firmware/.cargo/config.toml",
        "firmware/rust-toolchain.toml",
    ] {
        if !root.join(name).is_file() {
            return Err(format!("invalid project root, missing {name}"));
        }
    }
    fs::canonicalize(root).map_err(|err| format!("repository resolution: {err}"))
}

#[cfg(test)]
mod tests {
    //! Initial creation and replacement protection.
    use super::{create, json, read};
    use crate::checks::{Checked as _, check, check_eq};
    /// Return a fixture mismatch for overwritten, oversized or altered files.
    ///
    /// # Errors
    /// Return a filesystem or contract error.
    #[test]
    fn exclusive() -> Result<(), String> {
        let dir = tempfile::tempdir().checked()?;
        let path = dir.path().join("evidence");
        check!(json(&path, &true, 3).is_err());
        create(&path, b"first")?;
        check!(create(&path, b"second").is_err());
        check!(read(&path, 4, "fixture").is_err());
        check_eq!(read(&path, 5, "fixture")?, b"first");
        dir.close().checked()
    }

    /// Resolve a complete checkout and reject every missing mandatory file individually.
    ///
    /// # Errors
    /// Return setup, path resolution or unexpected validation failures.
    #[test]
    fn complete_project_root() -> Result<(), String> {
        use std::fs;

        use super::repo;
        let dir = tempfile::tempdir().checked()?;
        let root = dir.path();
        fs::create_dir_all(root.join("firmware/.cargo")).checked()?;
        let inputs = [
            "Cargo.toml",
            "Cargo.lock",
            "firmware/.cargo/config.toml",
            "firmware/rust-toolchain.toml",
        ];
        for path in inputs {
            create(&root.join(path), b"fixture")?;
        }
        check_eq!(repo(root)?, root.canonicalize().checked()?);
        for path in inputs {
            let file = root.join(path);
            fs::remove_file(&file).checked()?;
            check!(repo(root).is_err_and(|error| error.contains(path)));
            create(&file, b"fixture")?;
        }
        Ok(())
    }
}
