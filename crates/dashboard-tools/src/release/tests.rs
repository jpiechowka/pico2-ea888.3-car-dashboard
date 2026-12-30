//! No-publish release checks with independent workflow, report and log fixtures.
use alloc::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::{env, fs};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use tempfile::{TempDir, tempdir};

use super::shards::{self, Producer};
use super::{Action, Job, SHARDS, WORKFLOW, action, clean, context, digest, identity, owner, partition, reports, rows};
use crate::checks::{Checked as _, check, check_eq};
use crate::matrix::{self, ARM, WASM, json_line, save_log};
use crate::quality_fixtures::examples;
use crate::{files, sha};

/// Fixed native compiler target used for synthetic native receipts on all hosts.
const HOST: &str = "x86_64-pc-windows-msvc";
/// Placeholder commit of the required width for fixture identity comparisons.
const COMMIT: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
/// Stable fixture workflow context.
const RUN: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

/// Return an isolated host, cross or Markdown fixture `job` for `target` and `action`.
fn job(
    target: &str,
    action: &str,
) -> Job {
    let test = action == "test";
    let markdown = action == "markdown";
    let package = if markdown { "workspace" } else { "fixture" };
    let command = if test {
        vec![
            "cargo",
            "+nightly-2026-12-27",
            "test",
            "--locked",
            "-p",
            "fixture",
            "--target",
            target,
        ]
    } else if markdown {
        vec!["dashboard-tools", "examples", "--markdown"]
    } else {
        vec![
            "dashboard-tools",
            "examples",
            "--package",
            "fixture",
            "--target",
            target,
            "--lib",
        ]
    };
    Job {
        label: format!("root/{package}/{target}/default/dev/{action}"),
        cwd: ".".into(),
        package: package.into(),
        target: target.into(),
        variant: "default".into(),
        profile: "dev".into(),
        action: action.into(),
        argv: command.into_iter().map(String::from).collect(),
        env: BTreeMap::new(),
        pool: if test { "build".into() } else { "examples".into() },
        expected: if test { vec!["src/lib.rs".into()] } else { Vec::new() },
        images: Vec::new(),
        extern_manifest: String::new(),
    }
}

/// Return one native test and its corresponding native and cross examples.
fn jobs() -> Vec<Job> {
    vec![
        job(HOST, "test"),
        job(HOST, "examples-lib-fixture"),
        job(ARM, "examples-lib-fixture"),
    ]
}

/// Check the CLI and every configuration group against two deterministic partitions.
///
/// # Errors
/// Return lost ownership, a changed row order or invalid selectors.
#[test]
fn partitioning() -> Result<(), String> {
    let mut plan = jobs();
    plan.push(job(WASM, "examples-lib-fixture"));
    let mut release = plan.clone();
    for row in &mut release {
        "release".clone_into(&mut row.profile);
        row.label = row.label.replace("/dev/", "/release/");
    }
    let markdown = job(HOST, "markdown");
    let mut full = plan.clone();
    full.extend(release.clone());
    full.push(markdown.clone());
    let shards = partition(&full, 2)?;
    check_eq!(shards, vec![plan.clone(), release]);
    check_eq!(partition(&full, 2)?, shards);
    check!(partition(&plan, 2).is_err());
    let mut repeated = full.clone();
    repeated.insert(0, job(HOST, "test"));
    check!(partition(&repeated, 2).is_err());
    repeated.insert(0, markdown);
    check!(partition(&repeated, 2).is_err());
    for count in [0, 3, 257] {
        check!(partition(&full, count).is_err());
    }
    check_eq!(SHARDS, 128_usize);
    check_eq!(action(&["--list".into()])?, Action::List);
    check_eq!(action(&["--shard", "128"].map(OsString::from))?, Action::Shard(128));
    check_eq!(action(&["--merge".into()])?, Action::Merge);
    for args in [
        vec![],
        vec!["--shard", "0"],
        vec!["--shard", "129"],
        vec!["--list", "--merge"],
        vec!["--shard=2", "--merge"],
    ] {
        check!(action(&args.into_iter().map(OsString::from).collect::<Vec<_>>()).is_err());
    }
    Ok(())
}

/// Bind command order, revision, invocation, lockfiles, compiler and source identities.
///
/// # Errors
/// Return any identity collision, unexpected checkout acceptance or fixture failure.
#[test]
fn invocation_identity() -> Result<(), String> {
    let plan = jobs();
    let mut altered = plan.clone();
    let initial = identity(&plan, COMMIT, 1)?;
    altered.reverse();
    check!(identity(&altered, COMMIT, 1)? != initial);
    altered.reverse();
    let _flags = altered
        .first_mut()
        .checked()?
        .env
        .insert("RUSTFLAGS".into(), "changed".into());
    check!(identity(&altered, COMMIT, 1)? != initial);
    check!(identity(&plan, &"c".repeat(40), 1)? != initial);
    check!(identity(&plan, COMMIT, 2)? != initial);
    check!(identity(&plan, "wrong", 1).is_err());
    clean(COMMIT, COMMIT, b"")?;
    check!(clean(COMMIT, "different", b"").is_err());
    check!(clean(COMMIT, COMMIT, b" M source.rs").is_err());
    let sandbox = tempdir().checked()?;
    let root = sandbox.path();
    for workspace in matrix::WORKSPACES {
        let dir = root.join(workspace);
        fs::create_dir_all(&dir).checked()?;
        files::create(&dir.join("Cargo.lock"), b"frozen")?;
    }
    let tools = root.join("versions.json");
    files::create(&tools, br#"{"rustc":"build one"}"#)?;
    let mut workflow: BTreeMap<_, _> = WORKFLOW
        .into_iter()
        .map(|name| (name.to_owned(), "fixture".to_owned()))
        .collect();
    let before = (COMMIT.to_owned(), "a".repeat(64));
    let initial_context = context(root, &before, &plan, root, HOST, &workflow)?;
    check!(initial_context != context(root, &before, &altered, root, HOST, &workflow)?);
    let other = (COMMIT.to_owned(), "b".repeat(64));
    check!(initial_context != context(root, &other, &plan, root, HOST, &workflow)?);
    "retry".clone_into(workflow.get_mut("GITHUB_RUN_ATTEMPT").checked()?);
    check!(initial_context != context(root, &before, &plan, root, HOST, &workflow)?);
    "fixture".clone_into(workflow.get_mut("GITHUB_RUN_ATTEMPT").checked()?);
    fs::write(&tools, br#"{"rustc":"build two"}"#).checked()?;
    check!(initial_context != context(root, &before, &plan, root, HOST, &workflow)?);
    fs::write(&tools, br#"{"rustc":"build one"}"#).checked()?;
    fs::write(root.join("firmware/Cargo.lock"), b"changed").checked()?;
    check!(initial_context != context(root, &before, &plan, root, HOST, &workflow)?);
    sandbox.close().checked()
}

/// Return one version-pinned example report for the fixture `job` and `native` mode.
fn report(
    job: &Job,
    native: bool,
) -> Value {
    json!({
        "pin":examples::PIN,"rustdoc":format!("rustdoc nightly\ncommit-hash: {}\n",examples::COMMIT),
        "commands":[{"args":["rustdoc",format!("+{}",examples::PIN),"-Vv"],"status":0_u8}],"errors":[],"edition":"2024",
        "configuration":["--locked","--package","fixture","--target",job.target,"--message-format=json-render-diagnostics","--lib"],
        "items":[{"kind":"function","name":"read","location":"src/lib.rs:1","public":true,"aliases":[],"linked_test":null}],
        "tests":[{"name":"read","discovered":native,"result":if native{"executed"}else{"compiled"},"clippy":true,
            "assertions":1_u8,"compiled_sha256":"d".repeat(64),"displayed_sha256":"e".repeat(64),"info":"rust"}]
    })
}

/// Disposable native and ARM observations, including real compressed log streams.
struct Fixture {
    /// Owned temporary directory.
    root: TempDir,
    /// Original matrix evidence.
    out: PathBuf,
    /// Dedicated publication directory.
    receipts: PathBuf,
    /// Independent command order.
    jobs: Vec<Job>,
    /// Actual synthetic compiler evidence rows.
    rows: Vec<Value>,
    /// Local executable identity.
    producer: Producer,
}

impl Fixture {
    /// Create a real receipt fixture containing one native execution and one cross check.
    ///
    /// # Errors
    /// Return path, log or report serialization failures.
    fn new() -> Result<Self, String> {
        let root = tempdir().checked()?;
        let out = root.path().join("output");
        let receipts = root.path().join("receipts");
        fs::create_dir_all(out.join("logs")).checked()?;
        fs::create_dir_all(out.join("examples")).checked()?;
        let producer = Producer {
            path: env::current_exe().checked()?.to_str().checked()?.to_owned(),
            sha256: "c".repeat(64),
        };
        let tests = save_log(&out, b"test tests::read ... ok\n")?;
        let empty = save_log(&out, &[])?;
        let jobs = jobs();
        let mut rows = Vec::new();
        for (index, entry) in (1_usize..).zip(&jobs) {
            let mut row = json!({"label":entry.label,"index":index,"exit":0_u8,"status":"passed","problems":[],"compiled":entry.expected,
                "stdout":empty,"stderr":empty,"target_dir":out.join("build"),"seconds":0.1_f64,"diagnostics":0_u8,"tests":[],"generated":{},"argv":entry.argv});
            let fields = row.as_object_mut().checked()?;
            if entry.action == "test" {
                let _log = fields.insert("stdout".into(), tests.clone().into());
                let _cases = fields.insert(
                    "tests".into(),
                    json!([{"passed":1_u8,"failed":0_u8,"ignored":0_u8,"measured":0_u8,"filtered":0_u8}]),
                );
            } else {
                let native = entry.target == HOST;
                let file = out.join("examples").join(format!("{index}.json"));
                let bytes = json_line(&report(entry, native))?;
                files::create(&file, bytes.as_bytes())?;
                let _hash = fields.insert("example_sha256".into(), sha(bytes.as_bytes()).into());
                let mut argv = entry.argv.clone();
                argv.first_mut().checked()?.clone_from(&producer.path);
                argv.extend([
                    "--test-results".into(),
                    out.join(&tests).display().to_string(),
                    "--report".into(),
                    file.display().to_string(),
                ]);
                let _command = fields.insert("argv".into(), json!(argv));
                let _host = fields.insert("host_scenarios_for_cross_build".into(), Value::Bool(!native));
            }
            rows.push(row);
        }
        Ok(Self {
            root,
            out,
            receipts,
            jobs,
            rows,
            producer,
        })
    }

    /// Validate the supplied local fixture `rows`.
    ///
    /// # Errors
    /// Return any mismatch or unreadable local evidence.
    fn validate(
        &self,
        rows: &[Value],
    ) -> Result<Vec<Value>, String> {
        shards::validate(&self.jobs, rows, &self.out, &self.producer, None)
    }

    /// Write the logs and issue the single local shard.
    ///
    /// # Errors
    /// Return evidence and output failures.
    fn publish(&self) -> Result<(), String> {
        let data = self.rows.iter().map(json_line).collect::<Result<Vec<_>, _>>()?.concat();
        fs::write(self.out.join("results.jsonl"), data).checked()?;
        shards::publish(&self.receipts, 1, &self.jobs, COMMIT, RUN, &self.out, &self.producer)
    }

    /// Revalidate the fixture under the supplied `jobs`, `commit` and workflow `run`.
    ///
    /// # Errors
    /// Return missing, changed or invalid shard evidence.
    fn merge(
        &self,
        jobs: &[Job],
        commit: &str,
        run: &str,
    ) -> Result<TempDir, String> {
        let stage = tempdir().checked()?;
        shards::merge(&self.receipts, &[jobs.to_vec()], commit, run, stage.path())?;
        Ok(stage)
    }
}

/// Read stage filenames and digests for a replay directory at `root`.
///
/// # Errors
/// Return a missing or malformed original manifest.
fn inventory(root: &Path) -> Result<BTreeMap<String, String>, String> {
    serde_json::from_value(reports::read_json(&root.join("markdown-inputs.json"))?).checked()
}

/// Preserve original report bytes and reject changed, missing and additional Markdown input.
///
/// # Errors
/// Return failed replay, unexpected stage inventory or missed mutation.
#[test]
fn complete_replay() -> Result<(), String> {
    let fixture = Fixture::new()?;
    fixture.publish()?;
    let stage = fixture.merge(&fixture.jobs, COMMIT, RUN)?;
    let out = stage.path();
    let report = out.join("examples/0.json");
    let original = fs::read(fixture.out.join("examples/2.json")).checked()?;
    check_eq!(fs::read(&report).checked()?, original);
    check_eq!(
        examples::verified_snippets(&report)?,
        BTreeSet::from([["d".repeat(64), "e".repeat(64), "rust".into()]])
    );
    check!(!out.join("pending.json").exists());
    check!(fixture.publish().is_err());
    let files = inventory(out)?;
    reports::verify_stage(out, &files)?;
    fs::write(&report, b"changed").checked()?;
    check!(reports::verify_stage(out, &files).is_err());
    let extra = fixture.merge(&fixture.jobs, COMMIT, RUN)?;
    fs::write(extra.path().join("examples/stale.json"), b"extra").checked()?;
    check!(reports::verify_stage(extra.path(), &files).is_err());
    let missing = tempdir().checked()?;
    fs::create_dir_all(missing.path().join("examples")).checked()?;
    check!(reports::verify_stage(missing.path(), &files).is_err());
    missing.close().checked()?;
    extra.close().checked()?;
    stage.close().checked()?;
    fixture.root.close().checked()
}

/// Verify local evidence independently of the aggregate status and deployment markers.
///
/// # Errors
/// Return an unexpectedly accepted result, changed invocation or broken log.
#[test]
fn local_failures() -> Result<(), String> {
    let fixture = Fixture::new()?;
    check_eq!(fixture.validate(&fixture.rows)?.len(), 3_usize);
    for (key, value) in [
        ("index", json!(true)),
        ("status", json!("blocked")),
        ("exit", json!(false)),
        ("exit", json!(1_u8)),
        ("problems", json!(["bad"])),
        ("diagnostics", json!(1_u8)),
        ("compiled", json!([])),
        ("tests", json!([])),
        ("stderr", json!("omitted")),
        ("argv", json!(["cargo", "test"])),
        ("image", json!({})),
        ("seconds", json!(-1_i32)),
    ] {
        let mut rows = fixture.rows.clone();
        let _prior = rows
            .first_mut()
            .checked()?
            .as_object_mut()
            .checked()?
            .insert(key.to_owned(), value);
        check!(fixture.validate(&rows).is_err(), "accepted {key}");
    }
    check!(fixture.validate(fixture.rows.get(..2).checked()?).is_err());
    for index in [1_usize, 2] {
        let mut rows = fixture.rows.clone();
        let command = rows
            .get_mut(index)
            .checked()?
            .get_mut("argv")
            .checked()?
            .as_array_mut()
            .checked()?;
        let count = command.len().checked_sub(3).checked()?;
        *command.get_mut(count).checked()? = Value::String("missing.log".into());
        check!(fixture.validate(&rows).is_err());
    }
    let mut altered = fixture.rows.clone();
    *altered
        .last_mut()
        .checked()?
        .get_mut("host_scenarios_for_cross_build")
        .checked()? = Value::Bool(false);
    check!(fixture.validate(&altered).is_err());
    let initial = fixture.jobs.first().checked()?;
    let mut changed = initial.clone();
    "release".clone_into(&mut changed.profile);
    check!(owner(initial) != owner(&changed));
    let log = fixture
        .rows
        .first()
        .checked()?
        .get("stdout")
        .and_then(Value::as_str)
        .checked()?;
    fs::write(fixture.out.join(log), b"broken").checked()?;
    check!(fixture.publish().is_err());
    fixture.root.close().checked()
}

/// Require the exact shard set and plan and recheck each job even under a fresh outer digest.
///
/// # Errors
/// Return any accepted stale workflow, missing row, altered test or recomputed forged entry.
#[test]
fn independent_merge() -> Result<(), String> {
    let fixture = Fixture::new()?;
    fixture.publish()?;
    let mut reversed = fixture.jobs.clone();
    reversed.reverse();
    check!(fixture.merge(&reversed, COMMIT, RUN).is_err());
    check!(fixture.merge(&fixture.jobs, &"f".repeat(40), RUN).is_err());
    check!(fixture.merge(&fixture.jobs, COMMIT, &"f".repeat(64)).is_err());
    let receipt = fixture.receipts.join("1.json");
    let original = reports::read_json(&receipt)?;
    for (pointer, value) in [
        ("/rows/1", original.pointer("/receipt/rows/0").checked()?.clone()),
        ("/rows/0/result/tests/0/failed", json!(1_u8)),
        (
            "/rows/1/report",
            original.pointer("/receipt/rows/2/report").checked()?.clone(),
        ),
        ("/rows/2/result/host_scenarios_for_cross_build", json!(false)),
        ("/rows/1/job", json!("stale")),
        ("/producer/sha256", json!("invalid")),
    ] {
        let mut payload = original.get("receipt").checked()?.clone();
        *payload.pointer_mut(pointer).checked()? = value;
        let record = json!({"receipt":payload,"sha256":digest(&payload)?});
        fs::write(&receipt, json_line(&record)?).checked()?;
        check!(fixture.merge(&fixture.jobs, COMMIT, RUN).is_err(), "accepted {pointer}");
    }
    fs::write(&receipt, json_line(&original)?).checked()?;
    fs::write(fixture.receipts.join("extra.json"), b"extra").checked()?;
    check!(fixture.merge(&fixture.jobs, COMMIT, RUN).is_err());
    fixture.root.close().checked()
}

/// Require the pinned compiler identity, native test discovery and both exact source hashes.
///
/// Return an error if modified snippet evidence is accepted.
///
/// # Errors
/// Reject acceptance of a changed report even after its SHA-256 is recomputed.
#[test]
fn snippet_identity() -> Result<(), String> {
    let fixture = Fixture::new()?;
    for (pointer, value) in [
        ("/rustdoc", json!("wrong commit")),
        ("/commands", json!([])),
        ("/tests/0/compiled_sha256", json!("bad")),
        ("/tests/0/displayed_sha256", json!("bad")),
        ("/tests/0/discovered", json!(false)),
    ] {
        let mut changed = report(fixture.jobs.get(1).checked()?, true);
        *changed.pointer_mut(pointer).checked()? = value;
        let data = json_line(&changed)?;
        fs::write(fixture.out.join("examples/2.json"), &data).checked()?;
        let mut rows = fixture.rows.clone();
        *rows.get_mut(1).checked()?.get_mut("example_sha256").checked()? = sha(data.as_bytes()).into();
        check!(fixture.validate(&rows).is_err());
    }
    let native = json_line(&report(fixture.jobs.get(1).checked()?, true))?;
    fs::write(fixture.out.join("examples/2.json"), &native).checked()?;
    let false_cross = json_line(&report(fixture.jobs.get(2).checked()?, true))?;
    fs::write(fixture.out.join("examples/3.json"), &false_cross).checked()?;
    let mut changed = fixture.rows.clone();
    *changed.last_mut().checked()?.get_mut("example_sha256").checked()? = sha(false_cross.as_bytes()).into();
    check!(fixture.validate(&changed).is_err());
    fixture.root.close().checked()
}

/// Reject truncated, appended and oversized compressed reports independent of their Base64 framing.
///
/// # Errors
/// Return unexpected compressed data acceptance or a changed positive payload.
#[test]
fn compressed_limits() -> Result<(), String> {
    let fixture = Fixture::new()?;
    let rows = fixture.validate(&fixture.rows)?;
    let encoded = rows.get(1).checked()?.get("report").and_then(Value::as_str).checked()?;
    let original = fs::read(fixture.out.join("examples/2.json")).checked()?;
    check_eq!(reports::restore(encoded, original.len())?, original);
    check!(reports::restore(encoded, original.len().checked_sub(1).checked()?).is_err());
    let mut raw = STANDARD.decode(encoded).checked()?;
    let tail = raw.pop().checked()?;
    check!(reports::restore(&STANDARD.encode(&raw), original.len()).is_err());
    raw.push(tail);
    raw.push(0);
    check!(reports::restore(&STANDARD.encode(&raw), original.len()).is_err());
    check!(reports::restore("not valid", 64).is_err());
    fixture.root.close().checked()
}

/// Require exact release image scope, assembly identity, RAM and conservative frame evidence.
///
/// # Errors
/// Return acceptance of a mismatched release admission or attempted hardware claim.
#[test]
fn linked_evidence() -> Result<(), String> {
    let mut firmware = job(ARM, "build");
    "dashboard-pico2".clone_into(&mut firmware.package);
    "release".clone_into(&mut firmware.profile);
    firmware.images = vec!["pico2".into()];
    let admission = json!({"schema":3_u8,"gate":"practical_image","status":"STATIC_IMAGE_CHECKS_PASS","hardware_qualified":false,
        "complete_instruction_proof":false,"headroom":70_000_u32,"static_ram_bytes":454_288_u32,
        "elf_sha256":"a".repeat(64),"stack":{"method":"conservative_named_frames_v1"}});
    let image = json!({"profile":"release","hardware_qualified":false,"headroom":70_000_u32,"static_ram_bytes":454_288_u32,
        "elf_bytes":1_100_000_u32,"flash_bytes":900_000_u32,"program":{"elf_sha256":"a".repeat(64)},"configuration":{"bytes":256_u16},"admission":admission});
    rows::image(&firmware, &image)?;
    for (name, value) in [
        ("schema", json!(1_u8)),
        ("status", json!("failed")),
        ("hardware_qualified", json!(true)),
        ("stack", json!({})),
        ("headroom", json!(60_000_u32)),
        ("elf_sha256", json!("b".repeat(64))),
    ] {
        let mut changed = image.clone();
        *changed.get_mut("admission").checked()?.get_mut(name).checked()? = value;
        check!(rows::image(&firmware, &changed).is_err());
    }
    "dev".clone_into(&mut firmware.profile);
    let mut development = image;
    *development.get_mut("profile").checked()? = "dev".into();
    check!(rows::image(&firmware, &development).is_err());
    Ok(())
}

/// Keep CLI selectors exclusive and refuse an absent checkout before a shard
/// can create work or accept a receipt.
///
/// # Errors
/// Return any accepted invalid command, checkout or altered Markdown selection.
#[test]
fn trigger_guards() -> Result<(), String> {
    let dir = tempdir().checked()?;
    let missing = dir.path().join("unavailable");
    check!(super::checkout(&missing).is_err());
    check!(super::run(&["--merge", "--shard", "1"].map(OsString::from)).is_err());
    check!(super::run(&["--shard=0"].map(OsString::from)).is_err());
    check!(!missing.exists());
    let fixture = Fixture::new()?;
    fixture.publish()?;
    let stage = fixture.merge(&fixture.jobs, COMMIT, RUN)?;
    let producer = Producer::current()?;
    check_eq!(Path::new(&producer.path), env::current_exe().checked()?.as_path());
    check_eq!(producer.sha256, sha(&fs::read(&producer.path).checked()?));
    let mut documentation = job(HOST, "markdown");
    documentation.argv = vec!["dashboard-tools".into(), "examples".into(), "--modified".into()];
    let rejection = reports::markdown(dir.path(), &documentation, stage.path(), &BTreeMap::new())
        .err()
        .checked()?;
    check_eq!(rejection, "unexpected final command");
    check!(!stage.path().join("markdown-result.json").exists());
    stage.close().checked()?;
    fixture.root.close().checked()?;
    dir.close().checked()
}

/// Check the exact three selector commands for a private integration test.
/// A successful metadata check cannot replace the preceding documentation graph.
///
/// # Errors
/// Return missed command drift, invalid status, or rejection of an intact receipt.
#[test]
fn selector_commands() -> Result<(), String> {
    let mut document = job(HOST, "doc-private-test-resolution");
    let base = ["cargo", "+nightly-2026-12-27"];
    let command = |action: &str, tail: &[&str]| {
        base.iter()
            .copied()
            .chain([action, "--locked", "--test", "resolution"])
            .chain(tail.iter().copied())
            .map(String::from)
            .collect::<Vec<_>>()
    };
    document.argv = command("rustdoc", &["--", "--document-private-items"]);
    document.extern_manifest = "Cargo.toml".into();
    let mut actual = document.argv.clone();
    actual.extend(["--extern".into(), "fixture=build/libfixture.rmeta".into()]);
    let graph = ["-Zunstable-options", "--unit-graph"];
    let log = format!("logs/{}.gz", "d".repeat(64));
    let steps = [
        command("rustdoc", &graph),
        command("check", &graph),
        command("check", &[]),
    ]
    .map(|args| json!({"argv":args,"exit":0_u8,"error":null,"stdout":log,"stderr":log}));
    let row = json!({"argv":actual,"documentation_inputs":steps});
    let folder = tempdir().checked()?;
    let verify = |candidate: &Value| rows::command(&document, candidate, folder.path(), 1, None, "dashboard-tools");
    verify(&row)?;
    for (field, replacement) in [
        ("/documentation_inputs/0/argv/2", json!("check")),
        ("/documentation_inputs/1/exit", json!(false)),
        ("/documentation_inputs/2/stderr", json!("../out.log")),
        ("/documentation_inputs", json!(steps.get(..2).checked()?)),
        ("/documentation_inputs/2/error", json!("cancelled")),
        ("/argv", json!(document.argv)),
    ] {
        let mut changed = row.clone();
        *changed.pointer_mut(field).checked()? = replacement;
        check!(verify(&changed).is_err(), "accepted {field}");
    }
    folder.close().checked()
}
