//! Exercise the trusted Git boundary with controlled base and candidate inventories.
use std::fs;
use std::path::Path;

use crate::checks::{Checked as _, check};
use crate::policy::{INVENTORY, compare, protected};

/// Verify a real edit, addition or deletion of `name` with `old` and `new` UTF-8 bytes.
/// The inventory remains present. Only supplied files can be queried.
///
/// # Errors
/// Return any fixture failure or the trusted verifier's rejection.
fn change(
    name: &str,
    old: Option<&str>,
    new: Option<&str>,
) -> Result<(), String> {
    let temp = tempfile::tempdir().checked()?;
    let root = temp.path();
    let base = "0b".repeat(20);
    fs::create_dir_all(root.join(INVENTORY).parent().checked()?).checked()?;
    fs::write(root.join(INVENTORY), "inventory").checked()?;
    if let Some(text) = new {
        let path = root.join(name);
        fs::create_dir_all(path.parent().checked()?).checked()?;
        fs::write(path, text).checked()?;
    }
    let listing = |content: Option<&str>| {
        let mut bytes = format!("{INVENTORY}\0").into_bytes();
        if content.is_some() {
            bytes.extend_from_slice(name.as_bytes());
            bytes.push(0);
        }
        Ok(bytes)
    };
    let result = compare(root, &base, |args| {
        match args.first().copied() {
            Some("ls-tree") => listing(old),
            Some("ls-files") => listing(new),
            Some("show") if args.get(1) == Some(&format!("{base}:{INVENTORY}").as_str()) => Ok(b"inventory".to_vec()),
            Some("show") if args.get(1) == Some(&format!("{base}:{name}").as_str()) => {
                Ok(old.checked()?.as_bytes().to_vec())
            }
            _ => Err("unexpected comparison query".into()),
        }
    });
    temp.close().checked()?;
    result
}

/// New enforcement children, removed limits and changed decision code must still stop comparison.
///
/// # Errors
/// Return a missed control, rejected CRLF equivalent or rejected ordinary tool change.
#[test]
fn scoped_paths() -> Result<(), String> {
    for name in [
        "crates/dashboard-tools/src/gallery.rs",
        "crates/dashboard-tools/src/gallery/frames.rs",
        "crates/dashboard-tools/src/telemetry/parser.rs",
        "crates/dashboard-tools/README.md",
        "crates/dashboard-tools/src/policy_notes.rs",
        "crates/dashboard-runner/README.md",
        "docs/validation/host-tools.md",
    ] {
        check!(!protected(name));
        change(name, Some("before"), Some("after"))?;
        change(name, None, Some("added"))?;
        change(name, Some("gone"), None)?;
    }
    for name in [
        "crates/dashboard-tools/Cargo.toml",
        "crates/dashboard-tools/src/main.rs",
        "crates/dashboard-tools/src/policy/new.rs",
        "crates/dashboard-tools/src/suppressions/registry/continuity.rs",
        "crates/dashboard-tools/src/quality_fixtures/probes/controls.json",
        "crates/dashboard-tools/src/probe.rs",
        "crates/dashboard-tools/src/browser/server.rs",
        "crates/dashboard-tools/src/dashboard_stack/transport.rs",
        "crates/dashboard-tools/src/practical/limits.rs",
        "crates/dashboard-tools/src/image/elf.rs",
        "crates/dashboard-tools/src/contracts/base.x",
        "crates/dashboard-runner/src/supervise.rs",
        "crates/dashboard-provenance/src/archive.rs",
        "firmware/ble-probe/memory.x",
        "firmware/pico2/memory.x",
        "firmware/scripts/fixtures/dashboard-radio-ngm.json",
        "host/examples/rustdoc_inventory/visitor.rs",
        "host/tests/fixtures/rp2040_di_abi.rs",
    ] {
        check!(protected(name));
        change(name, Some("rule\n"), Some("rule\r\n"))?;
        for (old, new) in [
            (Some("before"), Some("after")),
            (None, Some("added")),
            (Some("gone"), None),
        ] {
            check!(
                change(name, old, new)
                    .err()
                    .is_some_and(|error| error.contains("independent review required"))
            );
        }
    }
    Ok(())
}

/// Permit handbook prose outside the standing section and reject corrupt base listings.
///
/// # Errors
/// Return an unexpected acceptance, rejected documentation edit or fixture failure.
#[test]
fn prose_and_listings() -> Result<(), String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for name in ["AGENTS.md", "LINT_POLICY.md"] {
        let old = super::read(&root, name)?;
        change(name, Some(&old), Some(&format!("Updated introduction.\n\n{old}")))?;
    }
    let base = "0c".repeat(20);
    for tree in [
        INVENTORY.to_owned(),
        format!("{INVENTORY}\0{INVENTORY}\0"),
        format!("{INVENTORY}\0\0"),
    ] {
        check!(compare(&root, &base, |_| Ok(tree.as_bytes().to_vec())).is_err());
    }
    Ok(())
}
