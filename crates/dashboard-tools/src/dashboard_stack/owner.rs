//! Dashboard source ownership, executable LOADs and reviewed Thumb boundaries.
use alloc::collections::{BTreeMap, BTreeSet};

use super::{Scope, any, contains, formatters, names, only, pattern};
use crate::image::elf::{Section, Symbol};
use crate::image::{FLASH_START, SETTINGS_START};
use crate::sha;

/// Snapshot publication path inside the linked firmware crate.
pub(super) const PUBLISH: &str = "5tasks11acquisition16publish_snapshot";
/// Legacy BLE task marker.
pub(super) const BLE: &str = "5pico25tasks3ble17___radio_task_task";
/// Owner-module BLE task marker.
pub(super) const BLE_OWNER: &str = "5pico25tasks3ble5owner17___radio_task_task";
/// Longan hardware implementation marker.
pub(super) const LONGAN: &str = "5pico27drivers6longan12HardwarePort";
/// Target benchmark batch marker.
pub(super) const BATCH: &str = "12target_bench5batch";
/// Split dashboard poll body identifier.
const TASK: &str = "5pico25owner21___dashboard_task_task36___dashboard_task_task_inner_function0";
/// Normalized Thumb owner of the retained renderer's between-cell checkpoint.
const CHECKPOINT: &str = "_RINCNCNCNvMs1_NtCs_5pico27runtimeNtBc_7Runtime14draw_dashboard000sEBe_";

/// Return whether `scope` contains the staged renderer. This selects a complete
/// family, never an exemption from [`extra`]'s exact ownership checks.
pub(super) fn staged(scope: &Scope<'_>) -> bool { scope.has(&["5pico27runtime", "14draw_dashboard"]) }
/// Exact task storage constructor prefix.
pub(super) const STORE: &str = "_RINvMNtNtCs_16embassy_executor3raw4utilINtB3_10UninitCellNCNvNvNt";
/// Exact executor task poll prefix.
pub(super) const POLL: &str = "_RNvMs1_NtCs_16embassy_executor3rawINtB5_11TaskStorageNCNvNvNt";
/// Compiler-emitted markers independently identifying split dashboard ownership.
const SPLIT: &[&str] = &[
    "5pico25owner",
    "5pico24boot21_____embassy_main_task",
    "5pico25tasks11acquisition5owner",
    "5pico27runtime",
    BLE_OWNER,
];

/// Return whether `scope` contains any marker for the split dashboard.
///
/// A measured local inventory must agree with the captured transport and benchmark selection. See
/// [`captured_recipe_matches_owners`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/config.rs).
pub(super) fn split(scope: &Scope<'_>) -> bool { scope.elf.functions().any(|body| any(&body.name, SPLIT)) }

/// Return the linked BLE marker in `scope`, or no marker for non-radio images.
///
/// A missing radio task owner or ambiguous crate identity must not authorize BLE accounting. See
/// [`emitter_and_transport_ownership`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/transport.rs).
///
/// # Errors
/// Reject a mixture of split and legacy task ownership.
pub(super) fn ble(scope: &Scope<'_>) -> Result<Option<&'static str>, String> {
    match (scope.has(&[BLE]), scope.has(&[BLE_OWNER])) {
        (true, true) => Err("mixed BLE task ownership".into()),
        (true, false) => Ok(Some(BLE)),
        (false, true) => Ok(Some(BLE_OWNER)),
        (false, false) => Ok(None),
    }
}

/// Identify the linked backend in `scope` independently of the captured recipe.
/// Return the canonical backend label.
///
/// A measured local inventory must agree with the captured transport and benchmark selection. See
/// [`captured_recipe_matches_owners`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/config.rs).
///
/// # Errors
/// Reject mixed BLE and wired implementation markers.
pub(super) fn backend(scope: &Scope<'_>) -> Result<&'static str, String> {
    match (ble(scope)?.is_some(), scope.has(&[LONGAN])) {
        (true, true) => Err("mixed dashboard transport markers".into()),
        (true, false) => Ok("ble-obd"),
        (false, true) => Ok("longan-rx12"),
        (false, false) => Ok("local"),
    }
}

/// Require a unique Thumb benchmark batch in `scope` when the marker exists.
/// Return its symbol or None without a marker.
///
/// A measured local inventory must agree with the captured transport and benchmark selection. See
/// [`captured_recipe_matches_owners`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/config.rs).
///
/// # Errors
/// Reject malformed, duplicated or aliased markers.
pub(super) fn batch<'image>(scope: &Scope<'image>) -> Result<Option<&'image Symbol>, String> {
    let mut matched = scope.elf.functions().filter(|body| body.name.contains(BATCH));
    let Some(body) = matched.next() else {
        return Ok(None);
    };
    if matched.next().is_some()
        || !pattern("^_RNvNtNtCs[A-Za-z0-9]+_5pico29profiling12target_bench5batch$")?.is_match(&body.name)
        || body.value <= 1
        || body.value & 1 == 0
        || scope
            .elf
            .functions()
            .any(|other| other.name != body.name && other.value & !1 == body.value & !1)
    {
        return Err("invalid or ambiguous dashboard benchmark marker".into());
    }
    Ok(Some(body))
}

/// Find one concrete Rust v0 crate disambiguator for `token` across `scope`.
/// Return the borrowed disambiguator.
///
/// A missing radio task owner or ambiguous crate identity must not authorize BLE accounting. See
/// [`emitter_and_transport_ownership`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/transport.rs).
///
/// # Errors
/// Reject a missing or ambiguous identity or a malformed internal expression.
pub(super) fn issuer<'image>(
    scope: &Scope<'image>,
    token: &str,
) -> Result<&'image str, String> {
    let matcher = pattern(&format!("Cs[A-Za-z0-9]+_{token}"))?;
    let ids: BTreeSet<_> = scope
        .elf
        .functions()
        .flat_map(|body| matcher.find_iter(&body.name).map(|item| item.as_str()))
        .collect();
    only(ids.into_iter()).ok_or_else(|| format!("ambiguous or missing crate {token}"))
}

/// Resolve the only function in `scope` containing every literal `token`.
/// Return its borrowed ELF symbol.
///
/// A one-byte change in the snapshot tail must not redirect a reviewed publication path. See
/// [`snapshot_tail`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/code.rs).
///
/// # Errors
/// Reject missing or duplicated entries, even if they have the same address.
pub(super) fn body<'image>(
    scope: &Scope<'image>,
    token: &[&str],
) -> Result<&'image Symbol, String> {
    only(scope.elf.functions().filter(|function| contains(&function.name, token)))
        .ok_or_else(|| format!("missing or ambiguous function {}", token.join(" + ")))
}

/// Return the reviewed `name` section with `flags` in a unique executable or
/// read-only `mode` segment of `scope`. Addresses are physical flash bytes.
///
/// A conflicting mapping or overlapping symbol invalidates executable ownership. See
/// [`executable_mapping`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/code.rs).
///
/// # Errors
/// Reject overlapping, relocated, truncated or non-flash sections and segments.
pub(super) fn mapped<'image>(
    scope: &Scope<'image>,
    name: &str,
    flags: u32,
    mode: u32,
) -> Result<&'image Section, String> {
    let elf = scope.elf;
    let section = elf.section(name)?;
    let start = section.address;
    let end = start.checked_add(section.size).ok_or("flash section overflow")?;
    if section.kind != 1 || section.flags != flags || start < FLASH_START || start >= end || end > SETTINGS_START {
        return Err(format!("invalid {name} flash section"));
    }
    let segment = only(elf.segments.iter().filter(|load| {
        load.kind == 1
            && load.virtual_address < end
            && load
                .virtual_address
                .checked_add(load.memory_size)
                .is_none_or(|limit| start < limit)
    }))
    .ok_or_else(|| format!("ambiguous {name} mapping"))?;
    if segment.flags != mode
        || segment.physical != segment.virtual_address
        || elf.physical(section, section.size)? != start
    {
        return Err(format!("{name} must map to flash with reviewed permissions"));
    }
    Ok(section)
}

/// Return whether `name` is one of the four primitive debug formatter families.
///
/// Each primitive formatter must have its own measured address and recognized issuer. See
/// [`current_inventory`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/config.rs).
pub(super) fn primitive(name: &str) -> bool {
    any(
        name,
        &[
            "4core3fmtRbNtB6_5Debug3fmt",
            "4core3fmtRhNtB6_5Debug3fmt",
            "4core3fmtRtNtB6_5Debug3fmt",
            "4core3fmtRuNtB6_5Debug3fmt",
        ],
    )
}

/// Select reviewed text by raw `name` and normalized `identity` for `separate` owner
/// builds and optional formatter `targets`.
/// Return true for an included function.
///
/// A conflicting mapping or overlapping symbol invalidates executable ownership. See
/// [`executable_mapping`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/code.rs).
fn selected(
    name: &str,
    identity: &str,
    separate: bool,
    targets: bool,
) -> bool {
    let shared = identity.split('.').next().unwrap_or_default();
    any(
        name,
        &[
            BATCH,
            "10microbench8workload",
            BLE,
            BLE_OWNER,
            "12HardwarePort",
            LONGAN,
            "16AcquisitionState8snapshot",
            "5pico25tasks11acquisition16publish_snapshot",
            "dashboard_config",
            "9from_utf8",
        ],
    ) || any(name, SPLIT)
        || (separate && name.contains("12embassy_sync"))
        || contains(name, &["8RxRunner", "9run_inner"])
        || primitive(name)
        || (targets && (formatters::target(identity) || name.contains("9const_oid4arcs")))
        || names::SHARED.iter().any(|entry| entry.0 == shared)
}

/// Sweep all function extents in `scope`, optionally checking formatter `targets`.
/// Return success after validating all applicable bodies.
///
/// A conflicting mapping or overlapping symbol invalidates executable ownership. See
/// [`executable_mapping`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/code.rs).
///
/// # Errors
/// Reject aliases or partial overlaps involving any selected Thumb body, missing
/// section membership or an invalid executable mapping.
pub(super) fn text(
    scope: &Scope<'_>,
    targets: bool,
) -> Result<(), String> {
    let section = mapped(scope, ".text", 6, 5)?;
    let limit = section
        .address
        .checked_add(section.size)
        .ok_or("text extent overflow")?;
    let separate = split(scope);
    let mut functions: Vec<_> = scope.elf.functions().collect();
    functions.sort_by_key(|function| function.value);
    let mut selected_end = 0;
    let mut high = 0;
    for function in functions {
        let start = function.value & !1;
        if start < selected_end {
            return Err("overlapping configuration body".into());
        }
        let end = start.checked_add(function.size).ok_or("function extent overflow")?;
        if selected(&function.name, &scope.normal(&function.name), separate, targets) {
            if function.index == 0
                || function.index != section.index
                || function.value & 1 == 0
                || start < high
                || start < section.address
                || end > limit
            {
                return Err(format!("invalid mapped configuration body at {start:#x}"));
            }
            selected_end = end;
        }
        high = high.max(end);
    }
    Ok(())
}

/// Concrete Rust v0 origins resolved from a verified snapshot instruction path.
pub(super) struct Snapshot<'image> {
    /// Dashboard core crate identifier including disambiguator.
    pub dashboard: &'image str,
    /// Configuration crate identifier including disambiguator.
    pub config: &'image str,
    /// Firmware emitter, absent only on archived core-owned snapshots.
    pub pico: Option<&'image str>,
    /// Source module, either acquisition or measurements.
    pub module: &'image str,
}

/// Encode a reviewed Thumb branch from `source` to `destination`, with byte
/// `offset` in the source and second-halfword `opcode`. Thumb bits must agree.
/// Return both little-endian halfwords.
///
/// A one-byte change in the snapshot tail must not redirect a reviewed publication path. See
/// [`snapshot_tail`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/code.rs).
///
/// # Errors
/// Reject odd or out-of-window displacements. The 2 MiB program bound fixes both J bits.
pub(super) fn branch(
    source: u32,
    destination: u32,
    offset: u32,
    opcode: u16,
) -> Result<[u8; 4], String> {
    let delta = i64::from(destination)
        .checked_sub(i64::from(source))
        .and_then(|value| value.checked_sub(i64::from(offset)))
        .and_then(|value| value.checked_sub(4))
        .ok_or("branch displacement overflow")?;
    if !(-0x0020_0000..0x0020_0000).contains(&delta) || delta & 1 != 0 {
        return Err("branch leaves flash window".into());
    }
    let high = 0xF000_u16 | u16::try_from((delta >> 12_u32) & 0x7FF).map_err(|error| error.to_string())?;
    let low = opcode | u16::try_from((delta >> 1_u32) & 0x7FF).map_err(|error| error.to_string())?;
    let [first, second] = high.to_le_bytes();
    let [third, fourth] = low.to_le_bytes();
    Ok([first, second, third, fourth])
}

/// Match the snapshot emitter, state body and exact load plus tail branch in `scope`.
/// Return the verified snapshot identity.
///
/// A one-byte change in the snapshot tail must not redirect a reviewed publication path. See
/// [`snapshot_tail`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/code.rs).
///
/// # Errors
/// Reject unknown compiler ownership, ambiguous bodies or changed metadata and instructions.
pub(super) fn snapshot<'image>(scope: &Scope<'image>) -> Result<Snapshot<'image>, String> {
    let source = body(scope, &["AcquisitionOwner", "8snapshot"])?;
    let matcher = pattern(concat!(
        "^_RNvMs8_Nt(Cs[A-Za-z0-9]+_14dashboard_core)",
        "(11acquisition|12measurements)INtB5_16AcquisitionOwner",
        "RNtNt(Cs[A-Za-z0-9]+_16dashboard_config)8validate15ValidatedConfigE8snapshot",
        "(?:B7_|(Cs[A-Za-z0-9]+_5pico2))$"
    ))?;
    let parts = matcher.captures(&source.name).ok_or("unreviewed snapshot owner")?;
    let field = |index| {
        parts
            .get(index)
            .map(|item| item.as_str())
            .ok_or("missing snapshot component")
    };
    let dashboard = field(1)?;
    let module = field(2)?;
    let config = field(3)?;
    let pico = parts.get(4).map(|item| item.as_str());
    if let Some(issuer) = pico {
        let publisher = body(scope, &["5pico25tasks11acquisition16publish_snapshot"])?;
        if publisher.name != format!("_RNvNtNt{issuer}{PUBLISH}") {
            return Err("snapshot emitter differs from publisher".into());
        }
    }
    if module == "12measurements" && pico.is_none() {
        return Err("unreviewed measurements snapshot emitter".into());
    }
    let state = body(scope, &["AcquisitionState", "8snapshot"])?;
    if state.name != format!("_RNvMs4_Nt{dashboard}{module}NtB5_16AcquisitionState8snapshot") {
        return Err("mismatched state snapshot".into());
    }
    scope.boundary(&source.name, (10, 0))?;
    scope.boundary(&state.name, (2174, 4208))?;
    let tail = branch(source.value, state.value, 6, 0xB800)?;
    let bytes = scope.elf.function_bytes(&source.name)?;
    if !bytes.starts_with(&[0x43, 0xF6, 0x38, 0x72, 0x8A, 0x58]) || !bytes.ends_with(&tail) {
        return Err("changed snapshot load or branch target".into());
    }
    Ok(Snapshot {
        dashboard,
        config,
        pico,
        module,
    })
}

/// Return the first and second halfwords of a reviewed Thumb move with `opcode` and `value`.
///
/// An altered linked artwork address cannot match the frozen startup header. See
/// [`startup_header`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/code.rs).
const fn move_words(
    opcode: u32,
    value: u32,
) -> [u32; 2] {
    [
        opcode | ((value >> 12_u32) & 15) | ((value >> 1_u32) & 0x400),
        0x100 | ((value & 0x700) << 4_u32) | (value & 255),
    ]
}

/// Bind the optional custom startup header in `scope` to its exact `config` crate and asset.
/// Return false only for the single zero storage byte of an empty asset.
///
/// Only the reviewed red landscape v1 and v2 containers qualify for this leaf.
/// An altered linked artwork address cannot match the frozen startup header. See
/// [`startup_header`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/code.rs).
///
/// # Errors
/// Reject altered symbols, mapping, data, lengths, instructions or frame size.
pub(super) fn custom(
    scope: &Scope<'_>,
    config: &str,
) -> Result<bool, String> {
    let asset = scope.elf.symbol("DASHBOARD_STARTUP_ASSET")?;
    let section = scope.elf.section(".startup_asset")?;
    if asset.info != 17
        || asset.index == 0
        || asset.index != section.index
        || (section.kind, section.flags, section.address, section.size) != (1, 0x0020_0002, asset.value, asset.size)
    {
        return Err("invalid owner startup asset mapping".into());
    }
    let raw = scope.elf.section_bytes(".startup_asset")?;
    if raw == [0] {
        return Ok(false);
    }
    // Both 1,012-byte assets have the same encoded rows. Studio v2 changes
    // only the version word and global CRC. Hash the storage sentinel too.
    // Each still requires the exact relocated 22-byte, zero-frame body below.
    if raw.len() != 1013
        || !matches!(
            sha(raw).as_str(),
            "8778a2a59ce3bfd9959d1f62b5e534a4dc4a6ddd2d43e0b9d604ab006d4852b6"
                | "3aefa306213d1677c07dd733589c97d2c6d66e37cd14359c9018c3b6bffcb9ec"
        )
    {
        return Err("unreviewed owner startup asset".into());
    }
    let name = names::HEADER.replace("Cs_16dashboard_config", config);
    scope.boundary(&name, (22, 0))?;
    let mut expected = Vec::new();
    for word in move_words(0xF240, asset.value)
        .into_iter()
        .chain(move_words(0xF2C0, asset.value >> 16_u32))
    {
        expected.extend_from_slice(&u16::try_from(word).map_err(|error| error.to_string())?.to_le_bytes());
    }
    expected.extend_from_slice(&[
        0x4F, 0xF4, 0x7D, 0x72, 0xC0, 0xE9, 0x00, 0x12, 0x00, 0x21, 0x01, 0x72, 0x70, 0x47,
    ]);
    if scope.elf.function_bytes(&name)? != expected {
        return Err("changed owner startup header".into());
    }
    Ok(true)
}

/// Bind the normalized functions in `scope` chosen by `select` to the exact `expected`
/// inventory of code lengths and frame sizes. Return the observed frames by identity.
///
/// Split execution must account for both launch paths and every reviewed runtime task. See
/// [`split_runtime`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/code.rs).
///
/// # Errors
/// Reject missing, repeated, changed, non-Thumb or overlapping functions.
pub(super) fn reviewed<Select>(
    scope: &Scope<'_>,
    select: Select,
    expected: &BTreeMap<String, (u32, u32)>,
) -> Result<BTreeMap<String, u32>, String>
where
    Select: Fn(&str) -> bool,
{
    let mut actual = BTreeMap::new();
    let mut ranges = Vec::new();
    for function in scope.elf.functions().filter(|entry| select(&entry.name)) {
        let name = scope.normal(&function.name);
        let address = function.value & !1;
        let size = scope.frame(function)?;
        if function.name.contains("Cs_")
            || address == 0
            || function.value & 1 == 0
            || !function.size.is_multiple_of(2)
            || expected.get(&name) != Some(&(function.size, size))
            || actual.insert(name, size).is_some()
        {
            return Err(format!("changed or duplicate owner boundary at {address:#x}"));
        }
        ranges.push((
            address,
            address.checked_add(function.size).ok_or("owner extent overflow")?,
        ));
    }
    if actual.len() != expected.len() {
        return Err("missing owner boundaries".into());
    }
    ranges.sort_unstable();
    let mut previous = 0;
    for (start, end) in ranges {
        if start < previous {
            return Err("overlapping owner boundaries".into());
        }
        previous = end;
    }
    Ok(actual)
}

/// Return additional dashboard and core 1 resident bytes for the split runtime in `scope`.
///
/// Split execution must account for both launch paths and every reviewed runtime task. See
/// [`split_runtime`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/code.rs).
///
/// # Errors
/// Reject changed task boundaries, missing or misaligned stack data and ambiguous crate issuers.
pub(super) fn extra(scope: &Scope<'_>) -> Result<(u32, u32), String> {
    let transport = backend(scope)?;
    let runtime = "_RNCNvMs1_NtCs_5pico27runtimeNtB7_7Runtime";
    let launch = "Cs_5pico27runtime18launch_acquisition0";
    let start = "_RINvNvNtCs_10embassy_rp9multicore11spawn_core113core1_startupNCNvNt";
    let wired = transport == "longan-rx12";
    let task = format!("_RNCNvNvNtCs_{TASK}B7_");
    let definition = only(scope.elf.functions().filter(|entry| scope.normal(&entry.name) == task))
        .ok_or("missing or ambiguous owner dashboard task")?;
    let live = scope.frame(definition)?;
    if live == 0 || !live.is_multiple_of(8) {
        return Err("invalid owner dashboard stack metadata".into());
    }
    for token in ["5pico2", "16embassy_executor", "10embassy_rp"] {
        let _owner = issuer(scope, token)?;
    }
    let complete = format!("{runtime}8complete0B9_");
    let draw = format!("{runtime}9draw_page0B9_");
    let boot = format!("_RNCNvNt{launch}B5_");
    let core1 = format!("{start}{launch}EB1e_");
    let wireless = transport == "ble-obd";
    let retained = staged(scope);
    let draw_boundary = match (retained, wireless) {
        (false, false) => (25_598, 2744),
        (false, true) => (25_578, 2744),
        (true, false) => (22_278, 2536),
        (true, true) => (22_258, 2536),
    };
    let mut expected = BTreeMap::from([
        (complete.clone(), (2940, 656)),
        (draw.clone(), draw_boundary),
        (boot.clone(), if wired { (18, 8) } else { (30, 24) }),
        (core1.clone(), (142, if wired { 24 } else { 40 })),
        (task, (definition.size, live)),
        (format!("{POLL}Cs_{TASK}E4pollB18_"), (34, 16)),
        (
            format!("{STORE}Cs_{TASK}E14write_in_placeNCNvB1a_14dashboard_task0EB1c_"),
            (38, 0),
        ),
    ]);
    if retained {
        let _added = expected.insert(CHECKPOINT.into(), if wireless { (408, 32) } else { (428, 48) });
    }
    let actual = reviewed(
        scope,
        |name| any(name, &["5pico27runtime", "dashboard_task_task"]),
        &expected,
    )?;
    let charge = |name: &str| actual.get(name).copied().ok_or("missing runtime body");
    // Include the callback even though it and the completion path run at different times.
    let checkpoint = if retained { charge(CHECKPOINT)? } else { 0 };
    Ok((
        super::sum(&[charge(&complete)?, charge(&draw)?, checkpoint])?,
        super::sum(&[charge(&boot)?, charge(&core1)?])?,
    ))
}
