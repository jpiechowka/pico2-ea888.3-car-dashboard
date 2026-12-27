//! Private Setup contracts. These are never accepted as public HTTP commands.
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
macro_rules! private_debug {
    ($($record:ident),+ $(,)?) => {$(
        impl Debug for $record {
            /// Write only the type and a fixed redaction marker to `f` and return its result.
            ///
            /// # Errors
            ///
            /// Propagates an error writing the marker, without reading any record fields.
            #[inline]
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
