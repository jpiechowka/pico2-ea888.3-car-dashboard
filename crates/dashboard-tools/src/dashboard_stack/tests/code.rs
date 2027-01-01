//! Exact reviewed Thumb bytes, linked data references, source modules and task ownership.
use alloc::collections::BTreeMap;

use dashboard_config::Geometry;
use dashboard_config::startup_asset::Asset;

use super::{Capture, section};
use crate::checks::{Checked as _, check, check_eq};
use crate::dashboard_stack::{formatters, owner};
use crate::image::elf::Segment;

/// Check the archived 16-byte unit formatter, including its branch destination and literal.
///
/// # Errors
/// Return missed instruction, relocation, constant or target mutations.
#[test]
fn formatter_relocations() -> Result<(), String> {
    let raw = [
        0x08, 0x46, 0x47, 0xF6, 0xAC, 0x31, 0xC1, 0xF2, 0x11, 0x01, 0x02, 0x22, 0xF8, 0xF7, 0x40, 0xBB,
    ];
    let targets = BTreeMap::from([("pad", 0x1008_9B44)]);
    let address = 0x1009_14B4;
    let base = 0x1011_7BAC;
    let data = Some((base, b"()".as_slice()));
    let spec = formatters::SPECS.last().checked()?;
    let detail = formatters::fingerprint(spec, address, &raw, &targets, data)?;
    check!(detail.contains("+12->pad@10089b44"));
    check!(detail.contains("normalized=c8e00e742060d6857b193d98656460e57c71a9e52d508a37207403798919c7d2"));
    for index in 0..raw.len() {
        let mut bad = raw;
        *bad.get_mut(index).checked()? ^= 1;
        check!(
            formatters::fingerprint(spec, address, &bad, &targets, data).is_err(),
            "formatter byte {index}"
        );
    }
    for target in [0x1008_9B45, 0x1008_9B46, 0x1100_0000] {
        check!(formatters::fingerprint(spec, address, &raw, &BTreeMap::from([("pad", target)]), data).is_err());
    }
    check!(formatters::fingerprint(spec, address, &raw, &BTreeMap::new(), data).is_err());
    check!(formatters::fingerprint(spec, address, &raw, &targets, Some((base, b"[]"))).is_err());
    check!(formatters::fingerprint(spec, address, &raw, &targets, Some((base, b"("))).is_err());
    let mut moved = raw;
    *moved.get_mut(4).checked()? ^= 1;
    let relocated = formatters::fingerprint(spec, address, &moved, &targets, Some((0x1011_7BAD, b"()")))?;
    check!(relocated.contains(spec.digest));
    check!(detail != relocated);
    Ok(())
}

/// Require unique mapped text, independent bodies and matching section and segment permissions.
/// Return a mismatch if the altered mappings pass.
///
/// # Errors
/// Report accepted aliases, changes to mapping or invalid addresses.
#[test]
fn executable_mapping() -> Result<(), String> {
    let mut capture = Capture::new();
    capture.elf.data = vec![0; 64];
    capture.elf.sections.push(section("", 0, 0, 0, 0, 0));
    capture.elf.sections.push(section(".text", 1, 0x1000_0000, 0, 64, 6));
    let segment = Segment {
        kind: 1,
        offset: 0,
        virtual_address: 0x1000_0000,
        physical: 0x1000_0000,
        file_size: 64,
        memory_size: 64,
        flags: 5,
        alignment: 4,
    };
    capture.elf.segments.push(segment);
    capture.add("dashboard_config", 0x1000_0004, 8, 8);
    capture.add("_RNvMsb_NtCsTest_4core3fmtNtB5_9Formatter3pad", 0x1000_0010, 8, 8);
    owner::text(&capture.scope()?, true)?;
    for offset in [
        0x1000_0002,
        0x1000_0004,
        0x1000_000A,
        0x1000_000E,
        0x1000_0010,
        0x1000_0016,
    ] {
        let mut bad = capture.clone();
        bad.add("overlap", offset, 4, 0);
        check!(owner::text(&bad.scope()?, true).is_err());
    }
    for changed in [
        Segment { flags: 4, ..segment },
        Segment {
            physical: 0x1000_0004,
            ..segment
        },
        Segment {
            file_size: 60,
            ..segment
        },
    ] {
        let mut bad = capture.clone();
        bad.elf.segments = vec![changed];
        check!(owner::text(&bad.scope()?, true).is_err());
    }
    capture.elf.segments.push(segment);
    check!(owner::text(&capture.scope()?, true).is_err());
    Ok(())
}

/// Require the exact 22-byte startup helper and both reviewed encodings of the red frame.
///
/// # Errors
/// Return lost symbol, instruction, frame or data checks.
#[test]
fn startup_header() -> Result<(), String> {
    let mut capture = Capture::new();
    let config = "CsConfig_16dashboard_config";
    let leaf = [
        0x45, 0xF6, 0x28, 0x61, 0xC1, 0xF2, 0x08, 0x01, 0x4F, 0xF4, 0x7D, 0x72, 0xC0, 0xE9, 0x00, 0x12, 0x00, 0x21,
        0x01, 0x72, 0x70, 0x47,
    ];
    capture.elf.data.extend_from_slice(&leaf);
    capture.elf.data.extend_from_slice(include_bytes!(
        "../../../../dashboard-config/tests/fixtures/red-landscape-v1.easa"
    ));
    capture.elf.data.push(0);
    capture.elf.sections = vec![
        section("", 0, 0, 0, 0, 0),
        section(".text", 1, 0x1000_0140, 0, 22, 6),
        section(".startup_asset", 2, 0x1008_5E28, 22, 1013, 0x0020_0002),
    ];
    capture.add(
        "_RNvMNtCsConfig_16dashboard_config13startup_assetNtB2_5Asset6header",
        0x1000_0140,
        22,
        0,
    );
    capture.report("DASHBOARD_STARTUP_ASSET", 0x1008_5E28, 1013);
    capture.elf.symbols.last_mut().checked()?.index = 2;
    check!(owner::custom(&capture.scope()?, config)?);
    // The Studio v2 export changed only the container version and global CRC.
    // Retain the v1 fixture unmodified. Verify the independently observed CRC with the decoder.
    let mut current = capture.clone();
    let container = current.elf.data.get_mut(leaf.len()..1034).checked()?;
    container
        .get_mut(8..10)
        .checked()?
        .copy_from_slice(&2_u16.to_le_bytes());
    container
        .get_mut(28..32)
        .checked()?
        .copy_from_slice(&0x2749_F102_u32.to_le_bytes());
    check_eq!(Asset::parse(container).checked()?.geometry(), Geometry::Landscape);
    check!(owner::custom(&current.scope()?, config)?);
    for reviewed in [&capture, &current] {
        for position in 0..reviewed.elf.data.len() {
            let mut bad = reviewed.clone();
            *bad.elf.data.get_mut(position).checked()? ^= 1;
            check!(
                owner::custom(&bad.scope()?, config).is_err(),
                "modified byte {position}"
            );
        }
    }
    check!(owner::custom(&capture.scope()?, "CsOther_16dashboard_config").is_err());
    capture.grow(&["6header"], 8)?;
    check!(owner::custom(&capture.scope()?, config).is_err());
    capture.sizes.clear();
    check!(owner::custom(&capture.scope()?, config).is_err());
    Ok(())
}

/// Replay matched core and firmware snapshot paths. Any single-byte change must fail.
/// Return a mismatch for changed dispatch acceptance.
///
/// # Errors
/// Report foreign emitter, tail target or changed state acceptance.
#[test]
fn snapshot_tail() -> Result<(), String> {
    for (module, suffix, destination, tail) in [
        ("11acquisition", "B7_", 0x1000_000C, [0x00, 0xF0, 0x01, 0xB8]),
        (
            "11acquisition",
            "CsExample_5pico2",
            0x1002_91A0,
            [0x29, 0xF0, 0xCB, 0xB8],
        ),
        (
            "12measurements",
            "CsExample_5pico2",
            0x1002_1910,
            [0x21, 0xF0, 0x83, 0xBC],
        ),
    ] {
        let mut capture = Capture::new();
        capture.elf.data = vec![0x43, 0xF6, 0x38, 0x72, 0x8A, 0x58];
        capture.elf.data.extend_from_slice(&tail);
        capture.elf.sections = vec![section("", 0, 0, 0, 0, 0), section(".text", 1, 0x1000_0000, 0, 10, 6)];
        let snapshot=format!("_RNvMs8_NtCsUnit_14dashboard_core{module}INtB5_16AcquisitionOwnerRNtNtCsConfig_16dashboard_config8validate15ValidatedConfigE8snapshot{suffix}");
        capture.add(&snapshot, 0x1000_0000, 10, 0);
        capture.add(
            &format!("_RNvMs4_NtCsUnit_14dashboard_core{module}NtB5_16AcquisitionState8snapshot"),
            destination,
            2174,
            4208,
        );
        capture.add(
            "_RNvNtNtCsExample_5pico25tasks11acquisition16publish_snapshot",
            0x1005_0000,
            130,
            4192,
        );
        check_eq!(owner::snapshot(&capture.scope()?)?.module, module);
        for position in 0..10_usize {
            let mut bad = capture.clone();
            *bad.elf.data.get_mut(position).checked()? ^= 1;
            check!(owner::snapshot(&bad.scope()?).is_err());
        }
        let mut other = capture.clone();
        let symbol = other.elf.symbols.first_mut().checked()?;
        symbol.name = symbol.name.replace("CsUnit_", "CsOther_");
        check!(owner::snapshot(&other.scope()?).is_err());
        let mut missing = capture.clone();
        missing.grow(&["AcquisitionState"], 1)?;
        check!(owner::snapshot(&missing.scope()?).is_err());
        capture.add(&format!("{snapshot}.1"), 0x1006_0000, 10, 0);
        check!(owner::snapshot(&capture.scope()?).is_err());
    }
    Ok(())
}

/// Verify task, draw, completion and both core 1 launch frames in the split demo.
///
/// # Errors
/// Return wrong path totals, issuer ambiguity or an accepted replacement.
#[test]
fn split_runtime() -> Result<(), String> {
    let mut capture = Capture::new();
    let runtime = "_RNCNvMs1_NtCsPanel_5pico27runtimeNtB7_7Runtime";
    let launch = "CsPanel_5pico27runtime18launch_acquisition0";
    let task = "CsPanel_5pico25owner21___dashboard_task_task36___dashboard_task_task_inner_function0";
    let poll = "_RNvMs1_NtCsExec_16embassy_executor3rawINtB5_11TaskStorageNCNvNvNt";
    let store = "_RINvMNtNtCsExec_16embassy_executor3raw4utilINtB3_10UninitCellNCNvNvNt";
    let start = "_RINvNvNtCsRp_10embassy_rp9multicore11spawn_core113core1_startupNCNvNt";
    for (address, (name, width, size)) in (0x1000_0000_u32..).step_by(0x0002_0000).zip([
        (format!("{runtime}8complete0B9_"), 2940, 656),
        (format!("{runtime}9draw_page0B9_"), 25_598, 2744),
        (format!("_RNCNvNt{launch}B5_"), 30, 24),
        (format!("{start}{launch}EB1e_"), 142, 40),
        (format!("_RNCNvNvNt{task}B7_"), 88_054, 7848),
        (format!("{poll}{task}E4pollB18_"), 34, 16),
        (
            format!("{store}{task}E14write_in_placeNCNvB1a_14dashboard_task0EB1c_"),
            38,
            0,
        ),
    ]) {
        capture.add(&name, address, width, size);
    }
    check_eq!(owner::extra(&capture.scope()?)?, (3400_u32, 64_u32));
    let mut staged = capture.clone();
    let callback = "_RINCNCNCNvMs1_NtCsPanel_5pico27runtimeNtBc_7Runtime14draw_dashboard000sEBe_";
    staged.add(callback, 0x1018_0000, 428, 48);
    check!(
        owner::extra(&staged.scope()?).is_err(),
        "new checkpoint with legacy draw"
    );
    let draw = capture
        .elf
        .functions()
        .find(|row| row.name.contains("9draw_page"))
        .checked()?;
    let address = draw.value & !1;
    staged.omit(draw);
    staged.add(&draw.name, address, 22_278, 2536);
    check_eq!(owner::extra(&staged.scope()?)?, (3240_u32, 64_u32));
    let mut ble = staged.clone();
    ble.add("CsPanel_5pico25tasks3ble5owner17___radio_task_task", 0x101A_0000, 4, 8);
    check!(
        owner::extra(&ble.scope()?).is_err(),
        "BLE rejects local draw and checkpoint"
    );
    for symbol in staged.elf.functions().filter(|row| row.name.contains("draw_")) {
        ble.omit(symbol);
        let size = if symbol.name == callback { 32 } else { 2536 };
        ble.add(
            &symbol.name,
            symbol.value & !1,
            symbol.size.checked_sub(20).checked()?,
            size,
        );
    }
    check_eq!(owner::extra(&ble.scope()?)?, (3224_u32, 64_u32));
    for symbol in staged.elf.functions().filter(|row| row.name.contains("draw_")) {
        let mut missing = staged.clone();
        missing.omit(symbol);
        check!(owner::extra(&missing.scope()?).is_err());
        let mut bad_frame = staged.clone();
        let _prior = bad_frame.sizes.insert(symbol.value & !1, 32);
        check!(owner::extra(&bad_frame.scope()?).is_err());
        let mut foreign = staged.clone();
        let entry = foreign
            .elf
            .symbols
            .iter_mut()
            .find(|row| row.name == symbol.name)
            .checked()?;
        entry.size = entry.size.checked_sub(20).checked()?;
        check!(
            owner::extra(&foreign.scope()?).is_err(),
            "reject BLE body on local target"
        );
    }
    for body in capture.elf.functions() {
        let mut missing = capture.clone();
        missing.omit(body);
        check!(owner::extra(&missing.scope()?).is_err());
        let mut unmeasured = capture.clone();
        unmeasured.unmeasure(body)?;
        check!(owner::extra(&unmeasured.scope()?).is_err());
        for mutation in 0..5_u8 {
            let mut bad = capture.clone();
            let entry = bad.elf.symbols.iter_mut().find(|row| row.name == body.name).checked()?;
            match mutation {
                0 => entry.name.push_str(".1"),
                1 => entry.value &= !1,
                2 => entry.size = 0,
                3 => entry.size = entry.size.checked_add(1).checked()?,
                _ => entry.name = entry.name.replace("CsPanel_", "CsOther_"),
            }
            check!(owner::extra(&bad.scope()?).is_err());
        }
    }
    capture.add("5pico25tasks3ble17___radio_task_task", 0x1010_0000, 4, 8);
    check!(owner::extra(&capture.scope()?).is_err());
    Ok(())
}

/// Exhaust the reviewed issuer alphabet and all transport, benchmark and tracing combinations.
///
/// # Errors
/// Return any newly unguarded placement or an incorrect requirement for extra fingerprints.
#[test]
fn fingerprint_recipes() -> Result<(), String> {
    let expected = [
        ("local", false, false, "dddc"),
        ("local", false, true, "dddc"),
        ("local", false, true, "pppc"),
        ("longan-rx12", false, true, "dddc"),
        ("ble-obd", false, true, "dddc"),
        ("ble-obd", true, true, "dddc"),
        ("ble-obd", false, true, "popp"),
        ("ble-obd", false, true, "pppc"),
        ("ble-obd", true, true, "dodd"),
    ];
    let mut names = vec![String::new()];
    for _ in 0_u8..4 {
        names = names
            .iter()
            .flat_map(|stem| "pcdor".chars().map(move |part| format!("{stem}{part}")))
            .collect();
    }
    check_eq!(names.len(), 625_usize);
    for backend in ["local", "longan-rx12", "ble-obd", "unknown"] {
        for (bench, trace) in [(true, true), (false, true), (true, false), (false, false)] {
            for name in &names {
                check_eq!(
                    formatters::required(backend, bench, trace, name),
                    expected.contains(&(backend, bench, trace, name.as_str()))
                );
            }
        }
    }
    Ok(())
}

/// Require complete executable and read-only backing and limit extra diagnostics to the public Linux workflow.
///
/// # Errors
/// Return a missing mapping rejection, child process failure or overly broad workflow classification.
#[test]
fn formatter_evidence_and_diagnostic_scope() -> Result<(), String> {
    use std::env;
    use std::process::Command;

    use dashboard_runner::{Options, run_stream};
    /// Expected public-workflow classification for a single supervised child process.
    const CHILD: &str = "DASHBOARD_FORMATTER_SCOPE_CHILD";
    if let Some(expected) = env::var_os(CHILD) {
        check_eq!(formatters::public_workflow(), expected == "public");
        return Ok(());
    }
    let fixture = Capture::new();
    check!(formatters::verify(&fixture.scope()?, &BTreeMap::new(), true).is_err());
    let owner = "jpiechowka/pico2-ea888.3-car-dashboard";
    for (repository, platform, scope) in [
        (owner, "Linux", "public"),
        ("fork/dashboard", "Linux", "private"),
        (owner, "Windows", "private"),
    ] {
        let mut cmd = Command::new(env::current_exe().checked()?);
        let child = cmd
            .args([
                "--exact",
                "dashboard_stack::tests::code::formatter_evidence_and_diagnostic_scope",
            ])
            .env(CHILD, scope)
            .env("GITHUB_ACTIONS", "true")
            .env("RUNNER_OS", platform)
            .env("GITHUB_REPOSITORY", repository)
            .env(
                "GITHUB_WORKFLOW_REF",
                format!("{owner}/.github/workflows/ci.yml@refs/heads/master"),
            );
        let output = run_stream(child, Options::default(), &mut |_, _| Ok(())).checked()?;
        check!(output.status.success());
        check!(str::from_utf8(&output.stdout).checked()?.contains("1 passed"));
    }
    Ok(())
}
