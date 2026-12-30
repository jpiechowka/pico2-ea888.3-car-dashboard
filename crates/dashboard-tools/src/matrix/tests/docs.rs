//! Independent unit graphs and Cargo metadata for supplemental test and bench documentation.
use std::fs;
use std::path::Path;

use serde_json::{Value, json};
use tempfile::tempdir;

use super::HOST;
use crate::checks::{Checked as _, check, check_eq};
use crate::matrix::externs::{PIN, check_profile, library};
use crate::matrix::{coverage, documentation_externs, json_line};

/// Return the exact ordinary build profile and explicit harness `test` state.
fn profile(test: bool) -> Value {
    json!({"panic":"abort","opt_level":"3","debuginfo":0_u8,"overflow_checks":false,"debug_assertions":false,"test":test})
}

/// Construct a version 1 graph of a benchmark at `root` and direct dependencies
/// selected by the `mode`, either documentation or metadata-only checking.
///
/// Return the synthetic Cargo JSON tree.
fn graph(
    root: &Path,
    mode: &str,
) -> Value {
    let mut units = Vec::new();
    let mut dependencies = Vec::new();
    for (index, (name, alias)) in [("local", "local"), ("serde", "serde"), ("criterion", "timing")]
        .into_iter()
        .enumerate()
    {
        let features = if name == "local" { vec!["a"] } else { Vec::new() };
        units.push(json!({"pkg_id":name,"platform":HOST,"mode":"check","features":features,"profile":profile(false),"target":{"kind":["lib"],"name":name}}));
        if mode == "check" || name == "serde" {
            dependencies.push(json!({"index":index,"extern_crate_name":alias,"noprelude":false}));
        }
    }
    units.push(
        json!({"pkg_id":"local","platform":HOST,"mode":mode,"features":["a"],"profile":profile(false),
        "target":{"kind":["bench"],"name":"demo","src_path":root.join("bench.rs")},"dependencies":dependencies}),
    );
    json!({"version":1_u8,"roots":[3_u8],"units":units})
}

/// Write actual library metadata files under `root` and return their Cargo events.
///
/// # Errors
/// Return any fixture I/O failure.
fn artifacts(root: &Path) -> Result<Vec<Value>, String> {
    let mut events = Vec::new();
    let pool = root.join(HOST).join("release");
    for name in ["local", "serde", "criterion", "hidden"] {
        let dir = pool.join(name);
        fs::create_dir_all(&dir).checked()?;
        let path = dir.join(format!("lib{name}.rmeta"));
        fs::write(&path, []).checked()?;
        let features = if name == "local" { vec!["a"] } else { Vec::new() };
        let manifest = if name == "local" {
            root.join("Cargo.toml")
        } else {
            dir.join("Cargo.toml")
        };
        events.push(json!({"reason":"compiler-artifact","package_id":name,"features":features,
            "profile":profile(false),"target":{"kind":["lib"],"name":name},"manifest_path":manifest,"filenames":[path]}));
    }
    let file = pool.join("libdemo.rmeta");
    fs::write(&file, []).checked()?;
    events.push(json!({"reason":"compiler-artifact","package_id":"local","features":["a"],"profile":profile(true),
        "target":{"kind":["bench"],"name":"demo","src_path":root.join("bench.rs")},"manifest_path":root.join("Cargo.toml"),"filenames":[file]}));
    events.push(json!({"reason":"build-finished","success":true}));
    Ok(events)
}

/// Replay the documentation and `checked` selector graphs under `root`, followed by `events`.
///
/// # Errors
/// Return unexpected query flags, evidence errors or malformed graph inputs.
fn run(
    root: &Path,
    checked: &Value,
    events: &[Value],
) -> Result<Vec<String>, String> {
    let output = events.iter().map(json_line).collect::<Result<Vec<_>, _>>()?.concat();
    let mut responses = [json_line(&graph(root, "doc"))?, json_line(checked)?, output].into_iter();
    let request = |flags: &[String]| -> Result<String, String> {
        let action = flags.first().checked()?;
        check_eq!(
            flags.iter().any(|token| token == "-Zpanic-abort-tests"),
            action == "check"
        );
        responses.next().checked()
    };
    documentation_externs(
        request,
        &["--bench".into(), "demo".into()],
        &root.join("Cargo.toml"),
        &root.join("bench.rs"),
        HOST,
        root,
    )
}

/// Distinguish a renamed direct development dependency from a search-only transitive dependency.
///
/// # Errors
/// Return wrong dependency flags and any accepted graph substitution.
#[test]
fn direct_edges() -> Result<(), String> {
    let directory = tempdir().checked()?;
    let root = directory.path();
    let checked = graph(root, "check");
    let events = artifacts(root)?;
    let args = run(root, &checked, &events)?;
    let compiled = root.join(HOST).join("release");
    let mut expected = vec![
        "--extern".to_owned(),
        format!("local={}", compiled.join("local").join("liblocal.rmeta").display()),
        format!(
            "--extern=timing={}",
            compiled.join("criterion").join("libcriterion.rmeta").display()
        ),
    ];
    expected.extend(
        ["criterion", "hidden", "local", "serde"].map(|name| format!("-Ldependency={}", compiled.join(name).display())),
    );
    check_eq!(args, expected);
    for (path, replacement) in [
        ("/version", json!(true)),
        ("/units/3/platform", json!("foreign")),
        ("/units/3/profile/panic", json!("unwind")),
        ("/units/3/features", json!([])),
        ("/units/0/features", json!([])),
        ("/units/3/target/kind", json!(["test"])),
        ("/units/3/pkg_id", json!("foreign")),
        ("/units/3/dependencies/1/index", json!(2_u8)),
        ("/units/3/dependencies/2/noprelude", json!(true)),
        ("/units/3/dependencies/1/index", json!(-1_i32)),
        ("/units/3/dependencies/1/extern_crate_name", json!("local")),
    ] {
        let mut bad = checked.clone();
        *bad.pointer_mut(path).checked()? = replacement;
        check!(run(root, &bad, &events).is_err(), "accepted {path}");
    }
    directory.close().checked()
}

/// Ensure wrong artifacts, selector stubs and unsuccessful completion cannot grant externs.
///
/// # Errors
/// Return any accepted invalid profile, event, file or execution.
#[test]
fn artifacts_and_profiles() -> Result<(), String> {
    let directory = tempdir().checked()?;
    let root = directory.path();
    let checked = graph(root, "check");
    let events = artifacts(root)?;
    for (index, path, replacement) in [
        (4_usize, "/profile/test", json!(false)),
        (4, "/profile/opt_level", json!("0")),
        (4, "/features", json!([])),
        (4, "/filenames", json!([])),
        (4, "/filenames", json!([root.join("missing.rmeta")])),
        (4, "/manifest_path", json!(root.join("other"))),
        (0, "/features", json!(["other"])),
        (0, "/manifest_path", json!(root.join("other"))),
        (0, "/filenames", json!([root.join("../outside.rmeta")])),
        (5, "/success", json!(1_u8)),
    ] {
        let mut bad = events.clone();
        *bad.get_mut(index).checked()?.pointer_mut(path).checked()? = replacement;
        check!(run(root, &checked, &bad).is_err(), "accepted {index} {path}");
    }
    for index in [0_usize, 1, 2, 4, 5] {
        let mut missing = events.clone();
        let _lost = missing.remove(index);
        check!(run(root, &checked, &missing).is_err());
        let mut extra = events.clone();
        extra.push(events.get(index).checked()?.clone());
        check!(run(root, &checked, &extra).is_err());
    }
    for level in ["error", "warning"] {
        let mut bad = events.clone();
        bad.push(json!({"reason":"compiler-message","message":{"level":level}}));
        check!(run(root, &checked, &bad).is_err());
    }
    let manifest = root.join("Cargo.toml");
    let only = json_line(events.first().checked()?)?;
    check!(library(&only, &manifest)?.starts_with("local="));
    check!(library(&only.repeat(2), &manifest).is_err());
    check!(library("", &manifest).is_err());
    let mut malformed = profile(false);
    *malformed.get_mut("debug_assertions").checked()? = json!(0_u8);
    check!(check_profile(&malformed, &profile(false), "local", false).is_err());
    directory.close().checked()
}

/// Preserve source owners, aliases, scenarios, execution mode and assertion counts.
///
/// # Errors
/// Return lost coverage or acceptance of unverified test execution.
#[test]
fn coverage_contracts() -> Result<(), String> {
    let mut document = json!({"pin":PIN,"errors":[],"items":[{"kind":"fn","name":"read","location":"src/lib.rs:10","module":["example"],"owner":["Device"],"public":true,"aliases":["fetch"],"linked_test":"smoke"}],
        "tests":[{"name":"src/lib.rs - read (line 12)","result":"executed","clippy":true,"assertions":3_u8}]});
    let counts = coverage(&document)?;
    check_eq!(counts.len(), 5_usize);
    check_eq!(
        counts.get(&vec![
            "assertions".into(),
            "src/lib.rs - read".into(),
            "executed".into()
        ]),
        Some(&3_u64)
    );
    *document.pointer_mut("/tests/0/name").checked()? = json!("src/lib.rs - read (line 26)");
    check_eq!(coverage(&document)?, counts);
    *document.pointer_mut("/tests/0/clippy").checked()? = json!(false);
    check!(coverage(&document).is_err());
    Ok(())
}
