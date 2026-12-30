//! Publication follows completed capture and independent fixed-tool validation.
use alloc::sync::Arc;
use core::slice::from_ref;
use std::fs::{self, File};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use dashboard_config_tools::PICOTOOL_SHA256;
use dashboard_helper_protocol::{ArtifactId, ArtifactSummary, MAX_UF2_BYTES, SessionId, Sha256, Wire as _};
use serde_json::{Value, from_slice, json, to_value, to_vec};

use super::build_input::{AcceptedInput, FrozenInput, digest, identity};
use super::file_locks::{ancestors, read_bounded, read_file};
use super::process::{Output, ProcessContext, cancelled};
#[derive(Clone)]
/// Validated software artifact with immutable transfer bytes and optional retained native authority.
pub(super) struct Artifact {
    /// Session/input/source identities; software admission leaves hardware qualification false.
    pub summary: ArtifactSummary,
    /// Exact validated UF2 bytes, shared across cache and active operations.
    pub uf2: Arc<[u8]>,
    /// Native file/source lease required for flashing; absent for non-native representations.
    pub lease: Option<Arc<ArtifactLease>>,
}
/// Shared by cache and active operation; eviction cannot release an in-use artifact.
pub(super) struct ArtifactLease {
    /// Immutable accepted inputs and frozen source with owned build-attempt storage.
    frozen: Arc<FrozenInput>,
    /// Captured ELF pathname protected by retained file and ancestor handles.
    elf: PathBuf,
    /// Pinned converter executable and its retained identity.
    converter: Converter,
    /// Sorted, disjoint, non-touching half-open flash-address ranges for verification.
    verification_ranges: Vec<(u32, u32)>,
    /// Capture/UF2 files and ancestor handles retained until every lease owner drops.
    _holds: Vec<File>,
}
impl ArtifactLease {
    /// Return the immutable source and input locks for this lease.
    ///
    /// A synthetic lease retains the exact frozen workspace root. See
    /// [`snapshot_is_independent_and_detects_input_mutation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/build_input.rs).
    pub(super) fn frozen(&self) -> &FrozenInput { &self.frozen }

    /// Return the checked linked executable's held path.
    ///
    /// The offline lease reports the held linked fixture path. See
    /// [`snapshot_is_independent_and_detects_input_mutation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/build_input.rs).
    pub(super) fn elf(&self) -> &Path { &self.elf }

    /// Return the held converter pathname for this exact admission.
    ///
    /// The synthetic lease preserves the converter fixture path without executing it. See
    /// [`snapshot_is_independent_and_detects_input_mutation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/build_input.rs).
    pub(super) fn converter_path(&self) -> &Path { &self.converter.path }

    /// Return sorted, disjoint physical address intervals, with exclusive ends.
    ///
    /// A single 256-byte interval is returned with its exclusive end. See
    /// [`snapshot_is_independent_and_detects_input_mutation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/build_input.rs).
    pub(super) fn verification_ranges(&self) -> &[(u32, u32)] { &self.verification_ranges }
}

impl Artifact {
    /// Returns the native lease after rechecking frozen inputs, ELF/UF2/converter digests and range presence.
    /// Missing lease, file/source failures or identity mismatch return errors; this does not inspect a device.
    ///
    /// # Errors
    /// Report failed checks or missing authority. No device action occurs.
    ///
    /// Downloadable bytes alone do not provide a native lease. See
    /// [`artifact_download_requires_capability_and_uses_retained_bytes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/tests.rs).
    pub(super) fn verify_lease(&self) -> Result<&ArtifactLease, String> {
        self.check_lease()?;
        self.lease
            .as_deref()
            .ok_or_else(|| "Artifact has no retained native lease".into())
    }

    /// Return success after checking snapshot and converter identities before publication
    /// and at each explicit flash stage. No device operation occurs.
    ///
    /// # Errors
    ///
    /// Reject a missing lease, inaccessible input, changed digest or absent verification ranges.
    ///
    /// A download-only artifact lacks authority to flash. See
    /// [`artifact_download_requires_capability_and_uses_retained_bytes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/tests.rs).
    pub(super) fn check_lease(&self) -> Result<(), String> {
        let lease = self.lease.as_deref().ok_or("Artifact has no retained native lease")?;
        lease.frozen.verify()?;
        if digest(&read_bounded(
            &read_file(&lease.elf)?,
            32 * 1024 * 1024,
            "Artifact byte bound",
        )?) != self.summary.elf_sha256.as_str()
            || digest(&self.uf2) != self.summary.uf2_sha256.as_str()
            || lease.converter.hash != self.summary.converter_sha256.as_str()
            || lease.verification_ranges.is_empty()
        {
            return Err("Retained artifact identity mismatch".into());
        }
        Ok(())
    }
}
/// Pinned picotool executable held against replacement for the artifact's lifetime.
pub(super) struct Converter {
    /// Canonical absolute executable path used for conversion and version/capability checks.
    path: PathBuf,
    /// Windows handle denying executable writes/deletion while held.
    _file: File,
    /// Ancestor directory handles preventing relocation while held.
    _parents: Vec<File>,
    /// Lowercase SHA-256 of the bounded executable bytes.
    hash: String,
}
impl Converter {
    /// Return the canonical executable path protected by this converter's file and directory handles.
    ///
    /// The inert converter fixture retains its original path. See
    /// [`snapshot_is_independent_and_detects_input_mutation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/build_input.rs).
    pub(super) fn path(&self) -> &Path { &self.path }
}
/// Validation stdout may be a machine report; stderr is always observable.
///
/// Runs `tool` with `args` in `cwd` under owned `process` cancellation/output limits.
/// `machine_stdout` suppresses stdout relay; `sink` receives `(stderr, text)` for visible output.
/// Returns captured exit/raw output (including nonzero exit) or process/timeout/cancellation error.
///
/// # Errors
/// Return process setup, cancellation and timeout failures.
///
/// Exit 9 relays stderr but keeps machine stdout private. See
/// [`failed_validator_streams_stderr_but_preserves_machine_stdout_privately`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/artifacts.rs).
fn run_validation_tool(
    process: &mut ProcessContext,
    tool: &Path,
    args: &[&str],
    cwd: &Path,
    machine_stdout: bool,
    sink: &mut dyn FnMut(bool, &str),
) -> Result<Output, String> {
    process.capture(tool, args, cwd, machine_stdout, &mut |stderr, text| {
        if stderr || !machine_stdout {
            sink(stderr, text);
        }
    })
}

/// Return the byte-verified picotool in `repo`, retaining the file and ancestor handles before any execution.
///
/// A wrong file fails before dispatch. See
/// [`changed_converter_cannot_run`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/artifacts.rs).
///
/// # Errors
/// Reject missing, linked, oversized, unreadable or changed converter bytes.
pub(super) fn pinned_converter(repo: &Path) -> Result<Converter, String> {
    let path = repo.join("target/configurator-tools/bin/picotool.exe");
    let parents = ancestors(from_ref(&path))
        .map_err(|error| format!("Run Studio.ps1 -Setup to install picotool 2.3.1 ({error})"))?;
    let file =
        read_file(&path).map_err(|error| format!("Run Studio.ps1 -Setup to install picotool 2.3.1 ({error})"))?;
    let hash = digest(&read_bounded(&file, 16 * 1024 * 1024, "Converter byte bound")?);
    if hash != PICOTOOL_SHA256 {
        return Err("Run Studio.ps1 -Setup to restore the pinned picotool 2.3.1 executable".into());
    }
    Ok(Converter {
        path,
        _file: file,
        _parents: parents,
        hash,
    })
}

/// Returns the canonical picotool 2.3.1 converter under `repo`, retaining executable/ancestor locks.
///
/// `process` supervises version/help probes. Missing executable, lock/read failure, wrong version,
/// absent UF2 family/platform capability or process failure returns an error and releases partial holds.
///
/// # Errors
/// Reject missing, unreadable, unsupported or failed converters.
///
/// A workspace without the pinned executable returns setup guidance. See
/// [`snapshot_is_independent_and_detects_input_mutation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/build_input.rs).
pub(super) fn converter(
    process: &mut ProcessContext,
    repo: &Path,
) -> Result<Converter, String> {
    let pinned = pinned_converter(repo)?;
    let output = process.run(pinned.path(), &["version", "-s"], repo)?;
    if output.code != Some(0_i32) || output.stdout.trim() != "2.3.1" {
        return Err("Exact picotool2.3.1 converter required; run Studio.ps1 -Setup".into());
    }
    let help = process.run(pinned.path(), &["help", "uf2", "convert"], repo)?;
    if help.code != Some(0_i32) || !help.stdout.contains("--family") || !help.stdout.contains("--platform") {
        return Err("Pinned converter capabilities unavailable".into());
    }
    Ok(pinned)
}
/// Converts and validates the completed capture owned by `frozen` against accepted `input` for `session`.
///
/// `converter` supplies pinned executable authority; `process` bounds child work and cancellation;
/// `sink` receives stage/status and tool diagnostics without machine-report stdout.
/// Returns immutable UF2 plus retained lease only after source/input/image/range validation and a final
/// cancellation check. Errors publish no artifact, but generated UF2 and diagnostics can remain in the owned attempt.
/// Verification ranges must lie in `[0x10000000, 0x101FE000)`, excluding reserved settings.
/// Dashboard images may occupy the probe's capture region; export saved captures before switching firmware.
/// Software admission never asserts hardware qualification or authorizes a flash.
///
/// # Errors
/// Reject failed validation, cancellation or an unavailable retained identity.
///
/// A missing capture directory rejects admission before converter dispatch. See
/// [`snapshot_is_independent_and_detects_input_mutation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/build_input.rs).
pub(super) fn admit(
    process: &mut ProcessContext,
    frozen: Arc<FrozenInput>,
    input: &AcceptedInput,
    session: SessionId,
    converter: Converter,
    sink: &mut dyn FnMut(bool, &str),
) -> Result<Artifact, String> {
    frozen.verify()?;
    let capture = frozen.source_root().join("firmware/target/bench-captures/native");
    let mut holds = ancestors(&[capture.join("pico2.elf")])?;
    for name in [
        "pico2.elf",
        "manifest.json",
        "dashboard.eav",
        "startup_profile.bin",
        "startup_asset.bin",
        "build-options.json",
        "source-context.json",
        "memory-layout.json",
    ] {
        holds.push(read_file(&capture.join(name))?);
    }
    let elf = capture.join("pico2.elf");
    let uf2 = frozen.attempt_root().join("program.uf2");
    match fs::symlink_metadata(&uf2) {
        Ok(_) => return Err("Converter output already exists".into()),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error.to_string()),
    }
    let args = [
        "uf2",
        "convert",
        elf.to_str().ok_or("Invalid ELF path")?,
        uf2.to_str().ok_or("Invalid UF2 path")?,
        "--family",
        "rp2350-arm-s",
        "--platform",
        "rp2350",
    ];
    sink(true, "Running pinned UF2 converter");
    let conversion_result = run_validation_tool(process, &converter.path, &args, frozen.source_root(), false, sink)?;
    if conversion_result.code != Some(0_i32) {
        return Err("Pinned UF2 conversion failed".into());
    }
    let held_output = read_file(&uf2)?;
    let image = read_bounded(&held_output, MAX_UF2_BYTES, "Artifact byte bound")?;
    let inputs = frozen.attempt_root().join("input");
    let validation_args = [
        "artifact",
        capture.to_str().ok_or("Invalid capture path")?,
        inputs.to_str().ok_or("Invalid inputs path")?,
        uf2.to_str().ok_or("Invalid UF2 path")?,
    ];
    // Both invocations use the same held binary, matched to the immutable source tree at snapshot time.
    sink(true, "Running frozen artifact validator");
    let output = run_validation_tool(
        process,
        frozen.runner(),
        &validation_args,
        frozen.source_root(),
        true,
        sink,
    )?;
    if output.code != Some(0_i32) {
        return Err("Artifact validation failed; no artifact published".into());
    }
    let report: Value =
        from_slice(&output.raw_stdout).map_err(|error| format!("Invalid artifact validation result: {error}"))?;
    let summary = summary_for(&report, &image, input, &frozen, session, &converter.hash)?;
    let verification_ranges = ranges(&report)?;
    frozen.verify()?;
    if cancelled() {
        return Err("Artifact publication cancelled".into());
    }
    holds.push(held_output);
    let artifact = Artifact {
        summary,
        uf2: image.into(),
        lease: Some(Arc::new(ArtifactLease {
            frozen,
            elf,
            converter,
            verification_ranges,
            _holds: holds,
        })),
    };
    artifact.check_lease()?;
    Ok(artifact)
}

/// Return the checked software summary for `report` and immutable UF2 `image`.
///
/// Bind the exact `input`, `frozen` source inventory and `converter_hash` to
/// `session`. Keep the report inside the original artifact-ID recipe.
///
/// # Errors
/// Reject inconsistent hashes, options, sizes, protocol fields or claims.
///
/// Changing the image bytes without changing the report rejects the summary. See
/// [`snapshot_is_independent_and_detects_input_mutation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/build_input.rs).
fn summary_for(
    report: &Value,
    image: &[u8],
    input: &AcceptedInput,
    frozen: &FrozenInput,
    session: SessionId,
    converter_hash: &str,
) -> Result<ArtifactSummary, String> {
    validate_qualification(report)?;
    let uf2_sha256 = identity(image)?;
    let config_sha256 = identity(input.eav())?;
    let startup_profile_sha256 = identity(input.profile())?;
    let startup_asset_sha256 = identity(input.asset())?;
    for (field, expected) in [
        ("uf2_sha256", &uf2_sha256),
        ("config_sha256", &config_sha256),
        ("startup_profile_sha256", &startup_profile_sha256),
        ("startup_asset_sha256", &startup_asset_sha256),
    ] {
        if report.get(field).and_then(Value::as_str) != Some(expected.as_str()) {
            return Err("Artifact input digest mismatch".into());
        }
    }
    let uf2_bytes = u32::try_from(image.len()).map_err(|_oversized| "Artifact byte bound")?;
    let options = to_value(input.options()).map_err(|error| error.to_string())?;
    if report.get("uf2_bytes").and_then(Value::as_u64) != Some(u64::from(uf2_bytes))
        || report.get("options") != Some(&options)
    {
        return Err("Artifact options or length mismatch".into());
    }
    let project_sha256 = identity(input.project())?;
    let recipe = json!({"schema":1_u8,"project_sha256":project_sha256.as_str(),"source_sha256":frozen.source_digest(),"converter_sha256":converter_hash,"validation":report});
    let serialized = to_vec(&recipe).map_err(|error| error.to_string())?;
    let summary = ArtifactSummary {
        artifact_id: ArtifactId::new(digest(&serialized)).map_err(|error| error.to_string())?,
        session_id: session,
        editor_revision: input.revision(),
        project_sha256,
        config_sha256,
        startup_profile_sha256,
        startup_asset_sha256,
        source_sha256: Sha256::new(frozen.source_digest()).map_err(|error| error.to_string())?,
        elf_sha256: Sha256::new(
            report
                .get("elf_sha256")
                .and_then(Value::as_str)
                .ok_or("Missing ELF identity")?,
        )
        .map_err(|error| error.to_string())?,
        uf2_sha256,
        converter_sha256: Sha256::new(converter_hash).map_err(|error| error.to_string())?,
        options: input.options().clone(),
        uf2_bytes,
        hardware_qualified: false,
        flash_ready: false,
    };
    summary.validate().map_err(|error| error.to_string())?;
    Ok(summary)
}

/// Return the sorted, non-touching, half-open dashboard image ranges in `report`.
/// The reserved settings sector starts at `0x101F_E000`.
///
/// # Errors
/// Reject missing, malformed, empty or excessive ranges or addresses outside the image.
///
/// An end address one byte into settings is rejected. See
/// [`range_boundaries_preserve_settings`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/artifacts.rs).
fn ranges(report: &Value) -> Result<Vec<(u32, u32)>, String> {
    let entries = report
        .pointer("/program_image/verification_ranges")
        .and_then(Value::as_array)
        .ok_or("Missing qualified verification ranges")?;
    if entries.is_empty() || entries.len() > 1024 {
        return Err("Invalid verification ranges".into());
    }
    let mut verified = Vec::with_capacity(entries.len());
    let mut prior = None;
    for entry in entries {
        let (start, end): (u32, u32) = serde_json::from_value(entry.clone())
            .map_err(|error| format!("Missing qualified verification ranges: {error}"))?;
        if start < 0x1000_0000 || start >= end || end > 0x101F_E000 || prior.is_some_and(|last| last >= start) {
            return Err("Invalid verification ranges".into());
        }
        verified.push((start, end));
        prior = Some(end);
    }
    Ok(verified)
}

/// The retained Rust validator rechecks every image field. This boundary rejects
/// legacy or experimental receipts before publishing a native artifact.
///
/// Returns success only for `report` explicitly declaring schema 2 practical software admission with
/// instruction proof, hardware qualification and flash readiness all false; missing fields also fail.
///
/// # Errors
/// Reject a missing or inconsistent qualification marker.
///
/// A missing qualification marker blocks publication. See
/// [`only_explicit_practical_receipts_are_admitted`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/artifacts.rs).
fn validate_qualification(report: &Value) -> Result<(), String> {
    if report.get("schema_version").and_then(Value::as_u64) != Some(2)
        || report.get("scope").and_then(Value::as_str) != Some("practical_software_artifact")
        || report.get("image_gate").and_then(Value::as_str) != Some("practical")
        || report.get("complete_instruction_proof").and_then(Value::as_bool) != Some(false)
        || report.get("hardware_qualified").and_then(Value::as_bool) != Some(false)
        || report.get("flash_ready").and_then(Value::as_bool) != Some(false)
    {
        return Err("Unsupported artifact qualification".into());
    }
    Ok(())
}

#[cfg(all(test, windows))]
/// Check retained identity against synthetic, non-executable files inside an owned test attempt.
///
/// `frozen` is a real locked fixture built from `input`. No image, tool, or device operation is run.
/// A digest mismatch must invalidate the lease even when the expected files still exist.
///
/// # Errors
/// Return fixture, lock or identity errors and unexpected admission or dispatch.
pub(super) fn check_fixture_lease(
    frozen: FrozenInput,
    input: &AcceptedInput,
) -> Result<(), String> {
    use crate::fixture_checks::{Checked as _, check, check_eq};
    let mut process = ProcessContext::default();
    let repo = frozen.source_root();
    let failure = converter(&mut process, repo).err().checked()?;
    check!(failure.starts_with("Run Studio.ps1 -Setup"));
    let scratch = frozen.attempt_root().join("b");
    super::file_locks::create_exclusive(&scratch).checked()?;
    let path = scratch.join("converter.txt");
    let elf = scratch.join("linked.txt");
    fs::write(&path, b"offline converter fixture").checked()?;
    fs::write(&elf, b"offline linked fixture").checked()?;
    let tool = Converter {
        _parents: ancestors(from_ref(&path))?,
        _file: read_file(&path)?,
        hash: digest(&fs::read(&path).checked()?),
        path: path.clone(),
    };
    check_eq!(tool.path(), path);
    let session = SessionId::new("1".repeat(32)).checked()?;
    let image = vec![42_u8; 512];
    let report = json!({
        "schema_version":2_u8,"scope":"practical_software_artifact",
        "image_gate":"practical","complete_instruction_proof":false,
        "hardware_qualified":false,"flash_ready":false,
        "uf2_bytes":image.len(),"uf2_sha256":digest(&image),
        "elf_sha256":digest(&fs::read(&elf).checked()?),
        "config_sha256":digest(input.eav()),
        "startup_profile_sha256":digest(input.profile()),
        "startup_asset_sha256":digest(input.asset()),
        "options":input.options(),
        "program_image":{"verification_ranges":[[0x1000_0000_u32,0x1000_0100_u32]]}
    });
    let summary = summary_for(&report, &image, input, &frozen, session.clone(), &tool.hash)?;
    check_eq!(summary.source_sha256.as_str(), frozen.source_digest());
    check!(!summary.flash_ready && !summary.hardware_qualified);
    let changed = vec![43_u8; 512];
    check_eq!(
        summary_for(&report, &changed, input, &frozen, session.clone(), &tool.hash)
            .err()
            .checked()?,
        "Artifact input digest mismatch"
    );
    let snapshot = Arc::new(frozen);
    let lease = ArtifactLease {
        frozen: Arc::clone(&snapshot),
        _holds: vec![read_file(&elf)?],
        elf: elf.clone(),
        converter: tool,
        verification_ranges: ranges(&report)?,
    };
    let mut artifact = Artifact {
        summary,
        uf2: image.into(),
        lease: Some(Arc::new(lease)),
    };
    let held = artifact.verify_lease()?;
    check_eq!(held.frozen().source_root(), snapshot.source_root());
    check_eq!(held.elf(), elf);
    check_eq!(held.converter_path(), path);
    check_eq!(held.verification_ranges(), [(0x1000_0000, 0x1000_0100)]);
    artifact.uf2 = changed.into();
    check_eq!(
        artifact.check_lease().err().checked()?,
        "Retained artifact identity mismatch"
    );
    let retained = Arc::into_inner(artifact.lease.take().checked()?).checked()?;
    let mut observed = false;
    // The fixture has no capture directory. Admission must fail before attempting
    // to run the converter or sending any tool diagnostics.
    check!(
        admit(
            &mut process,
            snapshot,
            input,
            session,
            retained.converter,
            &mut |_, _| observed = true
        )
        .is_err()
    );
    check!(!observed && process.last_failure().is_none());
    Ok(())
}

#[cfg(test)]
mod qualification_tests {
    //! Receipt boundaries must explicitly distinguish practical image checks from physical qualification.
    use serde_json::json;

    use super::{ranges, validate_qualification};
    use crate::fixture_checks::{Checked as _, check, check_eq};

    /// Closed settings boundary, reserved-sector intrusion and touching intervals.
    ///
    /// # Errors
    /// Return an error if valid endpoints change or an invalid range is admitted.
    #[test]
    fn range_boundaries_preserve_settings() -> Result<(), String> {
        let low = 0x1000_0000_u32;
        let high = 0x101F_E000_u32;
        let report = |pairs: Vec<(u32, u32)>| json!({"program_image":{"verification_ranges":pairs}});
        check_eq!(ranges(&report(vec![(low, high)]))?, vec![(low, high)]);
        for pairs in [
            vec![],
            vec![(low, high.strict_add(1))],
            vec![(low.strict_sub(1), high)],
            vec![(low, low)],
            vec![(low, low.strict_add(5)), (low.strict_add(5), high)],
            vec![(low, high); 1025],
        ] {
            check!(ranges(&report(pairs)).is_err());
        }
        Ok(())
    }

    #[test]
    /// Every qualification field is required and incompatible/overclaiming receipts are rejected.
    ///
    /// # Errors
    /// Return an error for a rejected practical receipt or an accepted overclaim.
    fn only_explicit_practical_receipts_are_admitted() -> Result<(), String> {
        let valid = json!({"schema_version":2_u8,"scope":"practical_software_artifact",
            "image_gate":"practical","complete_instruction_proof":false,
            "hardware_qualified":false,"flash_ready":false});
        check!(validate_qualification(&valid).is_ok());
        for key in [
            "schema_version",
            "scope",
            "image_gate",
            "complete_instruction_proof",
            "hardware_qualified",
            "flash_ready",
        ] {
            let mut missing = valid.clone();
            check!(missing.as_object_mut().checked()?.remove(key).is_some());
            check!(validate_qualification(&missing).is_err(), "missing {key}");
        }
        for (key, value) in [
            ("schema_version", json!(1_u8)),
            ("scope", json!("conditional_software_artifact")),
            ("image_gate", json!("experimental-full")),
            ("complete_instruction_proof", json!(true)),
            ("hardware_qualified", json!(true)),
            ("flash_ready", json!(true)),
        ] {
            let mut invalid = valid.clone();
            *invalid.get_mut(key).checked()? = value;
            check!(validate_qualification(&invalid).is_err(), "invalid {key}");
        }
        Ok(())
    }
}

#[cfg(test)]
#[cfg(windows)]
mod diagnostic_tests {
    //! Windows subprocess regression for public diagnostics and private machine reports.
    use std::env::{current_dir, temp_dir, var_os};
    use std::fs;
    use std::path::PathBuf;

    use super::super::process::ProcessContext;
    use super::super::{file_locks, random_hex};
    use crate::fixture_checks::{Checked as _, check, check_eq};

    /// Altered converter bytes must fail locally before a version probe can run.
    ///
    /// # Errors
    /// Return a fixture error, unexpected launch or wrong failure classification.
    #[test]
    fn changed_converter_cannot_run() -> Result<(), String> {
        let repo = temp_dir().join(format!("studio-converter-{}", random_hex::<12>()?));
        file_locks::create_exclusive(&repo).checked()?;
        let bin = repo.join("target/configurator-tools/bin");
        fs::create_dir_all(&bin).checked()?;
        let file = bin.join("picotool.exe");
        fs::write(&file, b"untrusted").checked()?;
        let mut process = ProcessContext::default();
        let error = super::converter(&mut process, &repo).err().checked()?;
        check!(error.contains("restore the pinned picotool"));
        check!(process.last_failure().is_none());
        fs::remove_file(file).checked()?;
        for directory in [bin, repo.join("target/configurator-tools"), repo.join("target"), repo] {
            fs::remove_dir(directory).checked()?;
        }
        Ok(())
    }
    #[test]
    /// Failed validators expose stderr while their report stdout stays available only in captured output.
    ///
    /// # Errors
    /// Return a process error or unexpected machine-output disclosure.
    fn failed_validator_streams_stderr_but_preserves_machine_stdout_privately() -> Result<(), String> {
        let cmd = PathBuf::from(var_os("ComSpec").checked()?);
        let cwd = current_dir().checked()?;
        let mut observed = Vec::new();
        let output = super::run_validation_tool(
            &mut ProcessContext::default(),
            &cmd,
            &[
                "/d",
                "/q",
                "/c",
                "echo machine-report&echo validator-failure 1>&2&exit 9",
            ],
            &cwd,
            true,
            &mut |stderr, text| observed.push((stderr, text.to_owned())),
        )
        .checked()?;
        check_eq!(output.code, Some(9_i32));
        check!(String::from_utf8_lossy(&output.raw_stdout).contains("machine-report"));
        check!(
            observed
                .iter()
                .any(|event| event.0 && event.1.contains("validator-failure"))
        );
        check!(!observed.iter().any(|event| event.1.contains("machine-report")));
        Ok(())
    }
}
