//! Snapshot inputs common to the utility builder and its independent reader.
use alloc::collections::BTreeMap;
use core::fmt::Write as _;
use std::fs;
use std::path::Path;

use crate::{files, sha};

/// Recursed inputs. Skip build and cache components only below each watched tree.
const ROOTS: [&str; 7] = [
    "firmware/ble-probe",
    "firmware/pico2/src",
    "firmware/vendor",
    "crates",
    "firmware/.cargo",
    "firmware/scripts",
    "host/scripts",
];
/// Ancillary files outside the recursive roots, identical to the schema-2 producer.
const FILES: [&str; 13] = [
    "Cargo.toml",
    ".cargo/config.toml",
    "Cargo.lock",
    "rust-toolchain.toml",
    "firmware/Cargo.toml",
    "firmware/Cargo.lock",
    "firmware/rust-toolchain.toml",
    "firmware/pico2/Cargo.toml",
    "firmware/pico2/build.rs",
    "firmware/pico2/build_support.rs",
    "firmware/pico2/defmt_checks.rs",
    "firmware/pico2/memory.x",
    "firmware/pico2/rp235x_riscv.x",
];

/// Collect `path` under `repo` into `out`. Return success for a bounded, ordinary tree.
///
/// An ancestor named target cannot hide changes within the watched source tree. See
/// [`ancestor`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/probe/source.rs).
///
/// # Errors
/// Return traversal, encoding, symlink, entry count, size or duplicate errors.
fn collect(
    repo: &Path,
    path: &Path,
    out: &mut BTreeMap<String, String>,
) -> Result<(), String> {
    let relative = path.strip_prefix(repo).map_err(|error| error.to_string())?;
    if relative.components().count() > 64 || relative.as_os_str().len() > 4096 {
        return Err("source depth or path bound".into());
    }
    let metadata = path
        .symlink_metadata()
        .map_err(|error| format!("source metadata: {error}"))?;
    if metadata.is_dir() {
        for result in fs::read_dir(path).map_err(|error| format!("source listing: {error}"))? {
            let entry = result.map_err(|error| format!("source entry: {error}"))?;
            if !matches!(entry.file_name().to_str(), Some("target" | ".git" | "__pycache__")) {
                collect(repo, &entry.path(), out)?;
            }
        }
    } else if metadata.is_file() {
        if out.len() >= 20000 {
            return Err("source inventory bound".into());
        }
        let name = relative.to_str().ok_or("non-UTF8 source path")?.replace('\\', "/");
        let bytes = files::read(path, 32 * 1024 * 1024, "source member")?;
        if out.insert(name, sha(&bytes)).is_some() {
            return Err("duplicate source path".into());
        }
    } else {
        return Err("unsupported source entry".into());
    }
    Ok(())
}

/// Return a complete source map for `repo`. Hash raw working bytes, including line endings.
///
/// Changing one watched file invalidates an otherwise complete source manifest. See
/// [`stale_manifest_before_image_io`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/probe/source.rs).
///
/// # Errors
/// Return any inaccessible required file or ambiguous snapshot member.
pub(super) fn snapshot(repo: &Path) -> Result<BTreeMap<String, String>, String> {
    let mut files = BTreeMap::new();
    for path in FILES.into_iter().chain(ROOTS) {
        collect(repo, &repo.join(path), &mut files)?;
    }
    Ok(files)
}

/// Return the SHA-256 of sorted ASCII-escaped compact JSON for `sources`. Schema 2 hashes
/// supplementary characters as pairs of escaped UTF-16 code units.
///
/// A supplementary character in a path uses the same escaped spelling as the archived manifest. See
/// [`escaped_paths`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/probe/source.rs).
///
/// # Errors
/// Return a serialization or formatting failure.
pub(super) fn digest(sources: &BTreeMap<String, String>) -> Result<String, String> {
    let raw = serde_json::to_string(sources).map_err(|error| error.to_string())?;
    let mut encoded = String::new();
    for unit in raw.encode_utf16() {
        if unit < 127 {
            encoded.push(char::from(u8::try_from(unit).map_err(|error| error.to_string())?));
        } else {
            write!(encoded, "\\u{unit:04x}").map_err(|error| error.to_string())?;
        }
    }
    Ok(sha(encoded.as_bytes()))
}

#[cfg(test)]
mod tests {
    //! Canonical source identity across encodings and nested output directories.
    use alloc::collections::BTreeMap;
    use std::fs;

    use super::{collect, digest};
    use crate::checks::{Checked as _, check, check_eq};
    use crate::sha;

    /// Return any mismatch against an independently encoded edge case.
    ///
    /// # Errors
    /// Return serialization or comparison failure.
    #[test]
    fn escaped_paths() -> Result<(), String> {
        let map = BTreeMap::from([(String::from("a\u{1f4c1}\u{7f}"), "a".repeat(64))]);
        let raw = format!(r#"{{"a\ud83d\udcc1\u007f":"{}"}}"#, "a".repeat(64));
        check_eq!(digest(&map)?, sha(raw.as_bytes()));
        Ok(())
    }
    /// Return any failure to detect changed source under an ignored-name ancestor.
    ///
    /// # Errors
    /// Return file errors or incorrect exclusions.
    #[test]
    fn ancestor() -> Result<(), String> {
        let dir = tempfile::tempdir().checked()?;
        let root = dir.path().join("target/crates");
        fs::create_dir_all(root.join("target")).checked()?;
        fs::write(root.join("target/ignore"), "build").checked()?;
        let path = root.join("main.rs");
        fs::write(&path, "first").checked()?;
        let mut before = BTreeMap::new();
        let mut after = BTreeMap::new();
        collect(dir.path(), &root, &mut before)?;
        fs::write(&path, "second").checked()?;
        collect(dir.path(), &root, &mut after)?;
        check_eq!(before.len(), 1_usize);
        check!(before != after);
        dir.close().checked()
    }

    /// Recompute a complete utility manifest and reject one changed source before opening either image.
    ///
    /// # Errors
    /// Return missing evidence, unexpected gate status or admission of a stale source identity.
    #[test]
    fn stale_manifest_before_image_io() -> Result<(), String> {
        use serde_json::json;

        use super::{FILES, ROOTS, snapshot};
        use crate::probe::{GATE, TARGET, full, manifest_digest};

        let folder = tempfile::tempdir().checked()?;
        let root = folder.path();
        for directory in ROOTS {
            fs::create_dir_all(root.join(directory)).checked()?;
        }
        for name in FILES {
            let path = root.join(name);
            fs::create_dir_all(path.parent().checked()?).checked()?;
            fs::write(&path, name.as_bytes()).checked()?;
        }
        let source = root.join("firmware/ble-probe/main.rs");
        fs::write(&source, b"first").checked()?;
        let entries = snapshot(root)?;
        check_eq!(entries.get("firmware/ble-probe/main.rs"), Some(&sha(b"first")));
        let identity = digest(&entries)?;
        let manifest = json!({"gate":GATE,"target":TARGET,"tool":"ble-probe","target_cpu":"cortex-m33","schema":2_u8,
            "sources":entries,"source_digest":identity,"elf_sha256":sha(b"ELF"),"uf2_sha256":sha(b"UF2")});
        check_eq!(manifest_digest(root, &manifest)?, identity);
        let path = root.join("capture.json");
        fs::write(&path, serde_json::to_vec(&manifest).checked()?).checked()?;
        fs::write(&source, b"second").checked()?;
        check!(
            full(root, &root.join("missing.elf"), &root.join("missing.uf2"), &path)
                .is_err_and(|message| message.contains("source changed"))
        );
        fs::write(&path, br#"{"schema":1,"schema":2}"#).checked()?;
        check!(
            full(root, &root.join("missing.elf"), &root.join("missing.uf2"), &path)
                .is_err_and(|message| message.contains("duplicate"))
        );
        Ok(())
    }
}
