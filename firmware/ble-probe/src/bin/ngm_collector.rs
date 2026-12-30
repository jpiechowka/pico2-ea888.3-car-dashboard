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
//! Explicit NGM research image: adapter-only Inspect and separately confirmed fixed ECU reads.
//! No startup probing, ECU writes, unlock, session changes, generic commands or automatic retries.
#![no_std]
#![no_main]

/// Emit a single defmt record, matching this binary's enabled filter levels.
/// The logger retains its original call-site module path, severity and arguments.
macro_rules! probe_log {
    (error, $($argument:tt)*) => {{
        // CLIPPY-LOCAL L017 — Defmt guards the module path before indexing.
        #[cfg_attr(filter_ngm_collector_error, expect(clippy::missing_asserts_for_indexing, reason = "The generated defmt path check first bounds the prefix"))]
        {
            defmt::error!($($argument)*);
        }
    }};
    (warn, $($argument:tt)*) => {{
        // CLIPPY-LOCAL L018 — Defmt guards the module path before indexing.
        #[cfg_attr(filter_ngm_collector_warn, expect(clippy::missing_asserts_for_indexing, reason = "The generated defmt path check first bounds the prefix"))]
        {
            defmt::warn!($($argument)*);
        }
    }};
    (info, $($argument:tt)*) => {{
        // CLIPPY-LOCAL L019 — Defmt guards the module path before indexing.
        #[cfg_attr(filter_ngm_collector_info, expect(clippy::missing_asserts_for_indexing, reason = "The generated defmt path check first bounds the prefix"))]
        {
            defmt::info!($($argument)*);
        }
    }};
}

include!("../application.rs");
include!("../ngm_modules.rs");
use defmt_rtt as _;
use panic_probe as _;

/// Fixed collector identity; enabling its feature cannot change another binary's policy.
const TOOL_KIND: ToolKind = ToolKind::NgmCollector;

/// Shared selected-peer owner; only an explicit Collect action may enter the read sub-session.
use self::identity_radio::inspect_peer as inspect_selected_peer;

#[unsafe(link_section = ".bi_entries")]
#[used]
/// Read-only image metadata; not adapter/ECU qualification or authority from a saved capture.
static INFO: [binary_info::EntryAddr; 4] = [
    binary_info::rp_program_name!(c"pico2w-ngm-collector"),
    binary_info::rp_program_description!(c"Manual NGM INFO and separately confirmed fixed ECU reads"),
    binary_info::rp_cargo_version!(),
    binary_info::rp_program_build_attribute!(),
];

#[used]
#[unsafe(no_mangle)]
#[unsafe(link_section = ".probe_tool")]
/// Linked discriminator 2 identifies the only image that accepts confirmed Collect requests.
pub static BLE_PROBE_TOOL_KIND: u8 = TOOL_KIND.discriminator();

// CLIPPY-LOCAL P003 — Only the boot executor starts collector owners.
#[expect(
    clippy::future_not_send,
    reason = "The collector boots with the local core0 Embassy Spawner"
)]
/// Starts this image on the core0 thread executor.
mod boot {
    use super::{Spawner, run};

    #[embassy_executor::main]
    /// Initializes owners using `spawner`; boot scans only. Returns after owner launch.
    /// Shared initialization panics on invalid hardware ownership or missing image feature.
    async fn main(spawner: Spawner) { run(spawner); }
}
