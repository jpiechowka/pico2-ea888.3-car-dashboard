//! Independent frozen slot, schema and serializer path regressions.
use super::Capture;
use crate::checks::{Checked as _, check, check_eq};
use crate::dashboard_stack::{current, legacy, names};

/// Construct the archived slot2 symbol and stack evidence.
///
/// # Errors
/// Return malformed fixture names, addresses or frame sizes.
fn slot() -> Result<Capture, String> {
    let mut capture = Capture::new();
    for row in include_str!("slot.txt").lines() {
        let mut fields = row.split_ascii_whitespace();
        let address = u32::from_str_radix(fields.next().checked()?, 16).checked()?;
        let size = fields.next().checked()?.parse().checked()?;
        capture.add(fields.next().checked()?, address, 4, size);
        check!(fields.next().is_none());
    }
    Ok(capture)
}

/// Return the earlier slot path in `capture` in bytes.
///
/// # Errors
/// Report unreviewed shapes and unmeasured paths.
fn charge(capture: &Capture) -> Result<u32, String> { legacy::configuration(&capture.scope()?) }

/// Every child in the original slot capture needs a name and a measured frame.
///
/// # Errors
/// Return changed totals or an unexpected admission.
#[test]
fn slot_boundaries() -> Result<(), String> {
    let original = slot()?;
    check_eq!(charge(&original)?, 1292_u32);
    for function in original.elf.functions() {
        let mut missing = original.clone();
        missing.unmeasure(function)?;
        check!(charge(&missing).is_err());
        let mut omitted = original.clone();
        omitted.omit(function);
        check!(charge(&omitted).is_err());
    }
    let mut source = original.clone();
    source.set(&["next_elementA"], 1000)?;
    check_eq!(charge(&source)?, 1856_u32);
    for (name, size, expected) in [
        ("dashboard_config_ConfigSeed_visit_seq", 64, 1356),
        ("dashboard_config_VecSeed_6Widget_visit_seq", 64, 1356),
        ("dashboard_config_19fill_default_config", 2000, 2824),
        ("dashboard_config_8controls17validate_controls", 9000, 9968),
        ("dashboard_config_8validate10text_valid", 9000, 9968),
    ] {
        let mut changed = original.clone();
        changed.add(name, 0x3000_0000, 4, size);
        check_eq!(charge(&changed)?, expected);
        let body = changed.elf.symbol(name)?.clone();
        changed.unmeasure(&body)?;
        check!(charge(&changed).is_err());
    }
    let mut outlined = original;
    outlined.add("dashboard_config_19decode_current_into", 0x3000_0000, 4, 64);
    outlined.set(&["12validate_ref"], 2000)?;
    check_eq!(charge(&outlined)?, 2964_u32);
    Ok(())
}

/// Preserve callback parents, optional terminal helpers and strict module coverage.
/// Return a failure if the startup budget shrinks incorrectly.
///
/// # Errors
/// Report lost frame charges, ambiguous helpers or accepted new outlines.
#[test]
fn startup_ceilings() -> Result<(), String> {
    let mut capture = slot()?;
    for (address, &(name, limit)) in (0x1100_0000_u32..).step_by(1024).zip(names::STARTUP) {
        capture.add(&name.replace("Cs_", "CsReviewed_"), address, 42, limit);
    }
    check_eq!(charge(&capture)?, 1452_u32);
    for body in capture.elf.functions().filter(|row| row.name.contains("CsReviewed_")) {
        let mut larger = capture.clone();
        larger.grow(&[&body.name], 1)?;
        check!(charge(&larger).is_err());
        let mut missing = capture.clone();
        missing.unmeasure(body)?;
        check!(charge(&missing).is_err());
        let mut ambiguous = capture.clone();
        ambiguous.add(&body.name.replace("CsReviewed_", "CsOther_"), 0x2100_0000, 42, 4);
        check!(charge(&ambiguous).is_err());
        let mut changed = capture.clone();
        changed.omit(body);
        changed.add(&format!("{}_extra", body.name), body.value & !1, 42, 4);
        check!(charge(&changed).is_err());
    }
    Ok(())
}

/// Advanced display, warning, LED and serializer outlines retain their parent costs.
///
/// # Errors
/// Return wrong path selection or loss of the advanced child.
#[test]
fn advanced_display_and_visitor_siblings() -> Result<(), String> {
    let mut fixture = slot()?;
    let array = fixture.body(&["12next_elementA"])?.clone();
    fixture.omit(&array);
    fixture.add(
        "dashboard_config_15decode_in_place4nextA_13ChannelSource",
        array.value & !1,
        4,
        760,
    );
    for (entry, (suffix, size)) in (0x3000_0000_u32..).step_by(4).zip([
        ("12next_element_15AdvancedDisplay", 384),
        ("12next_element_13PeakSelection", 16),
        ("12next_element_8Priority", 16),
        ("12next_elementb", 8),
        ("15decode_in_place4nextAtj8_", 56),
        ("15decode_in_place4nextb", 8),
        ("15decode_in_place4next_11LedSettings", 80),
        ("12next_element_10LedPattern", 32),
        ("15serialize_fieldAtj8_", 40),
        ("15serialize_field_11LedSettings", 16),
        ("15serialize_field_10LedPattern", 40),
        ("15serialize_fieldb", 8),
        ("15serialize_field_7Readout", 8),
        ("15serialize_field_9Secondary", 8),
        ("15serialize_field_13PeakSelection", 8),
    ]) {
        fixture.add(&format!("dashboard_config_{suffix}"), entry, 4, size);
    }
    check_eq!(charge(&fixture)?, 1616_u32);
    fixture.set(&["15AdvancedDisplay"], 2000)?;
    check_eq!(charge(&fixture)?, 3100_u32);
    let mut guarded = slot()?;
    for (prior, replacement, size) in [
        (
            "12WidgetColors12invalid_role",
            "dashboard_config12WidgetColors19visit_invalid_roles_12validate_ref",
            2000,
        ),
        (
            "4fuel13stoichiometry",
            "dashboard_config4fuel19visit_stoichiometry_12validate_ref",
            2400,
        ),
    ] {
        let original = guarded.body(&[prior])?.clone();
        guarded.omit(&original);
        guarded.add(replacement, original.value & !1, 4, size);
    }
    guarded.set(&["8validate12validate_ref"], 288)?;
    check_eq!(charge(&guarded)?, 3456_u32);
    guarded.add("dashboard_config8validate16visit_validation", 0x3100_0000, 4, 2000);
    check!(charge(&guarded).is_err());
    Ok(())
}

/// Exercise actual orientation and ignition builds with re-outlining, wrong children,
/// metadata loss and parent-frame growth.
///
/// # Errors
/// Return an unexpected computation or failed negative control.
#[test]
fn frozen_field_shapes() -> Result<(), String> {
    let orientation = Capture::file("orientation-stack-demo280.json")?;
    check_eq!(charge(&orientation)?, 2288_u32);
    let mut enlarged = orientation.clone();
    enlarged.grow(&["12load_at_boot"], 4096)?;
    check_eq!(charge(&enlarged)?, 6384_u32);
    for token in ["12next_element_6WidgetE", "15serialize_field_9Secondary"] {
        let mut changed = orientation.clone();
        changed.add(&format!("dashboard_config_{token}"), 0x3000_0000, 4, 4096);
        check!(charge(&changed)? > 4096);
        changed.add(&format!("dashboard_config_{token}_other"), 0x3000_0004, 4, 8);
        check!(charge(&changed).is_err());
    }
    let ignition = Capture::file("config-stack-schema7.json")?;
    check_eq!(charge(&ignition)?, 2296_u32);
    for (child, parent) in [
        (
            ["12next_element", "27IgnitionWarningPresentation"],
            ["12next_element", "15AdvancedDisplay"],
        ),
        (
            ["15serialize_field", "27IgnitionWarningPresentation"],
            ["15serialize_field", "6Widget"],
        ),
        (["7Readout", "17compatible_widget"], ["8validate", "12validate_ref"]),
    ] {
        let mut larger = ignition.clone();
        larger.set(&child, 10_000)?;
        let total = charge(&larger)?;
        check!(total > 9296);
        larger.grow(&parent, 1000)?;
        check_eq!(charge(&larger)?, total.checked_add(1000).checked()?);
        let body = ignition.body(&child)?;
        larger.unmeasure(body)?;
        check!(charge(&larger).is_err());
        let mut removed = ignition.clone();
        removed.omit(body);
        check!(charge(&removed).is_err());
        let mut duplicated = ignition.clone();
        duplicated.add(&format!("{}_other", body.name), 0x3100_0000, 4, 32);
        check!(charge(&duplicated).is_err());
    }
    let mut gauge = ignition;
    gauge.add(
        "_RNvMs0_NtCsFoo_16dashboard_config10appearanceNtB5_5Gauge12valid_domain",
        0x3000_0000,
        4,
        10_000,
    );
    let baseline = charge(&gauge)?;
    check!(baseline > 10_000);
    gauge.grow(&["8validate12validate_ref"], 1000)?;
    check_eq!(charge(&gauge)?, baseline.checked_add(1000).checked()?);
    gauge.add("dashboard_config_new_validation_child", 0x3100_0000, 4, 8);
    check!(charge(&gauge).is_err());
    Ok(())
}

/// Rebuild the recorded December BLE table and the independently observed vtable targets.
/// Return the reconstructed test capture.
///
/// # Errors
/// Report any missing or invalid frozen source file.
fn december() -> Result<Capture, String> {
    let mut capture = Capture::file("config-stack-december.json")?;
    for (address, (name, width, size)) in (0x2000_0000_u32..).step_by(512).zip([
        ("_RNvXs1g_NtCs_4core3fmtRjNtB6_5Debug3fmtCs_5pico2", 332, 40),
        ("_RNvXsZ_NtNtCs_4core3fmt3numjNtB7_5Debug3fmt", 328, 40),
        (
            "_RNvXsR_NtCs_4core6optionINtB5_6OptionhENtNtB7_3fmt5Debug3fmtCs_5pico2",
            82,
            24,
        ),
        (
            "_RNvXsR_NtCs_4core6optionINtB5_6OptiontENtNtB7_3fmt5Debug3fmtCs_5pico2",
            82,
            24,
        ),
    ]) {
        capture.add(name, address, width, size);
    }
    for (address, (tag, issuer, width, size)) in (0x3000_0000_u32..).step_by(512).zip([
        ('b', "5pico2", 38, 0),
        ('h', "14dashboard_core", 288, 32),
        ('t', "5pico2", 272, 32),
        ('u', "5pico2", 16, 0),
    ]) {
        capture.add(
            &format!("_RNvXs1g_NtCsLocal_4core3fmtR{tag}NtB6_5Debug3fmtCsTarget_{issuer}"),
            address,
            width,
            size,
        );
    }
    Ok(capture)
}

/// Return cumulative current inventory bytes for the isolated `fixture`.
///
/// # Errors
/// Reject unknown compiler boundaries or missing measurements.
fn cumulative(fixture: &Capture) -> Result<u32, String> { Ok(current::checked_frames(&fixture.scope()?, false)?.1) }

/// All reviewed current frames are additive. No missing or extra boundary gets lost.
/// Return any omitted charge or unexpected admission.
///
/// # Errors
/// Report incorrect totals and any accepted row omission, alias, growth or duplicate.
#[test]
fn current_inventory() -> Result<(), String> {
    let fixture = december()?;
    check_eq!(fixture.elf.symbols.len(), 86_usize);
    check_eq!(cumulative(&fixture)?, 5048_u32);
    for body in fixture.elf.functions() {
        let mut missing = fixture.clone();
        missing.unmeasure(body)?;
        check!(cumulative(&missing).is_err());
        let mut omitted = fixture.clone();
        omitted.omit(body);
        check!(cumulative(&omitted).is_err());
        let mut duplicate = fixture.clone();
        duplicate.add(&format!("{}.42", body.name), 0x3100_0000, body.size, 0);
        check!(cumulative(&duplicate).is_err());
        let mut growth = fixture.clone();
        let address = body.value & !1;
        let size = growth.sizes.get_mut(&address).checked()?;
        if address >= 0x2000_0000 {
            *size = size.checked_add(1).checked()?;
            check!(cumulative(&growth).is_err());
        } else {
            let ceiling = if body.name.contains("5Debug3fmt") {
                Some(112_u32)
            } else if body.name.contains("6u16_at") {
                Some(8)
            } else if body.name.contains("13assert_failed") || body.name.contains("13startup_asset") {
                Some(32)
            } else {
                None
            };
            if let Some(maximum) = ceiling {
                let remaining = maximum.checked_sub(*size).checked()?;
                *size = maximum;
                check_eq!(cumulative(&growth)?, 5048_u32.checked_add(remaining).checked()?);
                *growth.sizes.get_mut(&address).checked()? = maximum.checked_add(1).checked()?;
                check!(cumulative(&growth).is_err());
            } else {
                *size = size.checked_add(8).checked()?;
                check_eq!(cumulative(&growth)?, 5056_u32);
            }
        }
    }
    Ok(())
}

/// Couple the frozen inventory to actual dashboard sources and reject an ELF, workload or backend mismatch.
///
/// # Errors
/// Return source read, recipe or unexpected admission errors.
#[test]
fn captured_recipe_matches_owners() -> Result<(), String> {
    use alloc::collections::BTreeMap;
    use std::fs;
    use std::path::Path;

    use crate::dashboard_stack::{check, owner};
    use crate::source_context::{PATHS, SourceContext};

    let mut fixture = december()?;
    fixture.elf.data = vec![42];
    for body in &mut fixture.elf.symbols {
        if body.name.contains("3fmtRhNtB6_5Debug3fmtCsTarget_") {
            body.name = body.name.replace("14dashboard_core", "5pico2");
        }
        if body.name.contains("3fmtRuNtB6_5Debug3fmtCsTarget_") {
            body.name = body.name.replace("5pico2", "16dashboard_config");
        }
    }
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut sources = BTreeMap::new();
    for path in PATHS {
        sources.extend([(path.to_owned(), fs::read(repo.join(path)).checked()?)]);
    }
    let local = SourceContext::capture(&fixture.elf, "local", br#"{"features":[],"benchmark":false}"#, &sources)?;
    let wireless = SourceContext::capture(
        &fixture.elf,
        "wireless",
        br#"{"features":["ble-obd"],"benchmark":false}"#,
        &sources,
    )?;
    let snapshot = owner::Snapshot {
        module: "11acquisition",
        pico: None,
        dashboard: "CsLocal_14dashboard_core",
        config: "CsLocal_16dashboard_config",
    };
    check_eq!(current::configuration(&fixture.scope()?, &local, &snapshot)?, 5048_u32);
    check!(
        current::configuration(&fixture.scope()?, &wireless, &snapshot)
            .is_err_and(|error| error.contains("backend or benchmark"))
    );
    let mut extra = fixture.clone();
    extra.add("10microbench8workload", 0x3001_0000, 4, 0);
    check!(
        current::configuration(&extra.scope()?, &local, &snapshot)
            .is_err_and(|error| error.contains("benchmark workload"))
    );
    fixture.elf.data.push(0);
    check!(check(&fixture.elf, 0x0001_0000, &local).is_err_and(|error| error.contains("ELF identity mismatch")));
    Ok(())
}
