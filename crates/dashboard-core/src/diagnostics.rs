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
/// One outstanding read transaction with TX and response deadline ownership.
///
pub mod client;
/// Bounded normal-addressed classical CAN response reassembly.
///
pub mod isotp;
/// Non-self-framing RX12 records and explicitly qualified stream epochs.
///
pub mod longan;
/// Generic OBD capabilities and exact-width admitted quantity decoders.
///
pub mod obd;
/// Read-only request construction and service/identifier response matching.
pub mod request;
/// Partial UART write ownership through software flush and hardware-idle observation.
///
pub mod serial_tx;
/// Bounded bridge/session/acquisition service with explicit deployment qualification.
///
pub mod service;
/// Capability-scoped polling, source admission and coherent acquisition publication.
///
pub mod session;

/// Standard CAN data frames and the explicit Longan transmit layout.
mod frame;
pub use frame::{CanFrame, FrameError};
