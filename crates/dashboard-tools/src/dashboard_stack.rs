//! Conservative stack admission for reviewed RP2350 dashboard call paths.
//!
//! Every charge is in bytes. Distinct emitted bodies on a resident path count
//! once. The existing per-core reserves remain independent of child allowances.
//! See `docs/configurator/configuration-storage.md` for the reviewed assumptions.
//! This metadata cannot establish recursion bounds or physical high-water marks.
use alloc::collections::{BTreeMap, BTreeSet};

use regex::Regex;
use serde::Serialize;

use crate::frames;
use crate::image::Elf;
use crate::image::elf::Symbol;
use crate::source_context::SourceContext;
mod current;
mod formatters;
mod legacy;
mod names;
mod owner;
mod radio;
mod reports;
#[cfg(test)]
mod tests;
mod transport;

/// ELF and frame metadata from the same immutable snapshot, with a Rust v0 normalizer.
struct Scope<'image> {
    /// Parsed little-endian ARM executable.
    elf: &'image Elf,
    /// Stack bytes indexed by Thumb-cleared instruction address.
    sizes: &'image BTreeMap<u32, u32>,
    /// Normalizes only crate disambiguators, preserving every module and method.
    crates: Regex,
}

impl<'image> Scope<'image> {
    /// Pair an `elf` with its LLVM frame `sizes` and prepare bounded name matching.
    /// Return the paired lookup scope.
    ///
    /// Removing one measured helper or duplicating a normalized name must invalidate the December inventory. See
    /// [`current_inventory`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/config.rs).
    ///
    /// # Errors
    /// Report a failure compiling the fixed crate pattern.
    fn new(
        elf: &'image Elf,
        sizes: &'image BTreeMap<u32, u32>,
    ) -> Result<Self, String> {
        Ok(Self {
            elf,
            sizes,
            crates: pattern("Cs[A-Za-z0-9]+_")?,
        })
    }

    /// Return the normalized Rust v0 `name`, erasing only crate disambiguators.
    ///
    /// Removing one measured helper or duplicating a normalized name must invalidate the December inventory. See
    /// [`current_inventory`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/config.rs).
    fn normal(
        &self,
        name: &str,
    ) -> String {
        self.crates.replace_all(name, "Cs_").into_owned()
    }

    /// Test whether any emitted function contains all of `tokens`.
    /// Return true on a complete match.
    ///
    /// An extra benchmark workload cannot appear without the matching captured feature. See
    /// [`captured_recipe_matches_owners`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/config.rs).
    fn has(
        &self,
        tokens: &[&str],
    ) -> bool {
        self.elf.functions().any(|body| contains(&body.name, tokens))
    }

    /// Resolve `body` to its emitted stack bytes using the Thumb-cleared address.
    /// Return its recorded frame size, including a valid zero.
    ///
    /// Removing one measured helper or duplicating a normalized name must invalidate the December inventory. See
    /// [`current_inventory`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/config.rs).
    ///
    /// # Errors
    /// Reject a missing LLVM entry, distinguishing it from an explicit zero.
    fn frame(
        &self,
        body: &Symbol,
    ) -> Result<u32, String> {
        self.sizes
            .get(&(body.value & !1))
            .copied()
            .ok_or_else(|| format!("missing frame at 0x{:08x}", body.value & !1))
    }

    /// Require one concrete `name` with the reviewed `expected` code and frame sizes in bytes.
    /// Return success only for a matching Thumb body.
    ///
    /// A local emitter set must bind the exact publisher and conversion function before the formatter check. See
    /// [`emitter_and_transport_ownership`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/transport.rs).
    ///
    /// # Errors
    /// Reject missing, ambiguous or non-Thumb entries and changed lengths.
    fn boundary(
        &self,
        name: &str,
        expected: (u32, u32),
    ) -> Result<(), String> {
        let body = self.elf.function(name)?;
        if body.value <= 1 || body.value & 1 == 0 || (body.size, self.frame(body)?) != expected {
            return Err(format!("changed formatter boundary at 0x{:08x}", body.value));
        }
        Ok(())
    }

    /// Return the unique normalized address matching all `tokens`, optionally excluding
    /// compiler drop glue when `skip_drop` is set. Aliases may share a frame.
    ///
    /// Losing the size or identity of an archived child must invalidate the parent charge. See
    /// [`slot_boundaries`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/config.rs).
    ///
    /// # Errors
    /// Reject absent or ambiguous bodies, or an address without emitted metadata.
    fn select(
        &self,
        tokens: &[&str],
        skip_drop: bool,
    ) -> Result<u32, String> {
        let addresses: BTreeSet<_> = self
            .elf
            .functions()
            .filter(|body| (!skip_drop || !body.name.contains("drop_glue")) && contains(&body.name, tokens))
            .map(|body| body.value & !1)
            .collect();
        let address = only(addresses.into_iter())
            .ok_or_else(|| format!("missing or ambiguous stack path {}", tokens.join(" + ")))?;
        if !self.sizes.contains_key(&address) {
            return Err(format!("missing frame for {}", tokens.join(" + ")));
        }
        Ok(address)
    }

    /// Select the heaviest complete path from `parent` and the sibling `children`.
    /// Include each address once per candidate. Earlier siblings win equal weights.
    /// Return its deduplicated instruction addresses.
    ///
    /// Losing the size or identity of an archived child must invalidate the parent charge. See
    /// [`slot_boundaries`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/config.rs).
    ///
    /// # Errors
    /// Reject absent metadata or an overflowing path total.
    fn branch(
        &self,
        parent: &BTreeSet<u32>,
        children: &[BTreeSet<u32>],
    ) -> Result<BTreeSet<u32>, String> {
        let mut best = None;
        let mut highest = 0;
        for child in children {
            let path = parent | child;
            let bytes = frames::charge(self.sizes, &path)?;
            if best.is_none() || bytes > highest {
                highest = bytes;
                best = Some(path);
            }
        }
        Ok(best.unwrap_or_else(|| parent.clone()))
    }
}

/// Compile an internal `expression` for exact and bounded matching.
///
/// Removing one measured helper or duplicating a normalized name must invalidate the December inventory. See
/// [`current_inventory`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/config.rs).
///
/// # Errors
/// Return the regex compiler diagnostic if the reviewed pattern is invalid.
fn pattern(expression: &str) -> Result<Regex, String> { Regex::new(expression).map_err(|error| error.to_string()) }

/// Require all literal `tokens` in the same `name`, regardless of occurrence order.
/// Return true only for the complete conjunction.
///
/// A local emitter set must bind the exact publisher and conversion function before the formatter check. See
/// [`emitter_and_transport_ownership`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/transport.rs).
fn contains(
    name: &str,
    tokens: &[&str],
) -> bool {
    tokens.iter().all(|token| name.contains(token))
}

/// Test whether at least one of the literal `tokens` appears in `name`.
/// Return false for an empty selection.
///
/// An extra benchmark workload cannot appear without the matching captured feature. See
/// [`captured_recipe_matches_owners`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/config.rs).
fn any(
    name: &str,
    tokens: &[&str],
) -> bool {
    tokens.iter().any(|token| name.contains(token))
}

/// Return the only item of `entries`, or no value for an absent or ambiguous result.
///
/// A local emitter set must bind the exact publisher and conversion function before the formatter check. See
/// [`emitter_and_transport_ownership`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/transport.rs).
fn only<Entries>(mut entries: Entries) -> Option<Entries::Item>
where
    Entries: Iterator,
{
    let first = entries.next()?;
    entries.next().is_none().then_some(first)
}

/// Add resident frame byte counts in `terms` without saturating evidence.
/// Return the checked total in bytes.
///
/// One byte of extra demand at either reserve floor must reject the path. See
/// [`reserves`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests.rs).
///
/// # Errors
/// Reject totals outside the unsigned 32-bit record.
fn sum(terms: &[u32]) -> Result<u32, String> {
    terms.iter().try_fold(0_u32, |total, part| {
        total.checked_add(*part).ok_or_else(|| "stack path overflow".into())
    })
}

/// Schema 1 receipt for named frame estimates and the independent byte reserves.
#[derive(Debug, Serialize)]
pub(crate) struct FrameRecord {
    /// Conservative path totals in bytes.
    pub bounds: FrameBounds,
    /// Unavailable to named paths on core 0, in bytes.
    pub core0_reserve: u32,
    /// Fixed core 1 allocation in bytes.
    pub core1_bytes: u32,
    /// Unavailable to named paths on core 1, in bytes.
    pub core1_reserve: u32,
    /// Fixed scope identifier for this evidence.
    pub method: &'static str,
    /// Receipt version, currently 1.
    pub schema: u8,
}

/// Distinct resident paths. Core 1 construction and runtime occur on different polls.
#[derive(Clone, Copy, Debug, Serialize)]
pub(crate) struct FrameBounds {
    /// Core 0 boot poll and configuration path in bytes.
    pub boot: u32,
    /// Core 1 acquisition and initialization in bytes.
    pub constructor: u32,
    /// Core 0 draw and presentation path in bytes.
    pub dashboard: u32,
    /// Core 0 radio poll in bytes, absent for images without a radio task.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub radio: Option<u32>,
    /// Core 1 acquisition and snapshot path in bytes.
    pub runtime: u32,
}

/// Check `bounds` against available core 0 `headroom` and the fixed core 1 allocation.
/// Both units are bytes. Return the complete conservative schema 1 record.
///
/// One byte of extra demand at either reserve floor must reject the path. See
/// [`reserves`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests.rs).
///
/// # Errors
/// Reject an overflowing sum or a path consuming either reserved margin.
fn budgets(
    bounds: FrameBounds,
    headroom: u32,
) -> Result<FrameRecord, String> {
    let record = FrameRecord {
        bounds,
        core0_reserve: 8192,
        core1_bytes: 32 * 1024,
        core1_reserve: 4096,
        method: "conservative_named_frames_v1",
        schema: 1,
    };
    for (name, bytes) in [
        ("boot", Some(bounds.boot)),
        ("dashboard", Some(bounds.dashboard)),
        ("radio", bounds.radio),
    ] {
        if let Some(value) = bytes
            && sum(&[value, record.core0_reserve])? > headroom
        {
            return Err(format!("{name} stack path lacks 8 KiB reserve"));
        }
    }
    for (name, bytes) in [("constructor", bounds.constructor), ("runtime", bounds.runtime)] {
        if sum(&[bytes, record.core1_reserve])? > record.core1_bytes {
            return Err(format!("core1 {name} stack lacks 4 KiB reserve"));
        }
    }
    Ok(record)
}

/// Charge one address per publication boundary and all outlined descendants from `scope`.
/// Return the combined stack cost in bytes.
///
/// Distinct publication helpers count even if the poll delegates its work. See
/// [`outlined_publication_and_tasks`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests.rs).
///
/// # Errors
/// Reject missing or ambiguous publisher and snapshot boundaries, missing metadata or overflow.
fn publication(scope: &Scope<'_>) -> Result<u32, String> {
    let split = scope.has(&["AcquisitionOwner"]) || scope.has(&["AcquisitionState"]);
    let mut addresses = BTreeSet::from([scope.select(&["pico2", "publish_snapshot"], false)?]);
    let required: &[&str] = if split {
        &["AcquisitionOwner", "AcquisitionState"]
    } else {
        &["AcquisitionModel"]
    };
    for owner in required {
        let _added = addresses.insert(scope.select(&[owner, "8snapshot"], false)?);
    }
    addresses.extend(
        scope
            .elf
            .functions()
            .filter(|body| {
                any(
                    &body.name,
                    &[
                        "AcquisitionModel",
                        "AcquisitionOwner",
                        "AcquisitionState",
                        "Session",
                        "Vehicle",
                        "SensorState",
                    ],
                ) && any(&body.name, &["8snapshot", "tracked_snapshot", "snapshot_with_identity"])
            })
            .map(|body| body.value & !1),
    );
    frames::charge(scope.sizes, &addresses)
}

/// Sum every emitted constructor, policy and storage helper from `scope`, once per address.
/// Return the combined constructor stack bytes.
///
/// Every emitted policy or storage constructor adds its measured frame once. See
/// [`constructor_children`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests.rs).
///
/// # Errors
/// Reject a missing frame or an overflowing sum.
fn constructors(scope: &Scope<'_>) -> Result<u32, String> {
    let addresses = scope
        .elf
        .functions()
        .filter(|body| {
            let name = body.name.as_str();
            any(name, &["configured_vehicle", "configured_model"])
                || contains(name, &["OriginIssuer", "5issue"])
                || (contains(name, &["dashboard_config", "7catalog"])
                    && any(name, &["14resolve_source", "10definition"]))
                || contains(name, &["PreparedSession", "8assemble"])
                || (name.contains("Vehicle") && any(name, &["8assemble", "13prepare_inner"]))
                || (any(
                    name,
                    &[
                        "AcquisitionModel",
                        "AcquisitionOwner",
                        "AcquisitionState",
                        "Session",
                        "Vehicle",
                        "RuleEngine",
                        "RuleEngineState",
                    ],
                ) && any(
                    name,
                    &[
                        "new_inner",
                        "with_policy",
                        "assemble_variant",
                        "session_base",
                        "construction_base",
                        "initialize_for_session",
                        "initialize_bound_policy",
                        "initialize_measurements",
                        "4base",
                        "with_configuration",
                        "configured",
                        "legacy",
                        "3new",
                    ],
                ))
        })
        .map(|body| body.value & !1)
        .collect();
    frames::charge(scope.sizes, &addresses)
}

/// Evaluate `elf` against its paired `context` and available core 0 `headroom` in bytes.
/// Return conservative named path totals and reserves, separate from instruction research.
///
/// Changing the ELF after capture must stop the admission check before any stack charge. See
/// [`captured_recipe_matches_owners`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/config.rs).
///
/// # Errors
/// Reject stale source context, unreviewed shapes, missing metadata, overflow and insufficient reserves.
pub(crate) fn check(
    elf: &Elf,
    headroom: u32,
    context: &SourceContext,
) -> Result<FrameRecord, String> {
    context.validate(elf)?;
    let sizes = frames::read(elf)?;
    let scope = Scope::new(elf, &sizes)?;
    let modern = scope.has(&["15ValidatedConfig12validate_ref"]) || scope.has(&["8validate18thresholds_ordered"]);
    let split = owner::split(&scope);
    let config = if modern {
        owner::text(&scope, false)?;
        reports::benchmark(&scope)?;
        let snapshot = owner::snapshot(&scope)?;
        let marker = b"pub mod runtime;";
        if split != context.main_rs().windows(marker.len()).any(|window| window == marker) {
            return Err("dashboard ownership disagrees with source".into());
        }
        current::configuration(&scope, context, &snapshot)?
    } else {
        if split {
            return Err("missing split dashboard validator".into());
        }
        legacy::configuration(&scope)?
    };
    let (render, launch) = if split { owner::extra(&scope)? } else { (0, 0) };
    let boot = frames::task(elf, &sizes, "embassy_main_task")?;
    let dashboard = frames::task(elf, &sizes, "dashboard_task_task")?;
    let acquisition = sum(&[frames::task(elf, &sizes, "acquisition_task_task")?, launch])?;
    let init = scope.select(&["view_config", "initialize"], false)?;
    let initializer = *sizes.get(&init).ok_or("missing initializer frame")?;
    // Resident executor, builtins and panic children retain the reviewed 1024-byte allowance.
    // The vehicle path reserves 8192 for other synchronous children, drawing reserves 16384.
    let bounds = FrameBounds {
        boot: sum(&[boot, initializer, config, 1024])?,
        constructor: sum(&[acquisition, constructors(&scope)?, 1024])?,
        runtime: sum(&[acquisition, sum(&[publication(&scope)?, 1024])?.max(8192)])?,
        dashboard: sum(&[dashboard, render, 16 * 1024])?,
        radio: radio::poll(&scope)?,
    };
    budgets(bounds, headroom)
}
