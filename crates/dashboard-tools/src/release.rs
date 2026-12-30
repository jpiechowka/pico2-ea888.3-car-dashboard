//! Same-run partitioning and replay for the strict Windows release verification.
//!
//! Only locally regenerated jobs can execute. A shard uploads checked examples and
//! content identities. The merger verifies the complete ordered plan and replays
//! the original reports before asking the local Markdown harness to run.
use alloc::collections::{BTreeMap, BTreeSet};
use core::cmp::Reverse;
use std::ffi::OsString;
use std::path::Path;
use std::{env, fs};

use serde::Serialize;
use serde_json::json;
use sha2::{Digest as _, Sha256};
use tempfile::Builder;

use crate::matrix::{self, Job};
use crate::{event, files, output, policy, sha};
mod reports;
mod rows;
mod shards;
#[cfg(test)]
mod tests;

/// Required number of partitions in one complete workflow attempt.
const SHARDS: usize = 128;
/// Stable, mutually exclusive release verification actions.
const USAGE: &str = "usage: dashboard-tools release --list | --shard N | --merge";
/// Environment fields shared by the same trusted run, excluding per-runner identities.
const WORKFLOW: [&str; 6] = [
    "GITHUB_RUN_ID",
    "GITHUB_RUN_ATTEMPT",
    "GITHUB_REPOSITORY",
    "GITHUB_WORKFLOW_REF",
    "RUNNER_OS",
    "RUNNER_ARCH",
];

/// Return a SHA-256 digest of the canonical JSON line for `value`.
///
/// Recomputing an outer digest cannot legitimize altered inner evidence. See
/// [`release::tests::independent_merge`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/release/tests.rs).
///
/// # Errors
/// Return serialization errors.
fn digest<Data>(value: &Data) -> Result<String, String>
where
    Data: Serialize + ?Sized,
{
    Ok(sha(matrix::json_line(value)?.as_bytes()))
}

/// Require exactly `length` lowercase hexadecimal characters in `text`.
///
/// Return true only for the canonical spelling.
///
/// A malformed revision prevents the plan identity from being computed. See
/// [`release::tests::invocation_identity`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/release/tests.rs).
fn hexadecimal(
    text: &str,
    length: usize,
) -> bool {
    text.len() == length
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
}

/// Return a job's native test owner, identical across its ARM, Wasm and native variants.
///
/// Use the working directory, package, variant and profile of `job`.
///
/// A release example cannot reuse development-profile test evidence. See
/// [`release::tests::local_failures`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/release/tests.rs).
fn owner(job: &Job) -> [&str; 4] { [&job.cwd, &job.package, &job.variant, &job.profile] }

/// Distribute every non-Markdown row in `jobs` into `count` groups of related configurations.
/// Stable first-seen group order and the first shortest shard break ties.
///
/// Return ordered shards, keeping related jobs together.
///
/// A native test and its matching cross-target example remain in the same shard. See
/// [`release::tests::partitioning`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/release/tests.rs).
///
/// # Errors
/// Reject duplicate jobs, a missing or multiple Markdown job, unsupported counts and empty shards.
fn partition(
    jobs: &[Job],
    count: usize,
) -> Result<Vec<Vec<Job>>, String> {
    let (last, prior) = jobs.split_last().ok_or("missing release plan")?;
    if last.action != "markdown" || !(1..=256).contains(&count) {
        return Err("invalid release plan or shard count".into());
    }
    let mut groups = Vec::<Vec<&Job>>::new();
    let mut owners = BTreeMap::new();
    let mut labels = BTreeSet::from([last.label.as_str()]);
    for job in prior {
        if job.action == "markdown" || !labels.insert(job.label.as_str()) {
            return Err("duplicate release job".into());
        }
        let index = *owners.entry(owner(job)).or_insert_with(|| {
            let next = groups.len();
            groups.push(Vec::new());
            next
        });
        groups.get_mut(index).ok_or("invalid release group index")?.push(job);
    }
    groups.sort_by_key(|group| Reverse(group.len()));
    let mut shards = vec![Vec::<Job>::new(); count];
    for group in groups {
        let selected = shards
            .iter_mut()
            .min_by_key(|shard| shard.len())
            .ok_or("missing release partition")?;
        selected.extend(group.into_iter().cloned());
    }
    if shards.iter().any(Vec::is_empty) {
        return Err("empty release shard".into());
    }
    Ok(shards)
}

/// Bind the complete ordered `jobs` and their environment to `commit` and one-based
/// shard `index`. Index zero identifies the full plan, including Markdown.
///
/// Return the digest identifying the assigned work.
///
/// Reordering jobs or changing the commit or shard changes the execution identity. See
/// [`release::tests::invocation_identity`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/release/tests.rs).
///
/// # Errors
/// Reject malformed commit identities and serialization failures.
fn identity(
    jobs: &[Job],
    commit: &str,
    index: usize,
) -> Result<String, String> {
    if !hexadecimal(commit, 40) {
        return Err("missing release commit".into());
    }
    let mut state = Sha256::new();
    state.update(format!("{commit}:{index}\n"));
    for job in jobs {
        state.update(matrix::json_line(job)?);
    }
    Ok(dashboard_config_tools::hex_bytes(&state.finalize()))
}

/// Require a clean `status` and exact `head` matching the workflow `trigger`.
///
/// Return success only for the expected clean checkout.
///
/// A modified source or a different trigger commit blocks a release. See
/// [`release::tests::invocation_identity`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/release/tests.rs).
///
/// # Errors
/// Reject missing or changed commit identity and all modified or untracked sources.
fn clean(
    head: &str,
    trigger: &str,
    status: &[u8],
) -> Result<(), String> {
    if !hexadecimal(head, 40) || head != trigger {
        return Err("release checkout does not match workflow trigger".into());
    }
    if !status.is_empty() {
        return Err("dirty release checkout".into());
    }
    Ok(())
}

/// Read the trigger-bound commit and complete source snapshot under `root`.
///
/// Return the commit ID and source digest.
///
/// An unavailable checkout fails before a release can use any source snapshot. See
/// [`release::tests::trigger_guards`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/release/tests.rs).
///
/// # Errors
/// Reject a missing workflow trigger, Git errors or dirty checkout.
fn checkout(root: &Path) -> Result<(String, String), String> {
    let head = policy::git(root, &["rev-parse", "HEAD"])?;
    let commit = str::from_utf8(&head).map_err(|error| error.to_string())?.trim();
    let trigger = env::var("GITHUB_SHA").map_err(|_missing| "missing workflow trigger")?;
    let status = policy::git(root, &["status", "--porcelain=v1", "-z", "--untracked-files=all"])?;
    clean(commit, &trigger, &status)?;
    Ok((commit.into(), policy::snapshot(root)?))
}

/// Bind `jobs` under `root` to the checked `before` commit and source snapshot,
/// exact `host`, saved compiler identities in `out` and workflow `invocation`.
///
/// Return a deterministic identifier for comparing release stages.
///
/// The program version and lockfiles replace the retired Python runtime tuple.
/// Individual executable hashes are kept in each receipt because runner paths can differ.
///
/// Changing one lockfile or workflow attempt invalidates the run identity. See
/// [`release::tests::invocation_identity`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/release/tests.rs).
///
/// # Errors
/// Reject missing environment values, lockfiles, version evidence or malformed identities.
fn context(
    root: &Path,
    before: &(String, String),
    jobs: &[Job],
    out: &Path,
    host: &str,
    invocation: &BTreeMap<String, String>,
) -> Result<String, String> {
    let mut workflow = BTreeMap::new();
    for key in WORKFLOW {
        let value = invocation
            .get(key)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| format!("missing workflow identity {key}"))?;
        let _member = workflow.insert(key, value);
    }
    let mut locks = BTreeMap::new();
    for workspace in matrix::WORKSPACES {
        let bytes = files::read(
            &root.join(workspace).join("Cargo.lock"),
            matrix::OUTPUT_LIMIT,
            "release lockfile",
        )?;
        let _digest = locks.insert(workspace, sha(&bytes));
    }
    let tools = reports::read_json(&out.join("versions.json"))?;
    digest(
        &json!({"schema":3_u8,"plan":identity(jobs,&before.0,0)?,"shards":SHARDS,"snapshot":before.1,
        "host":host,"tools":tools,"dashboard_tools":env!("CARGO_PKG_VERSION"),"lockfiles":locks,"workflow":workflow}),
    )
}

/// A single supported release action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    /// Emit the one-based shard inventory without inspecting the checkout.
    List,
    /// Execute exactly one validated, one-based partition.
    Shard(
        /// Position in the complete one-based workflow partition inventory.
        usize,
    ),
    /// Revalidate all receipts and run the final Markdown check.
    Merge,
}

/// Parse `args` without supporting arbitrary jobs, commands or input paths.
///
/// Return exactly one list, execution or merge action.
///
/// Zero, out-of-range and combined shard selections are rejected. See
/// [`release::tests::partitioning`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/release/tests.rs).
///
/// # Errors
/// Reject unknown or combined actions and invalid partition indexes.
fn action(args: &[OsString]) -> Result<Action, String> {
    if args.iter().eq(["--list"]) {
        return Ok(Action::List);
    }
    if args.iter().eq(["--merge"]) {
        return Ok(Action::Merge);
    }
    let mut values = args.iter();
    let flag = values.next().and_then(|value| value.to_str()).ok_or(USAGE)?;
    let number = if flag == "--shard" {
        values.next().and_then(|value| value.to_str()).ok_or(USAGE)?
    } else {
        flag.strip_prefix("--shard=").ok_or(USAGE)?
    };
    let index = number.parse::<usize>().map_err(|_invalid| USAGE)?;
    if values.next().is_some() || !(1..=SHARDS).contains(&index) {
        return Err(USAGE.into());
    }
    Ok(Action::Shard(index))
}

/// Execute one release verification or listing action selected by `args`.
/// No workflow dispatch, publication, device action or arbitrary command is exposed.
///
/// Return success once the selected action publishes its own results.
///
/// Invalid or conflicting selectors stop before any release action. See
/// [`release::tests::trigger_guards`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/release/tests.rs).
///
/// # Errors
/// Reject policy, checkout and receipt drift, any failed partition or incomplete Markdown replay.
pub(crate) fn run(args: &[OsString]) -> Result<(), String> {
    if args.iter().eq(["--help"]) || args.iter().eq(["-h"]) {
        return output(USAGE.as_bytes());
    }
    let selected = action(args)?;
    if selected == Action::List {
        return output(&serde_json::to_vec(&(1..=SHARDS).collect::<Vec<_>>()).map_err(|error| error.to_string())?);
    }
    let checkout_path = files::repo(&env::current_dir().map_err(|error| error.to_string())?)?;
    let root = matrix::evaluate::plain(&checkout_path);
    let before = checkout(root)?;
    let pin = matrix::toolchain(root, None)?;
    policy::policy(root)?;
    let target = root.join("target");
    fs::create_dir_all(&target).map_err(|error| error.to_string())?;
    let out = Builder::new()
        .prefix("release-")
        .tempdir_in(&target)
        .map_err(|error| error.to_string())?
        .keep();
    fs::create_dir_all(out.join("logs")).map_err(|error| error.to_string())?;
    let mut environment = matrix::process_environment(&pin)?;
    let _metadata = environment.insert(
        "CARGO_TARGET_DIR".into(),
        out.join("metadata").to_str().ok_or("non-UTF-8 build output")?.into(),
    );
    let (host, members) = matrix::inventory(root, &pin, &out, &environment)?;
    policy::coverage(root, &members)?;
    let jobs = matrix::complete_plan(&pin, &host, &members)?;
    let partitions = partition(&jobs, SHARDS)?;
    let run = context(root, &before, &jobs, &out, &host, &environment)?;
    let folder = target.join("release-receipts");
    let producer = shards::Producer::current()?;
    match selected {
        Action::Shard(index) => {
            let batch = partitions.get(index.checked_sub(1).ok_or(USAGE)?).ok_or(USAGE)?;
            event(
                "release",
                "shard",
                format_args!("index={index} count={SHARDS} jobs={} commit={}", batch.len(), before.0),
            )?;
            matrix::plan(&out, &pin, &host, &members, batch, true)?;
            matrix::verify(root, &out, &environment, batch, true, "strict")?;
            if before != checkout(root)? || producer != shards::Producer::current()? {
                return Err("release checkout or executable changed during shard".into());
            }
            shards::publish(&folder, index, batch, &before.0, &run, &out, &producer)?;
        }
        Action::Merge => {
            event(
                "release",
                "merge",
                format_args!("validating {SHARDS} partitions against {} regenerated jobs", jobs.len()),
            )?;
            shards::merge(&folder, &partitions, &before.0, &run, &out)?;
            reports::markdown(root, jobs.last().ok_or("missing Markdown job")?, &out, &environment)?;
        }
        Action::List => return Err("listing does not execute a release plan".into()),
    }
    if before != checkout(root)? || producer != shards::Producer::current()? {
        return Err("release checkout or executable changed".into());
    }
    event(
        "release",
        "verified",
        format_args!(
            "commit={} complete_matrix={} producer_sha256={}",
            before.0,
            selected == Action::Merge,
            producer.sha256
        ),
    )
}
