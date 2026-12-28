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
//! Compact diagnostics retain the complete existing unit-enum Debug vocabulary.
#[cfg(test)]
mod tests {
    //! Compare each bounded label with its native debug spelling.
    use dashboard_core::discovery::capture::CaptureError;
    use dashboard_core::health::Fault;
    use dashboard_core::maintenance::Error;

    /// Every capture rejection remains distinguishable without a runtime Debug formatter.
    ///
    /// # Panics
    /// Panics if a capture error loses its exact label.
    #[test]
    fn capture_labels_preserve_diagnostic_names() {
        for value in [
            CaptureError::BufferTooSmall,
            CaptureError::TooLarge,
            CaptureError::NoPeer,
            CaptureError::InvalidState,
            CaptureError::Truncated,
            CaptureError::Magic,
            CaptureError::Version,
            CaptureError::Integrity,
            CaptureError::InvalidData,
            CaptureError::Relationships,
            CaptureError::Trailing,
        ] {
            assert_eq!(value.label(), format!("{value:?}"));
        }
    }

    /// Every maintenance rejection retains its existing exact diagnostic spelling.
    ///
    /// # Panics
    /// Panics if the maintenance error label differs from its variant.
    #[test]
    fn maintenance_labels_preserve_diagnostic_names() {
        for value in [
            Error::State,
            Error::Generation,
            Error::Pending,
            Error::Owner,
            Error::Clock,
            Error::Timeout,
        ] {
            assert_eq!(value.label(), format!("{value:?}"));
        }
    }

    /// Every watchdog cause retains its existing exact diagnostic spelling.
    ///
    /// # Panics
    /// Panics if a watchdog fault label differs from its diagnostic spelling.
    #[test]
    fn health_labels_preserve_diagnostic_names() {
        for value in [
            Fault::Clock,
            Fault::Supervisor,
            Fault::Acquisition,
            Fault::Rendering,
            Fault::Input,
            Fault::Display,
            Fault::Maintenance,
        ] {
            assert_eq!(value.label(), format!("{value:?}"));
        }
    }
}
