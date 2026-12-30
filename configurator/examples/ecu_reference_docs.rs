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
#![deny(unsafe_code)]
//! Deterministic Markdown projection of the same entries embedded in Studio.
use dashboard_configurator::ecu_reference::ENTRIES;
/// Writes the fixed catalogue and current binding metadata as Markdown to stdout.
/// Panics if stdout cannot be written; does not fetch evidence or alter project state.
///
/// # Errors
/// Returns serialization failures or a non-text binding identifier.
fn main() -> Result<(), String> {
    println!(
        "# ECU signal and research catalogue\n\nGenerated from `configurator/src/ecu_reference.rs`. Research reviewed \
         15 October 2026. No live qualification is established. Formulas are documentary text, never executable \
         decoders.\n"
    );
    let mut entries = ENTRIES.iter().peekable();
    while let Some(entry) = entries.next() {
        println!(
            "<a id=\"{}\"></a>\n\n## {}\n\n**{} · {}**\n\nApplicability: {}\n\n{}\n\nUnits: {}\n\nDocumentary \
             decoding/scaling: `{}`\n",
            entry.id,
            entry.title,
            entry.section.label(),
            entry.status.label(),
            entry.scope,
            entry.detail,
            entry.units,
            entry.formula
        );
        if let Some(id) = entry.definition {
            let encoded = serde_json::to_value(id).map_err(|error| error.to_string())?;
            let name = encoded
                .as_str()
                .ok_or_else(|| "expected text binding identifier".to_owned())?;
            println!("Dashboard binding: `{name}`. Live qualification remains required.\n");
        }
        if let Some(binding) = entry.binding() {
            println!(
                "Current catalogue request: `{}`. Decoder identifier: `{}`.\n\nReply/implementation note: \
                 {}\n\nAvailability: {}.\n",
                binding.request, binding.decoder, binding.interpretation, binding.availability
            );
        }
        for (index, url) in (1_usize..).zip(entry.references) {
            println!("- [Source {index}]({url})");
        }
        if entries.peek().is_some() {
            println!();
        }
    }
    Ok(())
}
