//! Mutations of the approved group, lint and target inventory.
use alloc::collections::BTreeSet;
use std::fs;
use std::path::Path;

use super::{INVENTORY, MIGRATION_BASE, PINS, WORKFLOW, compare, inventory, names, policy, read, standing, tables};
use crate::checks::{Checked as _, check_eq};
use crate::quality_fixtures;

mod continuity;

/// Return the exact policy inputs needed to check `root`, including every compiled root.
///
/// # Errors
/// Return inventory or source name errors.
fn required(root: &Path) -> Result<BTreeSet<String>, String> {
    let data = inventory(root)?;
    let mut list = BTreeSet::from([
        "AGENTS.md",
        INVENTORY,
        WORKFLOW,
        "clippy.toml",
        ".cargo/config.toml",
        "firmware/.cargo/config.toml",
        "rustfmt.toml",
        "LINT_POLICY.md",
        "crates/dashboard-tools/src/policy.rs",
        "crates/dashboard-tools/src/policy/verify.rs",
        "crates/dashboard-config/tests/support/checks.rs",
    ]);
    list.extend(PINS);
    for set in ["members", "workspaces"] {
        list.extend(names(data.get(set), set)?);
    }
    list.extend(
        data.get("roots")
            .checked()?
            .as_object()
            .checked()?
            .keys()
            .map(String::as_str),
    );
    Ok(list.into_iter().map(str::to_owned).collect())
}

/// Return a complete policy copy from `checkout` at `root` and verify its positive decision.
///
/// # Errors
/// Return a read, write or positive control mismatch.
fn copy(
    checkout: &Path,
    root: &Path,
) -> Result<(), String> {
    for name in required(checkout)? {
        let path = root.join(&name);
        fs::create_dir_all(path.parent().checked()?).checked()?;
        let _bytes = fs::copy(checkout.join(name), path).checked()?;
    }
    policy(root)
}

/// Return success when the policy in `root` rejects replacing `old` by `new` in `path` for `reason`.
/// Restoration is verified after every mutation.
///
/// # Errors
/// Return fixture, incorrect classification or failed restoration errors.
fn mutation(
    root: &Path,
    path: &str,
    old: &str,
    new: &str,
    reason: &str,
) -> Result<(), String> {
    let before = read(root, path)?;
    check!(before.contains(old));
    let target = root.join(path);
    fs::write(&target, before.replacen(old, new, 1)).checked()?;
    let result = policy(root);
    fs::write(target, before).checked()?;
    check!(
        result.err().is_some_and(|error| error.contains(reason)),
        "wrong rejection for {path}"
    );
    policy(root)
}

/// Exercise missing rules, regenerated registries, inheritance and all out-of-metadata harness decisions.
///
/// # Errors
/// Return any false acceptance or restoration failure.
#[test]
fn candidate() -> Result<(), String> {
    let root = tempfile::tempdir().checked()?;
    let path = root.path();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    copy(&source, path)?;
    let instructions = read(path, "AGENTS.md")?;
    let section = standing(&instructions)?;
    mutation(path, "AGENTS.md", section, "", "standing")?;
    for (name, old, new, expected) in [
        ("AGENTS.md", "No shortcuts.", "Optional.", "standing"),
        (
            "Cargo.toml",
            "missing_docs = \"deny\"",
            "missing_docs = \"warn\"",
            "lint levels",
        ),
        (
            "crates/dashboard-core/Cargo.toml",
            "workspace = true",
            "workspace = false",
            "inheritance",
        ),
        (
            "host/Cargo.toml",
            "pedantic = { level = \"deny\", priority = -1 }",
            "",
            "lint levels",
        ),
        (
            "firmware/Cargo.toml",
            "nursery = { level = \"deny\"",
            "nursery = { level = \"warn\"",
            "lint levels",
        ),
        ("host/tests/alarms.rs", "must_not_suspend,", "", "lint gates"),
        (
            "firmware/pico2/build.rs",
            "unused_crate_dependencies",
            "unused_results",
            "lint gates",
        ),
        (
            ".cargo/config.toml",
            "warnings = \"deny\"",
            "warnings = \"warn\"",
            "Cargo warnings",
        ),
        ("firmware/Cargo.toml", "opt-level = 3", "opt-level = 1", "harness"),
        ("host/Cargo.toml", "harness = false", "harness = true", "harness"),
        (
            "host/Cargo.toml",
            "bench = false",
            "bench = false\ntest = false",
            "harness",
        ),
        (
            "Cargo.toml",
            "[workspace.lints.clippy]",
            "[workspace.lints.clippy]\ncargo = \"deny\"",
            "lint levels",
        ),
    ] {
        mutation(path, name, old, new, expected)?;
    }
    let mut data = inventory(path)?;
    cargo_policy(path, &data)?;
    *data.pointer_mut("/tools/rustc/missing_docs/level").checked()? = json!("warn");
    fs::write(path.join(INVENTORY), serde_json::to_vec(&data).checked()?).checked()?;
    fs::write(
        path.join("Cargo.toml"),
        read(path, "Cargo.toml")?.replace("missing_docs = \"deny\"", "missing_docs = \"warn\""),
    )
    .checked()?;
    check!(
        policy(path)
            .err()
            .is_some_and(|error| error.contains("unreviewed policy change"))
    );
    copy(&source, path)?;
    root.close().checked()
}

/// Check continuity independently of the current code and its embedded hashes.
///
/// # Errors
/// Return missing rejection, malformed query or file failure.
#[test]
fn prior_controls() -> Result<(), String> {
    let temp = tempfile::tempdir().checked()?;
    let root = temp.path();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    copy(&source, root)?;
    let mut original = Vec::new();
    for file in required(&source)? {
        original.extend_from_slice(file.as_bytes());
        original.push(0);
    }

    let base = "0a".repeat(20);
    let query = |args: &[&str]| {
        if args.first().copied() == Some("show") {
            let (_, name) = args.get(1).checked()?.split_once(':').checked()?;
            return fs::read(source.join(name)).checked();
        }
        Ok(original.clone())
    };
    compare(root, &base, query)?;
    for name in [
        INVENTORY,
        "AGENTS.md",
        "crates/dashboard-tools/src/policy/verify.rs",
        "crates/dashboard-config/tests/support/checks.rs",
        WORKFLOW,
    ] {
        let text = read(root, name)?;
        let edited = if name == "AGENTS.md" {
            text.replace("No shortcuts.", "Optional.")
        } else {
            format!("{text}\n# edited\n")
        };
        fs::write(root.join(name), edited).checked()?;
        check!(
            compare(root, &base, query)
                .err()
                .is_some_and(|error| error.contains("trusted Rust controls"))
        );
        fs::write(root.join(name), text).checked()?;
    }
    compare(root, &base, query)?;
    compare(root, MIGRATION_BASE, |_| Ok(b"AGENTS.md\0".to_vec()))?;
    check!(compare(root, &base, |_| Ok(b"AGENTS.md\0".to_vec())).is_err());
    for id in ["", "master", "--help", &"1".repeat(39)] {
        check!(compare(root, id, query).is_err());
    }
    temp.close().checked()
}
use serde_json::json;

use super::live;
use crate::checks::check;
/// Return a regression for live classification drift.
///
/// # Errors
/// Return missed membership, unknown rule or default changes.
#[test]
fn classification() -> Result<(), String> {
    let registry = json!({"clippy":{"example":{"default":"allow","groups":["pedantic"]}}});
    let good = "clippy::example  allow  description\nclippy::pedantic  clippy::example\n";
    live::check(&registry, "clippy", "2024", good)?;
    for bad in [
        good.replace("pedantic", "nursery"),
        good.replace("allow", "warn"),
        String::new(),
        format!("{good}clippy::extra  deny  new\n"),
    ] {
        check!(live::check(&registry, "clippy", "2024", &bad).is_err());
    }
    Ok(())
}

/// Return success when all four Cargo checks in `data` are mandatory under `path`.
///
/// # Errors
/// Return a missing command flag or accepted change.
fn cargo_policy(
    path: &Path,
    data: &serde_json::Value,
) -> Result<(), String> {
    let registry = data.get("tools").checked()?;
    let selected = registry
        .get("clippy")
        .checked()?
        .as_object()
        .checked()?
        .iter()
        .filter(|&(_, row)| {
            row.get("level").is_some_and(|level| level == "deny")
                && row
                    .get("groups")
                    .and_then(serde_json::Value::as_array)
                    .is_some_and(|groups| groups.iter().any(|entry| entry == "cargo"))
        })
        .map(|(name, _)| name.as_str())
        .collect::<BTreeSet<_>>();
    check_eq!(selected, BTreeSet::from(quality_fixtures::CARGO_CHECKS));
    for host in [true, false] {
        let settings = tables(registry, host)?;
        let clippy = settings.get("clippy").checked()?;
        check!(clippy.get("multiple_crate_versions").is_none() && clippy.get("cargo").is_none());
        for &name in &selected {
            check!(clippy.get(name).is_some_and(|level| level == "deny"));
        }
    }
    for name in selected {
        mutation(path, "Cargo.toml", &format!("{name} = \"deny\""), "", "lint levels")?;
    }
    Ok(())
}

/// Check that untracked input mutation changes evidence and an empty target graph is rejected.
///
/// # Errors
/// Return missing drift, invalid Git setup or failed coverage decisions.
#[test]
fn inventory_scope() -> Result<(), String> {
    let temp = tempfile::tempdir().checked()?;
    let root = temp.path();
    let _repo = super::git(root, &["init", "--quiet"])?;
    fs::write(root.join("example.rs"), b"before").checked()?;
    let before = super::snapshot(root)?;
    fs::write(root.join("example.rs"), b"after").checked()?;
    check!(before != super::snapshot(root)?);
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    check!(super::coverage(&source, &[]).is_err());
    check!(super::listing(b"duplicate\0duplicate\0").is_err());
    check!(super::listing(b"incomplete").is_err());
    check!(super::trusted(root, "master").is_err());
    temp.close().checked()
}
