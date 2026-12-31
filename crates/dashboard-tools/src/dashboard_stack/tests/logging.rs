//! Captured defmt identities, strict telemetry pairs and section ownership.
use alloc::collections::BTreeMap;

use super::{Capture, read, section};
use crate::checks::{Checked as _, check, check_eq};
use crate::dashboard_stack::reports::{self, Radio};
use crate::image::elf::Segment;

/// Construct a nonloaded report section of `length` bytes.
///
/// # Errors
/// Return a fixture size conversion error.
fn logs(length: u32) -> Result<Capture, String> {
    let mut capture = Capture::new();
    capture.elf.data.resize(usize::try_from(length).checked()?, 0);
    capture
        .elf
        .sections
        .push(section(".defmt", 1, 0, 0, length, 0x0020_0000));
    Ok(capture)
}

/// Add exact frame telemetry `ids` at `positions` in the detached `capture`.
fn trace(
    capture: &mut Capture,
    positions: [u32; 2],
    ids: [&str; 2],
) {
    let [info, error] = positions;
    let [first, last] = ids;
    capture.report(&format!(r#"{{"package":"dashboard-pico2","tag":"defmt_info","data":"{{}}","disambiguator":"{first}","crate_name":"pico2"}}"#),info,1);
    capture.report(&format!(r#"{{"package":"dashboard-pico2","tag":"defmt_error","data":"Frame telemetry encoding failed","disambiguator":"{last}","crate_name":"pico2"}}"#),error,1);
}

/// Exercise ordinary and wired report separation, relocation and alias rejection.
///
/// # Errors
/// Return missed log substitution, incomplete reporting or a bad positive fixture.
#[test]
fn split_local() -> Result<(), String> {
    let mut fixture = logs(20)?;
    trace(&mut fixture, [4, 5], ["11862103497780467113", "1760726815946113460"]);
    reports::local(&fixture.scope()?, "local", true)?;
    check!(reports::local(&fixture.scope()?, "local", false).is_err());
    check!(reports::local(&fixture.scope()?, "longan-rx12", true).is_err());
    for (name, slot, size) in [("alias", 3, 2), ("telemetry encoding failed", 19, 1)] {
        let mut bad = fixture.clone();
        bad.report(name, slot, size);
        check!(reports::local(&bad.scope()?, "local", true).is_err());
    }
    let mut bad = fixture.clone();
    bad.elf.symbols.first_mut().checked()?.name.push('x');
    check!(reports::local(&bad.scope()?, "local", true).is_err());
    let mut missing = fixture.clone();
    let _absent = missing.elf.symbols.pop().checked()?;
    check!(reports::local(&missing.scope()?, "local", true).is_err());
    fixture.elf.segments.push(Segment {
        kind: 1,
        offset: 2,
        virtual_address: 0,
        physical: 0,
        file_size: 1,
        memory_size: 1,
        flags: 4,
        alignment: 1,
    });
    check!(reports::local(&fixture.scope()?, "local", true).is_err());
    Ok(())
}

/// Verify batch and reports are inseparable and report arity and slot ownership are checked.
/// Return an error if tampered records pass.
///
/// # Errors
/// Report unexpected acceptance of altered benchmark records or a failed fixture.
#[test]
fn benchmark_reports() -> Result<(), String> {
    let mut fixture = logs(20)?;
    reports::benchmark(&fixture.scope()?)?;
    fixture.add("_RNvNtNtCsTest_5pico29profiling12target_bench5batch", 256, 220, 48);
    check!(reports::benchmark(&fixture.scope()?).is_err());
    for (slot, (tag, count)) in (4_u32..).zip([
        ("BENCH1", 7),
        ("BENCHBUILD1", 6),
        ("BENCHCLOCK1", 6),
        ("BENCHENV1", 8),
        ("BENCHXIP1", 4),
        ("BENCHEND1", 2),
    ]) {
        let fields = ",{}".repeat(count);
        fixture.report(&format!(r#"{{"package":"dashboard-pico2","tag":"defmt_info","data":"{tag}{fields}","disambiguator":"{slot}","crate_name":"pico2"}}"#),slot,1);
    }
    reports::benchmark(&fixture.scope()?)?;
    for entry in &fixture.elf.symbols {
        let mut missing = fixture.clone();
        missing.omit(entry);
        check!(reports::benchmark(&missing.scope()?).is_err());
        let mut duplicate = fixture.clone();
        duplicate.elf.symbols.push(entry.clone());
        check!(reports::benchmark(&duplicate.scope()?).is_err());
        let mut changed = fixture.clone();
        let symbol = changed
            .elf
            .symbols
            .iter_mut()
            .find(|row| row.name == entry.name)
            .checked()?;
        symbol.name.push('x');
        check!(reports::benchmark(&changed.scope()?).is_err());
    }
    fixture.report("alias", 3, 2);
    check!(reports::benchmark(&fixture.scope()?).is_err());
    Ok(())
}

/// Replay `current` symbols in the `prior` slot order. Bind a new entire table to
/// the split owner and its exact `positions` and telemetry `ids` if `traced`.
///
/// `legacy_ids` isolates the owner check with valid prior telemetry. Only
/// `debug` permits a split build without tracing. Return success for
/// matched layouts and rejection of substituted single-record identifiers.
///
/// # Errors
/// Return a fixture mismatch, invalid symbol or unexpected gate decision.
fn current_radio_layout(
    prior: &Capture,
    current: &[String],
    debug: bool,
    traced: bool,
    positions: [u32; 2],
    ids: [&str; 2],
    legacy_ids: [&str; 2],
) -> Result<(), String> {
    let mut image = prior.clone();
    let mut moved = Vec::new();
    let slots = image.elf.symbols.get_mut(..current.len()).checked()?;
    for (index, (symbol, name)) in slots.iter_mut().zip(current).enumerate() {
        if symbol.name != *name {
            // Call-site hashes may move. No package, severity, template or crate change.
            let mut original: serde_json::Value = serde_json::from_str(&symbol.name).checked()?;
            let next: serde_json::Value = serde_json::from_str(name).checked()?;
            check_eq!(next.get("package").checked()?, "trouble-host");
            *original.get_mut("disambiguator").checked()? = next.get("disambiguator").checked()?.clone();
            check_eq!(original, next);
            moved.push(index);
            symbol.name.clone_from(name);
        }
    }
    check_eq!(moved.len(), if debug { 79 } else { 45 });
    // A legacy task with its own correct telemetry must fail on the table
    // itself. Using split IDs alone would also fail the independent pair gate.
    let mut legacy = image.clone();
    legacy.add("5pico25tasks3ble17___radio_task_task", 512, 2, 8);
    if traced {
        trace(&mut legacy, positions, legacy_ids);
        trace(&mut image, positions, ids);
    }
    for rejected in [&legacy, &image] {
        check!(
            reports::radio(&rejected.scope()?, traced)
                .is_err_and(|reason| reason == "unreviewed radio logging identity")
        );
    }
    image.add("5pico25tasks3ble5owner17___radio_task_task", 512, 2, 8);
    if !debug && !traced {
        check!(reports::radio(&image.scope()?, false).is_err());
        return Ok(());
    }
    check_eq!(
        reports::radio(&image.scope()?, traced)?,
        if debug {
            Radio::CreditDebug
        } else {
            Radio::CreditFiltered
        }
    );
    check!(reports::radio(&image.scope()?, !traced).is_err());
    for index in moved {
        let mut mixed = image.clone();
        let historical = &prior.elf.symbols.get(index).checked()?.name;
        mixed.elf.symbols.get_mut(index).checked()?.name.clone_from(historical);
        check!(reports::radio(&mixed.scope()?, traced).is_err());
    }
    Ok(())
}

/// Replay all eight captured `debug` and filtered radio sets, with and without
/// benchmark and frame telemetry. Check the precise slot IDs for both module families.
///
/// Return a mismatch for an unexpected layout decision.
///
/// # Errors
/// Reject bad fixtures, mixed trace pairs or acceptance of any altered record.
#[test]
fn radio_layouts() -> Result<(), String> {
    let records: BTreeMap<String, Vec<String>> = read("dashboard-radio-december.json")?;
    let patched: BTreeMap<String, Vec<String>> = read("dashboard-radio-ngm.json")?;
    for (debug, bench, traced, length, info, error) in [
        (true, false, false, 347, 72_u32, 156),
        (true, false, true, 349, 72, 156),
        (true, true, false, 353, 78, 162),
        (true, true, true, 355, 78, 162),
        (false, false, false, 260, 14, 85),
        (false, false, true, 262, 14, 85),
        (false, true, false, 267, 21, 92),
        (false, true, true, 269, 21, 92),
    ] {
        let mut original = logs(length)?;
        let names = records.get(if debug { "debug" } else { "filtered" }).checked()?;
        check_eq!(names.len(), if debug { 140_usize } else { 70_usize });
        for (index, name) in (0_u32..).zip(names) {
            let slot = if debug && index < 57 {
                15_u32.checked_add(index).checked()?
            } else {
                info.checked_add(u32::from(traced))
                    .and_then(|base| base.checked_add(index))
                    .and_then(|position| position.checked_sub(if debug { 57 } else { 0 }))
                    .checked()?
            };
            original.report(name, slot, 1);
        }
        if bench {
            original.add("_RNvNtNtCsTest_5pico29profiling12target_bench5batch", 256, 220, 48);
        }
        let mut fixture = original.clone();
        let ids = if bench {
            ["4168968253876649377", "4102104342082204075"]
        } else {
            ["10217406919184954215", "17500172050105733982"]
        };
        let split = if bench {
            ["18250425644482095743", "16890353987558132625"]
        } else {
            ["10386803724127510863", "10012134528989247119"]
        };
        let current = patched.get(if debug { "debug" } else { "filtered" }).checked()?;
        check_eq!(current.len(), names.len());
        current_radio_layout(&original, current, debug, traced, [info, error], split, ids)?;
        if traced {
            trace(&mut fixture, [info, error], ids);
        }
        let result = reports::radio(&fixture.scope()?, traced)?;
        check_eq!(result, if debug { Radio::Debug } else { Radio::Filtered });
        check!(reports::radio(&fixture.scope()?, !traced).is_err());
        let mut duplicate = fixture.clone();
        duplicate
            .elf
            .symbols
            .push(fixture.elf.symbols.first().checked()?.clone());
        check!(reports::radio(&duplicate.scope()?, traced).is_err());
        let mut changed = fixture.clone();
        changed.elf.symbols.first_mut().checked()?.name.push('x');
        check!(reports::radio(&changed.scope()?, traced).is_err());
        let mut alias = fixture.clone();
        alias.report("alias", fixture.elf.symbols.first().checked()?.value, 1);
        check!(reports::radio(&alias.scope()?, traced).is_err());
        if traced {
            let positions = [info, error];
            let mut lost = fixture.clone();
            let _missing = lost.elf.symbols.pop().checked()?;
            check!(reports::radio(&lost.scope()?, true).is_err());
            let mut mixed = original.clone();
            trace(&mut mixed, positions, [ids[0], split[1]]);
            check!(reports::radio(&mixed.scope()?, true).is_err());
            let mut owner = original;
            trace(&mut owner, positions, split);
            check!(reports::radio(&owner.scope()?, true).is_err());
            owner.add("5pico25tasks3ble5owner17___radio_task_task", 512, 2, 8);
            check_eq!(
                reports::radio(&owner.scope()?, true)?,
                if debug { Radio::OwnerDebug } else { Radio::OwnerFiltered }
            );
            owner.report("slot", info, 1);
            check!(reports::radio(&owner.scope()?, true).is_err());
        }
    }
    Ok(())
}
