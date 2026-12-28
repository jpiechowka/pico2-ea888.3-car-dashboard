//! `CANyonero` INFO framing and separately confirmed fixed diagnostic read collection.
//!
//! Bounded `CANyonero` codecs. The identity session issues INFO only; the separate
//! collection policy uses a closed diagnostic-read catalogue and owns no I/O.
//!
//! Wire framing and field order follow the public [CANyonero encoder](https://github.com/Automotive-Swift/Swift-CANyonero/blob/78091bb5599c4f5e3002fbd5700b826a625e8b04/Sources/libCANyonero/Protocol.cpp).
//! The 245-byte frame ceiling, 64-byte fields and strict text validation are local
//! admission policy, not measured adapter limits. Device adapters own all I/O.
//!
//! # Examples
//!
//! ```rust
//! use dashboard_core::ble::canyonero::{DecodeError, parse_frame};
//! let frame = b"\x1f\x91\0\x05V\n\n\n\n";
//! assert_eq!(
//!     parse_frame(frame).map(|id| id.vendor),
//!     Ok(Some("V")),
//!     "five fields include the vendor"
//! );
//! assert_eq!(
//!     parse_frame(b"\x1f"),
//!     Err(DecodeError::Truncated),
//!     "short header"
//! );
//! ```

use core::{fmt, str};

mod session;
pub use self::session::*;

/// Compiled ECU read identifiers and raw reply admission; never live measurements.
pub mod reads;

/// Explicit finite raw-CAN collection policy; separate from the INFO-only session.
pub mod collection;

/// Maximum retained received bytes, including the four-byte header.
pub const MAX_FRAME_BYTES: usize = 245;
/// Maximum admitted INFO body bytes, including separators and optional final LF.
pub const MAX_BODY_BYTES: usize = MAX_FRAME_BYTES - 4;
/// Maximum UTF-8 bytes in each identity field, before any separator.
pub const MAX_FIELD_BYTES: usize = 64;

/// Explicit local framing, text or remote-message failure; never a vehicle diagnosis.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::ble::canyonero::{DecodeError, validate_frame};
/// assert_eq!(
///     validate_frame(b"\x1f\x80\0\0"),
///     Err(DecodeError::UnexpectedType(0x80)),
///     "generic success is not INFO"
/// );
/// assert_eq!(
///     validate_frame(b"\x1f\xef\0\0"),
///     Err(DecodeError::Remote(0xEF)),
///     "retain remote error type"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeError {
    /// First byte was not 0x1F; scanning for a later marker is forbidden.
    Marker,
    /// Declared body exceeds the local 241-byte ceiling.
    UnsupportedSize,
    /// Message type cannot satisfy an INFO request; includes generic OK 0x80.
    UnexpectedType(
        /// Exact received type byte.
        u8,
    ),
    /// Explicit upstream negative response; opaque body remains raw evidence.
    Remote(
        /// Exact E0/E1/E2/E3/E4/E5/EF type byte.
        u8,
    ),
    /// Additional bytes followed the one allowed frame, including duplicate INFO.
    TrailingData,
    /// End of input arrived before a complete header or declared body.
    Truncated,
    /// Payload does not contain exactly five fields, allowing one final LF.
    FieldCount,
    /// A field exceeds 64 bytes even if the complete frame fits.
    FieldTooLong,
    /// A field is not valid UTF-8.
    InvalidUtf8,
    /// A field contains a Unicode control character, including NUL and DEL.
    ControlCharacter,
}

/// Incremental framing result, before session cleanup establishes success.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::ble::canyonero::{DecodeStatus, FrameDecoder};
/// let mut decoder = FrameDecoder::new();
/// assert_eq!(
///     decoder.push(b"\x1f\x91\0\x04"),
///     Ok(DecodeStatus::NeedMore),
///     "missing body"
/// );
/// assert_eq!(
///     decoder.push(b"\n\n\n\n"),
///     Ok(DecodeStatus::Complete),
///     "five empty fields"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeStatus {
    /// A header or body still needs bytes.
    NeedMore,
    /// One complete, locally validated INFO frame is available.
    Complete,
}

/// Borrowed validated INFO fields; an empty field is explicitly unavailable.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::ble::canyonero::{Identity, parse_frame};
/// let fields = parse_frame(b"\x1f\x91\0\x05V\n\n\n\n");
/// assert!(
///     matches!(
///         fields,
///         Ok(Identity {
///             vendor: Some("V"),
///             serial: None,
///             trailing_lf: false,
///             model: None,
///             hardware: None,
///             firmware: None,
///         })
///     ),
///     "absent serial and no extra separator"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Identity<'frame> {
    /// Vendor text, or unavailable when the transmitted field was empty.
    pub vendor: Option<&'frame str>,
    /// Model text, or unavailable when empty.
    pub model: Option<&'frame str>,
    /// Hardware revision text, or unavailable when empty.
    pub hardware: Option<&'frame str>,
    /// Serial text, or unavailable when empty; callers must treat it as private evidence.
    pub serial: Option<&'frame str>,
    /// Firmware version text, or unavailable when empty.
    pub firmware: Option<&'frame str>,
    /// True only for the accepted extra terminal-LF variant, not an empty fifth field.
    pub trailing_lf: bool,
}

/// Returns five fields borrowed from exactly one INFO frame in `bytes`.
///
/// Empty fields are unavailable. No receive buffer is copied or allocated.
///
/// # Errors
///
/// Rejects incomplete or oversized frames, other message types, suffixes and invalid INFO text.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::ble::canyonero::{DecodeError, parse_frame};
/// let frame = b"\x1f\x91\0\x06\nM\n\n\n\n";
/// assert_eq!(
///     parse_frame(frame).map(|id| (id.model, id.trailing_lf)),
///     Ok((Some("M"), true)),
///     "optional final separator"
/// );
/// assert_eq!(
///     parse_frame(b"\x1f\x91\0\x01X"),
///     Err(DecodeError::FieldCount),
///     "missing separators"
/// );
/// ```
#[inline]
pub fn parse_frame(bytes: &[u8]) -> Result<Identity<'_>, DecodeError> {
    let layout = parse_layout(bytes, false)?.ok_or(DecodeError::Truncated)?;
    identity_view(bytes, &layout.fields, layout.trailing_lf)
}

/// Checks exactly one INFO frame in `bytes`, returning unit on success.
///
/// Examines at most 241 body bytes without constructing identity views.
///
/// # Errors
///
/// Rejects the same framing and field errors as [`parse_frame`], including an incomplete body.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::ble::canyonero::{DecodeError, validate_frame};
/// assert_eq!(
///     validate_frame(b"\x1f\x91\0\x05V\n\n\n\n"),
///     Ok(()),
///     "valid five-field INFO"
/// );
/// assert_eq!(
///     validate_frame(b"\x1f\x91\0\xf2"),
///     Err(DecodeError::UnsupportedSize),
///     "body exceeds 241 bytes"
/// );
/// ```
#[inline]
pub fn validate_frame(bytes: &[u8]) -> Result<(), DecodeError> {
    parse_layout(bytes, false)?.ok_or(DecodeError::Truncated).map(|_| ())
}

/// Validated offsets only; no payload buffer is allocated for complete-frame callers.
struct FieldLayout {
    /// Five absolute UTF-8 field ranges within the admitted at-most245-byte frame.
    fields: [(u8, u8); 5],
    /// True for exactly one additional terminal LF beyond the five fields.
    trailing_lf: bool,
}

/// Parses the INFO layout in `raw`, with `omitted` marking bytes beyond retained capacity.
///
/// Returns five absolute field offsets and terminal LF status, or `None` for an incomplete frame.
/// Header and type errors take precedence over trailing data, then field count precedes text validation.
///
/// # Errors
///
/// Returns the first framing, field length, UTF-8 or control character error.
///
/// A proper prefix needs more bytes. A suffix after a complete frame fails.
/// See [`cached_completion_matches_identity_after_every_transition`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/ble/canyonero.rs).
fn parse_layout(
    raw: &[u8],
    omitted: bool,
) -> Result<Option<FieldLayout>, DecodeError> {
    let Some(&marker) = raw.first() else {
        return Ok(None);
    };
    if marker != 0x1F {
        return Err(DecodeError::Marker);
    }
    let Some(&[_, kind, high, low]) = raw.first_chunk::<4>() else {
        return Ok(None);
    };
    let body_len = usize::from(u16::from_be_bytes([high, low]));
    if body_len > MAX_BODY_BYTES {
        return Err(DecodeError::UnsupportedSize);
    }
    match kind {
        0x91 => {}
        0xE0..=0xE5 | 0xEF => return Err(DecodeError::Remote(kind)),
        _ => return Err(DecodeError::UnexpectedType(kind)),
    }
    let end = body_len.strict_add(4);
    if omitted || raw.len() > end {
        return Err(DecodeError::TrailingData);
    }
    let Some(body) = raw.get(4..end) else {
        return Ok(None);
    };
    // Count before validating text so an ambiguous field boundary never
    // produces a partially interpreted identity.
    let (fields_body, trailing_lf) = match body.split(|&byte| byte == b'\n').count() {
        5 => (body, false),
        6 => (body.strip_suffix(b"\n").ok_or(DecodeError::FieldCount)?, true),
        _ => return Err(DecodeError::FieldCount),
    };
    let mut fields = [(0, 0); 5];
    let mut start = 4_u8;
    for (range, field) in fields.iter_mut().zip(fields_body.split(|&byte| byte == b'\n')) {
        if field.len() > MAX_FIELD_BYTES {
            return Err(DecodeError::FieldTooLong);
        }
        let text = str::from_utf8(field).map_err(|_encoding| DecodeError::InvalidUtf8)?;
        if text.chars().any(char::is_control) {
            return Err(DecodeError::ControlCharacter);
        }
        let length = u8::try_from(field.len()).map_err(|_width| DecodeError::FieldTooLong)?;
        // Absolute end <= 245; advancing past the last field reaches at most 246.
        let stop = start.strict_add(length);
        *range = (start, stop);
        start = stop.strict_add(1);
    }
    Ok(Some(FieldLayout { fields, trailing_lf }))
}

/// Borrows the five admitted `fields` from `raw` and preserves `trailing_lf`.
/// Returns an identity with absent values for empty fields.
///
/// # Errors
///
/// Rejects a range outside retained bytes or invalid text instead of substituting an empty field.
///
/// Only a validated five-field reply exposes borrowed text.
/// See [`cached_completion_matches_identity_after_every_transition`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/ble/canyonero.rs).
fn identity_view<'frame>(
    raw: &'frame [u8],
    fields: &[(u8, u8); 5],
    trailing_lf: bool,
) -> Result<Identity<'frame>, DecodeError> {
    let field = |(start, end): (u8, u8)| -> Result<Option<&'frame str>, DecodeError> {
        let bytes = raw
            .get(usize::from(start)..usize::from(end))
            .ok_or(DecodeError::Truncated)?;
        let text = str::from_utf8(bytes).map_err(|_encoding| DecodeError::InvalidUtf8)?;
        Ok((!text.is_empty()).then_some(text))
    };
    let &[vendor, model, hardware, serial, firmware] = fields;
    Ok(Identity {
        vendor: field(vendor)?,
        model: field(model)?,
        hardware: field(hardware)?,
        serial: field(serial)?,
        firmware: field(firmware)?,
        trailing_lf,
    })
}

/// Copies the fitting prefix of `bytes` into `storage` starting at `offset`.
/// Returns the initialized end, or `None` without writing on an invalid offset.
///
/// Feeding the header one byte at a time retains the prefix for the body.
/// See [`cached_completion_matches_identity_after_every_transition`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/ble/canyonero.rs).
fn append_prefix(
    storage: &mut [u8],
    offset: usize,
    bytes: &[u8],
) -> Option<usize> {
    let tail = storage.get_mut(offset..)?;
    let count = tail.len().min(bytes.len());
    tail.get_mut(..count)?.copy_from_slice(bytes.get(..count)?);
    Some(offset.strict_add(count))
}

/// Incremental one-frame decoder with a single raw buffer and borrowed text views.
/// Each push examines at most 245 retained bytes; suffixes fail without scanning.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::ble::canyonero::{DecodeStatus, FrameDecoder};
/// let mut decoder = FrameDecoder::new();
/// assert_eq!(
///     decoder.push(b"\x1f\x91\0\x05V\n\n\n\n"),
///     Ok(DecodeStatus::Complete),
///     "complete vendor frame"
/// );
/// assert_eq!(
///     decoder.identity().and_then(|id| id.vendor),
///     Some("V"),
///     "borrowed vendor"
/// );
/// ```
pub struct FrameDecoder {
    /// Received stream prefix, retained without normalization for later explicit export.
    raw: [u8; MAX_FRAME_BYTES],
    /// Initialized prefix length, bounded by `MAX_FRAME_BYTES`.
    len: u8,
    /// Total bytes supplied before the first fault, saturating at `u64::MAX`.
    observed: u64,
    /// First error is sticky; further pushes do not alter evidence.
    error: Option<DecodeError>,
    /// Validated field ranges as absolute byte offsets into raw.
    fields: [(u8, u8); 5],
    /// True after all five fields were validated and no suffix was observed.
    complete: bool,
    /// Whether the successful body used one additional terminal LF.
    trailing_lf: bool,
}

impl Default for FrameDecoder {
    /// Returns a new empty decoder with no received bytes or fault.
    ///
    /// A fresh decoder accepts an INFO frame containing only a serial number.
    /// See [`decoder_debug_omits_serial`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/ble/canyonero.rs).
    #[inline]
    fn default() -> Self { Self::new() }
}

impl FrameDecoder {
    /// Returns an empty decoder without reading any source.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::ble::canyonero::FrameDecoder;
    /// let decoder = FrameDecoder::new();
    /// assert_eq!(decoder.observed_bytes(), 0, "no input yet");
    /// assert_eq!(decoder.identity(), None, "no validated identity");
    /// ```
    #[must_use = "retain the decoder between chunks"]
    #[inline]
    pub const fn new() -> Self {
        Self {
            raw: [0; MAX_FRAME_BYTES],
            len: 0,
            observed: 0,
            error: None,
            fields: [(0, 0); 5],
            complete: false,
            trailing_lf: false,
        }
    }

    /// Appends `bytes` in stream order and returns framing progress or the first fault.
    /// Empty input is a no-op, not EOF. A complete frame plus any suffix fails in
    /// this same call; later nonempty input also revokes completion. At most 245
    /// prefix bytes are copied, with loss reported by `evidence_truncated`.
    ///
    /// # Errors
    ///
    /// Latches the first header, body, text or suffix error and retains the received prefix.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::ble::canyonero::{DecodeError, DecodeStatus, FrameDecoder};
    /// let mut decoder = FrameDecoder::new();
    /// assert_eq!(
    ///     decoder.push(b"\x1f\x91\0\x05V\n\n\n\n"),
    ///     Ok(DecodeStatus::Complete),
    ///     "complete vendor frame"
    /// );
    /// assert_eq!(
    ///     decoder.push(b"x"),
    ///     Err(DecodeError::TrailingData),
    ///     "suffix revokes completion"
    /// );
    /// assert_eq!(decoder.identity(), None, "no validated identity");
    /// ```
    #[inline]
    pub fn push(
        &mut self,
        bytes: &[u8],
    ) -> Result<DecodeStatus, DecodeError> {
        if let Some(error) = self.error {
            return Err(error);
        }
        let was_complete = self.complete;
        self.observed = self
            .observed
            .saturating_add(u64::try_from(bytes.len()).unwrap_or(u64::MAX));
        let Some(length) =
            append_prefix(&mut self.raw, usize::from(self.len), bytes).and_then(|end| u8::try_from(end).ok())
        else {
            self.complete = false;
            self.error = Some(DecodeError::UnsupportedSize);
            return Err(DecodeError::UnsupportedSize);
        };
        self.len = length;
        let result = if was_complete && !bytes.is_empty() {
            Err(DecodeError::TrailingData)
        } else {
            self.parse()
        };
        if let Err(error) = result {
            self.error = Some(error);
            self.complete = false;
        }
        result
    }

    /// Ends the stream: returns Complete only for one valid whole frame, otherwise
    /// latches Truncated or preserves the existing fault. Does not discard evidence.
    ///
    /// # Errors
    ///
    /// Incomplete input becomes `Truncated`. A previously recorded error always takes priority.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::ble::canyonero::{DecodeError, DecodeStatus, FrameDecoder};
    /// let mut decoder = FrameDecoder::new();
    /// assert_eq!(
    ///     decoder.push(b"\x1f"),
    ///     Ok(DecodeStatus::NeedMore),
    ///     "partial header"
    /// );
    /// assert_eq!(
    ///     decoder.finish(),
    ///     Err(DecodeError::Truncated),
    ///     "unfinished frame at EOF"
    /// );
    /// assert_eq!(
    ///     decoder.push(b"\x91"),
    ///     Err(DecodeError::Truncated),
    ///     "sticky EOF failure"
    /// );
    /// ```
    #[inline]
    pub const fn finish(&mut self) -> Result<DecodeStatus, DecodeError> {
        if let Some(error) = self.error {
            return Err(error);
        }
        if self.complete {
            return Ok(DecodeStatus::Complete);
        }
        self.error = Some(DecodeError::Truncated);
        Err(DecodeError::Truncated)
    }

    /// Returns the retained received prefix; no bytes are synthesized or normalized.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::ble::canyonero::{DecodeError, FrameDecoder};
    /// let mut decoder = FrameDecoder::new();
    /// assert_eq!(
    ///     decoder.push(b"bad"),
    ///     Err(DecodeError::Marker),
    ///     "invalid first byte"
    /// );
    /// assert_eq!(decoder.raw(), b"bad", "retain malformed bytes");
    /// ```
    #[must_use = "preserve the unmodified receive evidence"]
    #[inline]
    pub fn raw(&self) -> &[u8] { self.raw.get(..usize::from(self.len)).unwrap_or_default() }

    /// Returns bytes supplied before failure, saturating at `u64::MAX`.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::ble::canyonero::{DecodeError, FrameDecoder, MAX_FRAME_BYTES};
    /// let mut decoder = FrameDecoder::new();
    /// assert_eq!(
    ///     decoder.push(&[0; MAX_FRAME_BYTES + 1]),
    ///     Err(DecodeError::Marker),
    ///     "marker error takes priority"
    /// );
    /// assert_eq!(decoder.observed_bytes(), 246, "count the discarded byte");
    /// assert_eq!(decoder.raw().len(), 245, "bounded retained prefix");
    /// ```
    #[must_use = "compare the observed and retained byte counts"]
    #[inline]
    pub const fn observed_bytes(&self) -> u64 { self.observed }

    /// Returns true if supplied bytes exceeded the retained prefix capacity.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::ble::canyonero::{DecodeError, FrameDecoder, MAX_FRAME_BYTES};
    /// let mut decoder = FrameDecoder::new();
    /// assert!(!decoder.evidence_truncated(), "empty buffer");
    /// assert_eq!(
    ///     decoder.push(&[0; MAX_FRAME_BYTES + 1]),
    ///     Err(DecodeError::Marker),
    ///     "marker error takes priority"
    /// );
    /// assert!(decoder.evidence_truncated(), "omitted suffix");
    /// ```
    #[must_use = "distinguish a retained prefix from the entire input"]
    #[inline]
    pub const fn evidence_truncated(&self) -> bool { self.observed > u64::from(self.len) }

    /// Returns the big-endian declared body length once all four header bytes exist.
    /// This is evidence only and may exceed the accepted local limit.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::ble::canyonero::{DecodeError, FrameDecoder};
    /// let mut decoder = FrameDecoder::new();
    /// assert_eq!(decoder.declared_body_bytes(), None, "missing length header");
    /// assert_eq!(
    ///     decoder.push(b"\x1f\x91\x01\0"),
    ///     Err(DecodeError::UnsupportedSize),
    ///     "oversized declaration"
    /// );
    /// assert_eq!(
    ///     decoder.declared_body_bytes(),
    ///     Some(256),
    ///     "big-endian length survives rejection"
    /// );
    /// ```
    #[must_use = "inspect the declared length separately from admission"]
    #[inline]
    pub fn declared_body_bytes(&self) -> Option<u16> {
        (self.len >= 4).then(|| u16::from_be_bytes([self.raw[2], self.raw[3]]))
    }

    /// Returns the first decoder fault, or None while incomplete or valid.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::ble::canyonero::{DecodeError, FrameDecoder};
    /// let mut decoder = FrameDecoder::new();
    /// assert_eq!(decoder.error(), None, "fresh decoder");
    /// assert_eq!(
    ///     decoder.push(b"!"),
    ///     Err(DecodeError::Marker),
    ///     "reject unknown marker"
    /// );
    /// assert_eq!(
    ///     decoder.error(),
    ///     Some(DecodeError::Marker),
    ///     "retain first error"
    /// );
    /// ```
    #[must_use = "check the first sticky decoder failure"]
    #[inline]
    pub const fn error(&self) -> Option<DecodeError> { self.error }

    /// Returns cached whole-frame admission without constructing text views. Only
    /// successful parsing sets completion; a suffix or sticky fault revokes it.
    /// Session predicates use this exact [`Self::identity`] availability condition.
    ///
    /// A suffix after a valid frame revokes the cached identity.
    /// See [`cached_completion_matches_identity_after_every_transition`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/ble/canyonero.rs).
    const fn has_identity(&self) -> bool { self.complete && self.error.is_none() }

    /// Returns borrowed validated field text only while one whole frame remains valid.
    /// A later duplicate/suffix or any fault makes the identity unavailable.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::ble::canyonero::{DecodeStatus, FrameDecoder};
    /// let mut decoder = FrameDecoder::new();
    /// assert_eq!(decoder.identity(), None, "no validated identity");
    /// assert_eq!(
    ///     decoder.push(b"\x1f\x91\0\x05V\n\n\n\n"),
    ///     Ok(DecodeStatus::Complete),
    ///     "complete vendor frame"
    /// );
    /// assert_eq!(
    ///     decoder.identity().and_then(|id| id.vendor),
    ///     Some("V"),
    ///     "borrowed vendor"
    /// );
    /// ```
    #[must_use = "check whether a complete identity is available"]
    #[inline]
    pub fn identity(&self) -> Option<Identity<'_>> {
        if !self.complete || self.error.is_some() {
            return None;
        }
        identity_view(self.raw(), &self.fields, self.trailing_lf).ok()
    }

    /// Validates the retained header/body, returning progress or a local protocol error.
    /// Publishes field offsets/completion only after all fields pass shared borrowed
    /// validation. No caller-controlled loop exceeds the 245-byte raw buffer.
    ///
    /// # Errors
    ///
    /// Rejects malformed INFO while preserving the original receive buffer.
    ///
    /// A final field byte completes the view only after validation.
    /// See [`cached_completion_matches_identity_after_every_transition`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/ble/canyonero.rs).
    fn parse(&mut self) -> Result<DecodeStatus, DecodeError> {
        let Some(layout) = parse_layout(self.raw(), self.evidence_truncated())? else {
            return Ok(DecodeStatus::NeedMore);
        };
        self.fields = layout.fields;
        self.trailing_lf = layout.trailing_lf;
        self.complete = true;
        Ok(DecodeStatus::Complete)
    }
}

impl fmt::Debug for FrameDecoder {
    /// Show partial-frame bounds and error status without printing identity strings.
    ///
    /// # Errors
    ///
    /// Returns any error writing this summary to `f`.
    ///
    /// A completed frame shows its status without exposing the serial number.
    /// See [`decoder_debug_omits_serial`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/ble/canyonero.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("FrameDecoder")
            .field("len", &self.len)
            .field("observed", &self.observed)
            .field("complete", &self.complete)
            .field("error", &self.error)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
/// Cached completion must agree with borrowed identity admission after every mutation.
mod completion_tests {
    extern crate alloc;
    use self::alloc::format;
    use super::{DecodeError, DecodeStatus, FrameDecoder};

    /// Checks that valid private INFO text never appears in decoder diagnostics.
    ///
    /// # Panics
    ///
    /// Panics if the decoder rejects the serial field or includes it in debug output.
    #[test]
    fn decoder_debug_omits_serial() {
        let mut decoder = FrameDecoder::default();
        assert_eq!(
            decoder.push(b"\x1f\x91\0\x0a\n\n\nhidden\n"),
            Ok(DecodeStatus::Complete)
        );
        assert_eq!(decoder.identity().and_then(|id| id.serial), Some("hidden"));
        let summary = format!("{decoder:?}");
        assert!(summary.contains("complete: true"));
        assert!(!summary.contains("hidden"));
    }

    /// Prefixes, all byte mutations, EOF and sticky suffix failures retain identical admission.
    ///
    /// # Panics
    ///
    /// Panics if completion, identity, raw bytes or fault state disagree.
    #[test]
    fn cached_completion_matches_identity_after_every_transition() {
        let valid = *b"\x1f\x91\0\x09A\nB\nC\nD\nE";
        for offset in 0..valid.len() {
            for byte in 0..=u8::MAX {
                let mut bytes = valid;
                let selected = bytes.get_mut(offset);
                assert!(selected.is_some(), "every fixture byte can be mutated");
                if let Some(position) = selected {
                    *position = byte;
                }
                let mut decoder = FrameDecoder::new();
                assert!(!decoder.has_identity());
                for chunk in bytes.chunks(1) {
                    let progress = decoder.push(chunk);
                    assert_eq!(
                        progress == Ok(DecodeStatus::Complete),
                        decoder.has_identity(),
                        "completion status at mutated byte {offset}"
                    );
                    assert_eq!(decoder.has_identity(), decoder.identity().is_some());
                }
                let finished = decoder.finish();
                assert_eq!(
                    finished == Ok(DecodeStatus::Complete),
                    decoder.has_identity(),
                    "EOF status at mutated byte {offset}"
                );
                assert_eq!(decoder.has_identity(), decoder.identity().is_some());
                let failure = finished.and(Err(DecodeError::TrailingData));
                assert_eq!(
                    decoder.push(b"suffix"),
                    failure,
                    "suffix must revoke success or preserve the first fault"
                );
                assert!(!decoder.has_identity());
                assert!(decoder.identity().is_none());
                assert_eq!(
                    decoder.push(&valid),
                    failure,
                    "fresh bytes must not clear a sticky fault"
                );
                assert!(!decoder.has_identity());
                assert!(decoder.identity().is_none());
            }
        }
        for end in 0..valid.len() {
            let mut decoder = FrameDecoder::new();
            assert_eq!(
                decoder.push(valid.split_at(end).0),
                Ok(DecodeStatus::NeedMore),
                "proper prefix of {end} bytes"
            );
            assert!(!decoder.has_identity());
            assert_eq!(decoder.finish(), Err(DecodeError::Truncated), "EOF after {end} bytes");
            assert!(!decoder.has_identity());
            assert!(decoder.identity().is_none());
        }
    }
}
