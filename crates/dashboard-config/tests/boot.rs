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
//! Whole-document boot publication and fault-preserving fallback.
#[cfg(test)]
pub mod support;
#[cfg(test)]
mod tests {
    //! Boot publication tests.
    use dashboard_config::*;

    use super::support::{Checked as _, check, check_eq};

    #[test]
    /// A valid boot publishes its whole document; truncation publishes reviewed demo-only defaults plus a fault.
    ///
    /// # Errors
    /// Returns the fixture operation and caller on setup failure.
    fn startup_loads_one_whole_document_or_persists_the_default_fault() -> Result<(), String> {
        let mut config = default_config();
        config.views.first_mut().checked()?.name = "Track".try_into().checked()?;
        let valid = validate(config).checked()?;
        let mut out = [0; MAX_FILE_BYTES];
        let bytes = encode(&valid, &mut out).checked()?;
        let loaded = load_at_boot(bytes);
        check!(
            bytes.len() > 11,
            "a complete EAV header is required for the truncation cases"
        );
        check_eq!(loaded.fault, None, "boot accepted the complete file");
        let last = bytes.len().checked_sub(1).checked()?;
        check_publication(&loaded, &valid, bytes, last);
        Ok(())
    }

    /// Checks full publication for `loaded` and each truncated prefix of `bytes` against `valid`. The `last` index
    /// removes one byte.
    ///
    /// # Panics
    /// Fails if the result differs from the admitted settings or fallback loses its fault.
    fn check_publication(
        loaded: &BootConfig,
        valid: &ValidatedConfig,
        bytes: &[u8],
        last: usize,
    ) {
        assert_eq!(&loaded.config, valid);
        for cut in [0, 4, 11, last] {
            let fallback = load_at_boot(bytes.split_at(cut).0);
            assert!(fallback.fault.is_some());
            assert_eq!(fallback.config.config(), &default_config());
            assert!(
                fallback
                    .config
                    .config()
                    .widgets
                    .iter()
                    .all(|widget| widget.warning.applicability == Applicability::DemoOnly)
            );
        }
    }
}
