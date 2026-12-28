//! Bounded BLE adapter protocol. Real ECU reads remain unqualified.
pub mod canyonero;
/// Bounded ELM ASCII reply parsing and profile-qualified command handling.
pub mod elm;
/// Transport lifecycle/fault snapshots and bounded transition logging.
pub mod transport;
/// BLE link state, failures and transition logging. Retain the original import and documentation path.
#[doc(inline)]
pub use self::transport as link;
/// Serialized completion-based polling cadence and transaction tickets.
pub mod poll;
/// Shared discovered-write, radio-clock and liveness contracts.
pub mod runtime;
/// Epoch-bound single-flight adapter/synthetic protocol sessions.
pub mod session;
pub mod termination;
