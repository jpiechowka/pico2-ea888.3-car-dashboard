//! Capture and comparison admission regressions.
use alloc::collections::BTreeMap;
use core::iter::once;
use std::ffi::OsString;
use std::fs;
use std::path::Path;

use serde_json::{Value, json};
use tempfile::tempdir;

use super::{
    BENCH,
    BUILD,
    Capture,
    Estimate,
    Identity,
    LEGACY,
    NATIVE,
    OPTIONAL,
    PRODUCER,
    archive,
    capture,
    compare,
    environment,
    records,
    relative,
    restore,
    selected,
    simple,
    sources,
};
use crate::checks::{Checked as _, check, check_eq};

mod process;

/// Check the portable identity grammar used by capture and restore.
///
/// # Errors
/// Return an unexpected name admission.
#[test]
fn simple_names() -> Result<(), String> {
    simple("baseline-case_1")?;
    for name in ["", ".", "..", "-option", "dir/file", "a\\b", "AUX", "com1"] {
        check!(simple(name).is_err());
    }
    for path in [
        "",
        "c:/foo",
        "/bad",
        "one/../two",
        "one\\two",
        "./root",
        "file:stream",
        "a//b",
        "q/dir.",
    ] {
        check!(relative(path).is_err());
    }
    Ok(())
}

/// Keep feature switches and Criterion filters distinct, requiring finite deadlines and an explicit identity.
///
/// # Errors
/// Return an unexpected parser admission or rejection.
#[test]
fn capture_rejects_argument_injection_and_invalid_deadlines() -> Result<(), String> {
    let args = ["baseline", "--runner-id", "runner", "--filter"];
    for filter in ["--measurement-time=0.1", "--sample-size=10", "--", "-h"] {
        let words: Vec<_> = args.into_iter().chain([filter]).map(OsString::from).collect();
        check!(capture::request(&words).is_err());
    }
    for filter in ["", "scene/|acquisition/", "\\-literal"] {
        let words: Vec<_> = args.into_iter().chain([filter]).map(OsString::from).collect();
        check!(capture::request(&words).is_ok());
    }
    for word in [
        "--timeout-seconds=0",
        "--timeout-seconds=nan",
        "--timeout-seconds=inf",
        "--timeout-seconds=-1",
        "--runner-id=second",
        "--features=--release",
        "--filter=--bench",
    ] {
        check!(capture::request(&["name".into(), "--runner-id=id".into(), word.into()]).is_err());
    }
    check!(capture::request(&["name".into()]).is_err());
    Ok(())
}

/// Confirm the sole approved Cargo build configuration and reject overrides without reflecting secrets.
///
/// # Errors
/// Return a missing rejection or violation of diagnostic privacy.
#[test]
fn compiler_and_configuration_policy() -> Result<(), String> {
    check_eq!(
        environment::setting("build", true, br#"{"build":{"warnings":"deny"}}"#, b"")?,
        "warnings=deny"
    );
    for raw in [
        "",
        "null",
        r#"{"build":{"warnings":"warn"}}"#,
        r#"{"build":{"warnings":"deny","rustc":"private"}}"#,
    ] {
        let error = environment::setting("build", true, raw.as_bytes(), b"")
            .err()
            .checked()?;
        check!(!error.contains("private"));
    }
    for key in environment::CONFIG_KEYS.into_iter().filter(|&key| key != "build") {
        let message = format!("config value `{key}` is not set");
        check_eq!(environment::setting(key, false, b"", message.as_bytes())?, "not set");
        check!(environment::setting(key, true, b"", b"").is_err());
        check!(environment::setting(key, false, b"", b"unexpected error").is_err());
    }
    for key in [
        "RUSTC",
        "RUSTC_WRAPPER",
        "RUSTC_WORKSPACE_WRAPPER",
        "CARGO_BUILD_RUSTFLAGS",
        "CARGO_PROFILE_BENCH_OPT_LEVEL",
        "CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUNNER",
        "CARGO_TARGET_DIR",
        "CARGO_ENCODED_RUSTFLAGS",
        "CARGO_INCREMENTAL",
        "CRITERION_HOME",
    ] {
        let error = environment::checked_env([(key.into(), "private".into())])
            .err()
            .checked()?;
        check!(!error.contains("private"));
    }
    let permitted = environment::checked_env([
        ("RUSTUP_TOOLCHAIN".into(), "nightly".into()),
        ("RUSTC_WRAPPER".into(), "".into()),
    ])?;
    check_eq!(permitted.get("RUSTUP_TOOLCHAIN").map(String::as_str), Some("nightly"));
    Ok(())
}

/// Return a synthetic, controlled legacy capture with a single 100 ns fixture.
fn legacy() -> Capture {
    let selected: BTreeMap<_, _> = once(BENCH)
        .chain(LEGACY)
        .chain(BUILD)
        .map(|name| (name.to_owned(), b"fixture".to_vec()))
        .collect();
    Capture {
        identity: Identity {
            capture_policy: 2,
            capture_tool: None,
            runner_id: "controlled".into(),
            host: "host".into(),
            processor: "cpu".into(),
            rustc: "rustc".into(),
            rustc_path: Some("fixture-rustc".into()),
            environment: BTreeMap::new(),
            cargo_config: BTreeMap::new(),
            sha256: archive::hashes(&selected),
            command: ["cargo", "bench", "--locked", "--", "test"].map(str::to_owned).to_vec(),
        },
        records: BTreeMap::from([(
            "fixture".to_owned(),
            Estimate {
                point: 100.0,
                lower: 95.0,
                upper: 105.0,
            },
        )]),
        selected,
    }
}

/// Verify that changes and omissions of each helper, fixture or build input invalidate comparisons.
///
/// # Errors
/// Return an ignored identity change or a spurious rejection of implementation-only changes.
#[test]
fn workload_and_supervisor_are_part_of_identity() -> Result<(), String> {
    let helpers = [
        "host/benches/vehicle_port/mod.rs",
        "host/benches/vehicle_port/cases.rs",
        "host/benches/registration/batch.rs",
        "host/benches/data/fixture.bin",
    ];
    for name in helpers.into_iter().chain(OPTIONAL).chain(BUILD).chain(LEGACY) {
        let mut before = legacy();
        before
            .identity
            .sha256
            .entry(name.to_owned())
            .or_default()
            .push_str("before");
        let after = legacy();
        check!(compare::compare(&before, &after, 20.0).is_err());
        let mut omitted = legacy();
        omitted.identity.sha256.retain(|key, _| key != name);
        check!(compare::compare(&before, &omitted, 20.0).is_err());
    }
    let mut before = legacy();
    before.identity.capture_tool = Some(PRODUCER.to_owned());
    before
        .identity
        .sha256
        .extend(NATIVE.map(|name| (name.to_owned(), "hash".to_owned())));
    let mut after = legacy();
    after.identity = before.identity.clone();
    check!(compare::compare(&before, &after, 20.0)?.1);
    for name in NATIVE {
        after.identity.sha256.get_mut(name).checked()?.push('x');
        check!(compare::compare(&before, &after, 20.0).is_err());
        check!(after.identity.sha256.remove(name).is_some());
        check!(compare::compare(&before, &after, 20.0).is_err());
        after.identity.sha256.clone_from(&before.identity.sha256);
    }
    for name in [
        "crates/dashboard-tools/src/bench/archive/extension.rs",
        "crates/dashboard-runner/src/supervise/new.rs",
        "crates/dashboard-tools/src/bench/future.rs",
    ] {
        check!(after.identity.sha256.insert(name.into(), "changed".into()).is_none());
        check!(compare::compare(&before, &after, 20.0).is_err());
        check!(after.identity.sha256.remove(name).is_some());
    }
    check!(
        after
            .identity
            .sha256
            .insert("crates/dashboard-core/src/render.rs".into(), "changed".into())
            .is_none()
    );
    check!(compare::compare(&before, &after, 20.0)?.1);
    Ok(())
}

/// Check pass, point-estimate review, non-overlap regression and all comparison identity columns.
///
/// # Errors
/// Return a verdict, identity or coverage failure.
#[test]
fn controlled_gate_decisions() -> Result<(), String> {
    let before = legacy();
    let original = *before.records.get("fixture").checked()?;
    for (point, lower, want) in [
        (90.0_f64, 85.0_f64, "pass"),
        (120.0_f64, 115.0_f64, "pass"),
        (121.0_f64, 115.0_f64, "review"),
        (140.0_f64, 139.0_f64, "regression"),
    ] {
        let candidate = Estimate {
            point,
            lower,
            upper: point + 5.0_f64,
        };
        check_eq!(compare::decision(original, candidate, 20.0)?.1, want);
    }
    for budget in [0.0_f64, -1.0_f64, f64::NAN, f64::INFINITY] {
        check!(compare::compare(&before, &before, budget).is_err());
    }
    for parameter in [
        "runner_id",
        "host",
        "processor",
        "rustc",
        "environment",
        "cargo_config",
        "capture_policy",
        "sha256",
        "command",
    ] {
        let mut after = legacy();
        match parameter {
            "runner_id" => after.identity.runner_id.clear(),
            "host" => after.identity.host.push('x'),
            "processor" => after.identity.processor.push('x'),
            "rustc" => after.identity.rustc.push('x'),
            "environment" => {
                after
                    .identity
                    .environment
                    .extend([("RUSTUP_TOOLCHAIN".into(), "private".into())]);
            }
            "cargo_config" => after.identity.cargo_config.extend([("build".into(), "changed".into())]),
            "capture_policy" => after.identity.capture_policy = 1,
            "sha256" => after.identity.sha256.clear(),
            "command" => after.identity.command.insert(3, "--no-default-features".into()),
            _ => return Err("unreviewed fixture".into()),
        }
        check!(compare::compare(&before, &after, 20.0).is_err());
    }
    let mut after = legacy();
    after.identity.runner_id = "  ".into();
    check!(compare::compare(&after, &after, 20.0).is_err());
    let mut missing = legacy();
    missing.records.clear();
    check!(matches!(compare::compare(&before,&missing,20.0), Err(error) if error=="measurement coverage differs"));
    Ok(())
}

/// Create a valid policy-2 archive and raw samples at `root`, returning editable JSON metadata.
///
/// # Errors
/// Return archive, I/O or serialization failures.
fn create_fixture(root: &Path) -> Result<Value, String> {
    let capture = legacy();
    let case = root.join("fixture");
    fs::create_dir_all(&case).checked()?;
    archive::save(root, &capture.selected, &capture.identity.sha256)?;
    let mut metadata = serde_json::to_value(capture.identity).checked()?;
    let fields = metadata.as_object_mut().checked()?;
    check!(fields.insert("median_ns".into(), json!({"fixture":100_u64})).is_none());
    check!(
        fields
            .insert("sample_counts".into(), json!({"fixture":30_u64}))
            .is_none()
    );
    fs::write(root.join("metadata.json"), serde_json::to_vec(&metadata).checked()?).checked()?;
    let samples = json!({"iters":vec![1_u32;30],"times":vec![100_u32;30]});
    let estimates = json!({"median":{"point_estimate":100_u32,"confidence_interval":{"confidence_level":0.95_f64,"lower_bound":95_u32,"upper_bound":105_u32}}});
    fs::write(case.join("sample.json"), serde_json::to_vec(&samples).checked()?).checked()?;
    fs::write(case.join("estimates.json"), serde_json::to_vec(&estimates).checked()?).checked()?;
    for name in ["benchmark.json", "tukey.json"] {
        fs::write(case.join(name), b"{}").checked()?;
    }
    Ok(metadata)
}

/// Check raw median reconstruction, file completeness, positive samples and independent count/hash validation.
///
/// # Errors
/// Return fixture failures or unexpected archive admission.
#[test]
fn raw_integrity_and_counts() -> Result<(), String> {
    let folder = tempdir().checked()?;
    let root = folder.path();
    let metadata = create_fixture(root)?;
    let admitted = records::load(root)?;
    let observed = admitted.records.get("fixture").checked()?;
    check_eq!(
        [observed.point, observed.lower, observed.upper].map(f64::to_bits),
        [100.0_f64, 95.0_f64, 105.0_f64].map(f64::to_bits)
    );
    for (name, invalid) in [
        ("metadata.json", json!([])),
        ("fixture/sample.json", Value::Null),
        ("fixture/sample.json", json!({"iters":"bad","times":vec![100_u32;30]})),
        (
            "fixture/sample.json",
            json!({"iters":vec![1_u32;30],"times":vec![10_000_u32;30]}),
        ),
        (
            "fixture/sample.json",
            json!({"iters":vec![1_u32;29],"times":vec![100_u32;29]}),
        ),
        ("fixture/estimates.json", json!({"median":null})),
    ] {
        let path = root.join(name);
        let original = fs::read(&path).checked()?;
        fs::write(&path, serde_json::to_vec(&invalid).checked()?).checked()?;
        check!(records::load(root).is_err());
        fs::write(&path, original).checked()?;
    }
    for name in ["benchmark.json", "tukey.json"] {
        let path = root.join("fixture").join(name);
        fs::remove_file(&path).checked()?;
        check!(records::load(root).is_err());
        fs::write(&path, b"{}").checked()?;
    }
    let sample = root.join("fixture/sample.json");
    let original = fs::read_to_string(&sample).checked()?;
    for token in ["0", "-1", "NaN", "Infinity", "true", "1e999"] {
        fs::write(&sample, original.replacen("100", token, 1)).checked()?;
        check!(records::load(root).is_err());
    }
    fs::write(&sample, original).checked()?;
    for (pointer, value) in [
        ("/sample_counts/fixture", json!(31_u64)),
        ("/sha256", json!({"wrong":"value"})),
        ("/median_ns/fixture", json!(99_u64)),
    ] {
        let mut changed = metadata.clone();
        *changed.pointer_mut(pointer).checked()? = value;
        fs::write(root.join("metadata.json"), serde_json::to_vec(&changed).checked()?).checked()?;
        check!(records::load(root).is_err());
    }
    Ok(())
}

/// The selected review admits just the historical migrations and rejects changed supervisors and runner identity.
///
/// # Errors
/// Return a fixture mismatch or confidence in an unreviewed migration.
#[test]
fn selected_review_is_narrow() -> Result<(), String> {
    let mut before = legacy();
    let mut after = legacy();
    let [config, rules, view] = selected::FILES;
    for name in [config, rules] {
        before.selected.extend([(name.to_owned(), b"struct C {}\n".to_vec())]);
        after.selected.extend([(
            name.to_owned(),
            b"struct C {}\n                orientation: None,\n".to_vec(),
        )]);
    }
    before.selected.extend([(view.to_owned(), b"fn view() {}\n".to_vec())]);
    after.selected.extend([(
        view.to_owned(),
        b"fn view() {}\n\nfn orientation(c: &mut Criterion) {\n}\n".to_vec(),
    )]);
    before.identity.sha256 = archive::hashes(&before.selected);
    after.identity.sha256 = archive::hashes(&after.selected);
    selected::admit(&before, &after)?;
    check!(compare::compare(&before, &after, 20.0).is_err());
    after.identity.runner_id.push('b');
    check!(selected::admit(&before, &after).is_err());
    after.identity.runner_id.clone_from(&before.identity.runner_id);
    after
        .identity
        .sha256
        .extend([("host/scripts/owned_process.py".to_owned(), "changed".to_owned())]);
    check!(selected::admit(&before, &after).is_err());
    after.identity.sha256 = archive::hashes(&after.selected);
    after.selected.get_mut(view).checked()?.insert(0, b'X');
    check!(selected::admit(&before, &after).is_err());
    Ok(())
}

/// Verify native source keys, new raw data collection and refusal to reuse or overwrite Criterion evidence.
///
/// # Errors
/// Return setup, validation or accidental replacement failures.
#[test]
fn fresh_samples_and_repeat_restore() -> Result<(), String> {
    let folder = tempdir().checked()?;
    let root = folder.path();
    let baseline = root.join("host/baselines/capture");
    create_fixture(&baseline).map(drop)?;
    fs::write(baseline.join("fixture/auxiliary.txt"), b"retained").checked()?;
    let args = [OsString::from("capture")];
    // Keep CLI output off libtest's status stream. A raw write can split a parallel test's receipt.
    check_eq!(
        restore::run(root, &args)?,
        "Baseline capture: 1 measurement directories restored"
    );
    check_eq!(
        restore::run(root, &args)?,
        "Baseline capture: 0 measurement directories restored"
    );
    let target = root.join("host/target/criterion");
    let raw = target.join("fixture/capture/sample.json");
    check_eq!(
        fs::read(target.join("fixture/capture/auxiliary.txt")).checked()?,
        b"retained"
    );
    check!(sources::matching(&target, "/capture/sample.json")?.contains("fixture/capture/sample.json"));
    let output = root.join("saved");
    let report = capture::collect(&target, "capture", &output)?;
    check_eq!(report.sample_counts.get("fixture"), Some(&30_usize));
    check!(capture::collect(&target, "capture", &output).is_err());
    fs::write(&raw, b"changed").checked()?;
    check!(restore::run(root, &args).is_err());
    check_eq!(fs::read(&raw).checked()?, b"changed");
    check!(restore::run(root, &["../capture".into()]).is_err());
    check!(capture::run(root, &["capture".into(), "--runner-id=id".into()]).is_err());
    Ok(())
}

/// Check archive CRC independently of metadata hashes, and reject duplicate JSON columns.
///
/// # Errors
/// Return an unexpected acceptance of damaged archives or ambiguous records.
#[test]
fn malformed_archive_or_metadata() -> Result<(), String> {
    let folder = tempdir().checked()?;
    let root = folder.path();
    let metadata = create_fixture(root)?;
    let manifest = root.join("metadata.json");
    let text = fs::read_to_string(&manifest).checked()?;
    fs::write(&manifest, text.replacen('{', "{\"capture_policy\":2,", 1)).checked()?;
    check!(records::load(root).is_err());
    fs::write(&manifest, serde_json::to_vec(&metadata).checked()?).checked()?;
    let path = root.join("source.zip");
    let bytes = fs::read(&path).checked()?;
    let mut broken = bytes.clone();
    for (signature, offset) in [(b"PK\x03\x04", 14_usize), (b"PK\x01\x02", 16)] {
        let start = broken.windows(4).position(|prefix| prefix == signature).checked()?;
        *broken.get_mut(start.checked_add(offset).checked()?).checked()? ^= 1;
    }
    fs::write(&path, broken).checked()?;
    check!(records::load(root).is_err(), "CRC changed in both headers");
    fs::write(&path, bytes.get(..32).checked()?).checked()?;
    check!(records::load(root).is_err(), "truncated archive");
    Ok(())
}

/// Bind every root manifest and crate input and notice non-Rust helper additions.
///
/// # Errors
/// Return a missing path, unexpectedly accepted removal or I/O failure.
#[test]
fn portable_source_inventory() -> Result<(), String> {
    let folder = tempdir().checked()?;
    let root = folder.path();
    fs::create_dir_all(root.join(".cargo")).checked()?;
    fs::create_dir_all(root.join("crates/producer/src/nested")).checked()?;
    for name in [
        "Cargo.toml",
        "Cargo.lock",
        "rust-toolchain.toml",
        ".cargo/config.toml",
        "crates/producer/Cargo.toml",
        "crates/producer/build.rs",
        "crates/producer/src/main.rs",
        "crates/producer/src/nested/fixture.bin",
    ] {
        fs::write(root.join(name), b"fixture").checked()?;
    }
    let names = sources::shared_inputs(root)?;
    check_eq!(names.len(), 8_usize);
    check!(names.contains("crates/producer/src/nested/fixture.bin"));
    fs::write(root.join("crates/producer/src/nested/new.dat"), b"new").checked()?;
    check!(sources::shared_inputs(root)? != names);
    fs::remove_file(root.join("Cargo.lock")).checked()?;
    check!(sources::shared_inputs(root).is_err());
    Ok(())
}

/// Replay complete matched archives through the strict and historical command routes.
///
/// # Errors
/// Return evidence, admission or unexpected command status failures.
#[test]
fn comparison_command_routes() -> Result<(), String> {
    let folder = tempdir().checked()?;
    let before = folder.path().join("before");
    let after = folder.path().join("after");
    create_fixture(&before).map(drop)?;
    create_fixture(&after).map(drop)?;
    let base = before.as_os_str().to_owned();
    let candidate = after.as_os_str().to_owned();
    let args = [
        "compare".into(),
        base.clone(),
        candidate.clone(),
        "--budget-percent=5".into(),
        "--gate".into(),
    ];
    check!(compare::compare(&records::load(&before)?, &records::load(&after)?, 5.0)?.1);
    let historical = ["compare-selected".into(), base, candidate];
    check!(super::run(&historical).is_err());
    let [config, rules, view] = selected::FILES;
    for (path, new) in [(&before, false), (&after, true)] {
        let mut fixture = legacy();
        let migration = if new {
            "                orientation: None,\n"
        } else {
            ""
        };
        for name in [config, rules] {
            fixture
                .selected
                .extend([(name.into(), format!("struct C {{}}\n{migration}").into_bytes())]);
        }
        let standalone = if new {
            "\nfn orientation(c: &mut Criterion) {\n}\n"
        } else {
            ""
        };
        fixture
            .selected
            .extend([(view.into(), format!("fn view() {{}}\n{standalone}").into_bytes())]);
        let hashes = archive::hashes(&fixture.selected);
        fs::remove_file(path.join("source.zip")).checked()?;
        archive::save(path, &fixture.selected, &hashes)?;
        let metadata = path.join("metadata.json");
        let mut contents: Value = serde_json::from_slice(&fs::read(&metadata).checked()?).checked()?;
        *contents.get_mut("sha256").checked()? = json!(hashes);
        fs::write(metadata, serde_json::to_vec(&contents).checked()?).checked()?;
    }
    check!(super::run(&args).is_err_and(|error| error.contains("fixture or capture source changed")));
    let (_kind, paths) = historical.split_first().checked()?;
    let mut recorded = Vec::new();
    selected::run(paths, |bytes| {
        recorded.extend_from_slice(bytes);
        Ok(())
    })?;
    let report: Value = serde_json::from_slice(&recorded).checked()?;
    check_eq!(report.get("before").checked()?, "before");
    check_eq!(report.get("after").checked()?, "after");
    check_eq!(report.pointer("/rows/0/workload").checked()?, "fixture");
    check_eq!(report.pointer("/rows/0/median_ci_overlap").checked()?, &true);
    check!(super::run(&["restore".into(), "../outside".into()]).is_err());
    Ok(())
}

/// Verify real source capture includes all required inputs plus binaries and shares the same file hashes.
///
/// # Errors
/// Return missing source or mismatch against an independent file read.
#[test]
fn native_snapshot_and_host_probes() -> Result<(), String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let snapshot = sources::snapshot(&root)?;
    for name in once(BENCH).chain(BUILD).chain(NATIVE) {
        check_eq!(snapshot.get(name).checked()?, &fs::read(root.join(name)).checked()?);
    }
    let (platform, cpu) = environment::platform()?;
    check!(!platform.trim().is_empty() && !cpu.trim().is_empty());
    let directory = tempdir().checked()?;
    let missing = directory.path().join("unavailable");
    check!(environment::revision(&missing).is_err());
    check!(environment::configuration(&missing).is_err());
    check!(environment::compiler(&missing).is_err());
    Ok(())
}
