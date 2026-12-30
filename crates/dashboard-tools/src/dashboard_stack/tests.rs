//! Independent captured symbols, metadata, object bytes and mutation controls.
use alloc::collections::BTreeMap;
use std::path::Path;

use dashboard_config_tools::read_bounded;
use serde::Deserialize;
use serde::de::DeserializeOwned;

use super::{Scope, constructors, contains, frames, publication};
use crate::checks::Checked as _;
use crate::image::Elf;
use crate::image::elf::{Section, Symbol};

mod code;
mod config;
mod logging;
mod wireless;

/// Detached function table and LLVM frames, independent of production admission.
#[derive(Clone)]
struct Capture {
    /// Detached ELF fixture, including synthetic metadata and optional backed bytes.
    elf: Elf,
    /// Thumb-cleared instruction addresses with frame bytes.
    sizes: BTreeMap<u32, u32>,
}
/// File-backed frozen function row.
#[derive(Deserialize)]
struct Entry {
    /// Concrete Rust v0 name.
    name: String,
    /// Thumb-cleared entry.
    address: u32,
    /// Observed frame bytes.
    frame: u32,
}
/// Frozen entries from one linked image.
#[derive(Deserialize)]
struct Rows {
    /// Observed code identities and stack sizes.
    functions: Vec<Entry>,
}

/// Read one tracked JSON fixture by `name`, including only the expected type `Record`.
///
/// # Errors
/// Return any fixture read or type failure.
fn read<Record>(name: &str) -> Result<Record, String>
where
    Record: DeserializeOwned,
{
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../firmware/scripts/fixtures")
        .join(name);
    let bytes = read_bounded(&path, 128 * 1024).checked()?;
    serde_json::from_slice(&bytes).checked()
}

/// Return a synthetic allocated section with fixed `name`, `index`, `address`,
/// `offset` and `size` in bytes and ELF `flags`.
fn section(
    name: &str,
    index: usize,
    address: u32,
    offset: u32,
    size: u32,
    flags: u32,
) -> Section {
    Section {
        name: name.into(),
        index,
        kind: 1,
        flags,
        address,
        offset,
        size,
        link: 0,
        entry_size: 0,
    }
}

impl Capture {
    /// Return an empty metadata fixture.
    const fn new() -> Self {
        Self {
            elf: Elf {
                data: Vec::new(),
                segments: Vec::new(),
                sections: Vec::new(),
                symbols: Vec::new(),
            },
            sizes: BTreeMap::new(),
        }
    }

    /// Load the recorded `name` table. Four-byte stand-ins represent functions whose
    /// code lengths are irrelevant for the specific isolated call-tree test.
    ///
    /// # Errors
    /// Return an unreadable or malformed fixture.
    fn file(name: &str) -> Result<Self, String> {
        let rows: Rows = read(name)?;
        let mut fixture = Self::new();
        for row in rows.functions {
            fixture.add(&row.name, row.address, 4, row.frame);
        }
        Ok(fixture)
    }

    /// Add a function with `name`, Thumb-cleared `address`, byte `width` and `frame` bytes.
    fn add(
        &mut self,
        name: &str,
        address: u32,
        width: u32,
        frame: u32,
    ) {
        self.elf.symbols.push(Symbol {
            name: name.into(),
            value: address | 1,
            size: width,
            info: 2,
            index: 1,
        });
        let _prior = self.sizes.insert(address, frame);
    }

    /// Add a global report object at `slot` with `name` and byte `width`.
    fn report(
        &mut self,
        name: &str,
        slot: u32,
        width: u32,
    ) {
        self.elf.symbols.push(Symbol {
            name: name.into(),
            value: slot,
            size: width,
            info: 17,
            index: 1,
        });
    }

    /// Return the linked metadata view of this fixture.
    ///
    /// # Errors
    /// Report a failure preparing symbol normalization.
    fn scope(&self) -> Result<Scope<'_>, String> { Scope::new(&self.elf, &self.sizes) }

    /// Resolve a required fixture body by its `tokens`.
    /// Return the borrowed test symbol.
    ///
    /// # Errors
    /// Report missing captured names.
    fn body(
        &self,
        tokens: &[&str],
    ) -> Result<&Symbol, String> {
        self.elf
            .functions()
            .find(|row| !row.name.contains("drop_glue") && contains(&row.name, tokens))
            .checked()
    }

    /// Set frame `bytes` for the first function matching `tokens`.
    /// Return success once the fixture is modified.
    ///
    /// # Errors
    /// Reject a missing body or LLVM row.
    fn set(
        &mut self,
        tokens: &[&str],
        bytes: u32,
    ) -> Result<(), String> {
        let address = self.body(tokens)?.value & !1;
        *self.sizes.get_mut(&address).checked()? = bytes;
        Ok(())
    }

    /// Increase the frame matching `tokens` by `bytes`.
    /// Return success after a checked increase.
    ///
    /// # Errors
    /// Reject a missing body, missing frame or overflow.
    fn grow(
        &mut self,
        tokens: &[&str],
        bytes: u32,
    ) -> Result<(), String> {
        let address = self.body(tokens)?.value & !1;
        let size = self.sizes.get_mut(&address).checked()?;
        *size = size.checked_add(bytes).checked()?;
        Ok(())
    }

    /// Remove the named `body` from the detached symbol table.
    fn omit(
        &mut self,
        body: &Symbol,
    ) {
        self.elf.symbols.retain(|entry| entry.name != body.name);
    }

    /// Remove only the frame row for `body`.
    ///
    /// # Errors
    /// Return an error if the starting metadata was already absent.
    fn unmeasure(
        &mut self,
        body: &Symbol,
    ) -> Result<(), String> {
        let _frame = self.sizes.remove(&(body.value & !1)).checked()?;
        Ok(())
    }
}

use super::{FrameBounds, budgets};
use crate::checks::{check, check_eq};
/// Test the exact existing margins and reject overflow or one-byte growth.
///
/// # Errors
/// Return the failed comparison at either core's limit.
#[test]
fn reserves() -> Result<(), String> {
    let bounds = FrameBounds {
        boot: 56 * 1024,
        dashboard: 56 * 1024,
        radio: Some(56 * 1024),
        constructor: 28 * 1024,
        runtime: 28 * 1024,
    };
    let record = budgets(bounds, 64 * 1024)?;
    check_eq!(record.core1_bytes, 32 * 1024);
    for changed in [
        FrameBounds {
            boot: 56 * 1024 + 1,
            ..bounds
        },
        FrameBounds {
            dashboard: 56 * 1024 + 1,
            ..bounds
        },
        FrameBounds {
            radio: Some(56 * 1024 + 1),
            ..bounds
        },
        FrameBounds {
            runtime: 28 * 1024 + 1,
            ..bounds
        },
    ] {
        check!(budgets(changed, 64 * 1024).is_err());
    }
    let legacy = FrameBounds {
        boot: 50_344,
        constructor: 25_456,
        runtime: 10_056,
        dashboard: 30_000,
        radio: None,
    };
    let ordinary = budgets(legacy, 68_648)?;
    let serialized = serde_json::to_value(&ordinary).checked()?;
    check!(serialized.get("bounds").checked()?.get("radio").is_none());
    for constructor in [38_576 + 1024, 22_528 + 31_808 + 1024, 5400 + 31_520 + 1024] {
        check!(budgets(FrameBounds { constructor, ..legacy }, 68_648).is_err());
    }
    check!(budgets(FrameBounds { boot: 87_124, ..legacy }, 68_648).is_err());
    check!(budgets(bounds, 64 * 1024 - 1).is_err());
    check!(
        budgets(
            FrameBounds {
                boot: u32::MAX,
                ..bounds
            },
            u32::MAX
        )
        .is_err()
    );
    check!(
        budgets(
            FrameBounds {
                constructor: 28 * 1024 + 1,
                ..bounds
            },
            u32::MAX
        )
        .is_err()
    );
    Ok(())
}

/// Count task bodies and publication storage by address, even when a poll delegates.
///
/// # Errors
/// Return an unexpected count or a missed missing or ambiguous boundary.
#[test]
fn outlined_publication_and_tasks() -> Result<(), String> {
    let mut capture = Capture::new();
    capture.add("TaskStorage_dashboard_task_4poll", 100, 4, 16);
    capture.add("dashboard_task_body", 200, 4, 17_936);
    capture.add("dashboard_task_alias", 200, 4, 17_936);
    capture.add("dashboard_task_write_in_place", 300, 4, 64);
    check_eq!(
        frames::task(&capture.elf, &capture.sizes, "dashboard_task")?,
        17_952_u32
    );
    let _frame = capture.sizes.remove(&200).checked()?;
    check!(frames::task(&capture.elf, &capture.sizes, "dashboard_task").is_err());
    let mut split = Capture::new();
    split.add("pico2_tasks_acquisition_publish_snapshot", 0x100, 4, 100);
    split.add("AcquisitionOwner_8snapshot", 0x200, 4, 8);
    split.add("AcquisitionState_8snapshot", 0x300, 4, 4000);
    split.add("SensorState_22snapshot_with_identity", 0x400, 4, 168);
    split.add("Session_8snapshot", 0x500, 4, 16);
    split.add("Vehicle_8snapshot", 0x500, 4, 16);
    check_eq!(publication(&split.scope()?)?, 4292_u32);
    for body in split.elf.functions() {
        let mut bad = split.clone();
        bad.unmeasure(body)?;
        check!(publication(&bad.scope()?).is_err());
    }
    for body in split.elf.functions().take(3) {
        let mut missing = split.clone();
        missing.omit(body);
        check!(publication(&missing.scope()?).is_err());
        let mut ambiguous = split.clone();
        ambiguous.add(&format!("{}_other", body.name), 0x600, 4, 8);
        check!(publication(&ambiguous.scope()?).is_err());
    }
    let mut earlier = Capture::new();
    earlier.add("pico2_tasks_acquisition_publish_snapshot", 0x100, 4, 3792);
    earlier.add("AcquisitionModel_8snapshot", 0x200, 4, 4400);
    earlier.add("SensorState_22snapshot_with_identity", 0x300, 4, 168);
    check_eq!(publication(&earlier.scope()?)?, 8360_u32);
    Ok(())
}

/// Every emitted owner, policy, variant and source constructor must contribute its own frame.
///
/// # Errors
/// Return unexpected accounting or an accepted missing constructor size.
#[test]
fn constructor_children() -> Result<(), String> {
    let mut capture = Capture::new();
    let names = [
        "pico2_configured_vehicle",
        "pico2_configured_model",
        "AcquisitionOwner_with_configuration",
        "AcquisitionState_with_policy",
        "RuleEngineState_3new",
        "Session_new_inner",
        "AcquisitionOwner_session_base",
        "AcquisitionOwner_initialize_for_session",
        "AcquisitionOwner_configured_sources",
        "AcquisitionOwner_initialize_bound_policy",
        "RuleEngineState_initialize_bound_policy",
        "PreparedSession_construction_base",
        "Session_initialize_measurements",
        "AcquisitionState_4base",
        "PreparedVehicle_16assemble_variant_const_true",
        "PreparedVehicle_16assemble_variant_const_false",
        "PreparedSession_16assemble_variant_const_true",
        "OriginIssuer_5issue",
        "dashboard_config_7catalog_14resolve_source",
        "dashboard_config_7catalog_10definition",
        "PreparedSession_8assemble",
        "PreparedVehicle_8assemble",
        "Vehicle_13prepare_inner",
    ];
    for (address, name) in (0x1000_u32..).step_by(4).zip(names) {
        capture.add(name, address, 4, 32);
    }
    capture.add("Vehicle_configured_alias", 0x1000, 4, 32);
    check_eq!(constructors(&capture.scope()?)?, 736_u32);
    for body in capture.elf.functions() {
        let mut changed = capture.clone();
        changed.grow(&[&body.name], 32)?;
        check_eq!(constructors(&changed.scope()?)?, 768_u32);
        changed.unmeasure(body)?;
        check!(constructors(&changed.scope()?).is_err());
    }
    Ok(())
}
