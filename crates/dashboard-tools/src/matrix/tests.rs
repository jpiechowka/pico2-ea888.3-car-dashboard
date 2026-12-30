//! Inventory and evidence regressions, with no device execution.
use alloc::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Value, json};
use tempfile::tempdir;

use super::externs::PIN;
use super::plan::{self, Features, Target, configuration, strings};
use super::{ARM, Job, PICO, PROBE, Package, environment, evaluate, json_line, options, toolchain};
use crate::checks::{Checked as _, check, check_eq};
use crate::{evidence, files};
mod docs;
mod receipts;

/// Stable Windows target used for native contract fixtures on every host.
const HOST: &str = "x86_64-pc-windows-msvc";

/// Resolve this checkout, keeping ordinary Windows path spelling for comparisons.
///
/// # Errors
/// Return a missing or invalid workspace root.
fn root() -> Result<PathBuf, String> {
    Ok(evaluate::plain(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .checked()?,
    )
    .to_path_buf())
}

/// Build one synthetic eligible target for `kind` and `name`, with the specified source `path`.
///
/// Return the target metadata fixture.
fn target(
    kind: &str,
    name: &str,
    path: &str,
) -> Target {
    Target {
        kind: kind.into(),
        name: name.into(),
        path: path.into(),
        required: Vec::new(),
        doc: matches!(kind, "lib" | "bin"),
        doctest: kind == "lib",
        test: true,
    }
}

/// Return the synthetic library and integration-test package.
fn sample() -> Package {
    Package {
        cwd: ".".into(),
        name: "demo".into(),
        edition: "2024".into(),
        manifest: "Cargo.toml".into(),
        features: BTreeMap::new(),
        targets: vec![
            target("lib", "demo", "src/lib.rs"),
            target("test", "resolver", "tests/resolver.rs"),
        ],
    }
}

/// Return the exact default dev job matching `action`.
///
/// # Errors
/// Reject a missing action or invalid synthetic package.
fn job(action: &str) -> Result<Job, String> {
    let mut jobs = Vec::new();
    configuration(&mut jobs, PIN, &[&sample()], HOST, &Features::default(), false, true)?;
    jobs.into_iter().find(|row| row.action == action).checked()
}

/// Real Cargo binary declaration in either firmware package.
#[derive(Deserialize)]
struct Binary {
    /// Target name.
    name: String,
    /// Relative Rust source path.
    path: String,
    /// Activation conditions.
    #[serde(rename = "required-features", default)]
    required: Vec<String>,
}
/// Real manifest shape needed for checking compiler selections.
#[derive(Deserialize)]
struct Manifest {
    /// Exported Cargo feature names and values.
    features: BTreeMap<String, Vec<String>>,
    /// Declared binaries, including default-off tools.
    bin: Vec<Binary>,
}

/// Read the `folder` firmware manifest under the independent `package` identity.
///
/// Return the package fixture with its declared feature graph.
///
/// # Errors
/// Reject missing or unreadable manifests.
fn firmware(
    folder: &str,
    package: &str,
) -> Result<Package, String> {
    let manifest = format!("firmware/{folder}/Cargo.toml");
    let bytes = files::read(&root()?.join(&manifest), 128 * 1024, "firmware manifest")?;
    let parsed: Manifest = toml::from_str(str::from_utf8(&bytes).checked()?).checked()?;
    let mut targets = Vec::new();
    if package == PICO {
        targets.push(target("lib", "demo", "src/lib.rs"));
    }
    for binary in parsed.bin {
        targets.push(Target {
            required: binary.required,
            ..target("bin", &binary.name, &binary.path)
        });
    }
    Ok(Package {
        cwd: "firmware".into(),
        name: package.into(),
        edition: "2024".into(),
        manifest,
        features: parsed.features,
        targets,
    })
}

/// Preserve conditional binaries, edition, explicit selection and exclusive plan output.
///
/// # Errors
/// Return failed comparisons, metadata or filesystem errors.
#[test]
fn metadata_inventory() -> Result<(), String> {
    let directory = root()?;
    let mut raw = json!({"version":1_u8,"workspace_root":directory.join("firmware"),"workspace_members":["probe-id"],"workspace_default_members":[],
        "packages":[{"name":PROBE,"manifest_path":directory.join("firmware/ble-probe/Cargo.toml"),"id":"probe-id","edition":"2024",
        "features":{"ngm-identity":[]},"targets":[{"name":"ngm-identity","kind":["bin"],"required-features":["ngm-identity"],
        "doc":true,"doctest":false,"test":false,"src_path":directory.join("firmware/ble-probe/src/bin/ngm_identity.rs")}]}]});
    let members = plan::metadata(&directory, "firmware", json_line(&raw)?.as_bytes())?;
    let mut jobs = Vec::new();
    let features = Features {
        enabled: strings(&["ngm-identity"]),
        ..Features::default()
    };
    configuration(
        &mut jobs,
        PIN,
        &[members.first().checked()?],
        ARM,
        &features,
        false,
        true,
    )?;
    let dir = tempdir().checked()?;
    super::plan(dir.path(), PIN, HOST, &members, &jobs, true)?;
    let document = evidence::parse(
        &files::read(&dir.path().join("plan.json"), 128 * 1024, "sample plan")?,
        "plan",
    )?;
    check_eq!(
        document.pointer("/packages/0/edition").and_then(Value::as_str),
        Some("2024")
    );
    check_eq!(
        document.pointer("/packages/0/targets/0/required"),
        Some(&json!(["ngm-identity"]))
    );
    check_eq!(
        document.pointer("/jobs/0/argv"),
        Some(&json!(jobs.first().checked()?.argv))
    );
    check_eq!(document.get("partial"), Some(&Value::Bool(true)));
    check!(super::plan(dir.path(), PIN, HOST, &members, &jobs, true).is_err());
    *raw.get_mut("workspace_default_members").checked()? = json!(["probe-id"]);
    check!(plan::metadata(&directory, "firmware", json_line(&raw)?.as_bytes()).is_err());
    dir.close().checked()
}

/// Enumerate all 2560 valid dashboard profiles and all six isolated utility combinations.
///
/// # Errors
/// Return lost combinations, invalid aliases or exposure to a device runner.
#[test]
fn firmware_variants() -> Result<(), String> {
    let mut dashboard = firmware("pico2", PICO)?;
    let rows = plan::variants(&dashboard, ARM)?;
    let mut seen = BTreeSet::new();
    for row in &rows {
        check!(seen.insert((row.enabled.clone(), row.custom, row.no_default)));
        let backend = row
            .enabled
            .iter()
            .filter(|name| matches!(name.as_str(), "demo" | "ble-obd" | "longan-rx12"))
            .count();
        check!(backend <= 1);
        let clocks = row.enabled.iter().filter(|name| name.starts_with("cpu")).count();
        check!(clocks.checked_add(usize::from(row.custom)).checked()? <= 1);
    }
    check_eq!(seen.len(), 2560_usize);
    for (enabled, no_default) in [
        (strings(&["demo", "frame-trace", "te-trace"]), true),
        (
            strings(&["ble-obd", "cpu280-spi70-1v30", "frame-trace", "te-trace"]),
            false,
        ),
        (strings(&["serial-display", "full-frame"]), false),
    ] {
        check!(seen.contains(&(enabled, false, no_default)));
    }
    let _previous = dashboard.features.insert("unreviewed".into(), Vec::new());
    check!(plan::variants(&dashboard, ARM).is_err());
    let probe = firmware("ble-probe", PROBE)?;
    let variants = plan::variants(&probe, ARM)?;
    check_eq!(variants.len(), 6_usize);
    for variant in variants {
        let mut tools = BTreeSet::from(["ble-probe"]);
        if variant.enabled.iter().any(|name| name == "ngm-collector") {
            tools.extend(["ngm-identity", "ngm-collector"]);
        }
        if variant.enabled.iter().any(|name| name == "ngm-identity") {
            let _seen = tools.insert("ngm-identity");
        }
        let mut jobs = Vec::new();
        configuration(&mut jobs, PIN, &[&probe], ARM, &variant, false, true)?;
        for profile in ["dev", "release"] {
            let mut observed = BTreeSet::new();
            for entry in jobs.iter().filter(|entry| entry.profile == profile) {
                check!(
                    !entry
                        .argv
                        .iter()
                        .any(|flag| matches!(flag.as_str(), "test" | "run" | "bench" | "ble-obd" | PICO))
                );
                check!(
                    entry
                        .env
                        .get("RUSTDOCFLAGS")
                        .checked()?
                        .contains("target-cpu=cortex-m33")
                );
                check!(!entry.env.contains_key("RUSTFLAGS"));
                check_eq!(entry.env.get("CARGO_PROFILE_RELEASE_STRIP").checked()?, "none");
                for tool in &entry.images {
                    check!(entry.argv.windows(2).any(|pair| pair == ["--bin", tool.as_str()]));
                    check_eq!(
                        entry
                            .argv
                            .iter()
                            .any(|arg| arg == "llvm-args=--inline-threshold=100000"),
                        profile == "release"
                    );
                    check!(observed.insert(tool.as_str()));
                }
            }
            check_eq!(observed, tools);
        }
    }
    Ok(())
}

/// Verify per-profile harness flags, public and private doc pool isolation, and compiler coverage.
///
/// # Errors
/// Return a changed action or missing option.
#[test]
fn host_targets() -> Result<(), String> {
    let mut package = sample();
    package.targets.extend([
        target("bin", "tool", "src/main.rs"),
        target("bench", "measure", "benches/run.rs"),
        target("example", "how", "examples/how.rs"),
    ]);
    let mut jobs = Vec::new();
    configuration(&mut jobs, PIN, &[&package], HOST, &Features::default(), false, true)?;
    for profile in ["dev", "release"] {
        let group: Vec<_> = jobs.iter().filter(|entry| entry.profile == profile).collect();
        let docs = group
            .iter()
            .filter(|entry| entry.action.starts_with("doc-"))
            .map(|entry| entry.pool.as_str())
            .collect::<BTreeSet<_>>();
        check_eq!(docs.len(), 10_usize);
        check_eq!(
            group
                .iter()
                .filter(|entry| entry.action.starts_with("examples-"))
                .count(),
            5_usize
        );
        for entry in group {
            let contains = |flag: &str| entry.argv.iter().any(|token| token == flag);
            check!(contains(HOST));
            check_eq!(contains("--release"), profile == "release");
            if entry.argv.first().checked()? == "cargo" {
                check!(contains("--locked"));
            }
            match entry.action.as_str() {
                "check" => {
                    check!(!contains("--all-targets"));
                }
                "check-all" => {
                    check!(contains("--all-targets"));
                }
                "test" => {
                    check!(contains("--all-targets") && contains("--no-fail-fast"));
                }
                "doctest" => {
                    check!(contains("--doc"));
                }
                "clippy" => {
                    check!(contains("--keep-going") && entry.argv.ends_with(&strings(&["--", "-D", "warnings"])));
                }
                _ => {}
            }
        }
    }
    Ok(())
}

/// Keep both profiles, tests and dependent rustdoc checks together when selecting a shard.
///
/// # Errors
/// Return lost jobs, duplicates, unmatched selectors or dependency mismatch.
#[test]
fn selection() -> Result<(), String> {
    let mut jobs = Vec::new();
    for feature in ["a", "b", "c", "d", "e", "f", "g", "h"] {
        let features = Features {
            enabled: strings(&[feature]),
            ..Features::default()
        };
        configuration(&mut jobs, PIN, &[&sample()], HOST, &features, false, true)?;
    }
    let left = plan::select(jobs.clone(), &[], "1/2")?;
    let right = plan::select(jobs.clone(), &[], "2/2")?;
    let first = left.iter().map(Job::configuration).collect::<BTreeSet<_>>();
    check!(right.iter().all(|row| !first.contains(row.configuration())));
    check_eq!(left.len().checked_add(right.len()).checked()?, jobs.len());
    let selected = plan::select(
        jobs.clone(),
        &strings(&["*/default+a/dev/doc-private-test-resolver"]),
        "1/1",
    )?;
    check!(
        selected
            .iter()
            .map(|row| row.action.as_str())
            .eq(["check-all", "doc-private-test-resolver"])
    );
    check!(plan::select(jobs.clone(), &strings(&["*", "missing"]), "1/1").is_err());
    check!(plan::select(jobs, &[], "0/2").is_err());
    check!(plan::select(vec![job("check")?, job("check")?], &[], "1/1").is_err());
    Ok(())
}

/// Inherited compiler overrides must never affect planned settings or mutate the caller.
///
/// # Errors
/// Return a malformed selection or a mismatched environment.
#[test]
fn child_isolation() -> Result<(), String> {
    let keys = [
        "PATH",
        "CARGO_TARGET_DIR",
        "RUSTC_WRAPPER",
        "CARGO_BUILD_BUILD_DIR",
        "RUSTDOCFLAGS",
        "CARGO_TARGET_THUMBV8M_MAIN_NONE_EABIHF_RUSTFLAGS",
        "CARGO_ENCODED_RUSTFLAGS",
        "RUSTFLAGS",
        "CARGO_PROFILE_RELEASE_STRIP",
        "CLIPPY_CONF_DIR",
        "DASHBOARD_CPU_HZ",
        "RUST_TEST_THREADS",
    ];
    let input = keys
        .map(|key| (key.to_owned(), "fixture".to_owned()))
        .into_iter()
        .collect::<BTreeMap<_, _>>();
    let child = environment(PIN, input.clone());
    check_eq!(input.get("RUSTC_WRAPPER").checked()?, "fixture");
    for key in ["RUSTC_WRAPPER", "RUSTC_WORKSPACE_WRAPPER"] {
        check_eq!(child.get(key).checked()?, "");
    }
    check_eq!(child.get("CARGO_INCREMENTAL").checked()?, "0");
    check_eq!(child.get("RUSTUP_TOOLCHAIN").checked()?, PIN);
    check_eq!(input.keys().filter(|key| child.contains_key(*key)).count(), 2_usize);
    check!(options(&["strict", "--pin", PIN].map(OsString::from)).is_err());
    check!(options(&["baseline", "--pin", PIN].map(OsString::from)).is_ok());
    check!(toolchain(&root()?, Some("nightly")).is_err());
    check_eq!(toolchain(&root()?, None)?, PIN);
    check_eq!(
        json_line(&json!({"z":"\u{1f600}","a":"\u{00a4}"}))?,
        "{\"a\":\"\\u00a4\",\"z\":\"\\ud83d\\ude00\"}\n"
    );
    Ok(())
}

/// Check the CLI and work directory boundaries before any compiler command can run.
/// Even missing preflight tools must leave an auditable first observation.
///
/// # Errors
/// Return unexpected CLI acceptance, writable collisions or missing preflight evidence.
#[test]
fn preflight_failures() -> Result<(), String> {
    let dir = tempdir().checked()?;
    let out = dir.path().join("receipts");
    let args = ["plan", "--out", "receipts"].map(OsString::from);
    let parsed = options(&args)?;
    check_eq!(
        super::directory(dir.path(), &parsed)?,
        evaluate::plain(&out.canonicalize().checked()?)
    );
    check!(super::directory(dir.path(), &parsed).is_err());
    let env = super::process_environment(PIN)?;
    check_eq!(env.get("RUSTUP_TOOLCHAIN").checked()?, PIN);
    check!(super::inventory(&dir.path().join("missing-root"), PIN, &out, &env).is_err());
    let raw = files::read(&out.join("preflight.jsonl"), 4096, "preflight")?;
    let row = evidence::parse(&raw, "failed tooling")?;
    check_eq!(row.get("argv"), Some(&json!(["rustup", "show", "active-toolchain"])));
    check_eq!(row.get("exit"), Some(&Value::Null));
    check!(row.get("error").is_some_and(Value::is_string));
    check!(super::run(&["strict", "--pin", PIN].map(OsString::from)).is_err());
    check!(super::run(&["plan", "--out", "--shard"].map(OsString::from)).is_err());
    dir.close().checked()
}

/// Ensure the full plan rejects an omitted workspace or a new firmware member.
/// Independent member enumeration remains separate from partial selection.
///
/// # Errors
/// Return an unexpected plan, missing package or selection error.
#[test]
fn inventory_completeness() -> Result<(), String> {
    let mut members = vec![sample()];
    let failure = super::complete_plan(PIN, HOST, &members).err().checked()?;
    check!(failure.contains("empty") || failure.contains("missing"));
    let mut extra = firmware("ble-probe", PROBE)?;
    "unreviewed".clone_into(&mut extra.name);
    members.push(extra);
    let rejected = super::complete_plan(PIN, HOST, &members).err().checked()?;
    check_eq!(rejected, "unreviewed firmware package");
    Ok(())
}
