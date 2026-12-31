//! Control substitution, body edits, missing owners and stale digests.
use std::path::Path;

use super::{compare, records};
use crate::checks::{Checked as _, check, check_eq};
use crate::sha;
use crate::suppressions::{REGISTRY, read};

/// Registered fixture owner with both a const and a function.
const OWNER: &str = "firmware/pico2/src/view_config.rs";

/// Return the checked-in source and the actual policy at the repository root.
///
/// # Errors
/// Return any fixture read failure.
fn inputs() -> Result<(String, String), String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    Ok((read(&root.join(OWNER))?, read(&root.join("LINT_POLICY.md"))?))
}

/// A normal implementation edit must refresh every affected row. Missing or stale evidence fails.
///
/// # Errors
/// Return a fixture failure or the wrong decision about a digest or review.
#[test]
fn refresh() -> Result<(), String> {
    let (source, old) = inputs()?;
    let edited = source.replace("CONFIGURATION.take()", "{ CONFIGURATION }.take()");
    check!(source != edited);
    let digest = sha(source.as_bytes());
    let updated = sha(edited.as_bytes());
    let policy = old.replace(&digest, &updated);
    let load = |name: &str| {
        check_eq!(name, OWNER);
        Ok((source.clone(), format!("\u{feff}{}", edited.replace('\n', "\r\n"))))
    };
    compare(&old, &policy, load)?;
    check!(compare(&old, &policy, |_| Err("no source".into())).is_err());
    check!(compare(&old, &old.replacen(&digest, &updated, 1), load).is_err());
    check!(compare(&old, &old.replace(&digest, &"0".repeat(64)), load).is_err());
    check!(compare(&old.replace(&digest, &"0".repeat(64)), &policy, load).is_err());
    Ok(())
}

/// Recomputing a full-owner digest cannot endorse a different declaration or approval.
///
/// # Errors
/// Return any unobserved mutation or trusted comparison error on clean input.
#[test]
fn invalid_refresh() -> Result<(), String> {
    let (source, old) = inputs()?;
    let row = records(&old)?.get("D001").checked()?.row;
    let digest = sha(source.as_bytes());
    for candidate in [
        old.replace(row, ""),
        old.replace(row, &format!("{row}\n{row}")),
        old.replace("D001", "X999"),
        old.replace(OWNER, "firmware/pico2/src/other.rs"),
        old.replace("redundant_pub_crate", "future_not_send"),
        old.replace(REGISTRY, ""),
        format!("{old}\n{REGISTRY}"),
        format!("{old}\n|  X999| malformed columns |"),
        format!("{old}\n{}", row.replace("D001", "X999")),
    ] {
        check!(compare(&old, &candidate, |_| Ok((source.clone(), source.clone()))).is_err());
    }
    for edited in [
        source.replace("initialize()", "another()"),
        source.replace("pub(super)", "pub"),
        source.replace("Boot identity", "Another rationale"),
        source.replace("The boot source", "A different source"),
        source.replace("clippy::redundant_pub_crate", "clippy::future_not_send"),
        source.replace("fn initialize()", "mod initialize"),
        source.replace("pub(super) fn initialize", "#[cfg(unix)] pub(super) fn initialize"),
        format!("mod another {{\n{source}\n}}"),
        format!("{source}\n{{"),
        source.replace("D002", "D001"),
    ] {
        check!(source != edited);
        let candidate = old.replace(&digest, &sha(edited.as_bytes()));
        check!(compare(&old, &candidate, |_| Ok((source.clone(), edited.clone()))).is_err());
    }
    Ok(())
}

/// A change outside an annotated block is independent of its token content and containing function.
///
/// # Errors
/// Return an unexpected scope decision or failed source and row extraction.
#[test]
fn anonymous_block() -> Result<(), String> {
    let (source, policy) = inputs()?;
    let marker = super::sites(OWNER, &source)?.first().checked()?.decision;
    let before = format!("fn run() {{\n{marker}\n{{ use local::item; }}\n}}");
    let row = records(&policy)?.get("D001").checked()?.row;
    let registry = |text: &str| {
        format!(
            "{REGISTRY}\n{}",
            row.replace(&sha(source.as_bytes()), &sha(text.as_bytes()))
        )
    };
    let run = |after: &str| {
        compare(&registry(&before), &registry(after), |_| {
            Ok((before.clone(), after.to_owned()))
        })
    };
    run(&format!("fn helper() {{}}\n{before}"))?;
    check!(run(&before.replace("local::item", "other::item")).is_err());
    check!(run(&before.replace("fn run", "fn another")).is_err());
    Ok(())
}

/// Preserve conditional branches and the enclosing implementation even for identical method names.
///
/// # Errors
/// Return an unexpected scope decision or failed source and row extraction.
#[test]
fn nested_scopes() -> Result<(), String> {
    let (source, policy) = inputs()?;
    let marker = super::sites(OWNER, &source)?.first().checked()?.decision;
    let row = records(&policy)?.get("D001").checked()?.row;
    let registry = |text: &str| {
        format!(
            "{REGISTRY}\n{}",
            row.replace(&sha(source.as_bytes()), &sha(text.as_bytes()))
        )
    };
    let statement = format!("fn run() {{\n{marker}\nlet value = if cond {{ a }} else {{ b }};\n}}");
    let item = format!("#[cfg(unix)] impl A {{\n{marker}\nfn fetch() {{ old() }}\n}}");
    for (before, after) in [
        (&statement, statement.replace("else { b }", "else { c }")),
        (&item, item.replace("impl A", "impl B")),
        (&item, item.replace("unix", "windows")),
    ] {
        check!(
            compare(&registry(before), &registry(&after), |_| {
                Ok((before.clone(), after.clone()))
            })
            .is_err()
        );
    }
    let after = format!("// µs\n{}", item.replace("old()", "new()"));
    compare(&registry(&item), &registry(&after), |_| {
        Ok((item.clone(), after.clone()))
    })
}

/// Replay a harmless leading comment across every real owner, including conditional and stacked sites.
///
/// # Errors
/// Return missing source, ambiguous token attachment, digest mismatch or a rejected unchanged decision.
#[test]
fn all_registered_owners() -> Result<(), String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let policy = read(&root.join("LINT_POLICY.md"))?;
    let entries = records(&policy)?;
    let owners = entries
        .values()
        .map(|record| record.owner)
        .collect::<super::BTreeSet<_>>();
    for owner in owners {
        let source = read(&root.join(owner))?;
        let after = format!("// Reviewed source.\n{source}");
        let changed = policy.replace(&sha(source.as_bytes()), &sha(after.as_bytes()));
        check!(policy != changed);
        compare(&policy, &changed, |path| {
            check_eq!(path, owner);
            Ok((source.clone(), after.clone()))
        })?;
    }
    Ok(())
}
