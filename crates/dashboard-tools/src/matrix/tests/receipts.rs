//! Failure accounting for actual Cargo artifacts and execution reports.
use alloc::collections::BTreeMap;
use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};

use flate2::read::GzDecoder;
use serde_json::{Value, json};
use tempfile::tempdir;

use super::{job, root};
use crate::checks::{Checked as _, check, check_eq};
use crate::matrix::evaluate::{Counts, evaluate, generated, suites};
use crate::matrix::run::{audit_check_output, example_receipt};
use crate::matrix::{Capture, PICO, json_line, save_log};
use crate::sha;

/// A successful build marker, independent of any later test results.
const FINISH: &str = "{\"reason\":\"build-finished\",\"success\":true}\n";
/// Representative single-test summary.
const TEST: &str = "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\n";

/// Build a recorded compiler result from explicit `stdout`, `stderr` and `code`.
///
/// Return the byte-level capture for receipt verification.
fn observation(
    stdout: &str,
    stderr: &str,
    code: Option<i32>,
) -> Capture {
    Capture {
        code,
        stdout: stdout.as_bytes().to_vec(),
        stderr: stderr.as_bytes().to_vec(),
        error: None,
    }
}

/// Emit a single compiler-artifact row for the synthetic library under `directory`.
///
/// # Errors
/// Return serialization errors.
fn artifact(directory: &Path) -> Result<String, String> {
    json_line(&json!({"reason":"compiler-artifact","target":{"src_path":directory.join("src/lib.rs")}}))
}

/// Fail on broken output, warnings and missing evidence even after a clean process exit.
///
/// # Errors
/// Return a missed negative or unexpected positive rejection.
#[test]
fn diagnostics() -> Result<(), String> {
    let directory = root()?;
    let check = job("check")?;
    let compiled = artifact(&directory)?;
    let complete = format!("{compiled}{FINISH}");
    check!(
        evaluate(&directory, &check, &observation(&complete, "", Some(0_i32)))?
            .problems
            .is_empty()
    );
    for line in [
        "warning: cargo problem",
        "Warning: bad rustfmt key",
        "LINK : warning LNK9999: message",
        "rust-lld: warning: bad",
    ] {
        check!(
            !evaluate(&directory, &check, &observation(&complete, line, Some(0_i32)))?
                .problems
                .is_empty()
        );
    }
    let report = json_line(
        &json!({"reason":"compiler-message","message":{"level":"warning","code":{"code":"missing_docs"},"message":"undocumented","spans":[{"file_name":"src/lib.rs","line_start":7_u8,"column_start":3_u8,"is_primary":true}]}}),
    )?;
    let result = evaluate(
        &directory,
        &check,
        &observation(&format!("{report}{complete}"), "", Some(0_i32)),
    )?;
    check!(!result.problems.is_empty());
    let first = result.diagnostics.first().checked()?;
    check_eq!(first.get("lint").and_then(Value::as_str), Some("missing_docs"));
    check_eq!(
        first.get("spans"),
        Some(&json!([{"file_name":"src/lib.rs","line_start":7_u8,"column_start":3_u8}]))
    );
    for broken in [
        observation(&compiled, "", Some(0_i32)),
        observation(FINISH, "", Some(0_i32)),
        observation(&complete, "", Some(101_i32)),
        observation(&complete, "", None),
    ] {
        check!(!evaluate(&directory, &check, &broken)?.problems.is_empty());
    }
    check!(
        evaluate(
            &directory,
            &check,
            &observation(&format!("{{bad\n{complete}"), "", Some(0_i32))
        )
        .is_err()
    );
    Ok(())
}

/// Require every linked test executable to launch and each test to be counted exactly once.
///
/// Return an error if incomplete or double-counted results pass.
///
/// # Errors
/// Report missed filtered, ignored, unlaunched or forged tests.
#[test]
fn harness_observations() -> Result<(), String> {
    let directory = root()?;
    let doctest = job("doctest")?;
    let compiled = format!("{}{FINISH}", artifact(&directory)?);
    let read = |summary: &str| {
        evaluate(
            &directory,
            &doctest,
            &observation(&format!("{compiled}{summary}"), "", Some(0_i32)),
        )
    };
    check!(read(TEST)?.problems.is_empty());
    check!(!read("")?.problems.is_empty());
    check!(!read(&TEST.replace("1 passed", "0 passed"))?.problems.is_empty());
    for name in ["failed", "ignored", "measured", "filtered"] {
        check!(
            !read(&TEST.replace(&format!("0 {name}"), &format!("1 {name}")))?
                .problems
                .is_empty()
        );
    }
    let harness = job("test")?;
    let mut messages = String::new();
    for (name, file) in [("demo", "src/lib.rs"), ("resolver", "tests/resolver.rs")] {
        messages.push_str(&json_line(&json!({"reason":"compiler-artifact","target":{"name":name,"src_path":directory.join(file)},"executable":directory.join(name),"profile":{"test":true}}))?);
    }
    messages.push_str(FINISH);
    let summary = format!("test named ... ok\n{TEST}");
    let full = format!("{messages}{summary}{summary}");
    let launched = "Running lib (demo)\nRunning test (resolver)\n";
    check!(
        evaluate(&directory, &harness, &observation(&full, launched, Some(0_i32)))?
            .problems
            .is_empty()
    );
    for (output, stderr) in [
        (&full, ""),
        (&full, "Running lib (demo)\nRunning test (other)\n"),
        (&format!("{messages}{summary}"), launched),
        (&full.replace("named ... ok", "missing"), launched),
    ] {
        check!(
            !evaluate(&directory, &harness, &observation(output, stderr, Some(0_i32)))?
                .problems
                .is_empty()
        );
    }
    Ok(())
}

/// Prevent one reviewed suite's excess assertions from hiding another executable's missing tests.
///
/// Return an error if an underfilled suite passes.
///
/// # Errors
/// Report a mismatched native launch pairing.
#[test]
fn native_minima() -> Result<(), String> {
    let mut harness = job("test")?;
    "dashboard-build-profiles".clone_into(&mut harness.package);
    let programs = BTreeMap::from([
        (
            "crates/dashboard-build-profiles/src/lib.rs".into(),
            PathBuf::from("lib.exe"),
        ),
        (
            "crates/dashboard-build-profiles/tests/resolver.rs".into(),
            PathBuf::from("resolver.exe"),
        ),
    ]);
    let mut runs = ["resolver.exe".to_owned(), "lib.exe".to_owned()];
    let counts = [
        Counts {
            passed: 14,
            ..Counts::default()
        },
        Counts {
            passed: 2,
            ..Counts::default()
        },
    ];
    check!(suites(&harness, &programs, &runs, &counts).is_empty());
    check!(!suites(&harness, &programs, &runs, counts.get(..1).checked()?).is_empty());
    runs.reverse();
    check!(
        suites(&harness, &programs, &runs, &counts)
            .iter()
            .any(|message| message.contains("resolver.rs"))
    );
    check!(!suites(&harness, &BTreeMap::new(), &[], &[]).is_empty());
    Ok(())
}

/// Inspect actual generated source bytes inside the selected fresh Cargo pool.
///
/// # Errors
/// Return missing digests, out-of-pool acceptance or an accepted malformed generator.
#[test]
fn generated_bindings() -> Result<(), String> {
    let directory = root()?;
    let temp = tempdir().checked()?;
    let output = temp.path().join("build/out");
    fs::create_dir_all(&output).checked()?;
    let generated_file = output.join("clock_profile.rs");
    let bytes = b"/// Requested SPI rate in hertz.\npub const SPI: u32 = 125000;\n";
    fs::write(&generated_file, bytes).checked()?;
    let generator = "firmware/pico2/build.rs";
    let build = json_line(
        &json!({"reason":"compiler-artifact","package_id":"dashboard","target":{"kind":["custom-build"],"src_path":directory.join(generator)}}),
    )?;
    let emitted = json_line(&json!({"reason":"build-script-executed","package_id":"dashboard","out_dir":output}))?;
    let report = format!("{build}{emitted}{}{FINISH}", artifact(&directory)?);
    let mut check = job("check")?;
    "firmware".clone_into(&mut check.cwd);
    PICO.clone_into(&mut check.package);
    let mut result = evaluate(&directory, &check, &observation(&report, "", Some(0_i32)))?;
    let digests = generated(&mut result, temp.path())?;
    check_eq!(
        digests.get("firmware/pico2/build.rs/clock_profile.rs"),
        Some(&sha(bytes))
    );
    check!(result.problems.is_empty());
    check!(generated(&mut result, &temp.path().join("another")).is_err());
    fs::write(&generated_file, b"/*").checked()?;
    check!(generated(&mut result, temp.path()).is_err());
    let missing = evaluate(
        &directory,
        &check,
        &observation(&format!("{}{FINISH}", artifact(&directory)?), "", Some(0_i32)),
    )?;
    check!(missing.problems.iter().any(|problem| problem.contains(generator)));
    temp.close().checked()
}

/// Check missing example reports and standalone metadata setup using the real validators.
///
/// # Errors
/// Return a missed mismatched receipt or a rejected valid check artifact.
#[test]
fn example_controls() -> Result<(), String> {
    let temp = tempdir().checked()?;
    let file = temp.path().join("receipt.json");
    let example = job("examples-lib-demo")?;
    check!(example_receipt(&example, &file).is_err());
    fs::write(
        &file,
        br#"{"pin":"nightly-2026-12-27","errors":[],"commands":[{}],"configuration":["other"]}"#,
    )
    .checked()?;
    check!(example_receipt(&example, &file).is_err());
    let directory = root()?;
    let complete = format!("{}{FINISH}", artifact(&directory)?);
    let command = ["check".to_owned()];
    let source = directory.join("src/lib.rs");
    audit_check_output(
        &directory,
        &complete,
        temp.path(),
        &command,
        "demo",
        super::HOST,
        &source,
    )?;
    check!(audit_check_output(&directory, FINISH, temp.path(), &command, "demo", super::HOST, &source).is_err());
    check!(audit_check_output(&directory, &complete, temp.path(), &[], "demo", super::HOST, &source).is_err());
    temp.close().checked()
}

/// Preserve original raw bytes in one gzip stream, rejecting corrupt reused output.
///
/// Return an error on a round-trip mismatch or undetected corruption.
///
/// # Errors
/// Report failed decompression, duplicate storage or changed evidence acceptance.
#[test]
fn logs() -> Result<(), String> {
    let temp = tempdir().checked()?;
    let logs = temp.path().join("logs");
    fs::create_dir_all(&logs).checked()?;
    let data = b"error: failed prerequisite\n";
    let name = save_log(temp.path(), data)?;
    check_eq!(save_log(temp.path(), data)?, name);
    check_eq!(fs::read_dir(&logs).checked()?.count(), 1_usize);
    let file = temp.path().join(&name);
    let mut decoder = GzDecoder::new(fs::File::open(&file).checked()?);
    let mut raw = Vec::new();
    check_eq!(decoder.read_to_end(&mut raw).checked()?, data.len());
    check_eq!(raw, data);
    drop(decoder);
    fs::write(file, b"broken").checked()?;
    check!(save_log(temp.path(), data).is_err());
    temp.close().checked()
}
