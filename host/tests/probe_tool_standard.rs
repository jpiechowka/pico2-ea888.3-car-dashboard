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
//! Compile-time standard policy remains independent of identity code availability.
#[path = "../../firmware/ble-probe/src/tool.rs"]
pub mod tool;

/// Same fixed policy supplied by the ordinary binary, never mutable state.
const TOOL_KIND: tool::ToolKind = tool::ToolKind::StandardProbe;
#[cfg(test)]
mod tests {
    //! Check the fixed entrypoint policy without initializing an executor.
    use super::tool;
    /// Product selection must be evaluable before any runtime initialization.
    const PRODUCT: &str = tool::tool_kind().usb_product();

    /// Standard inspection and USB identity cannot depend on an initialization call.
    ///
    /// # Panics
    /// Fails if the fixed image product, inspection policy or linked byte changes.
    #[test]
    fn standard_policy_is_available_at_compile_time() {
        assert_eq!(PRODUCT, "Pico BLE Probe Captures");
        assert_eq!(tool::tool_kind().inspect_label(), "Inspect GATT");
        assert_eq!(tool::tool_kind().discriminator(), 0);
    }
}
