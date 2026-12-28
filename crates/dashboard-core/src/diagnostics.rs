//! Bounded, hardware-independent classical CAN diagnostic transport.
//!
//! # Examples
//!
//! ```
//! use dashboard_core::diagnostics::{CanFrame, FrameError};
//! let frame = CanFrame::new(0x7E8, &[1, 0]);
//! assert_eq!(
//!     frame.and_then(|value| value.longan_tx()),
//!     Err(FrameError::Length),
//!     "known short DLC cannot be sent by Longan"
//! );
//! ```
/// Exact incremental Longan mode handshake and command identity fencing.
pub mod bootstrap;
pub mod client;
pub mod isotp;
pub mod longan;
pub mod obd;
pub mod polling;
/// Read-only request construction and service/identifier response matching.
pub mod request;
pub mod serial_tx;
pub mod service;
/// Diagnostic session admission, polling and counters. Retain the original import and documentation path.
#[doc(inline)]
pub use self::polling as session;

/// Standard CAN data frames and the explicit Longan transmit layout.
mod frame;
pub use frame::{CanFrame, FrameError};
