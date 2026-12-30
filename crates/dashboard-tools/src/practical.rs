//! Practical dashboard image checks and independent consumption of a completed capture.
//! The evidence records software checks only. It never grants permission to flash.
use core::array::from_fn;
use std::ffi::OsString;
use std::path::Path;

use dashboard_config::MAX_FILE_BYTES;
use dashboard_config::startup_asset::MAX_ASSET_BYTES;
use serde_json::{Value, json};

use crate::image::{self, Elf, ProgramMap, ProgramRecord};
use crate::source_context::{INPUT_CAP, SourceContext};
use crate::{dashboard_stack, event, evidence, files, output, sha};
#[cfg(test)]
mod tests;

/// Maximum size of memory and option records in bytes.
pub(crate) const RECORD_LIMIT: usize = 64 * 1024;
/// Maximum completed manifest size in bytes.
const MANIFEST_LIMIT: usize = 4 * 1024 * 1024;
/// Supported image-only form. The configuration, if supplied, must match exactly.
const USAGE: &str = "usage: dashboard-tools dashboard-image ELF --source-context SOURCE --result FILE [--config EAV]";

/// Results for the same immutable executable, retained together through conversion checks.
pub(crate) struct CheckedImage {
    /// Physical LOAD bytes and erased ranges for UF2 comparison.
    pub map: ProgramMap,
    /// Linked EAV, physical ranges and boot evidence before adding startup assets.
    pub program: ProgramRecord,
    /// Schema 3 memory and conservative named stack path evidence.
    pub memory: Value,
}

/// Return a complete practical receipt for `elf` and its `context`. If present,
/// `expected` must contain exactly the EAV bytes accepted by the user.
///
/// Partial snapshots and invalid image receipts must not admit a build. See
/// [`dashboard::tests::worktree_guard`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard/tests.rs).
///
/// # Errors
/// Return the first mapping, identity, current schema, stack, lockout or size error.
/// No adjacent-file search or fallback to the current source checkout is made.
pub(crate) fn check(
    elf: &Elf,
    context: &SourceContext,
    expected: Option<&[u8]>,
) -> Result<CheckedImage, String> {
    let (static_bytes, headroom) = image::geometry(elf)?;
    let (map, mut program) = image::inspect_program(elf)?;
    let eav = elf.section_bytes(".dashboard_config")?;
    if expected.is_some_and(|bytes| bytes != eav) {
        return Err("accepted EAV differs from linked image".into());
    }
    let _orientation = image::linked::orientation(eav)?;
    program.linked_configuration = Some(image::linked_configuration(elf, eav)?);
    event(
        "dashboard-image",
        "program",
        format_args!(
            "elf_bytes={} eav_bytes={} pages={} static_bytes={static_bytes} headroom_bytes={headroom}",
            elf.data.len(),
            eav.len(),
            map.pages.len()
        ),
    )?;
    let stack = dashboard_stack::check(elf, headroom, context)?;
    image::check_boundaries(elf)?;
    event(
        "dashboard-image",
        "stack",
        format_args!(
            "boot={} dashboard={} acquisition={} core0_reserve={} core1_reserve={} lockout=verified",
            stack.bounds.boot, stack.bounds.dashboard, stack.bounds.runtime, stack.core0_reserve, stack.core1_reserve
        ),
    )?;
    let memory = json!({
        "schema":3_u8,"gate":"practical_image","status":"STATIC_IMAGE_CHECKS_PASS",
        "hardware_qualified":false,"complete_instruction_proof":false,
        "elf_sha256":program.elf_sha256,"config_sha256":sha(eav),
        "source_context_sha256":sha(&context.bytes()?),"static_ram_bytes":static_bytes,
        "headroom":headroom,"stack":stack,
        "assumptions":["supported_rp2350_pico2_fresh_boot_and_selected_profile",
          "source_reviewed_named_paths_and_fixed_child_stack_allowances",
          "source_reviewed_buffer_config_and_flash_ownership_protocols"],
        "limitations":["no_complete_instruction_effect_or_activation_graph_proof",
          "no_exception_or_reset_reentry_safety_proof",
          "captured_source_pair_is_not_complete_compiler_consumed_input_closure",
          "no_physical_stack_high_water_clock_voltage_or_device_qualification"]
    });
    if serde_json::to_vec_pretty(&memory)
        .map_err(|error| error.to_string())?
        .len()
        > RECORD_LIMIT
    {
        return Err("practical image receipt exceeds byte cap".into());
    }
    Ok(CheckedImage { map, program, memory })
}

/// Return success after checking a dashboard ELF and creating the new result file named by `args`.
///
/// Malformed operations fail before writing evidence or opening a device. See
/// [`tests::invalid_dispatch`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/main.rs).
///
/// # Errors
/// Reject malformed arguments, stale inputs, invalid software artifacts and publication errors.
pub(crate) fn run(args: &[OsString]) -> Result<(), String> {
    let mut words = args.iter();
    let [
        Some(path),
        Some(source_flag),
        Some(source),
        Some(result_flag),
        Some(result),
    ] = from_fn(|_| words.next())
    else {
        return Err(USAGE.into());
    };
    if source_flag != "--source-context" || result_flag != "--result" {
        return Err(USAGE.into());
    }
    let expected = match from_fn(|_| words.next()) {
        [None, None, None] => None,
        [Some(flag), Some(config), None] if flag == "--config" => {
            Some(files::read(Path::new(config), MAX_FILE_BYTES, "accepted EAV")?)
        }
        _ => return Err(USAGE.into()),
    };

    let elf = Elf::read(Path::new(path))?;
    let context = SourceContext::parse(
        &files::read(Path::new(source), INPUT_CAP, "source context")?,
        &elf,
        None,
    )?;
    let checked = check(&elf, &context, expected.as_deref())?;
    files::json(Path::new(result), &checked.memory, RECORD_LIMIT)?;
    event(
        "dashboard-image",
        "published",
        format_args!("schema=3 gate=practical hardware_qualified=false"),
    )
}

/// Read a bounded object at `path` and return its fields for `role` within `limit` bytes.
///
/// Provisional or wrongly typed receipts never reach the ELF reader. See
/// [`practical::tests::incomplete`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/practical/tests.rs).
///
/// # Errors
/// Reject duplicates, scalar documents or input errors.
fn object(
    path: &Path,
    limit: usize,
    role: &str,
) -> Result<Value, String> {
    let record = evidence::parse(&files::read(path, limit, role)?, role)?;
    if !record.is_object() {
        return Err(format!("expected {role} object"));
    }
    Ok(record)
}

/// Return success when the completed `manifest` contains exactly the frozen `attempt`
/// bytes as a digest plus the decoded options, including the accepted `options`.
///
/// Semantic and byte comparisons both reject substituted evidence. See
/// [`practical::tests::identity`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/practical/tests.rs).
///
/// # Errors
/// Reject missing selections, ambiguous option encodings or mismatched identities.
fn options_match(
    manifest: &Value,
    attempt: &[u8],
    options: &Value,
) -> Result<(), String> {
    let build = evidence::parse(attempt, "capture options")?;
    if manifest.get("build_options") != Some(&build)
        || build.get("normalized") != Some(options)
        || manifest.get("build_options_sha256").and_then(Value::as_str) != Some(&sha(attempt))
    {
        return Err("captured build options differ from accepted inputs".into());
    }
    Ok(())
}

/// Require the recomputed `memory` to agree with both `raw` receipt and `manifest`.
/// Return success only for an exact match including all limitation flags and raw hash.
///
/// Semantic and byte comparisons both reject substituted evidence. See
/// [`practical::tests::identity`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/practical/tests.rs).
///
/// # Errors
/// Reject stale, substituted or structurally ambiguous receipts.
fn verify_memory(
    manifest: &Value,
    raw: &[u8],
    memory: &Value,
) -> Result<(), String> {
    if manifest.get("memory_layout") != Some(memory)
        || evidence::parse(raw, "memory receipt")? != *memory
        || manifest.get("memory_layout_json_sha256").and_then(Value::as_str) != Some(&sha(raw))
    {
        return Err("practical memory evidence mismatch".into());
    }
    Ok(())
}

/// Recompute the software receipt for a completed `capture` directory using separate
/// accepted `inputs` and the converted `uf2` path. Return the schema 2 comparison.
///
/// Provisional or wrongly typed receipts never reach the ELF reader. See
/// [`practical::tests::incomplete`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/practical/tests.rs).
///
/// # Errors
/// Reject incomplete, substituted, oversized, ambiguous or mismatched evidence,
/// including a changed attempt directory, startup payload or any changed UF2 byte.
fn validate(
    capture: &Path,
    inputs: &Path,
    uf2: &Path,
) -> Result<Value, String> {
    let manifest = object(&capture.join("manifest.json"), MANIFEST_LIMIT, "capture manifest")?;
    let attempt = capture
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("missing capture attempt")?;
    if manifest.get("schema").and_then(Value::as_u64) != Some(2)
        || manifest.get("image_gate").and_then(Value::as_str) != Some("practical")
    {
        return Err("completed schema 2 practical capture required".into());
    }
    let elf = Elf::read(&capture.join("pico2.elf"))?;
    let eav = files::read(&inputs.join("dashboard.eav"), MAX_FILE_BYTES, "accepted EAV")?;
    if eav != files::read(&capture.join("dashboard.eav"), MAX_FILE_BYTES, "captured EAV")?
        || manifest
            .pointer("/dashboard_config/embedded_sha256")
            .and_then(Value::as_str)
            != Some(&sha(&eav))
        || manifest.get("elf_sha256").and_then(Value::as_str) != Some(&sha(&elf.data))
    {
        return Err("capture ELF or EAV differs".into());
    }
    let options = object(&inputs.join("options.json"), RECORD_LIMIT, "accepted options")?;
    let recipe = files::read(&capture.join("build-options.json"), RECORD_LIMIT, "build options")?;
    options_match(&manifest, &recipe, &options)?;
    let raw = files::read(&capture.join("source-context.json"), INPUT_CAP, "source context")?;
    let context = SourceContext::parse(&raw, &elf, Some((attempt, &recipe)))?;
    if manifest.pointer("/source_context/sha256").and_then(Value::as_str) != Some(&sha(&raw)) {
        return Err("capture source context identity mismatch".into());
    }
    let CheckedImage {
        map,
        mut program,
        memory,
    } = check(&elf, &context, Some(&eav))?;
    verify_memory(
        &manifest,
        &files::read(&capture.join("memory-layout.json"), RECORD_LIMIT, "memory receipt")?,
        &memory,
    )?;
    let profile = files::read(&inputs.join("startup.easp"), 16, "accepted startup profile")?;
    let asset = files::read(&inputs.join("startup.easa"), MAX_ASSET_BYTES, "accepted startup asset")?;
    image::linked::validate_startup(image::linked::orientation(&eav)?, &profile, &asset)?;
    program.linked_startup = Some(image::linked_startup(&elf, &profile, &asset)?);
    let linked = serde_json::to_value(program).map_err(|error| error.to_string())?;
    if manifest.get("program_image") != Some(&linked) {
        return Err("capture program image identity mismatch".into());
    }
    let converted = image::read_uf2(uf2)?;
    let comparison = image::verify_uf2(&converted, &map)?;
    event(
        "artifact",
        "verified",
        format_args!(
            "bytes={} pages={} schema=2 flash_ready=false",
            converted.len(),
            map.pages.len()
        ),
    )?;
    Ok(json!({
        "schema_version":2_u8,"scope":"practical_software_artifact","image_gate":"practical",
        "complete_instruction_proof":false,"hardware_qualified":false,"flash_ready":false,
        "elf_sha256":sha(&elf.data),"uf2_sha256":sha(&converted),"uf2_bytes":converted.len(),
        "config_sha256":sha(&eav),"startup_profile_sha256":sha(&profile),"startup_asset_sha256":sha(&asset),
        "options":options,"program_image":linked,"uf2":comparison,"memory_layout":memory
    }))
}

/// Return success after writing the verified receipt for the three paths in `args`.
///
/// Malformed operations fail before writing evidence or opening a device. See
/// [`tests::invalid_dispatch`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/main.rs).
///
/// # Errors
/// Reject invalid paths, mismatched capture artifacts, invalid arguments or an output error.
pub(crate) fn artifact(args: &[OsString]) -> Result<(), String> {
    let mut words = args.iter();
    let [Some(capture), Some(inputs), Some(uf2), None] = from_fn(|_| words.next()) else {
        return Err("usage: dashboard-tools artifact CAPTURE INPUTS UF2".into());
    };
    let verified = validate(Path::new(capture), Path::new(inputs), Path::new(uf2))?;
    output(&serde_json::to_vec(&verified).map_err(|error| error.to_string())?)
}
