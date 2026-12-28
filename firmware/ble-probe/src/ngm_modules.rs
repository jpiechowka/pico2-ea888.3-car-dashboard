// Compiled only by the two explicit NGM entrypoints. Cargo required-features gates both.
/// Explicit fixed ECU read orchestration; only the collector binary may invoke it.
#[cfg(feature = "ngm-collector")]
mod collection_flow;
/// Bounded adapter-only identity orchestration behind explicit image selection.
mod identity_flow;
/// Hardware CoC adapter for manual identity and separately confirmed collection.
mod identity_radio;
