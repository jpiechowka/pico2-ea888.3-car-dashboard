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
//! Browser Studio entry point; native execution only explains the build workflow.
#[cfg(target_arch = "wasm32")]
extern crate alloc;

#[cfg(target_arch = "wasm32")]
/// Leptos browser adapters for the shared editor and synthetic renderer.
mod ui;

#[cfg(target_arch = "wasm32")]
/// Mount Studio into the browser document body under Leptos ownership.
fn main() { ui::mount(); }

#[cfg(not(target_arch = "wasm32"))]
/// Print the native workflow hint without starting the editor, helper or hardware.
/// The launch instructions and clean exit are checked by
/// [`native_launch_explains_browser_and_test_workflows`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/configurator/tests/helper_client.rs).
///
/// # Panics
/// Panics if the workflow hint cannot be written to standard output.
fn main() {
    println!("Build the browser studio with Trunk; run cargo test for native contracts.");
}
