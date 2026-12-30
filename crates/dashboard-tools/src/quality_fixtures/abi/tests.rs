//! Exercise the real compile-only probe plus ambiguous, incomplete and foreign Cargo artifacts.
use std::fs;
use std::path::PathBuf;

use serde_json::{Value, json};
use tempfile::{TempDir, tempdir};

use super::{FIXTURE, HAL, TARGET, example_source, hal_artifact, lint_flags, manifest, package_id, verify};
use crate::checks::{Checked as _, check, check_eq};
use crate::quality_fixtures::{array, check_cargo_levels, field, resolved, root, text};

/// Self-contained Cargo receipt and temporary archive.
struct Fixture {
    /// Automatically removed artifact directory.
    scratch: TempDir,
    /// Real checkout containing the vendored HAL.
    repo: PathBuf,
    /// Full path of the candidate archive.
    archive: PathBuf,
    /// Cargo evidence in the temporary artifact root.
    receipt: PathBuf,
    /// Complete, correctly bound release library metadata.
    item: Value,
    /// Successful Cargo completion.
    done: Value,
}

impl Fixture {
    /// Return one correctly parameterized candidate under the ARMv6-M release directory.
    ///
    /// # Errors
    /// Return missing metadata or temporary file failures.
    fn new() -> Result<Self, String> {
        let repo = root()?;
        let scratch = tempdir().checked()?;
        let folder = resolved(scratch.path())?;
        let archive = folder
            .join(TARGET)
            .join("release/build/embassy-rp/0123456789abcdef/out/libembassy_rp-0123456789abcdef.rlib");
        fs::create_dir_all(archive.parent().checked()?).checked()?;
        let mut contents = b"!<arch>\nmember".to_vec();
        contents.extend([0_u8; 54]);
        fs::write(&archive, contents).checked()?;
        let hal = repo.join(HAL);
        let path = hal.join("Cargo.toml");
        let meta = manifest(&fs::read(&path).checked()?)?;
        let package = package_id(&hal, text(field(&meta, "package")?, "version")?)?;
        let item = json!({"reason":"compiler-artifact","package_id":package,"manifest_path":path,
            "target":{"name":"embassy_rp","kind":["lib"],"crate_types":["lib"],"edition":"2024","src_path":hal.join("src/lib.rs")},
            "profile":{"opt_level":"3","debug_assertions":false,"overflow_checks":false,"test":false},
            "features":["intrinsics","rom-func-cache","rom-v2-intrinsics","rp2040"],
            "filenames":[archive,archive.with_extension("rmeta")],"executable":null});
        Ok(Self {
            scratch,
            repo,
            archive,
            receipt: folder.join("hal-artifacts.jsonl"),
            item,
            done: json!({"reason":"build-finished","success":true}),
        })
    }

    /// Return the selected archive for `records` in exact input order.
    ///
    /// # Errors
    /// Return write, validation or selection failures.
    fn select(
        &self,
        records: &[&Value],
    ) -> Result<PathBuf, String> {
        let lines = records.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n");
        fs::write(&self.receipt, format!("{lines}\n")).checked()?;
        hal_artifact(&self.repo, &self.receipt)
    }

    /// Require the artifact with `changes` to be rejected and return the diagnostic.
    ///
    /// # Errors
    /// Reject malformed test input or successful selection of an invalid build.
    fn rejected(
        &self,
        changes: &Value,
    ) -> Result<String, String> {
        let mut altered = self.item.clone();
        altered
            .as_object_mut()
            .checked()?
            .extend(changes.as_object().checked()?.clone());
        self.select(&[&altered, &self.done]).err().checked()
    }
}

/// Return success only for the reported archive even with stale neighbors and unrelated build scripts.
///
/// # Errors
/// Return I/O or selection failures.
#[test]
fn selects_reported_archive() -> Result<(), String> {
    let fixture = Fixture::new()?;
    fs::copy(
        &fixture.archive,
        fixture.archive.with_file_name("libembassy_rp-deadbeefdeadbeef.rlib"),
    )
    .checked()
    .map(drop)?;
    let build = json!({"reason":"compiler-artifact","target":{"name":"build_script_build"}});
    check_eq!(
        fixture.select(&[&build, &fixture.item, &fixture.done])?,
        fixture.archive
    );
    Ok(())
}

/// Reject missing, ambiguous, failed, incomplete, duplicate-key and warning-bearing receipts.
///
/// # Errors
/// Return the first unexpected successful selection or fixture error.
#[test]
fn complete_success_only() -> Result<(), String> {
    let fixture = Fixture::new()?;
    let item = &fixture.item;
    let done = &fixture.done;
    let failure = json!({"reason":"build-finished","success":false});
    let warning = json!({"reason":"compiler-message","message":{"level":"warning"}});
    for records in [
        vec![],
        vec![done],
        vec![item],
        vec![item, item, done],
        vec![item, &failure],
        vec![item, done, done],
        vec![item, &warning, done],
        vec![item, done, &warning],
    ] {
        check!(fixture.select(&records).is_err());
    }
    for filenames in [
        json!([fixture.archive.with_extension("rmeta")]),
        json!([fixture.archive, fixture.archive]),
    ] {
        check!(fixture.rejected(&json!({"filenames":filenames}))?.contains("HAL .rlib"));
    }
    fs::write(
        &fixture.receipt,
        format!("{item}\n{{\"reason\":\"build-finished\",\"success\":false,\"success\":true}}\n"),
    )
    .checked()?;
    check!(
        hal_artifact(&fixture.repo, &fixture.receipt)
            .err()
            .checked()?
            .contains("duplicate")
    );
    Ok(())
}

/// Return success only if each wrong source, target, profile and feature set fails admission.
///
/// # Errors
/// Return unexpected acceptance or configuration errors.
#[test]
fn rejects_other_builds() -> Result<(), String> {
    let fixture = Fixture::new()?;
    for changes in [
        json!({"package_id":"registry+other#embassy-rp@0.10.0"}),
        json!({"manifest_path":fixture.repo.join("host/Cargo.toml")}),
        json!({"features":["rp235xa","intrinsics"]}),
        json!({"features":["intrinsics","rom-func-cache","rom-v2-intrinsics","rp2040","std"]}),
        json!({"profile":{"test":true}}),
        json!({"profile":{"test":false,"opt_level":"0"}}),
        json!({"target":{"name":"embassy_rp","src_path":fixture.repo.join(FIXTURE)}}),
        json!({"executable":fixture.archive}),
    ] {
        check!(!fixture.rejected(&changes)?.is_empty());
    }
    Ok(())
}

/// Reject escaped directories, missing and malformed files even with valid Cargo metadata.
///
/// # Errors
/// Return an unexpected selection, diagnostic or file failure.
#[test]
fn bounds_and_format() -> Result<(), String> {
    let fixture = Fixture::new()?;
    let archive = &fixture.archive;
    let folder = resolved(fixture.scratch.path())?;
    let wrong = folder
        .join("thumbv8m.main-none-eabihf/release")
        .join(archive.file_name().checked()?);
    fs::create_dir_all(wrong.parent().checked()?).checked()?;
    fs::copy(archive, &wrong).checked().map(drop)?;
    for path in [
        wrong,
        archive.strip_prefix(folder).checked()?.to_owned(),
        archive
            .parent()
            .checked()?
            .join("../out")
            .join(archive.file_name().checked()?),
        archive.with_file_name("libembassy_rp-ffffffffffffffff.rlib"),
        archive.with_file_name("libother.rlib"),
        archive.with_file_name("libembassy_rp-123\n456.rlib"),
    ] {
        check!(
            fixture
                .rejected(&json!({"filenames":[path]}))?
                .contains("untrusted HAL archive")
        );
    }
    for contents in [b"".as_slice(), b"!<arch>\n", b"\x7fELF"] {
        fs::write(archive, contents).checked()?;
        check!(fixture.rejected(&json!({}))?.contains("invalid HAL archive"));
    }
    Ok(())
}

/// Verify inherited deny flags, priority order and rejection of weakened levels.
///
/// # Errors
/// Return missing policy, flag or diagnostic errors.
#[test]
fn inherits_workspace_policy() -> Result<(), String> {
    let source = fs::read_to_string(root()?.join("host/Cargo.toml")).checked()?;
    let policy = lint_flags(source.as_bytes())?;
    let projected = policy.get("clippy").checked()?;
    check_cargo_levels(projected)?;
    for unwanted in ["cargo", "multiple_crate_versions", "multiple-crate-versions"] {
        let mut changed = projected.clone();
        changed.push(format!("-Dclippy::{unwanted}"));
        check!(check_cargo_levels(&changed).is_err());
    }
    check_eq!(policy.get("rust").checked()?.first().checked()?, "-Dwarnings");
    for (name, flag) in [
        ("rust", "-Dunused_results"),
        ("clippy", "-Dclippy::arithmetic_side_effects"),
        ("rustdoc", "-Drustdoc::missing_doc_code_examples"),
    ] {
        check!(policy.get(name).checked()?.iter().any(|entry| entry == flag));
    }
    for (before, after, reason) in [
        ("workspace = true", "workspace = false", "inheritance"),
        ("unused_results = \"deny\"", "unused_results = \"warn\"", "weakened"),
    ] {
        check!(
            lint_flags(source.replace(before, after).as_bytes())
                .err()
                .checked()?
                .contains(reason)
        );
    }
    Ok(())
}

/// Compile and inspect the real ARMv6-M fixture, including drift, hidden calls and wrong high words.
///
/// # Errors
/// Return any tool, receipt or example-verification mismatch.
#[test]
fn compile_only_high_word() -> Result<(), String> {
    let directory = tempdir().checked()?;
    let repo = root()?;
    let out = resolved(directory.path())?;
    verify(&repo, &out)?;
    let result: Value = serde_json::from_slice(&fs::read(out.join("result.json")).checked()?).checked()?;
    check!(array(&result, "failures")?.is_empty());
    let mut steps = Vec::new();
    for row in array(&result, "commands")? {
        check_eq!(field(row, "status")?, &json!(0_i32));
        steps.push(text(row, "step")?);
    }
    check_eq!(
        steps,
        [
            "format",
            "clippy",
            "object",
            "public",
            "private",
            "extraction",
            "example-clippy"
        ]
    );
    let source = fs::read_to_string(repo.join(FIXTURE)).checked()?;
    let extraction = fs::read_to_string(out.join("extraction.stdout")).checked()?;
    let crossed = example_source(source.as_bytes(), extraction.replace("64_i32", "63_i32").as_bytes());
    check!(crossed.err().checked()?.contains("matching no_run"));
    for (original, replacement, reason) in [
        ("64_i32", "63_i32", "incorrect ABI example bit count"),
        ("0x0000_0001_0000_0000", "0x0000_0000_0000_0001", "isolate bit 32"),
        (
            "let count = unsafe { count_bits(0x0000_0001_0000_0000) };",
            r#"let example = "letcount=unsafe{count_bits(0x0000_0001_0000_0000)};assert_eq!(count,64_i32,";"#,
            "missing visible ABI call",
        ),
    ] {
        let mut data: Value = serde_json::from_str(&extraction).checked()?;
        let code = data.pointer_mut("/doctests/0/original_code").checked()?;
        *code = Value::String(code.as_str().checked()?.replace(original, replacement));
        let altered = source.replace(original, replacement);
        let error = example_source(altered.as_bytes(), &serde_json::to_vec(&data).checked()?)
            .err()
            .checked()?;
        check!(error.contains(reason), "expected {reason}, got {error}");
    }
    Ok(())
}
