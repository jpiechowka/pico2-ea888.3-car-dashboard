//! Native operation owners. The server alone coordinates their shared resources.
//!
//! Descriptor, build and prerequisite entry points keep their original public paths.
//! Internal leases, cleanup, process supervision and device operations are scoped
//! to this module. The portable protocol and job state have no access to them.
mod artifacts;
pub mod build_input;
mod build_storage;
mod device_inspection;
pub mod devices;
mod diagnostics;
mod file_locks;
mod flash;
mod flash_cleanup;
mod flash_intent;
mod host;
pub mod prerequisites;
mod process;
pub mod relay;
pub mod server;
mod terminal;
