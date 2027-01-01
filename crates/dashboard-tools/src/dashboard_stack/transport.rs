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
/// A shared issuer cannot distinguish runner and watch families, and two names alone do not prove their
/// fingerprints. See
/// [`emitter_and_transport_ownership`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/transport.rs).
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
    verify_sync(radio, traced, owner::staged(scope), &digest(runner)?, &digest(watch)?)
}

/// Match the `runner` and dashboard `watch` fingerprints to `radio` and `traced`.
/// Return success only for a complete measured pair.
///
/// The credit update changed the allocation helper. The `staged` renderer
/// ships with a separate wake registration and the contiguous TX driver.
/// Do not combine old and new issuer families or infer one from a digest alone.
///
/// # Errors
/// Reject legacy tasks, mixed generations or a changed `runner` or watch inventory.
fn verify_sync(
    radio: Radio,
    traced: bool,
    staged: bool,
    runner: &str,
    watch: &str,
) -> Result<(), String> {
    let expected = match radio {
        Radio::CreditDebug if staged => "3f258c5f731be5da035725acd1d0b8851360c46052aeb10c6eaeef50aae17959",
        Radio::CreditFiltered if staged && traced => "560c0800e2f4bb3d42878286893d23f9794543af8d29ac0e29a7afd1f3d13104",
        _ if staged => return Err("unreviewed staged radio family".into()),
        Radio::OwnerDebug => "647627b99ecdf6f25bd870d9350f36f96d885f7266f624061648b6c4b1d4771a",
        Radio::OwnerFiltered => "18973872db650c14a2d8356ffffb69cbb960dc48fb6bc0ddd11c9872f987b93c",
        Radio::CreditDebug => "43c4cb39f9929369f4736fcc49df263403e492636e37c8417f3c4c67730acd87",
        Radio::CreditFiltered => "e9b8dd37994744e57bae642e2b51f6ea74d018c0f8bda18397cfaee51bffe314",
        Radio::Filtered | Radio::Debug => return Err("unreviewed split radio logging layout".into()),
    };
    let dashboard = match (staged, traced) {
        (false, true) => "e03a94212cff5ea731d9591c340b8310e5292a661e412b4dcc0ab95c1933b3f7",
        (false, false) => "51ce6acca142a435e9e846f8dd5dd893f4c4a26fb13e720be60573282fe89a1b",
        (true, true) => "c1575d1c1e31206e66e4b018adb7a6d5692f8287bc3f60a651dbded3e47ddc72",
        (true, false) => "c1eba1f0732b99aa2d4b00ba5cc38299d3813b519d44e5f0d331d623496fa642",
    };
    if runner != expected || watch != dashboard {
        return Err("unreviewed radio sync identities".into());
    }
    Ok(())
}

/// Return the exact Join code and stack bytes for renderer generation `staged`,
/// linked log `layout` and frame telemetry selection `traced`.
///
/// # Errors
/// Reject staged builds without a measured combination of logging and TX code.
const fn join_boundary(
    staged: bool,
    layout: Radio,
    traced: bool,
) -> Result<(u32, u32), &'static str> {
    match (staged, layout) {
        (false, _) => Ok(layout.sizes()[0]),
        (true, Radio::CreditDebug) => Ok((16_572, 3496)),
        (true, Radio::CreditFiltered) if traced => Ok((16_076, 3504)),
        (true, _) => Err("unreviewed staged radio logging layout"),
    }
}

/// Require split owner `scope` to match either the wired implementation or the
/// supplied `radio` family and its `traced` status. Check `dashboard` and `core` issuers.
/// Return success for the expected issuer set.
///
/// Missing transport markers, task owners or executor issuers must each prevent acceptance. See
/// [`emitter_and_transport_ownership`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/transport.rs).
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
        let [_, rx] = layout.sizes();
        let join = join_boundary(owner::staged(scope), layout, traced)?;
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
/// Missing transport markers, task owners or executor issuers must each prevent acceptance. See
/// [`emitter_and_transport_ownership`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/transport.rs).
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
/// Missing transport markers, task owners or executor issuers must each prevent acceptance. See
/// [`emitter_and_transport_ownership`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/transport.rs).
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
/// Moving the last formatter to another crate invalidates an otherwise complete local emitter set. See
/// [`emitter_and_transport_ownership`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/transport.rs).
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

#[cfg(test)]
mod tests {
    //! Distinguish missing, incomplete and foreign transport evidence.
    use super::{
        BTreeMap,
        Radio,
        Scope,
        archived,
        join_boundary,
        owner,
        paired,
        radio_emitters,
        split,
        sync,
        verify_sync,
    };
    use crate::checks::{Checked as _, check, check_eq};
    use crate::image::Elf;
    use crate::image::elf::Symbol;

    /// Reject each mixed prior/current or filtered/debug radio inventory, even with
    /// a correct dashboard fingerprint. Return success for exactly four matching pairs.
    ///
    /// # Errors
    /// Report acceptance of a mismatched runner or rejection of an intact reviewed pair.
    #[test]
    fn sync_families_require_the_matching_report_table() -> Result<(), String> {
        let watch = "e03a94212cff5ea731d9591c340b8310e5292a661e412b4dcc0ab95c1933b3f7";
        let rows = [
            (
                Radio::OwnerDebug,
                "647627b99ecdf6f25bd870d9350f36f96d885f7266f624061648b6c4b1d4771a",
            ),
            (
                Radio::CreditDebug,
                "43c4cb39f9929369f4736fcc49df263403e492636e37c8417f3c4c67730acd87",
            ),
            (
                Radio::OwnerFiltered,
                "18973872db650c14a2d8356ffffb69cbb960dc48fb6bc0ddd11c9872f987b93c",
            ),
            (
                Radio::CreditFiltered,
                "e9b8dd37994744e57bae642e2b51f6ea74d018c0f8bda18397cfaee51bffe314",
            ),
        ];
        for (family, _) in rows {
            for (other, runner) in rows {
                check_eq!(verify_sync(family, true, false, runner, watch).is_ok(), family == other);
                check!(verify_sync(family, false, false, runner, watch).is_err());
                check!(verify_sync(family, true, true, runner, watch).is_err());
            }
        }
        Ok(())
    }

    /// Require the new runner, wake registration, log mode and callback to agree.
    ///
    /// # Errors
    /// Return a failure for a mixed generation, mode, trace selection or rejected measured pair.
    #[test]
    fn staged_sync_rejects_mixed_runner_and_watch_generations() -> Result<(), String> {
        check_eq!(join_boundary(false, Radio::CreditDebug, true), Ok((16_464, 3496)));
        check_eq!(join_boundary(true, Radio::CreditDebug, true), Ok((16_572, 3496)));
        check_eq!(join_boundary(true, Radio::CreditDebug, false), Ok((16_572, 3496)));
        check_eq!(join_boundary(true, Radio::CreditFiltered, true), Ok((16_076, 3504)));
        check!(join_boundary(true, Radio::CreditFiltered, false).is_err());
        check!(join_boundary(true, Radio::OwnerDebug, true).is_err());
        let logged = "c1575d1c1e31206e66e4b018adb7a6d5692f8287bc3f60a651dbded3e47ddc72";
        let quiet = "c1eba1f0732b99aa2d4b00ba5cc38299d3813b519d44e5f0d331d623496fa642";
        let old = "e03a94212cff5ea731d9591c340b8310e5292a661e412b4dcc0ab95c1933b3f7";
        let debug = "3f258c5f731be5da035725acd1d0b8851360c46052aeb10c6eaeef50aae17959";
        let filtered = "560c0800e2f4bb3d42878286893d23f9794543af8d29ac0e29a7afd1f3d13104";
        for (layout, runner) in [(Radio::CreditDebug, debug), (Radio::CreditFiltered, filtered)] {
            verify_sync(layout, true, true, runner, logged)?;
            check!(verify_sync(layout, true, true, runner, old).is_err());
            check!(verify_sync(layout, true, true, runner, quiet).is_err());
            check!(verify_sync(layout, true, false, runner, logged).is_err());
            check!(verify_sync(layout, false, true, runner, logged).is_err());
            check_eq!(
                verify_sync(layout, false, true, runner, quiet).is_ok(),
                layout == Radio::CreditDebug
            );
            check!(verify_sync(Radio::OwnerDebug, true, true, runner, logged).is_err());
            check!(verify_sync(Radio::OwnerFiltered, true, true, runner, logged).is_err());
        }
        check!(verify_sync(Radio::CreditDebug, true, true, filtered, logged).is_err());
        check!(verify_sync(Radio::CreditFiltered, true, true, debug, logged).is_err());
        Ok(())
    }

    /// Add a local `name` at `address` with exact `code` and `frame` byte lengths to `elf` and `sizes`.
    /// Return success after both records are present.
    ///
    /// # Errors
    /// Reject duplicate synthetic addresses.
    fn measured(
        elf: &mut Elf,
        sizes: &mut BTreeMap<u32, u32>,
        name: &str,
        address: u32,
        code: u32,
        frame: u32,
    ) -> Result<(), String> {
        check!(sizes.insert(address, frame).is_none());
        elf.symbols.push(Symbol {
            name: name.to_owned(),
            value: address | 1,
            size: code,
            index: 0,
            info: 2,
        });
        Ok(())
    }

    /// Substitute the prior Join, a filtered stack or a renamed owner into a measured
    /// row. Keep the staged selection and all other fields fixed.
    ///
    /// # Errors
    /// Return a failure if exact review rejects the measured row or admits any substitution.
    #[test]
    fn staged_join_rejects_replaced_code_frame_and_suffix() -> Result<(), String> {
        let expected = BTreeMap::from([(super::JOIN.to_owned(), join_boundary(true, Radio::CreditDebug, true)?)]);
        let name = super::JOIN.replace("Cs_", "CsDemo_");
        for (code, frame, suffix, admitted) in [
            (16_572, 3496, "", true),
            (16_464, 3496, "", false),
            (16_572, 3504, "", false),
            (16_572, 3496, ".1", false),
        ] {
            let mut elf = Elf {
                data: vec![],
                segments: vec![],
                sections: vec![],
                symbols: vec![],
            };
            let mut sizes = BTreeMap::new();
            measured(
                &mut elf,
                &mut sizes,
                &format!("{name}{suffix}"),
                0x1007_9038,
                code,
                frame,
            )?;
            let scope = Scope::new(&elf, &sizes)?;
            let result = owner::reviewed(&scope, |row| row.contains("radio_task_task"), &expected);
            check_eq!(result.is_ok(), admitted);
        }
        Ok(())
    }

    /// Check a complete local emitter set and reject foreign names, mixed ownership and missing transport evidence.
    ///
    /// # Errors
    /// Return missing expected boundaries or an accepted incomplete owner family.
    #[test]
    fn emitter_and_transport_ownership() -> Result<(), String> {
        let mut elf = Elf {
            data: vec![],
            segments: vec![],
            sections: vec![],
            symbols: vec![],
        };
        let mut sizes = BTreeMap::new();
        let pico = "CsP_5pico2";
        let config = "CsD_16dashboard_config";
        let dashboard = "CsC_14dashboard_core";
        let core = "CsR_4core";
        let snapshot = owner::Snapshot {
            module: "11acquisition",
            pico: Some(pico),
            config,
            dashboard,
        };
        measured(
            &mut elf,
            &mut sizes,
            &format!("_RNvNtNt{pico}{}", owner::PUBLISH),
            0x1000_1000,
            130,
            4192,
        )?;
        measured(
            &mut elf,
            &mut sizes,
            &format!("_RNvMs2_Nt{config}8validateNtB5_15ValidatedConfig12validate_ref"),
            0x1000_2000,
            10_770,
            280,
        )?;
        measured(
            &mut elf,
            &mut sizes,
            &format!("_RNvNtNt{core}3str8converts9from_utf8"),
            0x1000_5000,
            550,
            32,
        )?;
        for (address, (tag, emitter)) in (0x1000_6000_u32..)
            .step_by(512)
            .zip("bhtu".chars().zip([pico, pico, pico, dashboard]))
        {
            measured(
                &mut elf,
                &mut sizes,
                &format!("_RNvXs1g_Nt{core}3fmtR{tag}NtB6_5Debug3fmt{emitter}"),
                address,
                8,
                4,
            )?;
        }
        let scope = Scope::new(&elf, &sizes)?;
        paired(&scope, &snapshot, "local", "pppc", None, None, true)?;
        check!(paired(&scope, &snapshot, "local", "pppd", None, None, true).is_err());
        check!(
            paired(&scope, &snapshot, "ble-obd", "pppc", None, None, true)
                .is_err_and(|error| error.contains("missing radio logging"))
        );
        check!(
            archived(&scope, None, pico, dashboard, core)
                .is_err_and(|error| error.contains("missing dashboard transport markers"))
        );
        check!(
            archived(&scope, Some(Radio::Filtered), pico, dashboard, core)
                .is_err_and(|error| error.contains("missing BLE owner"))
        );
        check!(
            split(&scope, Some(Radio::OwnerDebug), true, dashboard, core)
                .is_err_and(|error| error.contains("missing split radio owner"))
        );
        check!(
            radio_emitters(&scope, Radio::Filtered, pico, core, "prpp", &mut BTreeMap::new())
                .is_err_and(|error| error.contains("16embassy_executor"))
        );
        measured(&mut elf, &mut sizes, "CsOne_12embassy_sync8RxRunner", 0x1000_8000, 4, 8)?;
        measured(&mut elf, &mut sizes, "CsOne_12embassy_sync5Watch", 0x1000_8010, 4, 8)?;
        check!(
            sync(&Scope::new(&elf, &sizes)?, Radio::OwnerDebug, true)
                .is_err_and(|error| error.contains("ambiguous radio"))
        );
        elf.symbols.last_mut().checked()?.name = "CsTwo_12embassy_sync5Watch".into();
        check!(
            sync(&Scope::new(&elf, &sizes)?, Radio::OwnerDebug, true)
                .is_err_and(|error| error.contains("unreviewed radio sync identities"))
        );
        Ok(())
    }
}
