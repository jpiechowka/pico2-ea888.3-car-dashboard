//! Check real compiler exits and evidence ownership without running target code.
use alloc::collections::BTreeMap;
use std::fs;

use serde_json::Value;
use tempfile::tempdir;

use super::{Job, JobRun, Receipts, execute, inputs, inspect, markdown, strings, verify};
use crate::checks::{Checked as _, check, check_eq};
use crate::matrix::externs::PIN;
use crate::matrix::process_environment;
use crate::{evidence, files};

/// A normal compiler query, invalid request and missing working directory
/// must produce distinct persisted status rows even when the suite fails.
///
/// # Errors
/// Return any missing row, incorrect failure classification or re-used run.
#[test]
fn observed_statuses() -> Result<(), String> {
    let temp = tempdir().checked()?;
    let root = temp.path();
    let out = root.join("out");
    fs::create_dir_all(out.join("logs")).checked()?;
    let child = process_environment(PIN)?;
    let mut valid = Job::new(".", "rustc", "host", "fixture", "dev", "version");
    valid.argv = strings(&["rustc", "--version"]);
    let mut invalid = Job::new(".", "rustc", "host", "fixture", "dev", "invalid");
    invalid.argv = strings(&["rustc", "--print=invalid-query"]);
    let mut blocked = Job::new("missing", "rustc", "host", "fixture", "dev", "missing");
    blocked.argv = valid.argv.clone();
    let jobs = [valid, invalid, blocked];
    let failure = verify(root, &out, &child, &jobs, true, "strict").err().checked()?;
    check_eq!(failure, "Rust verification is incomplete");
    let summary = evidence::parse(&files::read(&out.join("summary.json"), 4096, "summary")?, "summary")?;
    for field in ["passed", "failed", "blocked"] {
        check_eq!(summary.get(field).and_then(Value::as_u64), Some(1_u64));
    }
    let raw = fs::read_to_string(out.join("results.jsonl")).checked()?;
    let results = raw
        .lines()
        .map(|line| evidence::parse(line.as_bytes(), "matrix result"))
        .collect::<Result<Vec<_>, _>>()?;
    check!(
        results
            .iter()
            .filter_map(|row| row.get("status")?.as_str())
            .eq(["passed", "failed", "blocked"])
    );
    check!(
        results
            .get(1)
            .checked()?
            .get("diagnostics")
            .and_then(Value::as_u64)
            .is_some_and(|count| count > 0)
    );
    check!(verify(root, &out, &child, &jobs, true, "strict").is_err());
    check!(execute(root, &[], ".", &child).code.is_none());
    temp.close().checked()
}

/// A changed Markdown command or ambiguous documented source cannot start a child.
/// Preparation must retain the caller's command and diagnostics buffers unchanged.
///
/// # Errors
/// Return a launched command, accepted stale input or unexpected filesystem result.
#[test]
fn prerequisite_boundaries() -> Result<(), String> {
    let dir = tempdir().checked()?;
    let root = dir.path();
    let mut job = Job::new(".", "library", "host", "default", "dev", "markdown");
    job.argv = strings(&["dashboard-tools", "examples", "--unexpected"]);
    check!(markdown(root, &job, root, &BTreeMap::new()).is_err());
    check!(!root.join("markdown-result.json").exists());
    job.expected = strings(&["src/lib.rs", "src/main.rs"]);
    job.extern_manifest = "Cargo.toml".into();
    let worker = JobRun {
        root,
        job: &job,
        index: 1,
        env: BTreeMap::new(),
        target: root,
        out: root,
    };
    let mut commands = Vec::new();
    let mut diagnostics = Vec::new();
    let mut prior = Receipts::default();
    let rejected = worker.perform(&mut diagnostics, &mut prior).err().checked()?;
    check_eq!(rejected, "missing successful all-target receipt");
    let error = worker.requirements(&mut commands, &mut diagnostics).err().checked()?;
    check_eq!(error, "missing unique documented source");
    check!(commands.is_empty() && diagnostics.is_empty());
    dir.close().checked()
}

/// Refuse an executable outside the owned fresh pool and never create evidence
/// from an unreadable source snapshot or malformed ELF within the pool.
///
/// # Errors
/// Return acceptance of a path escape, malformed image, or incomplete capture.
#[test]
fn image_boundaries() -> Result<(), String> {
    let folder = tempdir().checked()?;
    let root = folder.path();
    let target = root.join("build");
    fs::create_dir_all(&target).checked()?;
    check!(inputs(root).is_err());
    let job = Job::new(
        "firmware",
        "dashboard-pico2",
        "thumbv8m.main-none-eabihf",
        "demo",
        "release",
        "build",
    );
    let outside = root.join("stale.elf");
    let inside = target.join("broken.elf");
    for file in [&outside, &inside] {
        files::create(file, b"truncated")?;
        let problem = inspect(root, &job, file, &target, &BTreeMap::new(), root, 1)
            .err()
            .checked()?;
        check_eq!(
            problem,
            if file == &outside {
                "executable outside fresh Cargo output"
            } else {
                "truncated ELF header"
            }
        );
    }
    check!(!root.join("source-1.json").exists());
    folder.close().checked()
}
