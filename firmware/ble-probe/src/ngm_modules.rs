// Compiled only by the two explicit NGM entrypoints. Cargo required-features gates both.
/// Explicit fixed ECU read orchestration; only the collector binary may invoke it.
#[cfg(feature = "ngm-collector")]
pub mod collection_flow;
/// Bounded adapter-only identity orchestration behind explicit image selection.
pub mod identity_flow;
/// Hardware channel for Inspect and confirmed collection.
///
pub mod identity_radio;
