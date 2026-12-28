//! Private Setup contracts. These are never accepted as public HTTP commands.
#![cfg_attr(doc, doc = include_str!("setup/example-active.md"))]
use core::fmt::{self, Debug, Formatter};

mod lease;
mod ledger;
mod schema;
pub use self::lease::*;
pub use self::ledger::*;
pub use self::schema::*;

/// Keep private control data out of ordinary and alternate diagnostics.
///
/// The formatter never traverses fields. Adding another secret to one of these
/// records cannot accidentally include it in a derived representation.
///
/// Ordinary and alternate debug output omit all private fields in
/// [`private_setup_formatting_exposes_no_fields`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-helper-protocol/tests/setup.rs).
macro_rules! private_debug {
    ($($record:ident),+ $(,)?) => {$(
        impl Debug for $record {
            /// Write only the type and a fixed redaction marker to `f` and return its result.
            ///
            /// # Errors
            ///
            /// Propagates an error writing the marker, without reading any record fields.
            #[inline]
            ///
            /// Ordinary and alternate debug output omit all private fields in
            /// [`private_setup_formatting_exposes_no_fields`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-helper-protocol/tests/setup.rs).
            fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
                f.write_str(concat!(stringify!($record), "(<redacted>)"))
            }
        }
    )+};
}

private_debug!(
    Nonce,
    SetupLeaseEnvelope,
    SetupLeaseMessage,
    SetupLeaseFrame,
    SetupLeasePeer,
    SetupLeasePeers
);
