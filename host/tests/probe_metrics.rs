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
#![deny(clippy::print_stderr, clippy::print_stdout, unsafe_code)]
//! Production telemetry lock and poll path with deterministic synthetic RAM/SP inputs.
//! No host address is interpreted as hardware memory or used for flash admission.

extern crate self as dashboard_pico2;

/// Fixed test observations in bytes, independent of linker and host addresses.
pub mod memory {
    /// Synthetic linker totals consumed by the same initialization as firmware.
    pub(crate) struct MemoryStats {
        /// Synthetic static allocation in bytes.
        pub static_ram: u32,
        /// Synthetic main RAM in bytes.
        pub ram_total: u32,
    }
    impl MemoryStats {
        /// Return the known 400 KiB fixture out of 512 KiB.
        pub(crate) const fn collect() -> Self {
            Self {
                static_ram: 409_600,
                ram_total: 0x0008_0000,
            }
        }
    }
    /// Return the synthetic core0 top so a zero-byte sample is valid.
    pub(crate) const fn stack_pointer() -> u32 { 0x2008_0000 }
}

#[path = "../../firmware/ble-probe/src/metrics.rs"]
pub mod metrics;
#[cfg(test)]
mod tests {
    //! Drive the synthetic stack and telemetry poll path without MMIO.
    use core::future::ready;
    use std::panic::catch_unwind;

    use super::metrics;

    /// Exercise actual task polling and paired publication. Core0 has a known
    /// empty-stack observation. The overflowed core1 interval stays unavailable.
    ///
    /// # Panics
    /// Panics if paired observations are inconsistent, the clock reverses or a stack observation is invented.
    #[test]
    fn polling_and_completion_share_one_coherent_observation() {
        use dashboard_core::discovery::{MemoryUse, ProbeDiagnostics};

        metrics::init((0x2007_0000, 0x2008_0000), u32::MAX - 10, 32);
        let mut data = ProbeDiagnostics::default();
        let before = metrics::snapshot_into(&mut data);
        assert_eq!(data.stacks, [None, None]);
        assert_eq!(
            data.ram,
            Some(MemoryUse {
                used: 409_600,
                total: 0x0008_0000
            })
        );
        // Use the same test and lock as the successful polls to rule out
        // interference from another test with the process-wide telemetry.
        for invalid in [2, usize::MAX] {
            let failed = catch_unwind(|| embassy_futures::block_on(metrics::measure(invalid, ready(()))));
            assert!(failed.is_err(), "unexpected telemetry lane {invalid}");
            let rejected = metrics::snapshot_into(&mut data);
            assert_eq!(rejected.completed, before.completed, "invalid poll completed a frame");
            assert_eq!(data.stacks, [None, None], "invalid core updated a stack");
        }
        for index in 0..2 {
            let work = metrics::measure(index, ready(index));
            assert_eq!(embassy_futures::block_on(work), index);
        }
        metrics::frame_completed();
        let after = metrics::snapshot_into(&mut data);
        assert_eq!(after.completed, before.completed.wrapping_add(1));
        assert_eq!(after.completed, metrics::completed());
        assert!(after.at_us >= before.at_us, "completion clock reversed");
        assert_eq!(
            data.stacks,
            [
                Some(MemoryUse {
                    used: 0,
                    total: 0x0001_0000
                }),
                None
            ]
        );
    }
}
