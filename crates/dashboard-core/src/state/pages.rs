//! Shared Dashboard/Debug/Logs page identity and navigation; configuration owns the enum contract.
//!
//! # Examples
//!
//! ```
//! use dashboard_core::pages::Page;
//! assert_eq!(Page::Dashboard.index(), 0, "first control page");
//! assert_eq!(Page::Logs.label(), "Logs", "diagnostic log page");
//! ```
/// Compatibility re-export of the validated control-page identity.
pub use dashboard_config::ControlPage as Page;
