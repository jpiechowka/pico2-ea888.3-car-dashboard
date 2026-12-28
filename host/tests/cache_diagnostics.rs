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
//! Cache identity exhaustion reporting and non-reuse across sources, channels and resets.
/// Actual firmware one-shot reporting adapter compiled on the host.
#[path = "../../firmware/pico2/src/cache_reporting.rs"]
pub mod firmware_reporting;

#[cfg(test)]
mod tests {
    //! Track reporting across independent cache lifetimes and sink failures.
    use dashboard_host_validation::acquisition::{AcquisitionModel, DashboardSnapshot};
    use dashboard_host_validation::cache_diagnostics::{
        CacheExhaustionCause as Cause,
        CacheExhaustionSeen,
        CacheExhaustionStatus as Status,
    };
    use dashboard_host_validation::view_config::Channel;

    use super::firmware_reporting;

    /// Each cause consumes one reporting opportunity across acquisition replacement/reset until reporter restart.
    ///
    /// # Panics
    /// Fails if a failed log sink causes duplicate reports.
    #[test]
    fn reporting_lifetime_consumes_failed_sink_attempts_once_per_cause() {
        let mut seen = CacheExhaustionSeen::default();
        let mut calls = Vec::new();
        for _ in 0_i32..3_i32 {
            for cause in seen
                .observe(DashboardSnapshot::EMPTY.cache_exhaustion_status())
                .causes()
            {
                calls.push(cause);
            }
        }
        assert_eq!(calls.len(), 0, "fresh publications have no faults");
        for cause in [
            Cause::ConfigIssuer,
            Cause::AcquisitionIssuer,
            Cause::GraphRevision(Channel::Egt),
            Cause::GraphRevision(Channel::Oil),
        ] {
            for _ in 0_i32..3_i32 {
                firmware_reporting::report(&mut seen, Status::from_cause(cause), |new| calls.push(new));
                let mut replacement = AcquisitionModel::demo();
                assert!(replacement.reset_statistics(1));
                assert_eq!(
                    seen.observe(replacement.snapshot().cache_exhaustion_status())
                        .causes()
                        .count(),
                    0
                );
            }
        }
        assert_eq!(calls.len(), 4);
        let mut restart = CacheExhaustionSeen::default();
        assert_eq!(
            restart
                .observe(Status::from_cause(Cause::ConfigIssuer))
                .causes()
                .count(),
            1
        );
    }

    /// Equal values never alias independent source/channel histories; duplicate ingestion preserves identity and reset
    /// changes it.
    ///
    /// # Panics
    /// Fails if a new cache lifetime inherits an earlier generation.
    #[test]
    fn independent_origins_and_reset_do_not_reuse_graph_identity() {
        let mut first = AcquisitionModel::demo();
        let mut second = AcquisitionModel::demo();
        assert!(first.ingest_batch([1.0; 8], 0));
        assert!(second.ingest_batch([2.0; 8], 0));
        assert!(first.ingest_batch([3.0; 8], 2_000));
        assert!(second.ingest_batch([3.0; 8], 2_000));
        let first_frame = first.snapshot();
        let second_frame = second.snapshot();
        assert_ne!(
            first_frame.sensors()[0].graph_cache_identity(),
            second_frame.sensors()[0].graph_cache_identity()
        );
        assert_ne!(
            first_frame.sensors()[0].graph_cache_identity(),
            first_frame.sensors()[1].graph_cache_identity()
        );
        assert!(!first.ingest_batch([3.0; 8], 2_000));
        assert_eq!(
            first_frame.sensors()[0].graph_cache_identity(),
            first.snapshot().sensors()[0].graph_cache_identity()
        );
        assert!(first.reset_statistics(1));
        assert_ne!(
            first_frame.sensors()[0].graph_cache_identity(),
            first.snapshot().sensors()[0].graph_cache_identity()
        );
        assert_eq!(DashboardSnapshot::EMPTY.sensors()[0].graph_cache_identity(), None);
    }

    /// Two issuer and eight channel causes have distinct bits and fit the existing 40-byte firmware log budget.
    ///
    /// # Panics
    /// Fails if a worst-case reason is truncated in the firmware buffer.
    #[test]
    fn all_cause_messages_fit_the_existing_firmware_log_and_have_ten_distinct_bits() {
        let causes = [Cause::ConfigIssuer, Cause::AcquisitionIssuer]
            .into_iter()
            .chain(Channel::ALL.map(Cause::GraphRevision));
        let mut status = Status::EMPTY;
        for cause in causes {
            assert!(cause.to_string().len() <= 40);
            status = status.union(Status::from_cause(cause));
        }
        assert_eq!(status.causes().count(), 10);
        assert_eq!(size_of::<Status>(), 2);
        assert_eq!(size_of::<CacheExhaustionSeen>(), 2);
    }
}
