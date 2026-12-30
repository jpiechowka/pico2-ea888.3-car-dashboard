//! Exercise actual rustdoc discovery, libtest, Cargo unit graphs and strict snippet compilation.
use core::slice;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use tempfile::{TempDir, tempdir};

use super::super::{
    BTreeMap,
    BTreeSet,
    Doctest,
    Tools,
    array,
    audit,
    contracts,
    driver,
    field,
    matrix,
    one,
    path_text,
    reconcile,
    selection,
    text,
    verified_snippets,
};
use super::{altered, case};
use crate::checks::{Checked as _, check, check_eq};
use crate::quality_fixtures::{resolved, root};
use crate::{evidence, sha};

/// Return the reviewed isolated fixture texts used for every real invocation.
///
/// # Errors
/// Return syntax or duplicate-key failures.
fn inputs() -> Result<Value, String> { evidence::parse(include_bytes!("fixtures.json"), "documentation fixtures") }

/// Write isolated library source `code` and package metadata `manifest` under `path`.
///
/// # Errors
/// Return temporary file or directory failures.
fn library(
    path: &Path,
    manifest: &str,
    code: &str,
) -> Result<(), String> {
    fs::create_dir_all(path.join("src")).checked()?;
    fs::write(path.join("Cargo.toml"), manifest).checked()?;
    fs::write(path.join("src/lib.rs"), code).checked()
}

/// Return the root for `directory` and an isolated Cargo target directory under it.
///
/// # Errors
/// Return path resolution or environment errors.
fn workspace(directory: &TempDir) -> Result<(PathBuf, Tools), String> {
    let path = resolved(directory.path())?;
    let mut tools = Tools::new(&root()?, &path)?;
    tools
        .env
        .extend([("CARGO_TARGET_DIR".into(), path_text(&path.join("target"))?.into())]);
    Ok((path, tools))
}

/// Create the offline lockfile and return the actual pinned host target used by `tools`.
///
/// # Errors
/// Return Cargo, rustdoc or version extraction errors.
fn prepare(tools: &mut Tools) -> Result<String, String> {
    let argv = ["cargo", "generate-lockfile", "--offline"].map(str::to_owned).to_vec();
    tools.run(argv, None, None, None, false).map(drop)?;
    let details = tools.run(vec!["rustdoc".into(), "-Vv".into()], None, None, None, false)?;
    Ok(one(
        details.lines().filter_map(|line| line.strip_prefix("host: ")),
        "rustdoc host",
    )?
    .to_owned())
}

/// Return one complete tool receipt for a `target` and command `options` in the given `workspace`.
///
/// # Errors
/// Return argument, environment or setup errors. Tool failures remain in the returned report.
fn run(
    workspace: &Tools,
    target: &str,
    options: &[&str],
) -> Result<Value, String> {
    let mut tools = Tools::new(&workspace.root, &workspace.cwd)?;
    tools.env = workspace.env.clone();
    let mut args = [
        "--package",
        "docprobe",
        "--target",
        target,
        "--lib",
        "--report",
        "result.json",
    ]
    .map(OsString::from)
    .to_vec();
    args.extend(options.iter().map(OsString::from));
    Ok(audit(&mut tools, &selection(&args)?))
}

/// Require all three tests in `report` to be discovered, linted and correctly executed.
///
/// # Errors
/// Return a raised diagnostic, missing result or mismatched execution mode.
fn accepted(report: &Value) -> Result<(), String> {
    let errors = array(report, "errors")?;
    check!(errors.is_empty(), "failed fixture {errors:?}");
    let mut modes = Vec::new();
    for test in array(report, "tests")? {
        check!(field(test, "clippy")?.as_bool() == Some(true));
        check!(field(test, "discovered")?.as_bool() == Some(true));
        modes.push(text(test, "result")?);
    }
    modes.sort_unstable();
    check_eq!(modes, ["compile_fail", "executed", "executed"]);
    Ok(())
}

/// Verify metadata, hidden formatting, real assertion failures, diagnostic identity and restored baseline coverage.
///
/// # Errors
/// Return missing or incorrect execution evidence from the pinned toolchain.
#[test]
fn discovery_format_execution_and_baseline() -> Result<(), String> {
    let directory = tempdir().checked()?;
    let (path, mut tools) = workspace(&directory)?;
    let fixtures = inputs()?;
    let source = text(&fixtures, "source")?;
    library(&path, text(&fixtures, "manifest")?, source)?;
    let target = prepare(&mut tools)?;
    let control = run(&tools, &target, &[])?;
    accepted(&control)?;
    let bytes = serde_json::to_vec(&control).checked()?;
    let baseline = path.join("control.json");
    fs::write(&baseline, &bytes).checked()?;
    check_eq!(verified_snippets(&baseline)?.len(), 3);
    markdown_drift(&bytes)?;
    for (sample, flags, expected) in [
        (
            source.to_owned(),
            vec!["--features", "extra"],
            "read: missing working # Examples",
        ),
        (
            source.replace("use docprobe", "use    docprobe"),
            vec![],
            "Rust documentation formatting differs",
        ),
        (source.replace("513", "512"), vec![], "assertion"),
        (source.replace("E0308", "E0425"), vec![], "E0425"),
    ] {
        fs::write(path.join("src/lib.rs"), sample).checked()?;
        let report = run(&tools, &target, &flags)?;
        let errors = array(&report, "errors")?;
        check!(
            errors
                .iter()
                .any(|issue| issue.as_str().is_some_and(|message| message.contains(expected))),
            "expected {expected}, got {errors:?}"
        );
    }
    fs::write(path.join("src/lib.rs"), source).checked()?;
    let restored = run(&tools, &target, &["--baseline-report", path_text(&baseline)?])?;
    accepted(&restored)?;
    check_eq!(text(&restored, "baseline_sha256")?, sha(&bytes));
    Ok(())
}

/// Resolve the right version when both direct and transitive aliases share a package name.
///
/// # Errors
/// Return any incorrect feature, dependency, execution or Clippy selection.
#[test]
fn alias_versions_are_distinct() -> Result<(), String> {
    let directory = tempdir().checked()?;
    let (path, mut tools) = workspace(&directory)?;
    let fixtures = inputs()?;
    let source = text(&fixtures, "source")?;
    for (name, version) in [("old", "1"), ("new", "2")] {
        let package = format!(
            "[package]\nname = \"wire\"\nversion = \"{version}.0.0\"\nedition = \"2024\"\n[lib]\ncrate-type = \
             [\"rlib\"]\n"
        );
        library(
            &path.join(name),
            &package,
            &format!("pub const VERSION: u8 = {version};\n"),
        )?;
    }
    library(
        &path.join("bridge"),
        r#"[package]
name = "bridge"
version = "1.0.0"
edition = "2024"
[dependencies]
old = {path = "../old", package = "wire"}
new = {path = "../new", package = "wire"}
"#,
        "pub const SUM: u8 = old::VERSION + new::VERSION;\n",
    )?;
    let project = path.join("probe");
    let manifest = format!(
        r#"{}
[dependencies]
bridge = {{path = "../bridge"}}
direct = {{path = "../new", package = "wire", optional = true}}
"#,
        text(&fixtures, "manifest")?
    );
    library(&project, &manifest, source)?;
    tools.cwd.clone_from(&project);
    let target = prepare(&mut tools)?;
    for (example, flags) in [
        ("bridge::SUM, 3", vec![]),
        ("direct::VERSION, 2", vec!["--features", "direct"]),
    ] {
        let marker = "/// assert_eq!(docprobe::length";
        let code = source.replace(marker, &format!("/// assert_eq!({example});\n{marker}"));
        fs::write(project.join("src/lib.rs"), code).checked()?;
        accepted(&run(&tools, &target, &flags)?)?;
    }
    Ok(())
}

/// Check effective visibility of globbed members without publishing hidden parent modules.
///
/// # Errors
/// Return any failed real rustdoc export, ownership or coverage check.
#[test]
fn glob_reexports_are_visible() -> Result<(), String> {
    let directory = tempdir().checked()?;
    let (path, mut tools) = workspace(&directory)?;
    fs::write(path.join("lib.rs"), text(&inputs()?, "glob")?).checked()?;
    let args = [
        "rustdoc",
        "--edition=2024",
        "-Zunstable-options",
        "--output-format=json",
        "--document-private-items",
        "--crate-name",
        "docprobe",
        "lib.rs",
    ];
    tools
        .run(args.map(str::to_owned).to_vec(), None, None, None, false)
        .map(drop)?;
    let data = evidence::parse(&fs::read(path.join("doc/docprobe.json")).checked()?, "glob API")?;
    let target = text(field(&data, "target")?, "triple")?;
    let items = contracts::contracts(&data, "docprobe", target, true)?;
    let names: BTreeMap<_, _> = items.iter().map(|item| (item.name.as_str(), item)).collect();
    for name in ["hidden", "bridge", "outer", "payload"] {
        check!(!names.get(name).checked()?.public, "{name}");
    }
    for name in ["nested", "REVISION", "decode", "fields", "Value", "get"] {
        check!(names.get(name).checked()?.public, "{name}");
    }
    check!(names.get("decode").checked()?.fallible.is_empty());
    check!(
        names
            .get("fields")
            .checked()?
            .aliases
            .iter()
            .any(|alias| alias == "wire")
    );
    let errors = reconcile(&items, &[], "docprobe", &[])?.errors;
    for name in ["decode", "fields", "nested", "Value", "get"] {
        check!(
            errors
                .iter()
                .any(|error| error.contains(&format!(" {name}: missing working # Examples"))),
            "{name}"
        );
    }
    check!(
        errors
            .iter()
            .any(|error| error.contains(" payload: missing documented scenario"))
    );
    check!(
        !errors
            .iter()
            .any(|error| error.contains(" hidden: ") || error.contains(" bridge: "))
    );
    check!(
        !contracts::contracts(&data, "docprobe", target, false)?
            .iter()
            .any(|item| item.public)
    );
    Ok(())
}

/// Actual local library build and its independently queried Cargo dependencies.
struct Built {
    /// Resolved manifest identity.
    package: Value,
    /// Full ordered Cargo messages.
    events: Vec<Value>,
    /// Candidate imports keyed by their direct aliases.
    direct: BTreeMap<String, Value>,
    /// Absolute target root.
    directory: PathBuf,
    /// Host triple selected by rustdoc.
    target: String,
    /// Rust library name.
    name: String,
    /// Workspace containing the selected manifest.
    workspace: PathBuf,
}

impl Built {
    /// Return the real pinned build and unit graph of `package` inside `member` using `tools`.
    ///
    /// # Errors
    /// Return execution, metadata or unit selection failures.
    fn new(
        tools: &mut Tools,
        member: &Path,
        package: &str,
    ) -> Result<Self, String> {
        let target = prepare(tools)?;
        let env = tools.env.clone();
        let common = ["build", "--offline", "--locked", "--target", &target].map(str::to_owned);
        let mut build = common.to_vec();
        build.push("--message-format=json".into());
        let events = tools.cargo(build, &env)?;
        let artifact = one(
            events
                .iter()
                .filter(|row| row.get("reason").and_then(Value::as_str) == Some("compiler-artifact")),
            "built library",
        )?;
        let name = package.replace('-', "_");
        let metadata = json!({"name":package,"id":text(artifact,"package_id")?,"manifest_path":member.join("Cargo.toml"),"dependencies":[]});
        let mut command = common.to_vec();
        command.extend(["-Zunstable-options".into(), "--unit-graph".into()]);
        let graph = one(tools.cargo(command, &env)?, "unit graph")?;
        let direct = driver::direct_units(&graph, &metadata, &name, &target, &[], "build")?;
        Ok(Self {
            package: metadata,
            events,
            direct,
            directory: tools.cwd.join("target"),
            target,
            name,
            workspace: tools.cwd.clone(),
        })
    }

    /// Return the actual build evidence borrowed by the snippet checker.
    fn evidence(&self) -> driver::Build<'_> {
        driver::Build {
            package: &self.package,
            workspace: &self.workspace,
            name: &self.name,
            target: &self.target,
            edition: "2024",
            features: &[],
            events: &self.events,
            direct: &self.direct,
            directory: &self.directory,
        }
    }
}

/// Check provider restrictions and package-relative inputs across both supported module names.
///
/// # Errors
/// Return any missing compiler evidence, wrong working directory or mistaken package environment.
#[test]
fn provider_workspace_and_package_inputs() -> Result<(), String> {
    let fixtures = inputs()?;
    for module in ["acquisition", "measurements"] {
        let directory = tempdir().checked()?;
        let (path, mut tools) = workspace(&directory)?;
        let member = path.join("crates/dashboard-core");
        fs::write(
            path.join("Cargo.toml"),
            "[workspace]\nresolver = \"3\"\nmembers = [\"crates/dashboard-core\"]\n",
        )
        .checked()?;
        let manifest = text(&fixtures, "manifest")?
            .replace("\"docprobe\"", "\"dashboard-core\"")
            .replace("[workspace]", "");
        let declaration = if module == "acquisition" {
            "pub mod acquisition;\n"
        } else {
            "#[path = \"acquisition.rs\"]\npub mod measurements;\n#[doc(inline)]\npub use self::measurements as \
             acquisition;\n"
        };
        library(
            &member,
            &manifest,
            &format!("#![feature(impl_restriction)]\n{declaration}"),
        )?;
        fs::write(
            member.join("src/acquisition.rs"),
            "pub impl(self) trait ConfigurationHandle {\n}\n",
        )
        .checked()?;
        fs::write(member.join("marker.txt"), "package").checked()?;
        let build = Built::new(&mut tools, &member, "dashboard-core")?;
        let provider = Doctest {
            name: format!("crates/dashboard-core/src/acquisition.rs - {module}::AcquisitionOwner (line 1)"),
            code: "use dashboard_core::acquisition::ConfigurationHandle;\nstruct Switching;\nimpl ConfigurationHandle \
                   for Switching {\n}"
                .into(),
            info: "compile_fail".into(),
            negative: true,
            ..Doctest::default()
        };
        let marker = r#"include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/marker.txt"))"#;
        let positive = case(
            "member input",
            &format!("let input = {marker};\nassert_eq!(input, \"package\");"),
        );
        let numbered = Doctest {
            info: "compile_fail,E0308".into(),
            negative: true,
            ..case("member mismatch", &format!("let value: u8 = {marker};"))
        };
        let cases = [provider, positive, numbered];
        let checked = driver::strict(&mut tools, &build.evidence(), &cases)?;
        check_eq!(checked, BTreeSet::from(cases.map(|test| test.name)));
        check_eq!(tools.snippet_locations.len(), 3);
        for (observed, expected) in tools.snippet_locations.iter().zip([&path, &member, &member]) {
            check_eq!(&observed.0, expected);
            check_eq!(observed.1.as_deref(), Some(path_text(&member)?));
        }
    }
    Ok(())
}

/// Reject altered completion, missing or duplicate artifacts and untyped profiles from `build`.
///
/// # Errors
/// Return unexpected dependency admission or error identity.
fn check_build_evidence(build: &Built) -> Result<(), String> {
    let dependencies = |events: &[Value]| {
        matrix::externs::dependencies(events, &build.direct, &build.name, &build.target, &build.directory)
    };
    dependencies(&build.events).map(drop)?;
    let event = |name: &str| {
        one(
            build
                .events
                .iter()
                .filter(|row| row.get("reason").and_then(Value::as_str) == Some(name)),
            "Cargo event",
        )
    };
    let artifact = event("compiler-artifact")?;
    let finish = event("build-finished")?;
    for rows in [
        vec![artifact.clone(), altered(finish, "success", json!(1_i32))?],
        vec![artifact.clone(), finish.clone(), finish.clone()],
        vec![artifact.clone(), artifact.clone(), finish.clone()],
        vec![finish.clone()],
        vec![artifact.clone()],
    ] {
        check!(dependencies(&rows).is_err());
    }
    let profile = field(artifact, "profile")?;
    for key in ["overflow_checks", "debug_assertions", "debuginfo"] {
        let value = if key == "debuginfo" {
            json!("unexpected")
        } else {
            json!(u8::from(field(profile, key)?.as_bool().checked()?))
        };
        let changed = altered(artifact, "profile", altered(profile, key, value)?)?;
        let rejection = dependencies(&[changed, finish.clone()]).err().checked()?;
        let reason = if key == "debuginfo" { "build profile" } else { key };
        check_eq!(rejection, format!("mismatched {reason} for docprobe"));
    }
    Ok(())
}

/// Ensure a Result-returning wrapper supplies no implicit trait import and checks user paths unchanged.
///
/// # Errors
/// Return any missed compiler error or unexpected warning in the valid imported version.
#[test]
fn scoped_result_wrapper_and_typed_profiles() -> Result<(), String> {
    let directory = tempdir().checked()?;
    let (path, mut tools) = workspace(&directory)?;
    let fixtures = inputs()?;
    let manifest = format!(
        "{}\n[lints.clippy]\nabsolute_paths = \"deny\"\n",
        text(&fixtures, "manifest")?
    );
    library(&path, &manifest, text(&fixtures, "source")?)?;
    let build = Built::new(&mut tools, &path, "docprobe")?;
    check_build_evidence(&build)?;
    let body = "let width = u8::try_from(docprobe::length([0, 9]))?;\nassert_eq!(width, 9);\nOk::<(), \
                core::num::TryFromIntError>(())";
    let unbound = text(&fixtures, "unbound")?;
    let imported = format!("use core::num::TryFromIntError;\n{}", body.replace("core::num::", ""));
    for (source, reason) in [
        (unbound, Some("E0405")),
        (imported.as_str(), None),
        (body, Some("clippy::absolute_paths")),
    ] {
        let test = Doctest {
            returns_result: true,
            ..case("length", source)
        };
        let checked = driver::strict(&mut tools, &build.evidence(), slice::from_ref(&test));
        if let Some(expected) = reason {
            let error = checked.err().checked()?;
            check!(error.contains(expected), "expected {expected}, got {error}");
        } else {
            check_eq!(checked?, BTreeSet::from([test.name]));
        }
    }
    Ok(())
}

/// Test a real Markdown inventory against the executed report in `bytes`, then alter the hidden setup.
///
/// # Errors
/// Return publication, Git, formatting or evidence identity failures.
fn markdown_drift(bytes: &[u8]) -> Result<(), String> {
    let directory = tempdir().checked()?;
    let (path, mut tools) = workspace(&directory)?;
    let reports = path.join("reports");
    fs::create_dir_all(&reports).checked()?;
    fs::write(reports.join("verified.json"), bytes).checked()?;
    fs::copy(tools.root.join("rustfmt.toml"), path.join("rustfmt.toml"))
        .checked()
        .map(drop)?;
    tools.root.clone_from(&path);
    tools.env.retain(|name, _value| !name.starts_with("GIT_"));
    tools
        .run(
            vec!["git".into(), "init".into(), "--quiet".into()],
            None,
            None,
            None,
            false,
        )
        .map(drop)?;
    let args = ["--markdown".into(), "--reports-dir".into(), reports.into_os_string()];
    let selected = selection(&args)?;
    for (name, valid) in [("docprobe", true), ("other", false)] {
        let text = format!("# Example\n\n~~~rust\n# use {name}::length;\nassert_eq!(length([1, 2]), 258);\n~~~\n");
        fs::write(path.join("guide.md"), text).checked()?;
        let report = audit(&mut tools, &selected);
        check_eq!(array(&report, "errors")?.is_empty(), valid, "{report}");
        check_eq!(array(&report, "markdown")?, [json!("guide.md:4")]);
    }
    Ok(())
}

/// Verify successful unit test names from plain or gzip receipts and reject failed or duplicate-key evidence.
///
/// # Errors
/// Return I/O, compression or incorrect receipt admission.
#[test]
fn verified_unit_names() -> Result<(), String> {
    use std::io::Write as _;

    use flate2::Compression;
    use flate2::write::GzEncoder;

    use super::super::receipts::test_names;

    let folder = tempdir().checked()?;
    let plain = folder.path().join("unit.log");
    let packed = folder.path().join("unit.log.gz");
    let rows = "test tests::empty ... ok\ntest tests::skipped ... \
                ignored\n{\"type\":\"test\",\"event\":\"ok\",\"name\":\"tests::filled\"}\n";
    fs::write(&plain, rows).checked()?;
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(rows.as_bytes()).checked()?;
    let compressed = encoder.finish().checked()?;
    fs::write(&packed, &compressed).checked()?;
    for path in [&plain, &packed] {
        check_eq!(test_names(Some(path))?, ["tests::empty", "tests::filled"]);
    }
    fs::write(
        &packed,
        compressed.get(..compressed.len().checked_sub(1).checked()?).checked()?,
    )
    .checked()?;
    check!(test_names(Some(&packed)).is_err());
    for corrupt in [
        "test result: FAILED. 1 passed",
        r#"{"type":"test","event":"failed","event":"ok","name":"wrong"}"#,
    ] {
        fs::write(&plain, format!("{rows}{corrupt}\n")).checked()?;
        check!(test_names(Some(&plain)).is_err());
    }
    Ok(())
}

/// Reject unknown, incomplete or conflicting fixture commands before any evidence can be overwritten.
///
/// # Errors
/// Return any successful admission or changed sentinel.
#[test]
fn reject_ambiguous_commands() -> Result<(), String> {
    use crate::quality_fixtures;
    let folder = tempdir().checked()?;
    let prior = folder.path().join("baseline.json");
    fs::write(&prior, b"retained").checked()?;
    let path = path_text(&prior)?;
    for (command, args) in [
        ("other", vec![]),
        ("abi", vec!["--out", path]),
        ("abi", vec!["--out", "--hal-artifact", path]),
        ("probes", vec!["--report", path, "--report", path]),
        (
            "examples",
            vec!["--markdown", "--reports-dir", path, "--package", "docprobe"],
        ),
        ("examples", vec!["--baseline-report", path, "--report", path]),
        ("examples", vec!["--package", "one", "--package", "two"]),
        (
            "examples",
            vec!["--package", "one", "--target", "host", "--lib", "--bin", "inner"],
        ),
    ] {
        let words = args.into_iter().map(OsString::from).collect::<Vec<_>>();
        check!(
            quality_fixtures::run(command, &words).is_err(),
            "unexpected acceptance of {command}"
        );
    }
    check_eq!(fs::read(&prior).checked()?, b"retained");
    Ok(())
}
