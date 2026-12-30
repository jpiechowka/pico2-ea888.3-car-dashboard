//! Exact owner- and backend-specific function emitters. Symbol identity, frame size,
//! logging configuration and selected transport must describe one build.
use alloc::collections::{BTreeMap, BTreeSet};

use super::reports::Radio;
use super::{Scope, contains, only, owner, pattern};
use crate::sha;

/// Archived hardware-port function suffixes and reviewed code and frame bytes.
const WIRED: &[(&str, (u32, u32))] = &[
    ("E10boot_eventB1i_", (512, 56)),
    ("E11step_inputsB1i_", (1942, 160)),
    ("E12receive_byteB1i_", (932, 120)),
    ("E13session_eventB1i_", (398, 88)),
    ("E4failB1i_", (364, 32)),
    ("E7enqueueB1i_", (390, 40)),
    ("E8transmitB1i_", (1092, 136)),
    ("E8assembleB1q_", (1194, 23200)),
];
/// Split radio task suffix including both owner modules.
const RADIO: &str = "NtNtCs_5pico25tasks3ble5owner17___radio_task_task32___radio_task_task_inner_function0";
/// Exact Join poll symbol. Rust v0 back-references distinguish the sibling host future.
const JOIN:&str="_RNvXs5_NtCs_15embassy_futures4joinINtB5_4JoinNCINvMs0_NtCs_5cyw436runnerINtB11_6RunnerINtNtB13_3spi6SpiBusNtNtCs_10embassy_rp4gpio6OutputINtCs_9cyw43_pio6PioSpiNtNtB26_11peripherals4PIO0Kj0_EEE17run_with_boundaryNCNCNvNvNtNtNtCs_5pico25tasks3ble5owner17___radio_task_task32___radio_task_task_inner_function00E0NCNvB4g_4host0ENtNtNtCs_4core6future6future6Future4pollB4k_";
/// Exact split radio receive worker.
const RX:&str="_RNCINvMs7_NtCs_12trouble_host4hostINtB8_8RxRunnerINtNtCs_6bt_hci10controller18ExternalControllerNtNtCs_5cyw439bluetooth8BtDriverKj5_EINtNtBa_11packet_pool16StaticPacketPoolNtNtNtCs_12embassy_sync14blocking_mutex3raw23CriticalSectionRawMutexKjfb_Kj8_EE9run_innerNtB8_12DummyHandlerE0Cs_5pico2";
/// Exact Join completion helper.
const OUTPUT:&str="_RNvMNtCs_15embassy_futures4joinINtB2_9MaybeDoneNCINvMs0_NtCs_5cyw436runnerINtB13_6RunnerINtNtB15_3spi6SpiBusNtNtCs_10embassy_rp4gpio6OutputINtCs_9cyw43_pio6PioSpiNtNtB28_11peripherals4PIO0Kj0_EEE17run_with_boundaryNCNCNvNvNtNtNtCs_5pico25tasks3ble5owner17___radio_task_task32___radio_task_task_inner_function00E0E11take_outputB4m_";

/// Bind the two separate embassy-sync inventories in `scope` to `radio` and `traced`.
/// Return success for a matched pair.
///
/// # Errors
/// Reject mixed generic owners, incomplete or malformed code or stack entries and changed inventories.
fn sync(
    scope: &Scope<'_>,
    radio: Radio,
    traced: bool,
) -> Result<(), String> {
    let issuer = pattern("Cs[A-Za-z0-9]{1,11}_12embassy_sync")?;
    let normalize = pattern("Cs[A-Za-z0-9]{1,11}_")?;
    let mut groups = BTreeMap::new();
    let mut runner = BTreeSet::new();
    let mut watch = BTreeSet::new();
    for body in scope
        .elf
        .functions()
        .filter(|body| body.name.contains("12embassy_sync"))
    {
        let name = body.name.as_str();
        let id = only(issuer.find_iter(name)).ok_or("invalid sync owner")?.as_str();
        if name.matches("12embassy_sync").count() != 1
            || !name.bytes().all(|byte| matches!(byte, b' '..=b'~'))
            || name.contains("Cs_")
            || body.value <= 1
            || body.value & 1 == 0
            || !body.size.is_multiple_of(2)
        {
            return Err("invalid owner sync boundary".into());
        }
        if name.contains("8RxRunner") {
            let _seen = runner.insert(id);
        }
        if name.contains("5Watch") {
            let _seen = watch.insert(id);
        }
        groups.entry(id).or_insert_with(Vec::new).push((
            normalize.replace_all(name, "Cs_"),
            body.size,
            scope.frame(body)?,
        ));
    }
    if groups.len() != 2 || runner.len() != 1 || watch.len() != 1 || runner == watch {
        return Err("ambiguous radio or dashboard sync owner".into());
    }
    let mut digest = |ids: BTreeSet<&str>| -> Result<String, String> {
        let id = only(ids.into_iter()).ok_or("missing sync owner")?;
        let rows = groups.get_mut(id).ok_or("missing sync family")?;
        rows.sort_unstable();
        let data = rows
            .iter()
            .map(|row| format!("{}:{}:{}", row.0, row.1, row.2))
            .collect::<Vec<_>>()
            .join("\n");
        Ok(sha(data.as_bytes()))
    };
    let expected = match radio {
        Radio::OwnerDebug => "647627b99ecdf6f25bd870d9350f36f96d885f7266f624061648b6c4b1d4771a",
        Radio::OwnerFiltered => "18973872db650c14a2d8356ffffb69cbb960dc48fb6bc0ddd11c9872f987b93c",
        Radio::Filtered | Radio::Debug => return Err("unreviewed split radio logging layout".into()),
    };
    let dashboard = if traced {
        "e03a94212cff5ea731d9591c340b8310e5292a661e412b4dcc0ab95c1933b3f7"
    } else {
        "51ce6acca142a435e9e846f8dd5dd893f4c4a26fb13e720be60573282fe89a1b"
    };
    if digest(runner)? != expected || digest(watch)? != dashboard {
        return Err("unreviewed radio sync identities".into());
    }
    Ok(())
}

/// Require split owner `scope` to match either the wired implementation or the
/// supplied `radio` family and its `traced` status. Check `dashboard` and `core` issuers.
/// Return success for the expected issuer set.
///
/// # Errors
/// Reject mixed or absent bodies, changed bytes or frames and unknown sync families.
fn split(
    scope: &Scope<'_>,
    radio: Option<Radio>,
    traced: bool,
    dashboard: &str,
    core: &str,
) -> Result<(), String> {
    for function in scope.elf.functions() {
        let name = &function.name;
        if (name.contains("12HardwarePort") && !name.contains(dashboard))
            || (contains(name, &[owner::BLE_OWNER, "4Join"]) && !name.contains(core))
        {
            return Err("different transport owner crate".into());
        }
    }
    if let Some(layout) = radio {
        if owner::ble(scope)? != Some(owner::BLE_OWNER) {
            return Err("missing split radio owner".into());
        }
        let [join, rx] = layout.sizes();
        let expected = BTreeMap::from([
            (
                format!("{}{RADIO}E14write_in_placeNCNvB1a_10radio_task0EB1g_", owner::STORE),
                (60, 88),
            ),
            (format!("{}{RADIO}E4pollB1c_", owner::POLL), (4382, 776)),
            (JOIN.into(), join),
            (OUTPUT.into(), (50, 8)),
            (RX.into(), rx),
        ]);
        let _verified = owner::reviewed(
            scope,
            |name| name.contains("radio_task_task") || contains(name, &["8RxRunner", "9run_inner"]),
            &expected,
        )?;
        sync(scope, layout, traced)?;
    } else {
        let mut expected = BTreeMap::new();
        for &(key, width) in WIRED {
            let prefix = if key == "E8assembleB1q_" {
                "_RNvMs_NtNtCs_14dashboard_core11diagnostics7serviceINtB4_15PreparedVehicleNtNtNtCs_"
            } else {
                "_RNvMs0_NtNtCs_14dashboard_core11diagnostics7serviceINtB5_7VehicleNtNtNtCs_"
            };
            let size = if key == "E8transmitB1i_" { (1096, 136) } else { width };
            let _prior = expected.insert(format!("{prefix}{}{key}", owner::LONGAN), size);
        }
        let _flush=expected.insert("_RNvXs_NtNtCs_5pico27drivers6longanNtB4_12HardwarePortNtNtNtCs_14dashboard_core11diagnostics7service4Port10poll_flush".into(),(198,24));
        let _verified = owner::reviewed(scope, |name| name.contains("12HardwarePort"), &expected)?;
    }
    Ok(())
}

/// Require every archived transport marker in `scope` to come from `pico`,
/// `dashboard` and `core` with the supplied `radio` logging family when present.
/// Return success for reviewed combinations.
///
/// # Errors
/// Reject missing, duplicate or unreviewed suffixes and mismatched frames.
fn archived(
    scope: &Scope<'_>,
    radio: Option<Radio>,
    pico: &str,
    dashboard: &str,
    core: &str,
) -> Result<(), String> {
    let (marker, mut expected) = if let Some(layout) = radio {
        let [join, _] = layout.sizes();
        (
            owner::ble(scope)?.ok_or("missing BLE owner")?,
            BTreeMap::from([
                ("0E14write_in_placeNCNvB1a_10radio_task0EB1e_", (64, 80)),
                ("00E0E11take_outputB4k_", (50, 8)),
                ("0E4pollB1a_", (4374, 776)),
                ("00E0NCNvB4e_4host0ENtNtNtCs_4core6future6future6Future4pollB4i_", join),
            ]),
        )
    } else {
        (owner::LONGAN, WIRED.iter().copied().collect())
    };
    let mut token = format!("{pico}{}", marker.strip_prefix("5pico2").unwrap_or(marker));
    if radio.is_some() {
        token.push_str("32___radio_task_task_inner_function");
    }
    for body in scope.elf.functions().filter(|body| body.name.contains(marker)) {
        let (prefix, suffix) = body.name.split_once(&token).ok_or("transport marker mismatch")?;
        let key = suffix.replace(core, "Cs_4core");
        let size = expected.remove(key.as_str()).ok_or("inconsistent transport marker")?;
        if radio.is_none() && !prefix.contains(&format!("{dashboard}11diagnostics7service")) {
            return Err("different Longan owner".into());
        }
        scope.boundary(&body.name, size)?;
    }
    if !expected.is_empty() {
        return Err("missing dashboard transport markers".into());
    }
    Ok(())
}

/// Check `scope` radio crate issuers and RX sizes for `layout`. Bind `pico`, `core` and
/// optional const-oid `owners` to the required formatter `emitters`.
///
/// Return success for matching linked issuers and emitter shapes.
///
/// # Errors
/// Reject missing or ambiguous libraries, receive workers and changed iterator bodies.
fn radio_emitters<'image>(
    scope: &Scope<'image>,
    layout: Radio,
    pico: &str,
    core: &str,
    owners: &str,
    emitters: &mut BTreeMap<char, &'image str>,
) -> Result<(), String> {
    let separate = owner::split(scope);
    for token in [
        "16embassy_executor",
        "15embassy_futures",
        "12trouble_host",
        "6bt_hci",
        "5cyw43",
        "12embassy_sync",
        "10embassy_rp",
        "9cyw43_pio",
    ] {
        if separate && token == "12embassy_sync" {
            continue;
        }
        let _id = owner::issuer(scope, token)?;
    }
    let runner = owner::body(scope, &["8RxRunner", "9run_inner"])?;
    if !runner.name.ends_with(pico) {
        return Err("missing radio owner".into());
    }
    let trouble = pattern("Cs[A-Za-z0-9]+_12trouble_host4host")?
        .find(&runner.name)
        .ok_or("missing formatter radio owner")?
        .as_str()
        .strip_suffix("4host")
        .ok_or("missing host suffix")?;
    let [_, rx] = layout.sizes();
    scope.boundary(&runner.name, rx)?;
    let _host = emitters.insert('r', trouble);
    if owners.contains('o') {
        let provider = owner::issuer(scope, "9const_oid")?;
        scope.boundary(
            &format!("_RNvXs_Nt{provider}4arcsNtB4_4ArcsNtNtNtNt{core}4iter6traits8iterator8Iterator4next"),
            (304, 32),
        )?;
        let _oid = emitters.insert('o', provider);
    }
    Ok(())
}

/// Bind all primitive `owners` in `scope` to `snapshot`, any `batch` and the selected
/// `backend`, `radio` logging family and frame telemetry switch `traced`.
/// Return success when all selected authorities agree.
///
/// # Errors
/// Reject changed emitters, foreign identities, missing or ambiguous bodies and sizes.
pub(super) fn paired<'image>(
    scope: &Scope<'image>,
    snapshot: &owner::Snapshot<'image>,
    backend: &str,
    owners: &str,
    batch: Option<&str>,
    radio: Option<Radio>,
    traced: bool,
) -> Result<(), String> {
    let pico = snapshot.pico.ok_or("missing formatter snapshot publisher")?;
    let config = snapshot.config;
    let dashboard = snapshot.dashboard;
    let separate = owner::split(scope);
    let mut emitters = BTreeMap::from([('p', pico), ('c', dashboard), ('d', config)]);
    scope.boundary(&format!("_RNvNtNt{pico}{}", owner::PUBLISH), (130, 4192))?;
    if let Some(name) = batch {
        if name != format!("_RNvNtNt{pico}9profiling{}", owner::BATCH) {
            return Err("benchmark publisher differs".into());
        }
        let workload = owner::body(scope, &["10microbench8workload"])?;
        if workload.name != format!("_RNvMs0_NtNt{dashboard}10microbench8workloadNtB5_7Fixture3run") {
            return Err("benchmark workload differs".into());
        }
        let current = (owners == "prpp" || separate) && snapshot.module == "12measurements";
        scope.boundary(&workload.name, (if current { 3776 } else { 3736 }, 656))?;
    }
    scope.boundary(
        &format!("_RNvMs2_Nt{config}8validateNtB5_15ValidatedConfig12validate_ref"),
        (10_770, 280),
    )?;
    let text = pattern("^_RNvNtNt(Cs[A-Za-z0-9]+_4core)3str8converts9from_utf8$")?;
    let core = only(
        scope
            .elf
            .functions()
            .filter_map(|entry| text.captures(&entry.name)?.get(1).map(|id| id.as_str())),
    )
    .ok_or("missing or ambiguous formatter core")?;
    scope.boundary(&format!("_RNvNtNt{core}3str8converts9from_utf8"), (550, 32))?;
    if backend != "local" {
        if (backend == "ble-obd") != radio.is_some() {
            return Err("missing radio logging evidence".into());
        }
        if separate {
            split(scope, radio, traced, dashboard, core)?;
        } else {
            archived(scope, radio, pico, dashboard, core)?;
        }
    }
    if let Some(layout) = radio {
        radio_emitters(scope, layout, pico, core, owners, &mut emitters)?;
    }
    if owners.len() != 4 || !owners.is_ascii() {
        return Err("incomplete formatter owners".into());
    }
    for (tag, id) in "bhtu".chars().zip(owners.chars()) {
        let emitter = emitters.get(&id).ok_or("unreviewed primitive formatter emitter")?;
        let _formatter = scope
            .elf
            .function(&format!("_RNvXs1g_Nt{core}3fmtR{tag}NtB6_5Debug3fmt{emitter}"))?;
    }
    Ok(())
}
