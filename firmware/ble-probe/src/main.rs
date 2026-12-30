#![feature(
    marked_unchecked_type_aliases,
    multiple_supertrait_upcastable,
    must_not_suspend,
    non_exhaustive_omitted_patterns_lint,
    strict_provenance_lints,
    supertrait_item_shadowing,
    unqualified_local_imports
)]
#![cfg_attr(doc, feature(rustdoc_missing_doc_code_examples))]
#![cfg_attr(doc, deny(rustdoc::missing_doc_code_examples))]
#![doc(test(attr(deny(warnings))))]
#![deny(clippy::print_stderr, clippy::print_stdout)]
//! Standard-only standalone BLE probe entrypoint, independent of package features.
//!
//! Core0 owns hardware, radio, read-only USB export and capture flash; core1 owns
//! the catalogue and rendering. Two affine framebuffers and bounded revision-tagged
//! messages cross cores. Connections require selected-peer inspection; no ECU polling.
#![no_std]
#![no_main]

/// Emit a single defmt record, matching this binary's enabled filter levels.
/// The logger retains its original call-site module path, severity and arguments.
macro_rules! probe_log {
    (error, $($argument:tt)*) => {{
        // CLIPPY-LOCAL L011 — Defmt guards the module path before indexing.
        #[cfg_attr(filter_ble_probe_error, expect(clippy::missing_asserts_for_indexing, reason = "The generated defmt path check first bounds the prefix"))]
        {
            defmt::error!($($argument)*);
        }
    }};
    (warn, $($argument:tt)*) => {{
        // CLIPPY-LOCAL L012 — Defmt guards the module path before indexing.
        #[cfg_attr(filter_ble_probe_warn, expect(clippy::missing_asserts_for_indexing, reason = "The generated defmt path check first bounds the prefix"))]
        {
            defmt::warn!($($argument)*);
        }
    }};
    (info, $($argument:tt)*) => {{
        // CLIPPY-LOCAL L013 — Defmt guards the module path before indexing.
        #[cfg_attr(filter_ble_probe_info, expect(clippy::missing_asserts_for_indexing, reason = "The generated defmt path check first bounds the prefix"))]
        {
            defmt::info!($($argument)*);
        }
    }};
}

include!("application.rs");
use defmt_rtt as _;
use panic_probe as _;

/// Fixed standard labels and image marker, paired with the standard inspector below.
const TOOL_KIND: ToolKind = ToolKind::StandardProbe;

/// Publishes the standard inspector's disconnect evidence before its terminal event.
pub mod standard_cleanup;
/// Fixed standard inspection entrypoint, independent of package feature unification.
pub mod standard_radio;
use self::standard_radio::inspect_peer as inspect_selected_peer;

#[unsafe(link_section = ".bi_entries")]
#[used]
/// Read-only picotool identity/build metadata for the standard discovery image.
static INFO: [binary_info::EntryAddr; 4] = [
    binary_info::rp_program_name!(c"pico2w-ble-probe"),
    binary_info::rp_program_description!(c"BLE discovery and manual read-only GATT inspection"),
    binary_info::rp_cargo_version!(),
    binary_info::rp_program_build_attribute!(),
];

#[used]
#[unsafe(no_mangle)]
#[unsafe(link_section = ".probe_tool")]
/// Linked utility discriminator: zero is the standard-only probe, regardless of features.
pub static BLE_PROBE_TOOL_KIND: u8 = TOOL_KIND.discriminator();

// CLIPPY-LOCAL P001 — Only the boot executor starts standard probe owners.
#[expect(
    clippy::future_not_send,
    reason = "The standard probe boots with the local core0 Embassy Spawner"
)]
/// Starts this image on the core0 thread executor.
mod boot {
    use super::{Spawner, run};

    #[embassy_executor::main]
    /// Starts shared owners with `spawner` and the fixed standard-only policy.
    /// Returns after initialization; shared owners run indefinitely. Panics if the
    /// one-time hardware/task initialization fails. Never selects identity by feature.
    async fn main(spawner: Spawner) { run(spawner); }
}
