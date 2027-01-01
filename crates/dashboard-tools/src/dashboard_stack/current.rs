//! December LLVM 23 configuration and debug inventories, complete backend and
//! recipe bindings and all emitted configuration and formatting frame charges.
use alloc::collections::{BTreeMap, BTreeSet};

use super::{Scope, contains, formatters, frames, names, owner, pattern, reports, transport};
use crate::source_context::SourceContext;

/// Complete primitive debug formatter identity, preserving the raw issuer spelling.
const FORMAT:&str="^_RNvXs1g_NtCs_4core3fmtR([bhtu])NtB6_5Debug3fmtCs_(5pico2|12trouble_host|14dashboard_core|16dashboard_config|9const_oid)$";

/// Distinct concrete functions and exact normalized owner inventories.
#[derive(Default)]
pub(super) struct Inventory<'image> {
    /// Address set charged once per distinct code body.
    addresses: BTreeSet<u32>,
    /// Normalized non-formatter configuration identities.
    config: BTreeSet<String>,
    /// All configuration debug identities, including required numeric copies.
    debug: BTreeSet<String>,
    /// Shared adapters accessed by vtables.
    shared: BTreeSet<String>,
    /// Monomorphization owner letters keyed by primitive type.
    owners: BTreeMap<char, char>,
    /// Concrete original primitive formatter symbols, including crate hashes.
    primitives: BTreeMap<char, &'image str>,
}

/// Resolve a recognized normalized primitive `issuer` into its reviewed placement letter.
/// Return the matched layout code.
///
/// A duplicated primitive issuer or an unmeasured helper invalidates the combined frame inventory. See
/// [`current_inventory`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/config.rs).
///
/// # Errors
/// Reject other emitters. A matching frame size alone cannot identify a library.
fn source(issuer: &str) -> Result<char, String> {
    match issuer {
        "5pico2" => Ok('p'),
        "12trouble_host" => Ok('r'),
        "14dashboard_core" => Ok('c'),
        "16dashboard_config" => Ok('d'),
        "9const_oid" => Ok('o'),
        _ => Err("unreviewed primitive issuer".into()),
    }
}

/// Gather every relevant body in `scope`, normalizing only approved suffixes.
/// Return the measured function inventory.
///
/// A duplicated primitive issuer or an unmeasured helper invalidates the combined frame inventory. See
/// [`current_inventory`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/config.rs).
///
/// # Errors
/// Reject missing frame metadata, duplicate names or addresses, wrong Thumb
/// entries, unknown shared adapters and any growth beyond a reviewed limit.
fn inventory<'image>(scope: &Scope<'image>) -> Result<Inventory<'image>, String> {
    let formatter = pattern(FORMAT)?;
    let copy = pattern(r"\.[0-9]+$")?;
    let mut result = Inventory::default();
    for body in scope.elf.functions() {
        let name = body.name.as_str();
        let primitive = owner::primitive(name);
        let mut identity = if contains(name, &["AcquisitionOwner", "8snapshot"]) {
            // The caller already bound this unique raw owner to its state snapshot.
            String::from(names::SNAPSHOT)
        } else {
            scope.normal(name)
        };
        let base = identity.split('.').next().unwrap_or_default();
        let shared = names::SHARED.iter().find(|row| row.0 == base);
        if !primitive && !name.contains("dashboard_config") && !name.contains("9from_utf8") && shared.is_none() {
            continue;
        }
        let address = body.value & !1;
        if address == 0 || body.value & 1 == 0 || !result.addresses.insert(address) {
            return Err("invalid or aliased configuration body".into());
        }
        let frame = scope.frame(body)?;
        if let Some(&(_, expected)) = shared {
            if identity != base || (body.size, frame) != expected || !result.shared.insert(identity) {
                return Err("changed or ambiguous shared config formatter".into());
            }
            continue;
        }
        if primitive {
            let parts = formatter.captures(&identity).ok_or("unreviewed primitive formatter")?;
            let tag = parts
                .get(1)
                .and_then(|item| item.as_str().chars().next())
                .ok_or("missing primitive tag")?;
            let owner = source(parts.get(2).ok_or("missing primitive owner")?.as_str())?;
            let spec = formatters::SPECS
                .iter()
                .find(|entry| entry.tag == tag)
                .ok_or("unknown primitive tag")?;
            if (body.size, frame) != spec.sizes || result.owners.insert(tag, owner).is_some() {
                return Err(format!("changed or duplicate primitive formatter {tag}"));
            }
            let _previous = result.primitives.insert(tag, name);
            continue;
        }
        let entries = if identity.contains("5Debug3fmt") {
            if frame > 112 || identity.rsplit_once('.').is_some_and(|(_, suffix)| suffix == "copy") {
                return Err("invalid config panic formatter".into());
            }
            identity = copy.replace(&identity, ".copy").into_owned();
            &mut result.debug
        } else {
            &mut result.config
        };
        if (identity.contains("13assert_failed") && frame > 32)
            || (identity.contains("13startup_asset6u16_at") && frame > 8)
        {
            return Err("configuration adapter grew beyond reviewed size".into());
        }
        if !entries.insert(identity) {
            return Err("ambiguous config helper".into());
        }
    }
    Ok(result)
}

/// Check `scope` implementation markers independently of the selected `backend` and `bench`.
/// Return success for an exact match.
///
/// A local linked image cannot satisfy captured BLE features or contain an unexplained benchmark workload. See
/// [`captured_recipe_matches_owners`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/config.rs).
///
/// # Errors
/// Reject a benchmark workload, wired service or radio path without its owner.
fn markers(
    scope: &Scope<'_>,
    backend: &str,
    bench: bool,
) -> Result<(), String> {
    if !bench && scope.has(&["10microbench8workload"]) {
        return Err("benchmark workload contradicts missing batch".into());
    }
    if backend != "longan-rx12" && scope.has(&["11diagnostics7service"]) {
        return Err("diagnostic service contradicts missing Longan port".into());
    }
    if backend != "ble-obd"
        && scope
            .elf
            .functions()
            .any(|entry| entry.name.contains("12trouble_host") && !owner::primitive(&entry.name))
    {
        return Err("radio code contradicts missing BLE task".into());
    }
    Ok(())
}

/// Return whether `profile` independently admits the complete archived `owners` tuple.
///
/// The traced local pppc tuple still requires separate publisher and formatter evidence. See
/// [`traced_local_requires_bound_fingerprint`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/current.rs).
fn reviewed(
    profile: &str,
    owners: &str,
) -> bool {
    matches!(
        (profile, owners),
        ("ble-obd", "pcpp" | "dddd" | "dcdd" | "drdd")
            | ("ble-bench", "pcpp" | "pppp" | "prpp")
            | (
                "longan-rx12",
                "dcdc" | "dddd" | "pppc" | "pcpc" | "pppd" | "pcpd" | "dcdd"
            )
            | ("local", "pppd" | "pcpd" | "dcdd" | "dddd")
    )
}

/// Return whether `profile`, `bench` and `owners` require independent emitter evidence.
///
/// The traced local pppc tuple still requires separate publisher and formatter evidence. See
/// [`traced_local_requires_bound_fingerprint`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/current.rs).
fn requires_pair(
    profile: &str,
    bench: bool,
    owners: &str,
) -> bool {
    (!bench || profile == "ble-bench")
        && matches!(
            (profile, owners),
            ("local", "pppc" | "dddc") | ("longan-rx12", "dddc") | ("ble-obd" | "ble-bench", "prpp" | "prpc" | "drdc")
        )
}

/// Return whether `owners` is a reviewed split placement for `backend`, `bench` and `traced`.
///
/// The traced local pppc tuple still requires separate publisher and formatter evidence. See
/// [`traced_local_requires_bound_fingerprint`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/current.rs).
fn placement(
    backend: &str,
    bench: bool,
    traced: bool,
    owners: &str,
) -> bool {
    matches!(
        (backend, bench, traced, owners),
        ("local", false, _, "pppp" | "dddd")
            | ("longan-rx12" | "ble-obd", false, _, "pppp")
            | ("longan-rx12", false, true, "dddd")
            | ("ble-obd", false, true, "prpp" | "drdd")
            | ("ble-obd", true, true, "pppp" | "prpp")
    )
}

/// Return whether the staged renderer's untraced BLE placement requires all
/// formatter fingerprints for `staged`, `backend`, `bench`, `traced` and `owners`.
///
/// The original placement table still applies to archived builds.
fn staged_fingerprint(
    staged: bool,
    backend: &str,
    bench: bool,
    traced: bool,
    owners: &str,
) -> bool {
    staged && backend == "ble-obd" && !bench && !traced && owners == "dodd"
}

/// Pair `scope` with `context`, the raw `snapshot` origin and verified primitive `items`.
/// Return success when the feature selections and linked issuers agree.
///
/// A local linked image cannot satisfy captured BLE features or contain an unexplained benchmark workload. See
/// [`captured_recipe_matches_owners`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/config.rs).
///
/// # Errors
/// Reject mismatched backend, benchmark, telemetry, issuer and code evidence.
/// Unreviewed split placements fail even after independent emitters pass.
fn recipe<'image>(
    scope: &Scope<'image>,
    context: &SourceContext,
    snapshot: &owner::Snapshot<'image>,
    items: &Inventory<'image>,
) -> Result<(), String> {
    let owners: String = "bhtu"
        .chars()
        .map(|tag| items.owners.get(&tag).copied().unwrap_or('?'))
        .collect();
    let backend = owner::backend(scope)?;
    let batch = owner::batch(scope)?;
    let bench = batch.is_some();
    let split = owner::split(scope);
    markers(scope, backend, bench)?;
    let profile = if backend == "ble-obd" && bench {
        "ble-bench"
    } else {
        backend
    };
    let shared = profile == "ble-bench" && owners == "drdd";
    let paired = requires_pair(profile, bench, &owners) || split;
    let (captured, benchmark, traced) = context.dashboard_recipe(shared || paired)?;
    if captured != backend || benchmark != bench {
        return Err("captured features disagree with linked dashboard backend or benchmark".into());
    }
    let mut unknown = false;
    if split {
        let fingerprint = formatters::required(backend, bench, traced, &owners)
            || staged_fingerprint(owner::staged(scope), backend, bench, traced, &owners);
        if fingerprint {
            let _verified = formatters::verify(scope, &items.primitives, true)?;
        }
        if !fingerprint && !placement(backend, bench, traced, &owners) {
            if owners.contains('?') || (owners.contains(['r', 'o']) && backend != "ble-obd") {
                return Err("unreviewed split dashboard formatter placement".into());
            }
            unknown = true;
        }
        if backend != "ble-obd" {
            reports::local(scope, backend, traced)?;
        }
    }
    let radio = if backend == "ble-obd" {
        Some(reports::radio(scope, traced)?)
    } else {
        None
    };
    if let Some(body) = batch {
        scope.boundary(&body.name, (220, 48))?;
        if shared {
            let prefix = body
                .name
                .strip_suffix("5pico29profiling12target_bench5batch")
                .ok_or("benchmark suffix")?;
            let publisher = owner::body(scope, &["5pico25tasks11acquisition16publish_snapshot"])?;
            if publisher.name != format!("{prefix}5pico2{}", owner::PUBLISH) {
                return Err("benchmark and snapshot publisher differ".into());
            }
        }
    }
    let ordinary = profile == "ble-obd" && owners == "pppp";
    if paired || (ordinary && snapshot.module == "12measurements") {
        transport::paired(
            scope,
            snapshot,
            backend,
            &owners,
            batch.map(|entry| entry.name.as_str()),
            radio,
            traced,
        )?;
    }
    if unknown {
        let detail = if formatters::public_workflow() {
            formatters::verify(scope, &items.primitives, false)?
        } else {
            String::new()
        };
        return Err(format!(
            "unreviewed split dashboard formatter placement backend={backend} benchmark={bench} trace={traced} \
             owners={owners} paired=passed{detail}"
        ));
    }
    if !(reviewed(profile, &owners) || ordinary || shared || paired) {
        return Err("unreviewed primitive formatter placement".into());
    }
    Ok(())
}

/// Sum every emitted configuration and formatting frame in `scope`, including
/// siblings. Bind the independent `context` and verified `snapshot` before returning bytes.
///
/// A local linked image cannot satisfy captured BLE features or contain an unexplained benchmark workload. See
/// [`captured_recipe_matches_owners`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/config.rs).
///
/// # Errors
/// Reject any missing or changed inventory, incompatible capture, or oversized total.
pub(super) fn configuration<'image>(
    scope: &Scope<'image>,
    context: &SourceContext,
    snapshot: &owner::Snapshot<'image>,
) -> Result<u32, String> {
    let split = owner::split(scope);
    if split && snapshot.module != "12measurements" {
        return Err("missing split dashboard measurements owner".into());
    }
    let custom = split && owner::custom(scope, snapshot.config)?;
    let (items, total) = checked_frames(scope, custom)?;
    recipe(scope, context, snapshot, &items)?;
    Ok(total)
}

/// Check the exact inventory in `scope`, including an independently verified
/// `custom` header if present. Return identities and cumulative frame bytes.
///
/// A duplicated primitive issuer or an unmeasured helper invalidates the combined frame inventory. See
/// [`current_inventory`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/config.rs).
///
/// # Errors
/// Reject missing, duplicated, changed or oversized frame evidence.
pub(super) fn checked_frames<'image>(
    scope: &Scope<'image>,
    custom: bool,
) -> Result<(Inventory<'image>, u32), String> {
    let items = inventory(scope)?;
    if items.config != names::required(custom) {
        return Err("unreviewed or missing config helpers".into());
    }
    if items.shared.len() != names::SHARED.len() {
        return Err("missing shared config formatter".into());
    }
    if items.primitives.len() != formatters::SPECS.len() {
        return Err("incomplete primitive formatter inventory".into());
    }
    if items.debug.len() != names::DEBUG.len() || names::DEBUG.iter().any(|name| !items.debug.contains(*name)) {
        return Err("unreviewed or missing config formatters".into());
    }
    let _bounded = names::startup(scope)?;
    let total = frames::charge(scope.sizes, &items.addresses)?;
    Ok((items, total))
}

#[cfg(test)]
mod tests {
    //! The traced local exception requires the same positive fingerprint as its verified capture.
    use super::{placement, requires_pair, reviewed, staged_fingerprint};
    use crate::checks::check;
    use crate::dashboard_stack::formatters;

    /// Only the linked staged BLE untraced tuple gets this additional fingerprint requirement.
    ///
    /// # Errors
    /// Return an error if any archived, traced, benchmark, local or mismatched issuer tuple is admitted.
    #[test]
    fn untraced_staged_formatter_scope() -> Result<(), String> {
        check!(staged_fingerprint(true, "ble-obd", false, false, "dodd"));
        check!(!staged_fingerprint(false, "ble-obd", false, false, "dodd"));
        check!(!staged_fingerprint(true, "ble-obd", false, true, "dodd"));
        check!(!staged_fingerprint(true, "ble-obd", true, false, "dodd"));
        check!(!staged_fingerprint(true, "local", false, false, "dodd"));
        check!(!staged_fingerprint(true, "ble-obd", false, false, "doop"));
        Ok(())
    }

    /// Require independent emission and code evidence for the traced Windows demo placement.
    ///
    /// # Errors
    /// Return any accidental extension to untraced or benchmark profiles.
    #[test]
    fn traced_local_requires_bound_fingerprint() -> Result<(), String> {
        check!(!reviewed("local", "pppc"));
        check!(reviewed("longan-rx12", "pppc"));
        check!(requires_pair("local", false, "pppc"));
        check!(!requires_pair("local", true, "pppc"));
        check!(!placement("local", false, true, "pppc"));
        check!(placement("local", false, true, "pppp"));
        check!(formatters::required("local", false, true, "pppc"));
        check!(!formatters::required("local", false, false, "pppc"));
        check!(!formatters::required("local", true, true, "pppc"));
        Ok(())
    }
}
