//! Inert mutation corpus, review consumption, environment controls and complete vendor owner checks.
use alloc::collections::{BTreeMap, BTreeSet};
use core::time::Duration;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use dashboard_runner::{Options, run_bounded};
use serde::Deserialize;

use super::{REGISTRY, examples, flags, inspect, inventory, lex, read, registry, run, source_findings};
use crate::checks::{Checked as _, check, check_eq};

/// One inert legacy negative control or clean counterexample. No input is compiled or executed.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    /// Synthetic relative path for format dispatch.
    path: String,
    /// Exact text to inspect, including any escaped strings or line endings.
    source: String,
    /// Required finding substring, absent for valid input and parser failures.
    pattern: Option<String>,
    /// One-based source line of the required finding.
    line: Option<usize>,
    /// Required parser error for inputs without a valid token stream.
    invalid: Option<String>,
}

/// Return the root containing this test crate. No external checkout is read.
fn root() -> PathBuf { Path::new(env!("CARGO_MANIFEST_DIR")).join("../..") }

/// Check each inert input for its exact gate and source position, including valid controls.
///
/// # Errors
/// Return malformed corpus, wrong classification, parser or message mismatch.
#[test]
fn corpus() -> Result<(), String> {
    let cases: Vec<Case> = serde_json::from_str(include_str!("fixtures.json")).checked()?;
    check_eq!(cases.len(), 102_usize);
    for (index, case) in cases.into_iter().enumerate() {
        let result = inspect(Path::new(&case.path), &case.source);
        if let Some(invalid) = case.invalid {
            check!(
                result.err().checked()?.contains(&invalid),
                "case {index} wrong parser failure"
            );
        } else if let Some(pattern) = case.pattern {
            let findings = result.map_err(|error| format!("case {index}: {error}"))?;
            let line = case.line.checked()?;
            check!(
                findings
                    .iter()
                    .any(|issue| issue.line == line && issue.message.contains(&pattern)),
                "case {index} missing {pattern} at line {line}"
            );
            check!(
                source_findings(&case.path, &case.source)?
                    .iter()
                    .any(|issue| issue.contains(&pattern)),
                "case {index} missing API result"
            );
        } else {
            check!(result?.is_empty(), "case {index} rejected a clean input");
        }
    }
    Ok(())
}

/// Verify literal decoding and preserve quote-stripped code, the original hidden marker and one-based source lines.
///
/// # Errors
/// Return missing token, bad text, line or fence classification.
#[test]
fn tokens_and_examples() -> Result<(), String> {
    let tokens = lex("// note\n/// Example\nfn r#type<'a>() { let text = br##\"raw\"##; }")?;
    let first = tokens.first().checked()?;
    check_eq!(
        (first.kind, first.text.as_str(), first.line),
        ("doc", " Example", 2_usize)
    );
    check!(
        tokens
            .iter()
            .any(|item| item.kind == "ident" && item.text == "type" && item.line == 3)
    );
    check!(tokens.iter().any(|item| item.kind == "literal" && item.text == "raw"));
    let blocks = examples("> ```rust\n> # let setup = 1;\n> ```\n    indented\n", 11)?;
    check_eq!(
        blocks,
        vec![
            ("# let setup = 1;".to_owned(), "rust".to_owned(), 12_usize),
            ("    indented".to_owned(), String::new(), 14_usize)
        ]
    );
    Ok(())
}

/// Encoded flags, aliases, wrappers and response files must fail without disclosing unrelated arguments.
///
/// # Errors
/// Return missing or incorrectly disclosed environment failures.
#[test]
fn ambient() -> Result<(), String> {
    let option = ['-', 'A'].into_iter().collect::<String>();
    for key in [
        "RUSTFLAGS",
        "RUSTDOCFLAGS",
        "CARGO_ENCODED_RUSTFLAGS",
        "CARGO_ENCODED_RUSTDOCFLAGS",
        "CARGO_BUILD_RUSTFLAGS",
        "CARGO_TARGET_THUMBV8M_MAIN_NONE_EABIHF_RUSTFLAGS",
        "CARGO_PROFILE_DEV_RUSTFLAGS",
        "CARGO_ALIAS_CHECKALL",
        "CLIPPY_ARGS",
    ] {
        let input = format!("-C\u{1F}target-cpu=cortex-m33\u{1F}{option}\u{1F}warnings");
        check_eq!(
            flags::environment(key, &input)?,
            [format!("{key}: forbidden flag {option}")]
        );
    }
    check!(flags::environment("RUSTFLAGS", "-Dwarnings -C target-cpu=cortex-m33")?.is_empty());
    check_eq!(
        flags::environment("RUSTDOCFLAGS", "@private")?,
        ["RUSTDOCFLAGS: opaque compiler response file"]
    );
    check_eq!(
        flags::environment("RUSTC_BOOTSTRAP", "1")?,
        ["RUSTC_BOOTSTRAP: external tool override"]
    );
    check_eq!(
        flags::environment("CLIPPY_ARGS", &format!("--no-deps__CLIPPY_HACKERY__{option}warnings"))?,
        [format!("CLIPPY_ARGS: forbidden flag {option}")]
    );
    Ok(())
}

/// A reviewed site may be consumed only once, at the exact registered line and owner hash.
///
/// # Errors
/// Return unexpected approval, source mismatch or inaccessible policy.
#[test]
fn reviewed_owners() -> Result<(), String> {
    let repo = root();
    let name = "firmware/pico2/src/view_config.rs";
    let path = repo.join(name);
    let source = read(&path)?;
    let mut reviewed = registry::approvals(&repo)?
        .into_iter()
        .filter(|entry| entry.1.contains(name))
        .collect::<BTreeMap<_, _>>();
    check_eq!(reviewed.len(), 2_usize);
    for text in [source.clone(), source.replace('\n', "\r\n")] {
        let mut remaining = reviewed.clone();
        let mut findings = inspect(&path, &text)?;
        registry::review(name, &text, &mut findings, &mut remaining)?;
        check!(findings.is_empty() && remaining.is_empty());
    }
    let marker = concat!("CLIPPY-", "LOCAL");
    for changed in [
        source.replacen(marker, "reviewed", 1),
        source.replacen("reason =", "wrong =", 1),
        source.replacen("clippy::", "clippy::pedantic,clippy::", 1),
        source.replacen("D001", "D002", 1),
        source.replacen("pub(super)", "pub", 1),
        format!("{source}\nmod child {{}}"),
        format!("{source}\n// {marker} A001 - orphaned rationale"),
    ] {
        check!(registry::review(name, &changed, &mut inspect(&path, &changed)?, &mut reviewed.clone()).is_err());
    }
    let mut duplicated = inspect(&path, &source)?;
    duplicated.extend_from_within(..);
    let error = registry::review(name, &source, &mut duplicated, &mut reviewed)
        .err()
        .checked()?;
    check!(error.contains("ambiguous"));
    Ok(())
}

/// A bad lint group, path traversal, duplicate ID or shortened digest may never authorize an exception.
///
/// # Errors
/// Return fixture creation errors or unexpected approvals.
#[test]
fn registry_scope() -> Result<(), String> {
    let repo = root();
    let approvals = registry::approvals(&repo)?;
    let row = approvals.get("D001").checked()?;
    let directory = tempfile::tempdir().checked()?;
    let folder = directory.path();
    let index = "docs/validation/rust-lint-inventory.json";
    fs::create_dir_all(folder.join("docs/validation")).checked()?;
    let _copied = fs::copy(repo.join(index), folder.join(index)).checked()?;
    let mut altered = vec![
        format!("{row}\n{row}"),
        row.replace("src/", "src/../"),
        row.strip_suffix(" |").checked()?.to_owned(),
    ];
    altered.extend(
        [
            "all",
            "missing_docs",
            "future_not_send_typo",
            "doc_markdown",
            "multiple_crate_versions",
            "cargo_common_metadata",
        ]
        .map(|lint| row.replace("redundant_pub_crate", lint)),
    );
    for changed in altered {
        fs::write(folder.join("LINT_POLICY.md"), format!("{REGISTRY}\n{changed}")).checked()?;
        check!(registry::approvals(folder).is_err(), "rejected registry entry");
    }
    directory.close().checked()
}

/// Return a complete nested fixture write for `path` and `text`.
///
/// # Errors
/// Return directory creation, invalid root or write failures.
fn write_fixture(
    path: &Path,
    text: &str,
) -> Result<(), String> {
    fs::create_dir_all(path.parent().checked()?).checked()?;
    fs::write(path, text).checked()
}

/// Inputs outside the repository may supply configuration but never source inventory members.
///
/// # Errors
/// Return a fixture failure or incorrect inventory, path, traversal or inheritance result.
#[test]
fn discovery() -> Result<(), String> {
    let directory = tempfile::tempdir().checked()?;
    let canonical = directory.path().canonicalize().checked()?;
    let folder = canonical.join("repo");
    let names = [
        "Cargo.toml",
        "LINT_POLICY.md",
        "extra/case.rs",
        "firmware/vendor/new/lib.rs",
    ];
    for name in names {
        write_fixture(&folder.join(name), if name == "LINT_POLICY.md" { REGISTRY } else { "" })?;
    }
    let listing = format!("{}\0", names.join("\0"));
    let selected = inventory::select(&folder, listing.as_bytes())?;
    check_eq!(selected, BTreeSet::from(names.map(|name| folder.join(name))));
    check!(inventory::check(&folder, &selected, BTreeMap::new())?.is_empty());
    let home = canonical.join("custom");
    for config in [canonical.join(".cargo/config"), home.join("config.toml")] {
        write_fixture(&config, "build.warnings='warn'")?;
        check!(inventory::inherited(&folder, &selected, &home)?.contains(&config));
        let mut extended = selected.clone();
        check!(extended.insert(config));
        check!(
            inventory::check(&folder, &extended, BTreeMap::new())?
                .iter()
                .any(|issue| issue.contains("weakened build.warnings"))
        );
    }
    check!(inventory::select(&folder, &[]).is_err());
    for tail in [
        "bad",
        "../escape.rs\0",
        "missing.rs\0",
        "C:/bad.rs\0",
        "x\ny.rs\0",
        "extra//case.rs\0",
    ] {
        check!(inventory::select(&folder, format!("{listing}{tail}").as_bytes()).is_err());
    }
    directory.close().checked()
}

/// Copy regular Rust owners from `source` into `destination`, returning their paths in `inputs`.
///
/// # Errors
/// Return fixture copy or filesystem errors.
fn copy_vendor(
    source: &Path,
    destination: &Path,
    inputs: &mut BTreeSet<PathBuf>,
) -> Result<(), String> {
    fs::create_dir_all(destination).checked()?;
    for entry in fs::read_dir(source).checked()? {
        let file = entry.checked()?;
        let path = file.path();
        let output = destination.join(file.file_name());
        if path.is_dir() {
            copy_vendor(&path, &output, inputs)?;
            continue;
        }
        if path.extension().is_some_and(|suffix| suffix == "rs") {
            let _bytes = fs::copy(path, &output).checked()?;
            check!(inputs.insert(output));
        }
    }
    Ok(())
}

/// Keep every finding-bearing upstream input pinned. An added vendor file gets no inherited approval.
///
/// # Errors
/// Return source fixture, changed digest or unexpected acceptance errors.
#[test]
fn vendor_changes() -> Result<(), String> {
    let folder = tempfile::tempdir().checked()?;
    let checkout = folder.path();
    let policy = checkout.join("LINT_POLICY.md");
    fs::write(&policy, REGISTRY).checked()?;
    let mut inputs = BTreeSet::from([policy]);
    let vendor = "firmware/vendor/cyw43/src";
    copy_vendor(&root().join(vendor), &checkout.join(vendor), &mut inputs)?;
    check!(inventory::check(checkout, &inputs, BTreeMap::new())?.is_empty());
    let cases: Vec<Case> = serde_json::from_str(include_str!("fixtures.json")).checked()?;
    let mutation = cases.first().checked()?.source.lines().nth(1).checked()?;
    for package in ["cyw43", "other", "cyw43-extra"] {
        let name = format!("firmware/vendor/{package}/src/new.rs");
        let path = checkout.join(&name);
        let mut selected = inputs.clone();
        check!(selected.insert(path.clone()));
        write_fixture(&path, "fn hidden() {}")?;
        check!(inventory::check(checkout, &selected, BTreeMap::new())?.is_empty());
        write_fixture(&path, &format!("{mutation}\nfn hidden() {{}}"))?;
        let issues = inventory::check(checkout, &selected, BTreeMap::new())?;
        check!(issues.contains(&format!("{name}:1: forbidden allow attribute")));
        write_fixture(&path, "fn hidden() {}")?;
        check!(inventory::check(checkout, &selected, BTreeMap::new())?.is_empty());
    }
    let owner = checkout.join(vendor).join("runner.rs");
    let original = read(&owner)?;
    write_fixture(&owner, &format!("{original}\n{mutation}\nfn hidden() {{}}"))?;
    check!(
        inventory::check(checkout, &inputs, BTreeMap::new())?
            .contains(&"firmware/vendor/cyw43: upstream attribute evidence changed".to_owned())
    );
    write_fixture(&owner, &original)?;
    check!(inventory::check(checkout, &inputs, BTreeMap::new())?.is_empty());
    folder.close().checked()
}

/// One untracked nested Rust source must block both direct inspection and a complete Git inventory.
/// A reviewed owner in the same disposable repository still consumes its exact two matching approvals.
///
/// # Errors
/// Return repository setup, source, inspection, missing issue or unexpected approval failures.
#[test]
fn untracked_mutation() -> Result<(), String> {
    let directory = tempfile::tempdir().checked()?;
    let checkout = directory.path();
    let init = run_bounded(
        Command::new("git").current_dir(checkout).args(["init", "--quiet"]),
        Options {
            timeout: Duration::from_secs(10),
            ..Options::default()
        },
    )
    .checked()?;
    check!(init.status.success());
    let original = root();
    let owner = "firmware/pico2/src/view_config.rs";
    let rows = registry::approvals(&original)?
        .into_values()
        .filter(|row| row.contains(owner))
        .collect::<Vec<_>>();
    check_eq!(rows.len(), 2_usize);
    write_fixture(
        &checkout.join("LINT_POLICY.md"),
        &format!("{REGISTRY}\n{}", rows.join("\n")),
    )?;
    for file in [owner, "Cargo.toml", "docs/validation/rust-lint-inventory.json"] {
        write_fixture(&checkout.join(file), &read(&original.join(file))?)?;
    }
    let file = checkout.join("nested/source.rs");
    let controls = [OsString::from("--source"), file.as_os_str().to_owned()];
    write_fixture(&file, "pub struct Accepted;")?;
    run(&controls)?;
    let cases: Vec<Case> = serde_json::from_str(include_str!("fixtures.json")).checked()?;
    write_fixture(&file, &cases.first().checked()?.source)?;
    check!(run(&controls).err().checked()?.contains("1 suppression audit failures"));
    let issues = inventory::audit(checkout)?;
    check!(
        issues
            .iter()
            .any(|message| message.contains("nested/source.rs:2: forbidden allow attribute"))
    );
    check!(
        !issues
            .iter()
            .any(|message| message.contains(owner) || message.contains("stale registered"))
    );
    directory.close().checked()
}
