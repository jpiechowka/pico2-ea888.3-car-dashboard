//! Evidence-only validation for BLE probe, NGM identity and collector images.
use core::array::from_fn;
use std::env::current_dir;
use std::ffi::OsString;
use std::path::Path;

use serde_json::{Value, json};

use crate::image::{Elf, ProgramMap, check_flash_lockout, geometry, inspect_program, read_uf2, verify_uf2};
use crate::{event, evidence, files, sha};
pub mod build;
pub mod layout;
mod source;
mod stack;
#[cfg(test)]
mod tests;

/// Wire discriminators in linked-marker order. No command chooses a policy by filename.
const TOOLS: [&str; 3] = ["ble-probe", "ngm-identity", "ngm-collector"];
/// The only supported ARM target.
const TARGET: &str = "thumbv8m.main-none-eabihf";
/// Full gate requires both the UF2 and a fresh matching source snapshot.
const GATE: &str = "ble_probe_practical_image";
/// Explicitly separate the limited layout action and the full linked check.
const USAGE: &str = "probe-image ELF (--elf-only [--expected-tool TOOL] | UF2 MANIFEST) --result NEW_FILE";

/// Return the checked ELF-only record for `elf` under the optional tool and source `expected` binding.
///
/// A source marker alone cannot identify a tool, and a malformed ELF cannot publish a receipt. See
/// [`rejected_utility_never_publishes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/probe/tests.rs).
///
/// # Errors
/// Reject malformed program layout, incorrect policy markers, stack or flash helper evidence.
pub(crate) fn inspect(
    elf: &Elf,
    expected: (Option<&str>, Option<&str>),
) -> Result<(ProgramMap, Value), String> {
    let tool = layout::tool(elf, expected.0)?;
    let identity = layout::identity(elf, expected.1)?;
    let (ram, headroom) = geometry(elf)?;
    let (map, program) = inspect_program(elf)?;
    let reservation = layout::reservation(elf, &map)?;
    check_flash_lockout(elf)?;
    let objects = layout::objects(elf)?;
    let charges = stack::check(elf, headroom)?;
    event(
        "probe-image",
        "layout",
        format_args!(
            "tool={tool} static_bytes={ram} headroom_bytes={headroom} pages={} hardware_qualified=false",
            map.pages.len()
        ),
    )?;
    let record = json!({
        "schema":1_u8,"gate":"ble_probe_elf_layout_only","status":"ELF_LAYOUT_CHECKS_PASS",
        "hardware_qualified":false,"complete_instruction_proof":false,"source_bound":false,"uf2_checked":false,
        "elf_sha256":program.elf_sha256,"static_ram_bytes":ram,"headroom":headroom,"objects":objects,"stack":charges,
        "program":program,"capture_reservation":reservation,"source_identity":identity,"tool":tool,"reviewed_flash_lockout":true
    });
    Ok((map, record))
}

/// Return the verified source identity for a bounded schema-2 `manifest` in `root`.
///
/// Changing one source invalidates the capture before either artifact can be opened. See
/// [`stale_manifest_before_image_io`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/probe/source.rs).
///
/// # Errors
/// Reject alternate gates, wrong targets, duplicate keys, type coercion and changed source bytes.
fn manifest_digest(
    root: &Path,
    manifest: &Value,
) -> Result<String, String> {
    if manifest.get("schema").and_then(Value::as_u64) != Some(2)
        || manifest.get("gate").and_then(Value::as_str) != Some(GATE)
        || manifest.get("target").and_then(Value::as_str) != Some(TARGET)
        || manifest.get("target_cpu").and_then(Value::as_str) != Some("cortex-m33")
        || !manifest
            .get("tool")
            .and_then(Value::as_str)
            .is_some_and(|tool| TOOLS.contains(&tool))
        || !["elf_sha256", "uf2_sha256", "source_digest"].iter().all(|key| {
            manifest.get(key).and_then(Value::as_str).is_some_and(|hash| {
                hash.len() == 64
                    && hash
                        .bytes()
                        .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
            })
        })
    {
        return Err("invalid utility manifest schema, target or identity".into());
    }
    let entries = manifest
        .get("sources")
        .and_then(Value::as_object)
        .filter(|map| (1..=20000).contains(&map.len()))
        .ok_or("source count")?;
    let actual = source::snapshot(root)?;
    if actual.len() != entries.len()
        || !actual
            .iter()
            .all(|(name, hash)| entries.get(name).and_then(Value::as_str) == Some(hash))
    {
        return Err("source changed since utility capture".into());
    }
    let digest = source::digest(&actual)?;
    if manifest.get("source_digest").and_then(Value::as_str) != Some(&digest) {
        return Err("utility digest mismatch".into());
    }
    Ok(digest)
}

/// Verify `executable` and `converted` against the exact `manifest_path` and `root` source tree.
/// Return a full schema-1 receipt only after independent UF2 equality.
///
/// Changing one source invalidates the capture before either artifact can be opened. See
/// [`stale_manifest_before_image_io`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/probe/source.rs).
///
/// # Errors
/// Fail on altered inputs, unexpected targets or any incomplete admission evidence.
fn full(
    root: &Path,
    executable: &Path,
    converted: &Path,
    manifest_path: &Path,
) -> Result<Value, String> {
    let raw = files::read(manifest_path, 8 * 1024 * 1024, "utility manifest")?;
    let manifest = evidence::parse(&raw, "utility manifest")?;
    let digest = manifest_digest(root, &manifest)?;
    let elf = Elf::read(executable)?;
    if manifest.get("elf_sha256").and_then(Value::as_str) != Some(&sha(&elf.data)) {
        return Err("ELF identity mismatch".into());
    }
    let (map, mut report) = inspect(&elf, (manifest.get("tool").and_then(Value::as_str), Some(&digest)))?;
    let record = verify_uf2(&read_uf2(converted)?, &map)?;
    if manifest.get("uf2_sha256").and_then(Value::as_str) != Some(&record.uf2_sha256) {
        return Err("UF2 identity mismatch".into());
    }
    if files::read(manifest_path, 8 * 1024 * 1024, "utility manifest")? != raw
        || manifest_digest(root, &manifest)? != digest
    {
        return Err("utility source or manifest changed during verification".into());
    }
    let final_fields = json!({"gate":GATE,"status":"STATIC_IMAGE_CHECKS_PASS","manifest_sha256":sha(&raw),"source_bound":true,"uf2_checked":true,"uf2":record,
      "limitations":["source snapshot is not compiler input closure","named stack paths require source review","physical clock, stack, display and RF unqualified"]});
    report
        .as_object_mut()
        .ok_or("invalid layout record")?
        .extend(final_fields.as_object().ok_or("invalid admission record")?.clone());
    Ok(report)
}

/// Dispatch bounded `args` and return success only for a newly persisted receipt.
///
/// A source marker alone cannot identify a tool, and a malformed ELF cannot publish a receipt. See
/// [`rejected_utility_never_publishes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/probe/tests.rs).
///
/// # Errors
/// Reject unsupported argument shapes, nonmatching images, IO failures and reused outputs.
pub(crate) fn run(args: &[OsString]) -> Result<(), String> {
    let mut words = args.iter().map(OsString::as_os_str).peekable();
    let [Some(executable), Some(next)] = from_fn(|_| words.next()) else {
        return Err(USAGE.into());
    };
    let report = if next == "--elf-only" {
        let expected = if words.peek().is_some_and(|word| *word == "--expected-tool") {
            let _flag = words.next();
            Some(words.next().and_then(|value| value.to_str()).ok_or(USAGE)?)
        } else {
            None
        };
        inspect(&Elf::read(Path::new(executable))?, (expected, None))?.1
    } else {
        let manifest = words.next().ok_or(USAGE)?;
        let root = files::repo(&current_dir().map_err(|error| error.to_string())?)?;
        full(&root, Path::new(executable), Path::new(next), Path::new(manifest))?
    };
    let [Some(flag), Some(path), None] = from_fn(|_| words.next()) else {
        return Err(USAGE.into());
    };
    if flag != "--result" || path.is_empty() {
        return Err(USAGE.into());
    }
    files::json(Path::new(path), &report, 8 * 1024 * 1024)?;
    event(
        "probe-image",
        "complete",
        format_args!(
            "status={} hardware_qualified=false",
            report
                .get("status")
                .and_then(Value::as_str)
                .ok_or("incomplete report")?
        ),
    )
}
