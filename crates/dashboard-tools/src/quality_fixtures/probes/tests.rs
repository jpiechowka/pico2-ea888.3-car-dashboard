//! Negative controls must fail for their exact reason and restore the only executable sample.
use alloc::collections::{BTreeMap, BTreeSet};
use std::fs;

use serde_json::json;
use tempfile::tempdir;

use super::diagnostics::{ResultRow, diagnostics, example_errors, verify};
use super::{
    CONFIGS,
    Controls,
    GATES,
    GROUPS,
    HEADER,
    Probe,
    command,
    controls,
    environment,
    field,
    manifest,
    policies,
    prepare,
    process,
    restored,
    source_checks,
    text,
    tool_probe,
};
use crate::checks::{Checked as _, check, check_eq};
use crate::quality_fixtures::{array, one, root};

/// Return the only probe in `suite` whose final expected finding is `name`.
///
/// # Errors
/// Return missing or ambiguous fixtures.
fn fixture<'suite>(
    suite: &'suite Controls,
    name: &str,
) -> Result<&'suite Probe, String> {
    one(
        suite
            .probes
            .iter()
            .filter(|probe| probe.expected.last().is_some_and(|label| label == name)),
        "mutation fixture",
    )
}

/// Return success for the complete gate, Clippy group and compiler coverage policy.
///
/// # Errors
/// Return the first uncovered or missing case.
#[test]
fn gate_coverage() -> Result<(), String> {
    let suite = controls()?;
    let selected: BTreeSet<_> = suite
        .probes
        .iter()
        .flat_map(|case| case.expected.iter().map(String::as_str))
        .collect();
    check_eq!(GROUPS.map(|(_, group)| group), ["all", "pedantic", "nursery"]);
    for code in GROUPS
        .map(|(code, _)| code)
        .into_iter()
        .chain(GATES.into_iter().flat_map(|(_, codes)| codes.iter().copied()))
        .chain([
            "rustdoc::missing_doc_code_examples",
            "clippy::cargo_common_metadata",
            "cargo::manual_readme",
            "cargo::missing_lints_inheritance",
            "clippy::missing_safety_doc",
            "clippy::missing_panics_doc",
            "clippy::missing_errors_doc",
        ])
    {
        check!(selected.contains(code), "missing {code}");
    }
    Ok(())
}

/// Require unique source edits and compile-only routes for every unsafe body.
///
/// # Errors
/// Return any ineffective mutation, added deny flags or unexpected runtime route.
#[test]
fn mutation_scope() -> Result<(), String> {
    let suite = controls()?;
    for case in &suite.probes {
        let changed = case.changed()?;
        check!(case.control != changed);
        let args = command(&case.route)?;
        check!(!args.iter().any(|arg| {
            ["-D", "-F", "--deny", "--forbid"]
                .iter()
                .any(|flag| arg.starts_with(flag))
        }));
        if case.control.contains("unsafe") || changed.contains("unsafe") {
            check!(matches!(args.get(1).map(String::as_str), Some("check" | "clippy")));
        }
        if args.iter().any(|arg| arg == "test") {
            check_eq!(case.control, suite.documented);
            check!(args.iter().any(|arg| arg == "--doc"));
        }
    }
    let invalid = Probe {
        route: "doc".into(),
        expected: vec!["missing".into()],
        original: "abc".into(),
        replacement: "xyz".into(),
        control: "abcabc".into(),
    };
    check!(invalid.changed().err().checked()?.contains("unique site"));
    check!(command("run").err().checked()?.contains("unknown probe"));
    Ok(())
}

/// Check exact workspace inheritance and rejection of altered headers or environment settings.
///
/// # Errors
/// Return file errors or policy drift.
#[test]
fn policy_projection() -> Result<(), String> {
    let suite = controls()?;
    let original = policies(&root()?)?;
    let directory = tempdir().checked()?;
    let path = directory.path();
    let prefix = prepare(path, &original, &suite)?;
    let before = manifest(original.get("Cargo.toml").checked()?)?;
    let after = manifest(&fs::read(path.join("Cargo.toml")).checked()?)?;
    check_eq!(
        field(field(&before, "workspace")?, "lints")?,
        field(field(&after, "workspace")?, "lints")?
    );
    check!(prefix.contains("must_not_suspend"));
    for name in CONFIGS {
        check_eq!(&fs::read(path.join(name)).checked()?, original.get(name).checked()?);
    }
    for (name, addition) in [
        (HEADER, "pub fn run() {}\n"),
        (".cargo/config.toml", "[env]\nNEW='extra'\n"),
    ] {
        let mut changed = original.clone();
        let data = changed.get_mut(name).checked()?;
        *data = [addition.as_bytes(), data.as_slice()].concat();
        let isolated = tempdir().checked()?;
        check!(prepare(isolated.path(), &changed, &suite).is_err());
    }
    Ok(())
}

/// Require the exact lint group, primary span, severity, multiplicity and artifact.
///
/// # Errors
/// Return unexpected acceptance or rejection of compiler events.
#[test]
fn diagnostic_identity() -> Result<(), String> {
    let name = "clippy::unreadable_literal";
    let expected = [name.to_owned()];
    let event = json!({"reason":"compiler-message","target":{"name":"dashboard_lint_probe"},
        "message":{"code":{"code":name},"message":"fixture","level":"error","rendered":"implied by `-D clippy::pedantic`","spans":[{"is_primary":true}]}});
    let valid = format!("{event}\n{}", json!({"reason":"build-finished","success":false}));
    diagnostics(&valid, &expected)?;
    for invalid in [
        valid.replace("pedantic", "nursery"),
        format!("{event}\n{valid}"),
        valid.replace("error", "warning"),
        valid.replace("true", "false"),
        valid.replace(name, "E0308"),
        String::new(),
    ] {
        check!(diagnostics(&invalid, &expected).is_err());
    }
    check!(
        diagnostics(r#"{"reason":"build-finished","success":true}"#, &[])
            .err()
            .checked()?
            .contains("artifact")
    );
    Ok(())
}

/// Require restoration and no attempted mutation after a broken compiler control.
///
/// # Errors
/// Return unexpected execution, changed source or file failure.
#[test]
fn bad_control_restores() -> Result<(), String> {
    let suite = controls()?;
    let probe = fixture(&suite, "implicit_provenance_casts")?;
    let directory = tempdir().checked()?;
    let path = directory.path();
    let prefix = prepare(path, &policies(&root()?)?, &suite)?;
    let rows = tool_probe(path, &prefix, &suite, probe, |_args| {
        Ok(ResultRow {
            code: 101,
            stdout: String::new(),
            stderr: "error: broken toolchain".into(),
        })
    })?;
    let [first, last] = <&[_; 2]>::try_from(rows.as_slice()).checked()?.each_ref();
    check_eq!([text(first, "phase")?, text(last, "phase")?], ["control", "restored"]);
    check!(rows.iter().all(|row| row.get("error").is_some()));
    check_eq!(
        fs::read_to_string(path.join("fixture/src/lib.rs"))
            .checked()?
            .replace("\r\n", "\n"),
        format!("{prefix}{}\n", probe.control)
    );
    Ok(())
}

/// Reject skipped and uncompilable samples or formatting changes outside the example.
///
/// # Errors
/// Return unexpected diagnostic status.
#[test]
fn exact_runtime_and_format() -> Result<(), String> {
    let suite = controls()?;
    for (name, changed, code, stdout, reason) in [
        (
            "doctest assertion",
            true,
            101_i32,
            "doctest compilation failed",
            "doctest result",
        ),
        ("doctest assertion", false, 0_i32, "running 0 tests", "doctest result"),
        (
            "doctest formatting",
            true,
            1_i32,
            "-fn f( ) {}\n+fn f() {}",
            "formatting changes",
        ),
    ] {
        let case = fixture(&suite, name)?;
        let source = if changed { case.changed()? } else { case.control.clone() };
        let output = ResultRow {
            code,
            stdout: stdout.into(),
            stderr: String::new(),
        };
        check!(
            verify(case, changed, &output, &source)
                .err()
                .checked()?
                .contains(reason)
        );
    }
    Ok(())
}

/// Exercise actual cargo fmt under hosted terminal color defaults, checking mutation and restoration.
///
/// # Errors
/// Return process, receipt, source or unexpected exit-code failures.
#[test]
fn hosted_format_probe() -> Result<(), String> {
    let suite = controls()?;
    let directory = tempdir().checked()?;
    let path = directory.path();
    let repo = root()?;
    let prefix = prepare(path, &policies(&repo)?, &suite)?;
    let mut env = environment(&repo, path)?;
    env.extend([
        ("GITHUB_ACTIONS".into(), "true".into()),
        ("CI".into(), "true".into()),
        ("TERM".into(), "xterm-256color".into()),
    ]);
    let lock = process(
        path,
        &env,
        &["cargo".into(), "generate-lockfile".into(), "--offline".into()],
    )?;
    check_eq!(lock.code, 0_i32, "{}", lock.stderr);
    let rows = tool_probe(path, &prefix, &suite, fixture(&suite, "doctest formatting")?, |args| {
        process(path, &env, args)
    })?;
    let [first, edited, last] = <&[_; 3]>::try_from(rows.as_slice()).checked()?.each_ref();
    for (row, phase, status) in [
        (first, "control", 0_i32),
        (edited, "mutation", 1_i32),
        (last, "restored", 0_i32),
    ] {
        check_eq!(text(row, "phase")?, phase);
        check_eq!(field(row, "exit")?, &json!(status));
        check!(row.get("error").is_none(), "unexpected diagnostic {row}");
    }
    check_eq!(text(first, "source_sha256")?, text(last, "source_sha256")?);
    check!(text(first, "source_sha256")? != text(edited, "source_sha256")?);
    Ok(())
}

/// Require both native lint evidence and warning denial, plus a visible counting assertion.
///
/// # Errors
/// Return missing controls, diagnostic mismatches or an accepted setup-only example.
#[test]
fn warning_denial_and_visible_examples() -> Result<(), String> {
    let suite = controls()?;
    let lint = fixture(&suite, "cargo::missing_lints_inheritance")?;
    for message in [
        "error: warnings are denied by `build.warnings` configuration",
        "warning: missing `[lints]` to inherit `[workspace.lints]`",
    ] {
        let output = ResultRow {
            code: 101,
            stdout: String::new(),
            stderr: message.into(),
        };
        check!(verify(lint, true, &output, "").err().checked()?.contains("inheritance"));
    }
    let case = fixture(&suite, "missing visible use and nontrivial assertion for count")?;
    check!(example_errors(&case.control)?.is_empty());
    check_eq!(example_errors(&case.changed()?)?, case.expected);
    Ok(())
}

/// Replay all seven inert suppression controls through the production scanner.
///
/// # Errors
/// Return unexpected findings, phase counts or hashes.
#[test]
fn source_control_receipts() -> Result<(), String> {
    let suite = controls()?;
    let directory = tempdir().checked()?;
    let path = directory.path();
    let prefix = prepare(path, &policies(&root()?)?, &suite)?;
    let records = source_checks(path, &prefix, &suite)?;
    check_eq!(records.len(), 21);
    for chunk in records.chunks(3) {
        let [first, edited, last] = <&[_; 3]>::try_from(chunk).checked()?.each_ref();
        check!(array(first, "findings")?.is_empty());
        check!(!array(edited, "findings")?.is_empty());
        check!(array(last, "findings")?.is_empty());
        check_eq!(text(first, "source_sha256")?, text(last, "source_sha256")?);
        check!(text(first, "source_sha256")? != text(edited, "source_sha256")?);
        check!(edited.get("error").is_none());
    }
    Ok(())
}

/// Require the final example and manifest to match before starting any command.
///
/// # Errors
/// Return any successful execution, unrelated diagnostic or file failure.
#[test]
fn final_execution_requires_restoration() -> Result<(), String> {
    let suite = controls()?;
    let directory = tempdir().checked()?;
    let path = directory.path();
    let prefix = prepare(path, &policies(&root()?)?, &suite)?;
    let empty = BTreeMap::new();
    check!(
        restored(path, &prefix, &suite, &empty)
            .err()
            .checked()?
            .contains("verified source")
    );
    fs::write(path.join("fixture/Cargo.toml"), "[package]").checked()?;
    check!(
        restored(path, &prefix, &suite, &empty)
            .err()
            .checked()?
            .contains("manifest")
    );
    Ok(())
}
