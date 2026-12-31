//! Verify nonloaded defmt slots independently of compiler and build recipe markers.
use alloc::collections::{BTreeMap, BTreeSet};

use super::{Scope, owner, pattern};
use crate::image::elf::{Section, Symbol};
use crate::sha;

/// Linked radio logging families with reviewed Join and RX code and stack sizes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Radio {
    /// Archived filtered logging.
    Filtered,
    /// Archived debug logging.
    Debug,
    /// Split owner with debug logging.
    OwnerDebug,
    /// Split owner with filtered logging and frame telemetry.
    OwnerFiltered,
    /// Split owner with backed credit notifications and the matching debug runner.
    CreditDebug,
    /// Split owner with backed credit notifications and the matching traced filtered runner.
    CreditFiltered,
}
impl Radio {
    /// Return the Join and RX pairs of code length and stack bytes.
    ///
    /// An archived BLE layout cannot supply a missing linked task owner. See
    /// [`emitter_and_transport_ownership`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/transport.rs).
    pub(super) const fn sizes(self) -> [(u32, u32); 2] {
        match self {
            Self::Filtered => [(15_428, 3488), (14_452, 880)],
            Self::Debug => [(15_812, 3480), (14_796, 928)],
            Self::OwnerDebug | Self::CreditDebug => [(16_464, 3496), (14_796, 928)],
            Self::OwnerFiltered | Self::CreditFiltered => [(16_364, 3496), (14_452, 880)],
        }
    }
}

/// Require a unique nonloaded report section in `scope`.
/// Return the matched metadata section.
///
/// A benchmark record must have its own valid storage and the expected payload. See
/// [`benchmark_reports`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/logging.rs).
///
/// # Errors
/// Reject truncated, allocated or LOAD-overlapping metadata.
fn section<'image>(scope: &Scope<'image>) -> Result<&'image Section, String> {
    let table = scope.elf.section(".defmt")?;
    let end = table.offset.checked_add(table.size).ok_or("report offset overflow")?;
    if table.kind != 1 || table.flags & 2 != 0 || usize::try_from(end).is_ok_and(|stop| stop > scope.elf.data.len()) {
        return Err("invalid defmt report section".into());
    }
    for segment in &scope.elf.segments {
        if segment.kind == 1
            && segment.file_size > 0
            && segment.offset < end
            && segment
                .offset
                .checked_add(segment.file_size)
                .is_none_or(|stop| stop > table.offset)
        {
            return Err("defmt report section overlaps a LOAD segment".into());
        }
    }
    Ok(table)
}

/// Check a one-byte global `row` belongs to `table` and lies in its address range.
/// Return true on a match.
///
/// A benchmark record must have its own valid storage and the expected payload. See
/// [`benchmark_reports`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/logging.rs).
fn valid(
    row: &Symbol,
    table: &Section,
) -> bool {
    row.index == table.index
        && row.size == 1
        && row.info == 17
        && row
            .value
            .checked_sub(table.address)
            .is_some_and(|delta| delta < table.size)
}

/// Return whether the `row` extent intersects `slot` in the same `table`. Boundaries have zero size.
///
/// A benchmark record must have its own valid storage and the expected payload. See
/// [`benchmark_reports`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/logging.rs).
fn overlap(
    row: &Symbol,
    table: &Section,
    slot: u32,
) -> bool {
    row.index == table.index && slot.checked_sub(row.value).is_some_and(|delta| delta < row.size)
}

/// Bind all six benchmark records to the unique batch in `scope`.
/// Return success if the batch and report selection agree.
///
/// A benchmark record must have its own valid storage and the expected payload. See
/// [`benchmark_reports`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/logging.rs).
///
/// # Errors
/// Reject absent, unexpected, overlapping or differently shaped records.
pub(super) fn benchmark(scope: &Scope<'_>) -> Result<(), String> {
    let rows = scope
        .elf
        .symbols
        .iter()
        .filter(|row| row.name.contains("\"data\":\"BENCH"));
    if owner::batch(scope)?.is_none() {
        if rows.count() != 0 {
            return Err("benchmark reports without a linked batch".into());
        }
        return Ok(());
    }
    let table = section(scope)?;
    let matcher = pattern(
        r#"^\{"package":"dashboard-pico2","tag":"defmt_info","data":"(BENCH[A-Z]*1)((?:,\{\})+)","disambiguator":"[0-9]+","crate_name":"pico2"\}$"#,
    )?;
    let mut required = BTreeMap::from([
        ("BENCH1", 7),
        ("BENCHBUILD1", 6),
        ("BENCHCLOCK1", 6),
        ("BENCHENV1", 8),
        ("BENCHXIP1", 4),
        ("BENCHEND1", 2),
    ]);
    let mut slots = BTreeSet::new();
    for row in rows {
        let record = matcher.captures(&row.name).ok_or("invalid benchmark report")?;
        let tag = record.get(1).ok_or("benchmark tag")?.as_str();
        let count = required.remove(tag).ok_or("unexpected benchmark report")?;
        let fields = record.get(2).ok_or("benchmark fields")?.as_str();
        if fields != ",{}".repeat(count) || !valid(row, table) || !slots.insert(row.value) {
            return Err("inconsistent benchmark report".into());
        }
    }
    if !required.is_empty() {
        return Err("missing benchmark reports".into());
    }
    for row in &scope.elf.symbols {
        if !matcher.is_match(&row.name) && slots.iter().any(|&slot| overlap(row, table, slot)) {
            return Err("overlapping benchmark report".into());
        }
    }
    Ok(())
}

/// Prefix of the reviewed frame info message.
const INFO: &str = r#"{"package":"dashboard-pico2","tag":"defmt_info","data":"{}","#;
/// Prefix of the reviewed frame encoding error.
const FAILURE: &str = r#"{"package":"dashboard-pico2","tag":"defmt_error","data":"Frame telemetry encoding failed","#;
/// Additional diagnostic error linked in traced wired images.
const DIAGNOSTIC: &str =
    r#"{"package":"dashboard-pico2","tag":"defmt_error","data":"Diagnostic telemetry encoding failed","#;

/// Join the trusted literal `prefix` and reviewed `id` into the exact expected defmt name.
/// Return the resulting symbol name.
///
/// The selected tracing mode must match the complete local report inventory. See
/// [`split_local`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/logging.rs).
fn name(
    prefix: &str,
    id: &str,
) -> String {
    format!("{prefix}\"disambiguator\":\"{id}\",\"crate_name\":\"pico2\"}}")
}

/// Match split local or wired dashboard reports in `scope` to `backend` and `traced` recipes.
/// Return success for the expected slot layout.
///
/// The selected tracing mode must match the complete local report inventory. See
/// [`split_local`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/logging.rs).
///
/// # Errors
/// Reject mismatched slots, section lengths, record values and aliases.
pub(super) fn local(
    scope: &Scope<'_>,
    backend: &str,
    traced: bool,
) -> Result<(), String> {
    let table = section(scope)?;
    let (length, entries): (u32, &[(&str, &str)]) = match (backend, traced) {
        ("local", false) => (17, &[]),
        ("longan-rx12", false) => (23, &[]),
        ("local", true) => (20, &[(INFO, "11862103497780467113"), (FAILURE, "1760726815946113460")]),
        ("longan-rx12", true) => {
            (
                28,
                &[
                    (INFO, "14449491467741692754"),
                    (INFO, "9318206599648348695"),
                    (DIAGNOSTIC, "13956385749444097022"),
                    (FAILURE, "8004848170569098329"),
                ],
            )
        }
        _ => return Err("unreviewed report backend".into()),
    };
    if table.address != 0 || table.size != length {
        return Err("unexpected owner report section".into());
    }
    let mut expected: BTreeMap<_, _> = (4_u32..)
        .zip(entries)
        .map(|(slot, &(prefix, id))| (slot, name(prefix, id)))
        .collect();
    let slots = expected.keys().copied().collect::<Vec<_>>();
    for row in &scope.elf.symbols {
        if (row.name.starts_with("{\"package\":\"dashboard-pico2\"")
            || row.name.contains("telemetry encoding failed")
            || slots.iter().any(|&slot| overlap(row, table, slot)))
            && (!valid(row, table) || expected.remove(&row.value).as_ref() != Some(&row.name))
        {
            return Err("unreviewed or overlapping owner reports".into());
        }
    }
    if !expected.is_empty() {
        return Err("missing owner reports".into());
    }
    Ok(())
}

/// Return complete ordered frame info/error disambiguator pairs for `split` and `bench`.
///
/// A modified record or a trace pair from different layouts must invalidate radio evidence. See
/// [`radio_layouts`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/logging.rs).
const fn identifiers(
    split: bool,
    bench: bool,
) -> &'static [(&'static str, &'static str)] {
    match (split, bench) {
        (false, false) => {
            &[
                ("8139115598645973815", "1048209544380672036"),
                ("10217406919184954215", "17500172050105733982"),
                ("15178528850356888731", "13104433717108714981"),
            ]
        }
        (false, true) => {
            &[
                ("6744552359882309789", "7872802356533557141"),
                ("4168968253876649377", "4102104342082204075"),
                ("10267460805293432434", "3796112816933013983"),
            ]
        }
        (true, false) => &[("10386803724127510863", "10012134528989247119")],
        (true, true) => &[("18250425644482095743", "16890353987558132625")],
    }
}

/// Validate the full telemetry pair or its absence in the `table` from `scope`.
///
/// A modified record or a trace pair from different layouts must invalidate radio evidence. See
/// [`radio_layouts`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/logging.rs).
///
/// The `bench` and `split` flags select the reviewed pair for the supplied `positions`.
/// Return success when both records agree with those selections.
///
/// # Errors
/// Reject missing, overlapping or unreviewed report names and positions.
fn telemetry(
    scope: &Scope<'_>,
    table: &Section,
    bench: bool,
    split: bool,
    positions: &[u32],
) -> Result<(), String> {
    let mut rows: Vec<_> = scope
        .elf
        .symbols
        .iter()
        .filter(|row| {
            row.name.starts_with(INFO)
                || row.name.starts_with(FAILURE)
                || row.name.contains("Frame telemetry encoding failed")
        })
        .collect();
    if rows.len() != positions.len() {
        return Err("unexpected frame telemetry report count".into());
    }
    if positions.is_empty() {
        return Ok(());
    }
    rows.sort_unstable_by_key(|row| row.value);
    for (row, &slot) in rows.iter().zip(positions) {
        if !valid(row, table) || row.value != slot {
            return Err("invalid frame telemetry slot".into());
        }
    }
    let &[info, error] = rows.as_slice() else {
        return Err("incomplete frame telemetry pair".into());
    };
    if !identifiers(split, bench)
        .iter()
        .any(|&(first, last)| info.name == name(INFO, first) && error.name == name(FAILURE, last))
    {
        return Err("unreviewed frame telemetry symbols".into());
    }
    for row in &scope.elf.symbols {
        if row.name != info.name && row.name != error.name && positions.iter().any(|&slot| overlap(row, table, slot)) {
            return Err("overlapping frame telemetry report".into());
        }
    }
    Ok(())
}

/// Match the `bench` selection, section byte `length` and complete slot `digest`
/// to a reviewed logging family and ordered telemetry positions.
///
/// Only a verified `split` owner may use the new records. The locked
/// [defmt macro](https://github.com/knurling-rs/defmt/blob/719491ca3529abd07205165b9b10e4d988552bc2/macros/src/construct.rs#L14-L20)
/// derives identifiers from call-site spans. Keep every historical layout distinct.
/// Return the matching family and expected offsets.
///
/// A modified record or a trace pair from different layouts must invalidate radio evidence. See
/// [`radio_layouts`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/logging.rs).
///
/// # Errors
/// Reject unknown combinations, even with a known record count.
fn layout(
    split: bool,
    bench: bool,
    length: u32,
    digest: &str,
) -> Result<(Radio, &'static [u32]), String> {
    let selected: (Radio, &[u32]) = match (bench, length, digest) {
        (false, 260, "fd3bc1a5703fcba8abffe823f7d56d9e46d11421a5e68fd5ad18718d64e97320")
        | (true, 267, "557d9493febfebc393470d9f90c7c7c755fac13bbfc85057a1bed4be38b49e06") => (Radio::Filtered, &[]),
        (false, 347, "3c9eedfc57be852394468a7dd47467b104de4a3548c6dd99e01630cede57169c")
        | (true, 353, "a9cd37c24b3a9b4df8935ef87962a5529054e348f610d1087ecaa382fe8d25f7") => (Radio::Debug, &[]),
        (false, 262, "4e649810432de0f99790d117201ba637a3542dc4bc985948c4fcbcb758b5c68d") => {
            (Radio::Filtered, &[14, 85])
        }
        (true, 269, "14dee2614807381a2d96ee5ef502b11332560e1584f033e63bbf32ef7d35fbb1") => (Radio::Filtered, &[21, 92]),
        (false, 349, "11bb98f2ea7cf3adfb0c3a54f3fd331a37842b7748de6d33e838a9a9b031ab1e") => (Radio::Debug, &[72, 156]),
        (true, 355, "99709713a950dd03bb0cb6031839f578c3dbf4465162be7c84ea869a84985565") => (Radio::Debug, &[78, 162]),
        // The channel manager edit moved Trouble call sites. Bind each complete new
        // table to its measured owner, mode and trace positions. No per-ID mixing.
        (false, 347, "d9c3cfd9662c07f443e651dcfea370ecd19f6b296cf5abb7090177f0532247ba")
        | (true, 353, "e2785536c387f1279ed8ffb8a07fa77760a3fde567cf27fdb90d142ce94ab3e4")
            if split =>
        {
            (Radio::CreditDebug, &[])
        }
        (false, 349, "0a556528c2ed21f85fdec3d14d10bf92251e2bf01c99c364768f0dac8380e33f") if split => {
            (Radio::CreditDebug, &[72, 156])
        }
        (true, 355, "198fe8166e3d682b3531320a0c648c9f58825e86b9e224723dd28243fdda7354") if split => {
            (Radio::CreditDebug, &[78, 162])
        }
        (false, 262, "d28322ed69296acca0b6d167b2bac1fe82f9e8323915228964345795065a778b") if split => {
            (Radio::CreditFiltered, &[14, 85])
        }
        (true, 269, "580d4cc183b565f1bf42ff1013e459ec5f88de04aff288ca56b0e62560672b62") if split => {
            (Radio::CreditFiltered, &[21, 92])
        }
        _ => return Err("unreviewed radio logging identity".into()),
    };
    Ok(selected)
}

/// Bind `scope` to a radio logging family and the captured `traced` flag.
/// Return the matched layout.
///
/// A modified record or a trace pair from different layouts must invalidate radio evidence. See
/// [`radio_layouts`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/logging.rs).
///
/// # Errors
/// Reject malformed symbols, mixed log identities, overlapping slots or changed telemetry.
pub(super) fn radio(
    scope: &Scope<'_>,
    traced: bool,
) -> Result<Radio, String> {
    let table = section(scope)?;
    if table.address != 0 {
        return Err("relocated radio report section".into());
    }
    let matcher = pattern(r#"^\{"package":"(?:cyw43|trouble-host)","tag":"defmt_(?:debug|info|warn)","#)?;
    let mut slots = BTreeMap::new();
    let mut names = BTreeSet::new();
    for row in scope.elf.symbols.iter().filter(|row| matcher.is_match(&row.name)) {
        if names.len() >= 140
            || row.name.len() > 256
            || !valid(row, table)
            || !row.name.is_ascii()
            || row.name.contains(['\n', '\r'])
            || !names.insert(row.name.as_str())
            || slots.insert(row.value, row.name.as_str()).is_some()
        {
            return Err("inconsistent radio report".into());
        }
    }
    if !matches!(names.len(), 70 | 140) {
        return Err("missing or unexpected radio reports".into());
    }
    for row in &scope.elf.symbols {
        if !names.contains(row.name.as_str()) && slots.keys().any(|&slot| overlap(row, table, slot)) {
            return Err("overlapping radio report".into());
        }
    }
    let encoded = slots
        .iter()
        .map(|(slot, text)| format!("{slot}:{text}"))
        .collect::<Vec<_>>()
        .join("\n");
    let bench = owner::batch(scope)?.is_some();
    let split = owner::ble(scope)? == Some(owner::BLE_OWNER);
    let (family, positions) = layout(split, bench, table.size, &sha(encoded.as_bytes()))?;
    if positions.is_empty() == traced {
        return Err("frame trace does not match linked radio logs".into());
    }
    telemetry(scope, table, bench, split, positions)?;
    if split {
        return match family {
            Radio::Filtered if traced => Ok(Radio::OwnerFiltered),
            Radio::Debug => Ok(Radio::OwnerDebug),
            Radio::CreditDebug | Radio::CreditFiltered => Ok(family),
            Radio::Filtered | Radio::OwnerDebug | Radio::OwnerFiltered => {
                Err("unreviewed split radio logging layout".into())
            }
        };
    }
    Ok(family)
}
