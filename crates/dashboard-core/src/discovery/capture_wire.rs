//! Read-only USB command parsing and bounded response framing; no transport I/O.
//!
//! # Examples
//!
//! ```rust
//! use dashboard_core::discovery::capture_wire::{Request, RequestParser};
//! let mut parser = RequestParser::new();
//! let command = b"BLECAP GET 4\r\n"
//!     .iter()
//!     .find_map(|&byte| parser.feed(byte));
//! assert_eq!(
//!     command,
//!     Some(Ok(Request::Get(3))),
//!     "wire slots start at one"
//! );
//! ```
use core::fmt;

use super::capture_store::{PAYLOAD_MAX, SLOT_COUNT, crc32};
/// Maximum bytes before LF in one command line, including optional CR.
pub const COMMAND_MAX: usize = 32;
/// Fixed binary response-header size in bytes, including header CRC.
pub const HEADER_BYTES: usize = 32;
/// Read-only commands admitted from newline-delimited ASCII; no mutation commands exist.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::discovery::capture_wire::{Request, RequestParser};
/// let mut parser = RequestParser::new();
/// let request = b"BLECAP LIST\n".iter().find_map(|&byte| parser.feed(byte));
/// assert_eq!(request, Some(Ok(Request::List)), "directory request");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    /// List all four logical slots followed by an End frame.
    List,
    /// Retrieve the newest journal-admitted capture in one slot.
    Get(
        /// Zero-based slot 0..4, parsed from wire digits 1..4.
        u8,
    ),
}
/// Command/framing failures; errors require transport-session policy at the caller boundary.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::discovery::capture_wire::{RequestParser, WireError};
/// let mut parser = RequestParser::new();
/// let invalid = b"BLECAP GET 0\n".iter().find_map(|&byte| parser.feed(byte));
/// assert_eq!(
///     invalid,
///     Some(Err(WireError::InvalidCommand)),
///     "no slot zero on the wire"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WireError {
    /// Command exceeded the bounded line buffer before its terminating LF.
    TooLong,
    /// Complete command line did not exactly match the supported grammar.
    InvalidCommand,
    /// Header magic/version/codes/reserved bytes or cross-field semantics were invalid.
    InvalidHeader,
    /// Header or payload CRC disagreed with its received bytes.
    Integrity,
    /// Header/payload/list-entry byte count violated its bound or declared length.
    Length,
}
/// Binary response frame role.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::discovery::capture_wire::{FrameHeader, FrameKind, FrameStatus, WireError};
/// let invalid = FrameHeader::new(FrameKind::Capture, FrameStatus::Ok, None, 1, b"x");
/// assert_eq!(
///     invalid,
///     Err(WireError::InvalidHeader),
///     "a capture needs a slot"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameKind {
    /// Slot status, with an eight-byte payload descriptor on success.
    ListEntry,
    /// Nonempty raw capture payload from a nonzero generation.
    Capture,
    /// Successful transaction terminator without slot or payload.
    End,
    /// Failed request outcome without payload or generation.
    Error,
}
/// Wire status code, separate from application capture-schema admission.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::discovery::capture_wire::{FrameHeader, FrameKind, FrameStatus};
/// let busy = FrameHeader::new(FrameKind::Error, FrameStatus::Busy, Some(0), 0, &[]);
/// assert_eq!(
///     busy.map(|reply| reply.status),
///     Ok(FrameStatus::Busy),
///     "preserve storage contention"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameStatus {
    /// Requested journal/frame operation succeeded.
    Ok,
    /// Slot has no committed payload and is erased.
    Empty,
    /// Journal admission found corrupt data without a readable selection.
    Corrupt,
    /// Journal format is unsupported by this firmware.
    Unsupported,
    /// Storage owner could not accept the read request.
    Busy,
    /// Command was malformed or unsupported.
    InvalidRequest,
    /// Storage operation failed.
    StorageError,
}
/// Validatable wire header; integer fields encode little-endian and slot encodes one-based.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::discovery::capture_wire::{FrameHeader, FrameKind, FrameStatus};
/// let end = FrameHeader::new(FrameKind::End, FrameStatus::Ok, None, 0, &[]);
/// let decoded = end
///     .and_then(FrameHeader::encode)
///     .and_then(|bytes| FrameHeader::decode(&bytes));
/// assert!(end.is_ok(), "valid terminator");
/// assert_eq!(decoded, end, "wire round trip");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameHeader {
    /// Response role determining allowed status/generation/payload combinations.
    pub kind: FrameKind,
    /// Outcome classification; only successful capture frames can carry capture bytes.
    pub status: FrameStatus,
    /// Zero-based slot 0..4; absent for End and optionally for Error.
    pub slot: Option<u8>,
    /// Nonzero committed generation for successful `ListEntry`/Capture, otherwise zero.
    pub generation: u64,
    /// Following payload byte count, at most 8192; successful `ListEntry` uses exactly eight.
    pub length: u16,
    /// CRC-32/ISO-HDLC of following payload, zero for empty payload.
    pub payload_crc: u32,
}
/// A partial USB command belongs to one session and must never be replayed.
impl !Copy for RequestParser {}

/// Incremental command-line parser that drains overflow through LF before resynchronizing.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::discovery::capture_wire::{Request, RequestParser};
/// let mut parser = RequestParser::new();
/// for &byte in b"BLECAP GE" {
///     assert_eq!(parser.feed(byte), None, "wait for newline");
/// }
/// let result = b"T 1\n".iter().find_map(|&byte| parser.feed(byte));
/// assert_eq!(result, Some(Ok(Request::Get(0))), "fragmented request");
/// ```
pub struct RequestParser {
    /// Bounded current line prefix; stale tail bytes are never parsed.
    bytes: [u8; COMMAND_MAX],
    /// Occupied prefix length, at most [`COMMAND_MAX`].
    len: usize,
    /// Line exceeded capacity; ignore further bytes until LF then return `TooLong`.
    overflow: bool,
}
impl Default for RequestParser {
    /// Returns an empty parser without a partial command or overflow state.
    ///
    /// A partial line never exposes its input bytes through diagnostics.
    /// See [`diagnostic_output_omits_partial_commands`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/discovery/capture_wire.rs).
    #[inline]
    fn default() -> Self { Self::new() }
}
impl RequestParser {
    /// Returns an empty parser; bytes are collected only by explicit [`Self::feed`] calls.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::discovery::capture_wire::{RequestParser, WireError};
    /// let mut parser = RequestParser::new();
    /// assert_eq!(
    ///     parser.feed(b'\n'),
    ///     Some(Err(WireError::InvalidCommand)),
    ///     "fresh parser has no pending command"
    /// );
    /// ```
    #[must_use = "Retain parser state until LF or a session reset."]
    #[inline]
    pub const fn new() -> Self {
        Self {
            bytes: [0; COMMAND_MAX],
            len: 0,
            overflow: false,
        }
    }

    /// Discards `self`'s partial line/overflow state, returning unit; storage need not be
    /// zeroed because length fences stale bytes. Call when the transport session changes.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::discovery::capture_wire::{RequestParser, WireError};
    /// let mut parser = RequestParser::new();
    /// for &byte in b"BLECAP GET " {
    ///     assert_eq!(parser.feed(byte), None, "partial input");
    /// }
    /// parser.reset();
    /// assert_eq!(parser.feed(b'1'), None, "new session");
    /// assert_eq!(
    ///     parser.feed(b'\n'),
    ///     Some(Err(WireError::InvalidCommand)),
    ///     "old prefix discarded"
    /// );
    /// ```
    #[inline]
    pub const fn reset(&mut self) {
        self.len = 0;
        self.overflow = false;
    }

    /// An overlong line is discarded through its newline, never reparsed as a suffix.
    /// Call reset when the USB session ends so a new host cannot finish an old command.
    /// Consumes `byte` into `self`, returning `None` until LF. At LF returns one parsed
    /// request or `TooLong`/`InvalidCommand`, then resets. Accepts exact `BLECAP LIST` or
    /// `BLECAP GET 1` through `4`, with optional single CR before LF; no whitespace folding.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::discovery::capture_wire::{Request, RequestParser};
    /// let mut parser = RequestParser::new();
    /// for &byte in b"BLECAP LIST" {
    ///     assert_eq!(parser.feed(byte), None, "incomplete command");
    /// }
    /// assert_eq!(parser.feed(b'\n'), Some(Ok(Request::List)), "one command");
    /// ```
    #[inline]
    pub fn feed(
        &mut self,
        byte: u8,
    ) -> Option<Result<Request, WireError>> {
        if byte != b'\n' {
            if let Some(target) = self.bytes.get_mut(self.len) {
                *target = byte;
                self.len = self.len.strict_add(1);
            } else {
                // Leave the full prefix untouched while draining through LF.
                self.overflow = true;
            }
            return None;
        }
        let result = if self.overflow {
            Err(WireError::TooLong)
        } else {
            let (prefix, _) = self.bytes.split_at(self.len);
            let line = prefix.strip_suffix(b"\r").unwrap_or(prefix);
            if line == b"BLECAP LIST" {
                Ok(Request::List)
            } else if let Some(&[digit @ b'1'..=b'4']) = line.strip_prefix(b"BLECAP GET ") {
                Ok(Request::Get(digit.strict_sub(b'1')))
            } else {
                Err(WireError::InvalidCommand)
            }
        };
        self.reset();
        Some(result)
    }
}
impl FrameHeader {
    /// Returns a validated header for `kind`, `status`, zero-based optional `slot`,
    /// `generation` and `payload`, computing payload length/CRC. Oversized payload returns
    /// `Length`; incompatible role/status/slot/generation combinations return `InvalidHeader`.
    ///
    /// Does not parse the contents of a successful `ListEntry` payload; validation does that later.
    ///
    /// # Errors
    ///
    /// Rejects payloads above [`PAYLOAD_MAX`] and headers that violate the frame role.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::discovery::capture_wire::{FrameHeader, FrameKind, FrameStatus, WireError};
    /// let reply = FrameHeader::new(FrameKind::Capture, FrameStatus::Ok, Some(0), 1, b"abc");
    /// assert_eq!(reply.map(|header| header.length), Ok(3), "payload length");
    /// assert_eq!(
    ///     FrameHeader::new(FrameKind::Capture, FrameStatus::Ok, Some(0), 0, b"abc"),
    ///     Err(WireError::InvalidHeader),
    ///     "zero generation"
    /// );
    /// ```
    #[inline]
    pub fn new(
        kind: FrameKind,
        status: FrameStatus,
        slot: Option<u8>,
        generation: u64,
        payload: &[u8],
    ) -> Result<Self, WireError> {
        if payload.len() > PAYLOAD_MAX {
            return Err(WireError::Length);
        }
        let header = Self {
            kind,
            status,
            slot,
            generation,
            length: u16::try_from(payload.len()).map_err(|_overflow| WireError::Length)?,
            payload_crc: crc32(payload),
        };
        header.validate()?;
        Ok(header)
    }

    /// Returns unit if `self`'s cross-field invariants hold; otherwise `InvalidHeader`.
    /// Checks slot/payload bounds, empty CRC and role-specific status/generation/length;
    /// it cannot check payload bytes that are not part of the header.
    ///
    /// Generation zero is invalid for a capture even with a valid header CRC.
    /// See [`frame_matches_independent_struct_zlib_fixture_and_enforces_semantics_after_crc`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/host/tests/probe_capture_wire.rs).
    ///
    /// # Errors
    ///
    /// Returns [`WireError::InvalidHeader`] for inconsistent role, slot, length, checksum or generation.
    fn validate(self) -> Result<(), WireError> {
        if self.slot.is_some_and(|slot| slot >= SLOT_COUNT)
            || usize::from(self.length) > PAYLOAD_MAX
            || (self.length == 0 && self.payload_crc != 0)
        {
            return Err(WireError::InvalidHeader);
        }
        let valid = match self.kind {
            FrameKind::Capture => {
                self.status == FrameStatus::Ok && self.slot.is_some() && self.generation != 0 && self.length != 0
            }
            FrameKind::ListEntry => {
                self.slot.is_some()
                    && if self.status == FrameStatus::Ok {
                        self.generation != 0 && self.length == 8
                    } else {
                        self.generation == 0 && self.length == 0 && self.status != FrameStatus::InvalidRequest
                    }
            }
            FrameKind::End => {
                self.status == FrameStatus::Ok && self.slot.is_none() && self.generation == 0 && self.length == 0
            }
            FrameKind::Error => self.status != FrameStatus::Ok && self.generation == 0 && self.length == 0,
        };
        if valid { Ok(()) } else { Err(WireError::InvalidHeader) }
    }

    /// Returns `self` as a 32-byte version-one header with zero reserved bytes and
    /// header CRC over its first 28 bytes; invalid metadata returns `InvalidHeader`.
    ///
    /// # Errors
    ///
    /// Rejects inconsistent header fields before computing the header CRC.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::discovery::capture_wire::{FrameHeader, FrameKind, FrameStatus, WireError};
    /// let end = FrameHeader::new(FrameKind::End, FrameStatus::Ok, None, 0, &[]);
    /// let encoded = end.and_then(FrameHeader::encode);
    /// assert!(
    ///     encoded.is_ok_and(|bytes| bytes.starts_with(b"BLECUSB1")),
    ///     "version one"
    /// );
    /// let invalid = end.and_then(|mut header| {
    ///     header.slot = Some(0);
    ///     FrameHeader::encode(header)
    /// });
    /// assert_eq!(
    ///     invalid,
    ///     Err(WireError::InvalidHeader),
    ///     "terminator cannot name a slot"
    /// );
    /// ```
    #[inline]
    pub fn encode(self) -> Result<[u8; HEADER_BYTES], WireError> {
        let mut bytes = [0; HEADER_BYTES];
        self.encode_into(&mut bytes)?;
        Ok(bytes)
    }

    /// Writes `self` into caller-owned 32-byte `bytes` as a version-one header, including
    /// zero reserved bytes and CRC over the first 28 bytes. Returns unit on success;
    /// invalid metadata returns `InvalidHeader` before changing any destination byte.
    ///
    /// # Errors
    ///
    /// Rejects inconsistent fields before modifying `bytes`.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::discovery::capture_wire::{
    ///     FrameHeader,
    ///     FrameKind,
    ///     FrameStatus,
    ///     HEADER_BYTES,
    ///     WireError,
    /// };
    /// let end = FrameHeader::new(FrameKind::End, FrameStatus::Ok, None, 0, &[]);
    /// let mut buffer = [255; HEADER_BYTES];
    /// let result = end.and_then(|mut header| {
    ///     header.length = 1;
    ///     FrameHeader::encode_into(header, &mut buffer)
    /// });
    /// assert_eq!(result, Err(WireError::InvalidHeader), "invalid end length");
    /// assert_eq!(
    ///     buffer, [255; HEADER_BYTES],
    ///     "rejection preserves the output"
    /// );
    /// ```
    #[inline]
    pub fn encode_into(
        self,
        bytes: &mut [u8; HEADER_BYTES],
    ) -> Result<(), WireError> {
        self.validate()?;
        bytes.fill(0);
        bytes[..8].copy_from_slice(b"BLECUSB1");
        bytes[8] = 1;
        bytes[9] = match self.status {
            FrameStatus::Ok => 0,
            FrameStatus::Empty => 1,
            FrameStatus::Corrupt => 2,
            FrameStatus::Unsupported => 3,
            FrameStatus::Busy => 4,
            FrameStatus::InvalidRequest => 5,
            FrameStatus::StorageError => 6,
        };
        bytes[10] = self.slot.map_or(0, |slot| slot.strict_add(1));
        bytes[11] = match self.kind {
            FrameKind::ListEntry => 0,
            FrameKind::Capture => 1,
            FrameKind::End => 2,
            FrameKind::Error => 3,
        };
        bytes[12..20].copy_from_slice(&self.generation.to_le_bytes());
        bytes[20..22].copy_from_slice(&self.length.to_le_bytes());
        bytes[24..28].copy_from_slice(&self.payload_crc.to_le_bytes());
        let crc = crc32(&bytes[..28]);
        bytes[28..32].copy_from_slice(&crc.to_le_bytes());
        Ok(())
    }

    /// Returns a validated header from exact 32-byte `input`. Rejects wrong length,
    /// magic/version/reserved bytes/codes, header CRC and cross-field inconsistencies;
    /// payload integrity remains the caller's separate [`Self::validate_payload`] step.
    ///
    /// # Errors
    ///
    /// Returns a length, framing or integrity error. No payload bytes are consumed.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::discovery::capture_wire::{FrameHeader, WireError};
    /// assert_eq!(
    ///     FrameHeader::decode(b"BLECUSB1"),
    ///     Err(WireError::Length),
    ///     "magic alone is incomplete"
    /// );
    /// ```
    #[inline]
    pub fn decode(input: &[u8]) -> Result<Self, WireError> {
        let bytes: &[u8; HEADER_BYTES] = input.try_into().map_err(|_wrong_length| WireError::Length)?;
        if &bytes[..8] != b"BLECUSB1" || bytes[8] != 1 || bytes[22..24] != [0, 0] {
            return Err(WireError::InvalidHeader);
        }
        let stored_crc = u32::from_le_bytes([bytes[28], bytes[29], bytes[30], bytes[31]]);
        if crc32(&bytes[..28]) != stored_crc {
            return Err(WireError::Integrity);
        }
        let status = match bytes[9] {
            0 => FrameStatus::Ok,
            1 => FrameStatus::Empty,
            2 => FrameStatus::Corrupt,
            3 => FrameStatus::Unsupported,
            4 => FrameStatus::Busy,
            5 => FrameStatus::InvalidRequest,
            6 => FrameStatus::StorageError,
            _ => return Err(WireError::InvalidHeader),
        };
        let slot = match bytes[10] {
            0 => None,
            1..=SLOT_COUNT => Some(bytes[10].strict_sub(1)),
            _ => return Err(WireError::InvalidHeader),
        };
        let kind = match bytes[11] {
            0 => FrameKind::ListEntry,
            1 => FrameKind::Capture,
            2 => FrameKind::End,
            3 => FrameKind::Error,
            _ => return Err(WireError::InvalidHeader),
        };
        let header = Self {
            kind,
            status,
            slot,
            generation: u64::from_le_bytes([
                bytes[12], bytes[13], bytes[14], bytes[15], bytes[16], bytes[17], bytes[18], bytes[19],
            ]),
            length: u16::from_le_bytes([bytes[20], bytes[21]]),
            payload_crc: u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]),
        };
        header.validate()?;
        Ok(header)
    }

    /// Returns unit if `self` is valid and following `bytes` match exact length and CRC.
    /// Successful `ListEntry` also validates its inner eight-byte descriptor. Returns
    /// `InvalidHeader`, `Length` or `Integrity` without modifying bytes or decoding capture schema.
    ///
    /// # Errors
    ///
    /// Rejects invalid headers, size mismatches, bad CRCs and invalid directory counts.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::discovery::capture_wire::{FrameHeader, FrameKind, FrameStatus, WireError};
    /// let reply = FrameHeader::new(FrameKind::Capture, FrameStatus::Ok, Some(0), 1, b"abc");
    /// let result = reply.and_then(|header| FrameHeader::validate_payload(header, b"abd"));
    /// assert_eq!(
    ///     result,
    ///     Err(WireError::Integrity),
    ///     "same length but different bytes"
    /// );
    /// ```
    #[inline]
    pub fn validate_payload(
        self,
        bytes: &[u8],
    ) -> Result<(), WireError> {
        self.validate()?;
        if bytes.len() != usize::from(self.length) {
            return Err(WireError::Length);
        }
        if crc32(bytes) != self.payload_crc {
            return Err(WireError::Integrity);
        }
        if self.kind == FrameKind::ListEntry && self.status == FrameStatus::Ok {
            return parse_list_payload(bytes).map(|(_length, _crc)| ());
        }
        Ok(())
    }
}

/// Valid LIST entries describe the journal payload without transferring it.
///
/// Returns eight little-endian bytes containing capture `length` and `payload_crc`;
/// rejects lengths outside 1..=8192. This CRC describes the capture, not this descriptor.
///
/// # Errors
///
/// Returns [`WireError::Length`] for an empty or oversized capture.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::discovery::capture_wire::{WireError, list_payload};
/// assert_eq!(
///     list_payload(1, 2),
///     Ok([1, 0, 0, 0, 2, 0, 0, 0]),
///     "little-endian fields"
/// );
/// assert_eq!(
///     list_payload(0, 2),
///     Err(WireError::Length),
///     "no empty captures"
/// );
/// ```
#[inline]
pub fn list_payload(
    length: u32,
    payload_crc: u32,
) -> Result<[u8; 8], WireError> {
    validate_list_length(length)?;
    let mut bytes = [0; 8];
    bytes[..4].copy_from_slice(&length.to_le_bytes());
    bytes[4..].copy_from_slice(&payload_crc.to_le_bytes());
    Ok(bytes)
}
/// Admit a nonempty capture `length` in bytes before either encoding or decoding a directory entry.
///
/// Empty and oversized captures cannot be listed.
/// See [`list_and_error_frames_are_unambiguous_and_bound_payload_metadata`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/host/tests/probe_capture_wire.rs).
///
/// # Errors
///
/// Returns [`WireError::Length`] outside the flash payload bound.
fn validate_list_length(length: u32) -> Result<(), WireError> {
    if length == 0 || usize::try_from(length).map_or(true, |len| len > PAYLOAD_MAX) {
        return Err(WireError::Length);
    }
    Ok(())
}
/// Returns `(capture_length, capture_crc)` from exact eight-byte `bytes`, decoding
/// little-endian fields and rejecting lengths outside 1..=8192.
///
/// Returns Length for
/// wrong descriptor size or bounds; outer frame CRC is verified separately.
///
/// # Errors
///
/// Rejects any size other than eight bytes and capture lengths outside 1..=8192.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::discovery::capture_wire::{WireError, parse_list_payload};
/// assert_eq!(
///     parse_list_payload(&[0, 1, 0, 0, 3, 0, 0, 0]),
///     Ok((256, 3)),
///     "length and payload checksum"
/// );
/// assert_eq!(
///     parse_list_payload(&[0; 7]),
///     Err(WireError::Length),
///     "one byte missing"
/// );
/// ```
#[inline]
pub fn parse_list_payload(bytes: &[u8]) -> Result<(u32, u32), WireError> {
    let (&[wire_length, wire_crc], &[]) = bytes.as_chunks::<4>() else {
        return Err(WireError::Length);
    };
    let length = u32::from_le_bytes(wire_length);
    let crc = u32::from_le_bytes(wire_crc);
    validate_list_length(length)?;
    Ok((length, crc))
}

impl fmt::Debug for RequestParser {
    /// Expose retained USB length and overflow status without the command prefix.
    ///
    /// A partial line never exposes its input bytes through diagnostics.
    /// See [`diagnostic_output_omits_partial_commands`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/discovery/capture_wire.rs).
    ///
    /// # Errors
    ///
    /// Returns any error writing this summary to `f`.
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("RequestParser")
            .field("len", &self.len)
            .field("overflow", &self.overflow)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
/// Partial command bytes cannot cross USB sessions or appear in diagnostics.
mod tests {
    extern crate alloc;
    use self::alloc::format;
    use self::alloc::string::String;
    use super::*;
    use crate::ble::session::fixture_checks::{check, check_eq};

    /// Check the default session, overflow drain and diagnostic redaction.
    ///
    /// # Errors
    ///
    /// Return a leaked prefix, lost overflow or accepted suffix after reset.
    #[test]
    fn diagnostic_output_omits_partial_commands() -> Result<(), String> {
        let mut parser = RequestParser::default();
        for byte in b"private".iter().copied().chain([b' '; COMMAND_MAX]) {
            check_eq!(parser.feed(byte), None);
        }
        let summary = format!("{parser:?}");
        check!(!summary.contains("private"));
        check!(summary.contains("overflow: true"));
        check_eq!(parser.feed(b'\n'), Some(Err(WireError::TooLong)));
        for &byte in b"BLECAP GET " {
            check_eq!(parser.feed(byte), None);
        }
        parser.reset();
        check_eq!(parser.feed(b'1'), None);
        check_eq!(parser.feed(b'\n'), Some(Err(WireError::InvalidCommand)));
        Ok(())
    }
}
