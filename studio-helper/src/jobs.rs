//! Bounded job state, pipe-output ingress and exact time/log ordering contracts.
//!
//! # Examples
//!
//! ```
//! use dashboard_helper_protocol::{JobId, OperationKind, SessionId};
//! use studio_helper::jobs::JobStore;
//! let state = SessionId::new("0".repeat(32)).and_then(|session| {
//!     let mut store = JobStore::new(session);
//!     let id = JobId::new("a".repeat(32))?;
//!     let opened = store.start(id, OperationKind::Build, None)?;
//!     Ok((store.summaries().len(), opened.events_closed))
//! });
//! assert_eq!(state, Ok((1, false)), "one open job");
//! ```
pub mod ingress;
pub mod ledger;
pub mod logs;
pub mod time;
/// Existing Studio callers use `jobs::store` for the job ledger and closure evidence.
pub use self::ledger as store;
pub use self::ledger::{JobStore, OutputClosure};
