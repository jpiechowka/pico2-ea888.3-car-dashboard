//! Push selection, durable negative controls and release prerequisites.
use alloc::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::Path;
use std::time::SystemTime;
use std::{env, fs};

use serde_json::{Value, json};
use tempfile::Builder;

use super::{coverage, git, live, policy, snapshot, trusted};
use crate::matrix::{self, Job};
use crate::{event, files, suppressions};

/// Exit status applies to the selected scope only.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Shared formatting, Clippy and independent controls.
    Quick,
    /// Full release prerequisites before partitioning.
    Preflight,
    /// Every job, including cross-target and expanded documentation.
    Full,
}
impl Mode {
    /// Return the exact mode from `args`.
    ///
    /// Missing prerequisites invalidate the push selection. See
    /// [`policy::verify::tests::selections`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/policy/verify.rs).
    ///
    /// # Errors
    /// Reject combined flags, explicit shortcuts and unknown names.
    fn parse(args: &[OsString]) -> Result<Self, String> {
        if args.is_empty() {
            return Ok(Self::Full);
        }
        if args.iter().eq(["--quick"]) {
            return Ok(Self::Quick);
        }
        if args.iter().eq(["--preflight"]) {
            return Ok(Self::Preflight);
        }
        Err("usage: dashboard-tools verify [--quick|--preflight]".into())
    }

    /// Return the stable mode used in stored receipts.
    ///
    /// Missing prerequisites invalidate the push selection. See
    /// [`policy::verify::tests::selections`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/policy/verify.rs).
    const fn label(self) -> &'static str {
        match self {
            Self::Quick => "quick",
            Self::Preflight => "preflight",
            Self::Full => "full",
        }
    }
}

/// Return whether `job` belongs to release prerequisites for the actual `host`.
///
/// Missing prerequisites invalidate the push selection. See
/// [`policy::verify::tests::selections`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/policy/verify.rs).
fn prerequisite(
    job: &Job,
    host: &str,
) -> bool {
    job.action == "fmt"
        || (job.cwd == "."
            && job.profile == "dev"
            && job.variant == "default"
            && job.target == host
            && if job.package == "workspace" {
                matches!(
                    job.action.as_str(),
                    "check-all" | "clippy" | "doc-public-lib" | "doc-private-lib" | "doctest"
                )
            } else {
                matches!(job.action.as_str(), "check" | "test" | "doctest")
            })
}

/// Return required jobs for `mode` from the complete `jobs` plan and active `host`.
///
/// Missing prerequisites invalidate the push selection. See
/// [`policy::verify::tests::selections`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/policy/verify.rs).
///
/// # Errors
/// Reject missing, duplicate or incomplete quick selections.
fn selected(
    jobs: &[Job],
    host: &str,
    mode: Mode,
) -> Result<Vec<Job>, String> {
    let selection = jobs
        .iter()
        .filter(|job| {
            prerequisite(job, host) && (mode != Mode::Quick || matches!(job.action.as_str(), "fmt" | "clippy"))
        })
        .cloned()
        .collect::<Vec<_>>();
    if mode == Mode::Quick {
        let roots = selection
            .iter()
            .filter(|job| job.action == "fmt")
            .map(|job| job.cwd.as_str())
            .collect::<BTreeSet<_>>();
        if roots != BTreeSet::from(matrix::WORKSPACES)
            || selection.len() != matrix::WORKSPACES.len().saturating_add(1)
            || selection.iter().filter(|job| job.action == "clippy").count() != 1
        {
            return Err("incomplete push coverage".into());
        }
    }
    Ok(selection)
}

/// Return the trusted commit for `root`. `provided` is mandatory in `ci`.
///
/// Missing prerequisites invalidate the push selection. See
/// [`policy::verify::tests::selections`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/policy/verify.rs).
///
/// # Errors
/// Return missing explicit CI authority, non-UTF-8 input or unresolved Git references.
fn revision(
    root: &Path,
    provided: Option<OsString>,
    ci: bool,
) -> Result<String, String> {
    if let Some(value) = provided {
        return value
            .into_string()
            .map_err(|_encoding| "invalid trusted base encoding".into());
    }
    if ci {
        return Err("missing trusted revision for CI".into());
    }
    let branches = git(root, &["for-each-ref", "--format=%(refname)", "refs/remotes"])?;
    let remote = "refs/remotes/origin/master";
    let name = if str::from_utf8(&branches)
        .map_err(|error| error.to_string())?
        .lines()
        .any(|entry| entry == remote)
    {
        remote
    } else {
        "HEAD"
    };
    let head = git(root, &["rev-parse", "--verify", name])?;
    Ok(str::from_utf8(&head)
        .map_err(|error| error.to_string())?
        .trim()
        .to_owned())
}

/// Record one independent `name` control with `args`, environment `child` and checkout `root`.
/// Return the actual success status after persisting bounded raw channels in `out`.
///
/// Nonzero child status and private streams must be retained for review. See
/// [`policy::verify::tests::failed_control`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/policy/verify.rs).
///
/// # Errors
/// Propagate receipt or logging failures. Never reuse a previous result.
fn control(
    root: &Path,
    out: &Path,
    name: &str,
    args: &[&str],
    child: &BTreeMap<String, String>,
) -> Result<bool, String> {
    let command = args.iter().map(|word| (*word).to_owned()).collect::<Vec<_>>();
    let result = matrix::execute(root, &command, ".", child);
    let ok = result.code == Some(0_i32) && result.error.is_none();
    let record = json!({"argv":command,"exit":result.code,"error":result.error,
        "stdout":matrix::save_log(out,&result.stdout)?,"stderr":matrix::save_log(out,&result.stderr)?});
    files::create(
        &out.join(format!("{name}.json")),
        matrix::json_line(&record)?.as_bytes(),
    )?;
    event(
        "verify",
        "control",
        format_args!(
            "name={name} passed={ok} stdout_bytes={} stderr_bytes={}",
            result.stdout.len(),
            result.stderr.len()
        ),
    )?;
    Ok(ok)
}

/// Run every control for `root` and `out` with `child` environment.
/// Return independent test, ABI and mutation status values, without short circuiting.
///
/// Nonzero child status and private streams must be retained for review. See
/// [`policy::verify::tests::failed_control`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/policy/verify.rs).
///
/// # Errors
/// Reject missing binary paths or failed receipt publication.
fn controls(
    root: &Path,
    out: &Path,
    child: &BTreeMap<String, String>,
) -> Result<[bool; 3], String> {
    let executable = env::current_exe().map_err(|error| error.to_string())?;
    let program = executable.to_str().ok_or("invalid verifier path")?;
    let tests = control(
        root,
        out,
        "tests",
        &[
            "cargo",
            "test",
            "--locked",
            "-p",
            "dashboard-tools",
            "-p",
            "dashboard-runner",
        ],
        child,
    )?;
    let abi = control(
        root,
        out,
        "abi",
        &[
            program,
            "abi",
            "--out",
            out.join("abi").to_str().ok_or("invalid ABI path")?,
        ],
        child,
    )?;
    let probes = control(
        root,
        out,
        "probes",
        &[
            program,
            "probes",
            "--report",
            out.join("probe-results.json").to_str().ok_or("invalid probe path")?,
        ],
        child,
    )?;
    Ok([tests, abi, probes])
}

/// Run one `mode` against `root`. Store results in `out` and update `record` as each phase finishes.
/// Return success only for the selected scope on unchanged candidate bytes.
///
/// New untracked files change candidate identity and invalidate stale plans. See
/// [`policy::tests::inventory_scope`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/policy/tests.rs).
///
/// # Errors
/// Reject changed policy, unverified tools, failed controls, incomplete jobs or final drift.
fn verify(
    root: &Path,
    out: &Path,
    mode: Mode,
    record: &mut Value,
) -> Result<(), String> {
    let before = snapshot(root)?;
    policy(root)?;
    let base = revision(
        root,
        env::var_os("RUST_POLICY_BASE"),
        env::var_os("GITHUB_ACTIONS").is_some(),
    )?;
    trusted(root, &base)?;
    let findings = suppressions::audit(root)?;
    if !findings.is_empty() {
        return Err(findings.join("\n"));
    }
    event("verify", "policy", format_args!("base={base} approval=matched"))?;
    let pin = matrix::toolchain(root, None)?;
    let mut child = matrix::process_environment(&pin)?;
    // Keep MSVC's longest dependency output below legacy path limits even in deep checkouts.
    // Isolate each verification from other builds and retain the target tree for replay.
    let target = Builder::new()
        .prefix("q-")
        .tempdir_in(root.join("target"))
        .map_err(|error| error.to_string())?
        .keep();
    let _target = child.insert(
        "CARGO_TARGET_DIR".into(),
        target.to_str().ok_or("invalid metadata path")?.into(),
    );
    let (host, members) = matrix::inventory(root, &pin, out, &child)?;
    coverage(root, &members)?;
    live::verify(root, out, &host, &child)?;
    let jobs = matrix::complete_plan(&pin, &host, &members)?;
    matrix::plan(out, &pin, &host, &members, &jobs, false)?;
    let first = selected(&jobs, &host, mode)?;
    event(
        "verify",
        "plan",
        format_args!("jobs={} prerequisites={}", jobs.len(), first.len()),
    )?;
    let remaining = jobs.len().checked_sub(first.len()).ok_or("invalid job count")?;
    *record = json!({"base":base,"sha256":before,"planned":jobs.len(),"mode":mode.label(),"complete":false,"unrun":remaining});
    let results = controls(root, out, &child)?;
    let stage = out.join("prerequisites");
    fs::create_dir_all(stage.join("logs")).map_err(|error| error.to_string())?;
    matrix::plan(&stage, &pin, &host, &members, &first, true)?;
    let checks = matrix::verify(root, &stage, &child, &first, true, "strict");
    let fields = record.as_object_mut().ok_or("invalid verification record")?;
    fields.extend([
        ("controls".into(), json!(results)),
        ("prerequisites".into(), Value::from(u8::from(checks.is_err()))),
    ]);
    checks?;
    if results.contains(&false) {
        return Err(format!("control failed, {remaining} jobs unverified"));
    }
    if mode == Mode::Full {
        let outcome = matrix::verify(root, out, &child, &jobs, false, "strict");
        let _updated = fields.remove("unrun");
        let _matrix = fields.insert("matrix".into(), Value::from(u8::from(outcome.is_err())));
        outcome?;
    }
    if before != snapshot(root)? {
        return Err("candidate changed during verification".into());
    }
    fields.extend([
        ("selected_passed".into(), Value::Bool(true)),
        ("complete".into(), Value::Bool(mode == Mode::Full)),
    ]);
    Ok(())
}

/// Run the verification selected by `args` and return success after publishing its scoped evidence.
///
/// Malformed operations fail before writing evidence or opening a device. See
/// [`tests::invalid_dispatch`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/main.rs).
///
/// # Errors
/// Preserve failure receipts and never issue release completion for a partial run.
pub(crate) fn run(args: &[OsString]) -> Result<(), String> {
    let mode = Mode::parse(args)?;
    let checkout = files::repo(&env::current_dir().map_err(|error| error.to_string())?)?;
    let root = matrix::evaluate::plain(&checkout);
    let parent = root.join("target");
    fs::create_dir_all(&parent).map_err(|error| error.to_string())?;
    let stamp = humantime::format_rfc3339_micros(SystemTime::now())
        .to_string()
        .replace([':', '-', '.'], "");
    let out = Builder::new()
        .prefix(&format!("rust-verification-{stamp}-"))
        .tempdir_in(parent)
        .map_err(|error| error.to_string())?
        .keep();
    fs::create_dir_all(out.join("logs")).map_err(|error| error.to_string())?;
    event(
        "verify",
        "start",
        format_args!("mode={} artifacts={}", mode.label(), out.display()),
    )?;
    let mut record = json!({"complete":false,"mode":mode.label(),"selected_passed":false});
    let result = verify(root, &out, mode, &mut record);
    files::json(&out.join("verification.json"), &record, 64 * 1024)?;
    result?;
    event(
        "verify",
        "passed",
        format_args!("mode={} release_complete={}", mode.label(), mode == Mode::Full),
    )
}

#[cfg(test)]
mod tests {
    //! Partial runs are never full releases.
    use std::fs;
    use std::path::Path;

    use super::{Job, Mode, matrix, revision, selected};
    use crate::checks::{Checked as _, check, check_eq};
    use crate::evidence;

    /// Return missing, duplicate and oversized quick selections or preflight drift.
    ///
    /// # Errors
    /// Return an incorrect control count, mode decision or missing revision error.
    #[test]
    fn selections() -> Result<(), String> {
        let job = |cwd: &str, action: &str| Job::new(cwd, "workspace", "host", "default", "dev", action);
        let mut jobs = matrix::WORKSPACES.map(|cwd| job(cwd, "fmt")).to_vec();
        jobs.push(job(".", "clippy"));
        let quick = jobs.clone();
        jobs.extend([job(".", "doctest"), job(".", "doc-private-lib")]);
        let release = jobs.clone();
        jobs.extend([job(".", "markdown"), job("host", "clippy")]);
        check_eq!(selected(&jobs, "host", Mode::Quick)?, quick);
        for mode in [Mode::Preflight, Mode::Full] {
            check_eq!(selected(&jobs, "host", mode)?, release);
        }
        for missing in &quick {
            let mut partial = jobs.clone();
            partial.retain(|entry| entry != missing);
            check!(selected(&partial, "host", Mode::Quick).is_err());
        }
        jobs.push(job(".", "clippy"));
        check!(selected(&jobs, "host", Mode::Quick).is_err());
        check_eq!(Mode::parse(&[])?.label(), "full");
        check!(Mode::parse(&["--quick".into(), "--preflight".into()]).is_err());
        check!(Mode::parse(&["other".into()]).is_err());
        check!(revision(Path::new("."), None, true).is_err());
        check_eq!(revision(Path::new("."), Some("value".into()), true)?, "value");
        Ok(())
    }

    /// Return a mismatch if the bounded child loses its exit status or either raw stream.
    ///
    /// # Errors
    /// Return any execution, capture or reread failure.
    #[test]
    fn failed_control() -> Result<(), String> {
        let base = tempfile::tempdir().checked()?;
        let root = base.path();
        fs::create_dir_all(root.join("logs")).checked()?;
        let environment = matrix::process_environment("nightly-2026-12-27")?;
        check!(!super::control(
            root,
            root,
            "bad",
            &["rustc", "--invalid-fixture-flag"],
            &environment
        )?);
        let receipt = evidence::parse(&fs::read(root.join("bad.json")).checked()?, "trial")?;
        check!(
            receipt
                .get("exit")
                .and_then(serde_json::Value::as_i64)
                .is_some_and(|code| code != 0)
        );
        for key in ["stdout", "stderr"] {
            check!(root.join(receipt.get(key).checked()?.as_str().checked()?).is_file());
        }
        check!(super::control(root, root, "bad", &["rustc", "--version"], &environment).is_err());
        base.close().checked()
    }
}
