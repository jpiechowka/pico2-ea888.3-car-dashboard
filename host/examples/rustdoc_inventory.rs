#![feature(
    marked_unchecked_type_aliases,
    multiple_supertrait_upcastable,
    must_not_suspend,
    non_exhaustive_omitted_patterns_lint,
    strict_provenance_lints,
    supertrait_item_shadowing,
    unqualified_local_imports
)]
#![cfg_attr(doc, feature(rustdoc_missing_doc_code_examples))]
#![cfg_attr(doc, deny(rustdoc::missing_doc_code_examples))]
#![doc(test(attr(deny(warnings))))]
#![deny(unsafe_code)]
//! Source-level Rust documentation inventory, including cfg-disabled/private items.
//!
//! Run from `host/` with `cargo run --example rustdoc_inventory -- ..`.
//! This checks documentation structure, not the truth of prose or macro expansion;
//! supported-target rustdoc builds and semantic review remain separate gates.

#[path = "rustdoc_inventory/mod.rs"]
pub mod rustdoc_inventory;

extern crate alloc;
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod fixture_checks;
use alloc::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{Read as _, Write as _};
use std::path::{Component, Path};
use std::process::{Command, ExitCode, Stdio};
use std::{env, io};

/// Maximum Git path-list bytes admitted before terminating the listing process.
const MAX_LIST_BYTES: u64 = 2 * 1024 * 1024;
/// Maximum UTF-8 source size admitted per file, in bytes.
const MAX_SOURCE_BYTES: u64 = 4 * 1024 * 1024;

/// Inventory CLI entry; returns failure for input/I/O errors or requested gaps.
///
/// One root path is required; `--check` additionally fails on uncovered contracts.
/// JSON is written only after the complete source inventory parses successfully.
fn main() -> ExitCode {
    match run() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("rustdoc inventory: {error}");
            ExitCode::from(2)
        }
    }
}

/// Consume CLI arguments and emit JSON; returns true when the requested gate passes.
///
/// # Errors
/// Errors retain path context. No source files, devices or Git objects are changed.
fn run() -> Result<bool, String> {
    let mut args = env::args().skip(1);
    let root = args.next().ok_or("usage: rustdoc_inventory ROOT [--check]")?;
    let remaining: Vec<_> = args.collect();
    if remaining.iter().any(|arg| arg != "--check") || remaining.len() > 1 {
        return Err("usage: rustdoc_inventory ROOT [--check]".into());
    }
    let report = inventory(Path::new(&root))?;
    let passes = remaining.is_empty()
        || report
            .get("uncovered_items")
            .and_then(serde_json::Value::as_u64)
            .ok_or("missing uncovered count")?
            == 0;
    let stdout = io::stdout();
    let mut output = stdout.lock();
    serde_json::to_writer_pretty(&mut output, &report).map_err(|error| error.to_string())?;
    output.write_all(b"\n").map_err(|error| error.to_string())?;
    Ok(passes)
}

/// List tracked and new unignored Rust paths beneath `root`; returns unique paths.
///
/// # Errors
/// Errors reject non-UTF-8 output, oversized listings and failed Git commands.
/// Git stderr is inherited; overflow kills and joins only the owned child.
fn rust_paths(root: &Path) -> Result<BTreeSet<String>, String> {
    let mut child = Command::new("git")
        .arg("-C")
        .arg(root)
        .args([
            "ls-files",
            "--cached",
            "--others",
            "--exclude-standard",
            "-z",
            "--",
            "*.rs",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|error| format!("git inventory: {error}"))?;
    let mut bytes = Vec::new();
    let read = child
        .stdout
        .take()
        .ok_or_else(|| "Git stdout unavailable".to_owned())
        .and_then(|stream| {
            stream
                .take(MAX_LIST_BYTES + 1)
                .read_to_end(&mut bytes)
                .map_err(|error| error.to_string())
        });
    if read.is_err() || !u64::try_from(bytes.len()).is_ok_and(|length| length <= MAX_LIST_BYTES) {
        let kill = child.kill();
        let wait = child.wait();
        return Err(format!(
            "Git inventory read failed or exceeded 2 MiB ({read:?}), kill={kill:?}, wait={wait:?}"
        ));
    }
    if !child.wait().map_err(|error| error.to_string())?.success() {
        return Err("Git inventory command failed".into());
    }
    let text = String::from_utf8(bytes).map_err(|error| format!("Git paths are not UTF-8: {error}"))?;
    let paths: BTreeSet<_> = text
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
        .collect();
    if paths.is_empty() {
        return Err("no Rust sources found".into());
    }
    Ok(paths)
}

/// Accept only relative normal components in `path`; returns false for escapes.
///
/// Both platform separator forms are validated, including Windows drive syntax.
fn safe_relative(path: &str) -> bool {
    !path.is_empty()
        && !path.contains(['\\', ':'])
        && Path::new(path)
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}

/// Parse every listed Rust file under `root`; returns complete source-order JSON.
///
/// # Errors
/// Errors reject escaping/symlinked paths, missing or oversized files and syntax
/// the pinned parser cannot understand. Cfg branches are retained, macros unexpanded.
fn inventory(root: &Path) -> Result<serde_json::Value, String> {
    let canonical = root.canonicalize().map_err(|error| format!("root: {error}"))?;
    let paths = rust_paths(&canonical)?;
    let mut files = Vec::new();
    let mut total = 0_usize;
    let mut uncovered = 0_usize;
    let mut sources = BTreeMap::new();
    let mut parsed = Vec::new();
    for relative in paths {
        if !safe_relative(&relative) {
            return Err(format!("unsafe source path: {relative}"));
        }
        let path = canonical.join(&relative);
        let resolved = path.canonicalize().map_err(|error| format!("{relative}: {error}"))?;
        if !resolved.starts_with(&canonical)
            || path
                .symlink_metadata()
                .map_err(|error| error.to_string())?
                .file_type()
                .is_symlink()
        {
            return Err(format!("source path escapes or is a symlink: {relative}"));
        }
        let mut bytes = Vec::new();
        let count = File::open(&resolved)
            .map_err(|error| format!("{relative}: {error}"))?
            .take(MAX_SOURCE_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| format!("{relative}: {error}"))?;
        if !u64::try_from(count).is_ok_and(|length| length <= MAX_SOURCE_BYTES) {
            return Err(format!("source larger than 4 MiB: {relative}"));
        }
        let source = String::from_utf8(bytes).map_err(|error| format!("{relative}: {error}"))?;
        let entries = rustdoc_inventory::inspect_source(&source).map_err(|error| format!("{relative}: {error}"))?;
        if sources.insert(relative.clone(), source).is_some() {
            return Err(format!("duplicate inventory owner: {relative}"));
        }
        parsed.push((relative, entries));
    }
    let inherited = rustdoc_inventory::includes::resolve(&sources)?;
    for (relative, mut entries) in parsed {
        let file = entries
            .first_mut()
            .ok_or_else(|| format!("{relative}: missing file entry"))?;
        let incoming = inherited.get(&relative).filter(|_| file.docs.trim().is_empty());
        if let Some(owners) = incoming {
            file.docs = owners
                .iter()
                .map(|owner| format!("Inherited from {}:{}\n{}", owner.path, owner.line, owner.docs))
                .collect::<Vec<_>>()
                .join("\n\n");
            file.missing.retain(|gap| gap != "docs");
        }
        total = total.checked_add(entries.len()).ok_or("source item count overflow")?;
        let missing = entries.iter().filter(|entry| !entry.missing.is_empty()).count();
        uncovered = uncovered.checked_add(missing).ok_or("uncovered count overflow")?;
        let items: Vec<_> = entries
            .into_iter()
            .map(|entry| {
                serde_json::json!({
                    "kind":entry.kind,"name":entry.name,"line":entry.line,
                    "docs":entry.docs,"missing":entry.missing,
                })
            })
            .collect();
        let owners: Vec<_> = incoming
            .into_iter()
            .flatten()
            .map(|owner| serde_json::json!({"path":owner.path,"line":owner.line}))
            .collect();
        files.push(
            serde_json::json!({"path":relative,"uncovered":missing,"items":items,"included_file_docs_from":owners}),
        );
    }
    Ok(
        serde_json::json!({"schema":1,"file_count":files.len(),"item_count":total,"uncovered_items":uncovered,"files":files}),
    )
}

#[cfg(test)]
mod tests {
    //! Path-boundary tests prevent a source inventory from reading outside its root.

    use super::safe_relative;
    use crate::fixture_checks::check;

    /// Reject cross-platform absolute/traversal spellings while allowing Rust paths.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with its source location.
    #[test]
    fn rejects_escaping_inventory_paths() -> Result<(), String> {
        for path in [
            "",
            "../outside.rs",
            "/tmp/out.rs",
            "C:/outside.rs",
            "a/../b.rs",
            "a\\b.rs",
        ] {
            check!(!safe_relative(path), "accepted {path}");
        }
        check!(safe_relative("crates/core/src/lib.rs"));
        check!(safe_relative("name with spaces.rs"));
        Ok(())
    }
}
