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
//! Build storage report decoding and explicit cleanup authority regressions.
/// Shared failure diagnostics for checked fixture operations and comparisons.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod fixture_checks;

#[cfg(test)]
mod tests {
    //! Build storage report decoding and explicit cleanup authority regressions.
    use dashboard_configurator::helper_client::BuildStorageView;
    use dashboard_helper_protocol::AttemptId;

    use super::fixture_checks::{Checked as _, check, check_eq};

    #[test]
    /// Only known unprotected closed records yield cleanup IDs; unknown IDs/path-like input and incomplete records
    /// cannot.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn cleanup_requires_a_current_unprotected_closed_record() -> Result<(), String> {
        let id = "a".repeat(32);
        for (state, protected, allowed) in [
            ("failed", false, true),
            ("artifact", false, true),
            ("artifact", true, false),
            ("incomplete", false, false),
        ] {
            let bytes = format!(
                r#"{{"attempts":[{{"attempt_id":"{id}","state":"{state}","bytes":1024,"protected":{protected}}}],"reason":""}}"#
            );
            let report = BuildStorageView::decode(bytes.as_bytes()).checked()?;
            check_eq!(report.cleanup_id(&id).is_some(), allowed);
            check!(report.cleanup_id(&"b".repeat(32)).is_none());
            check!(report.cleanup_id("../outside").is_none());
            if allowed {
                check_eq!(report.cleanup_id(&id).checked()?, AttemptId::new(&id).checked()?);
            }
        }

        Ok(())
    }

    #[test]
    /// Known storage conflict codes retain explanations but no cleanup authority; unknown schemas and excess bytes
    /// fail.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn storage_conflicts_remain_inspectable_without_enabling_cleanup() -> Result<(), String> {
        for code in ["BuildStorageBusy", "BuildStorageQuarantined", "BuildStorageUnavailable"] {
            let report = BuildStorageView::decode(format!(r#"{{"error":"{code}"}}"#).as_bytes()).checked()?;
            check!(report.cleanup_id(&"a".repeat(32)).is_none());
            check!(!report.explanation().is_empty());
        }
        for bytes in [
            br#"{"error":"anything"}"#.as_slice(),
            br#"{"attempts":[],"reason":"","extra":true}"#,
            b"{}",
            b"[]",
        ] {
            check!(BuildStorageView::decode(bytes).is_err());
        }
        check!(BuildStorageView::decode(&vec![b' '; 32 * 1024 + 1]).is_err());

        Ok(())
    }
}
