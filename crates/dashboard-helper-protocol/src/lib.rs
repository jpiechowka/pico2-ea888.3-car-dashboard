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
#![deny(clippy::print_stderr, clippy::print_stdout, unsafe_code, unused_crate_dependencies)]
//! Pure host/Wasm contracts. Call `decode` at untrusted wire boundaries.
pub mod options;
pub use self::options::*;
pub mod bounds;
pub use self::bounds::*;
pub mod jobs;
pub use self::jobs::*;
pub mod requests;
pub use self::requests::*;
pub mod devices;
pub mod setup;
pub use self::devices::*;

pub mod diagnostics;

pub mod flash_history;
pub use self::flash_history::*;
pub mod build_storage;
pub use self::build_storage::*;
