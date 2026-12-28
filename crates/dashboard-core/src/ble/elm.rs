//! Incremental ELM ASCII framing and explicitly configured raw CAN replies.
//!
//! # Examples
//!
//! ```
//! use dashboard_core::ble::elm::{Event, Parser, frame};
//! let mut parser = Parser::new();
//! for &byte in b"7E8 1 04" {
//!     assert_eq!(parser.push(byte), Ok(Event::None), "buffer one character");
//! }
//! let line = parser.push(b'\r');
//! assert!(matches!(line, Ok(Event::Line(text)) if frame(&text).is_ok_and(|can| can.data() == [4])), "decode the complete CAN payload");
//! assert_eq!(parser.push(b'>'), Ok(Event::Prompt), "next command boundary");
//! ```
use core::{fmt, mem};

use heapless::Vec;

use crate::diagnostics::CanFrame;

/// Maximum printable bytes in one ELM line, excluding CR/LF and prompt.
pub const LINE_CAPACITY: usize = 64;
/// Maximum reassembled diagnostic payload bytes, including positive/negative reply prefix.
pub const PAYLOAD_CAPACITY: usize = 64;

/// Bounded framing/reassembly classification shared by the parser and session.
///
/// # Examples
///
/// ```
/// use dashboard_core::ble::elm::{Error, LINE_CAPACITY, frame};
/// assert_eq!(
///     frame(&[b' '; LINE_CAPACITY + 1]),
///     Err(Error::Overflow),
///     "reject oversized lines before scanning"
/// );
/// assert_eq!(
///     frame(b"7E8 1"),
///     Err(Error::Frame),
///     "one payload byte is missing"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Line, notification or reassembly capacity was exceeded.
    Overflow,
    /// Stream contained a byte outside permitted printable ASCII/control delimiters.
    Ascii,
    /// Prompt placement, CAN grammar or terminal parser state is invalid.
    Frame,
    /// ISO-TP consecutive-frame ordering disagrees with the expected nibble.
    Sequence,
    /// A CAN reply came from an identifier other than the expected engine source.
    Foreign,
    /// Prompt arrived before a complete acceptable reply.
    Incomplete,
}

/// Result of consuming one ASCII stream byte.
///
/// # Examples
///
/// ```
/// use dashboard_core::ble::elm::{Event, Parser};
/// let mut parser = Parser::new();
/// assert_eq!(parser.push(b'A'), Ok(Event::None), "wait for delimiter");
/// assert!(matches!(parser.push(b'\r'), Ok(Event::Line(line)) if line.as_slice() == b"A"), "one-byte line");
/// ```
#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    /// No complete line or prompt yet, including empty CR/LF separators.
    None,
    /// Nonempty line completed by CR or LF.
    Line(
        /// Owned line bytes with no terminator.
        Vec<u8, LINE_CAPACITY>,
    ),
    /// Prompt at an empty line boundary; session still validates reply completeness.
    Prompt,
}

/// Incremental ASCII line/prompt parser that permanently poisons itself after an error.
///
/// # Examples
///
/// ```
/// use dashboard_core::ble::elm::{Error, Event, Parser};
/// let mut parser = Parser::new();
/// assert_eq!(parser.push(0x80), Err(Error::Ascii), "non-ASCII input");
/// assert_eq!(
///     parser.push(b'>'),
///     Err(Error::Frame),
///     "prompt cannot recover a failed parser"
/// );
/// assert_eq!(
///     Parser::new().push(b'>'),
///     Ok(Event::Prompt),
///     "fresh parser accepts a prompt"
/// );
/// ```
#[derive(Default)]
pub struct Parser {
    /// Current printable line prefix, at most 64 bytes.
    line: Vec<u8, LINE_CAPACITY>,
    /// Any previous parse/capacity error; only replacing the parser clears it.
    failed: bool,
}
impl Parser {
    /// Returns an empty unfailed parser without stream state from an earlier transaction.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ble::elm::{Event, Parser};
    /// assert_eq!(
    ///     Parser::new().push(b'\n'),
    ///     Ok(Event::None),
    ///     "no pending bytes at startup"
    /// );
    /// ```
    #[inline]
    #[must_use = "Retain the parser across all fragments of a response."]
    pub const fn new() -> Self {
        Self {
            line: Vec::new(),
            failed: false,
        }
    }

    /// Consumes `byte` into `self`, returning a complete line, boundary prompt or no event.
    ///
    /// CR or LF delivers a nonempty line and leaves the parser ready for the next byte.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Overflow`] above 64 printable bytes, [`Error::Ascii`] for bytes
    /// outside 0x20..=0x7E other than CR/LF, or [`Error::Frame`] for a mid-line prompt.
    /// Each error clears the line and permanently rejects further bytes with [`Error::Frame`].
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ble::elm::{Error, Event, Parser};
    /// let mut parser = Parser::new();
    /// assert_eq!(parser.push(b'X'), Ok(Event::None), "buffer the first byte");
    /// assert_eq!(parser.push(b'>'), Err(Error::Frame), "missing line break");
    /// ```
    #[inline]
    pub fn push(
        &mut self,
        byte: u8,
    ) -> Result<Event, Error> {
        if self.failed {
            return Err(Error::Frame);
        }
        let result = match byte {
            b'\r' | b'\n' if self.line.is_empty() => Ok(Event::None),
            b'\r' | b'\n' => Ok(Event::Line(mem::take(&mut self.line))),
            b'>' if self.line.is_empty() => Ok(Event::Prompt),
            b'>' => Err(Error::Frame),
            0x20..=0x7E => {
                self.line
                    .push(byte)
                    .map(|()| Event::None)
                    .map_err(|_rejected_byte| Error::Overflow)
            }
            _ => Err(Error::Ascii),
        };
        if result.is_err() {
            self.failed = true;
            self.line.clear();
        }
        result
    }
}

/// Returns a classic 11-bit CAN frame decoded from a raw `line` with headers and DLC.
///
/// Three hexadecimal identifier digits precede a single DLC digit (0..=8) and
/// exactly that many two-digit octets. ASCII spaces separate fields. Repeated,
/// leading and trailing spaces are permitted. Both letter cases are valid.
///
/// # Errors
///
/// Returns [`Error::Overflow`] above [`LINE_CAPACITY`] bytes. Incorrect widths,
/// field counts, invalid hex, extended identifiers and invalid DLC return [`Error::Frame`].
///
/// # Examples
///
/// ```
/// use dashboard_core::ble::elm::{Error, frame};
/// let reply = frame(b" 7e8  2 aF 00 ");
/// assert!(
///     reply.is_ok_and(|can| can.id() == 0x7E8 && can.data() == [0xAF, 0]),
///     "honor DLC and spacing"
/// );
/// assert_eq!(
///     frame(b"800 0"),
///     Err(Error::Frame),
///     "11-bit identifiers end at 7FF"
/// );
/// ```
#[inline]
pub fn frame(line: &[u8]) -> Result<CanFrame, Error> {
    if line.len() > LINE_CAPACITY {
        return Err(Error::Overflow);
    }
    let mut parts = line.split(|byte| *byte == b' ').filter(|part| !part.is_empty());
    let Some(&[high, middle, low]) = parts.next() else {
        return Err(Error::Frame);
    };
    let id = u16::from_be_bytes([hex(high)?, (hex(middle)? << 4_u32) | hex(low)?]);
    let Some(&[length]) = parts.next() else {
        return Err(Error::Frame);
    };
    let mut data = [0; 8];
    let payload = data.get_mut(..usize::from(hex(length)?)).ok_or(Error::Frame)?;
    for byte in &mut *payload {
        let Some(&[upper, lower]) = parts.next() else {
            return Err(Error::Frame);
        };
        *byte = (hex(upper)? << 4_u32) | hex(lower)?;
    }
    if parts.next().is_some() {
        return Err(Error::Frame);
    }
    CanFrame::new(id, payload).map_err(|_invalid_frame| Error::Frame)
}

/// Returns the nibble 0..=15 represented by ASCII hex `byte`, accepting either case.
///
/// [`all_bytes_have_exact_stream_and_hex_classifications`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/ble/elm.rs)
/// checks both cases of F map to 15 and G is rejected.
///
/// # Errors
///
/// Returns [`Error::Frame`] for every non-hexadecimal byte.
const fn hex(byte: u8) -> Result<u8, Error> {
    match byte {
        b'0'..=b'9' => Ok(byte & 0x0F),
        b'A' | b'a' => Ok(10),
        b'B' | b'b' => Ok(11),
        b'C' | b'c' => Ok(12),
        b'D' | b'd' => Ok(13),
        b'E' | b'e' => Ok(14),
        b'F' | b'f' => Ok(15),
        _ => Err(Error::Frame),
    }
}

impl fmt::Debug for Parser {
    /// Expose retained length and poison state without the adapter reply.
    ///
    /// # Errors
    ///
    /// Returns any error writing this summary to `f`.
    ///
    /// [`all_bytes_have_exact_stream_and_hex_classifications`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/ble/elm.rs)
    /// verifies that a pending line contributes only its length.
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("Parser")
            .field("line_len", &self.line.len())
            .field("failed", &self.failed)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
/// Stream poison, prompt-boundary and strict raw-CAN grammar regressions.
mod tests {
    extern crate alloc;

    use self::alloc::format;
    use self::alloc::string::String;
    use super::*;
    use crate::ble::session::fixture_checks::{Checked as _, check, check_eq};

    /// Returns unit after checking line buffering, CRLF handling and separate prompt
    /// publication, excluding framing bytes from CAN data.
    ///
    /// # Errors
    ///
    /// Return the first unexpected parser result or missing fixture value.
    #[test]
    fn stream_waits_for_line_boundaries_and_preserves_prompt() -> Result<(), String> {
        let mut parser = Parser::new();
        for byte in b"7E8 8 03 41 05 82 00 00 00 00" {
            check_eq!(parser.push(*byte), Ok(Event::None));
        }
        let completed = parser.push(b'\r').checked()?;
        let Event::Line(line) = completed else {
            return Err(format!("expected CAN line, received {completed:?}"));
        };
        check_eq!(frame(&line).checked()?.data(), &[3, 0x41, 5, 130, 0, 0, 0, 0]);
        check_eq!(parser.push(b'\n'), Ok(Event::None));
        check_eq!(parser.push(b'>'), Ok(Event::Prompt));
        Ok(())
    }

    /// Checks that a full 64-byte line survives parser reuse without including its terminator.
    ///
    /// # Errors
    ///
    /// Return the first unexpected parser result or missing fixture value.
    #[test]
    fn full_line_keeps_its_bytes_after_the_next_line_starts() -> Result<(), String> {
        let mut parser = Parser::new();
        for byte in [b'A'; 64] {
            check_eq!(parser.push(byte), Ok(Event::None));
        }
        let completed = parser.push(b'\r');
        check_eq!(parser.push(b'B'), Ok(Event::None));
        check!(matches!(completed, Ok(Event::Line(line)) if line.as_slice() == [b'A'; 64]));
        check!(matches!(parser.push(b'\n'), Ok(Event::Line(line)) if line.as_slice() == b"B"));
        Ok(())
    }

    /// Returns unit after checking exact line capacity and non-ASCII poison retention;
    /// delimiters must never recover a failed transaction parser.
    ///
    /// # Errors
    ///
    /// Return the first unexpected parser result or missing fixture value.
    #[test]
    fn overflow_and_non_ascii_poison_parser() -> Result<(), String> {
        let mut parser = Parser::new();
        for _ in 0_usize..64 {
            check_eq!(parser.push(b'A'), Ok(Event::None));
        }
        check_eq!(parser.push(b'A'), Err(Error::Overflow));
        check_eq!(parser.push(b'\r'), Err(Error::Frame));
        let mut invalid = Parser::new();
        check_eq!(invalid.push(0xFF), Err(Error::Ascii));
        check_eq!(invalid.push(b'>'), Err(Error::Frame));
        Ok(())
    }

    /// Returns unit after rejecting absent headers/DLC, extended identifiers, width/count
    /// errors and bad hex while admitting lowercase.
    ///
    /// # Errors
    ///
    /// Return the first unexpected parser result or missing fixture value.
    #[test]
    fn headers_dlc_and_exact_octets_are_mandatory() -> Result<(), String> {
        for line in [
            b"41 05 82".as_slice(),
            b"7E8 8 03 41 05 82",
            b"18DAF110 4 03 41 05 82",
            b"7E8 4 03 41 5 82",
            b"7E8 9 03 41 05 82",
            b"7E8 4 03 41 05 GG",
            b"7E8 0 00",
            b"7E8 01 00",
            b"7E8 1 000",
            b"7E8 1\t00",
            b"800 0",
            b"FFF 0",
            b"7FF A",
            b"7FF G",
            b"7GG 0",
        ] {
            check_eq!(frame(line), Err(Error::Frame), "{line:?}");
        }
        let empty = frame(b"  7FF  0 ").checked()?;
        check_eq!(empty.id(), 0x7FF);
        check!(empty.data().is_empty());
        check_eq!(frame(b"000 1 00").checked()?.id(), 0);
        check_eq!(frame(b"7e8 4 03 41 05 82").checked()?.id(), 0x7E8);
        Ok(())
    }

    /// Returns unit after confirming the standalone CAN parser rejects oversized input
    /// before scanning its whitespace, even outside the stream parser.
    ///
    /// # Errors
    ///
    /// Return the first unexpected parser result or missing fixture value.
    #[test]
    fn standalone_frame_decoder_also_bounds_input_work() -> Result<(), String> {
        let mut line = [b' '; 1024];
        let prefix = b"7E8 4 03 41 05 82";
        line.get_mut(..prefix.len()).checked()?.copy_from_slice(prefix);
        check_eq!(frame(line.get(..64).checked()?).checked()?.data(), &[3, 0x41, 5, 130]);
        check_eq!(frame(line.get(..65).checked()?), Err(Error::Overflow));
        check_eq!(frame(&line), Err(Error::Overflow));
        Ok(())
    }

    /// Verify the exact byte alphabet, including both cases and redaction of pending data.
    ///
    /// # Errors
    ///
    /// Return the first changed event, nibble, poison outcome or debug disclosure.
    #[test]
    fn all_bytes_have_exact_stream_and_hex_classifications() -> Result<(), String> {
        for byte in u8::MIN..=u8::MAX {
            let digit = char::from(byte).to_digit(16).map(u8::try_from).transpose().checked()?;
            check_eq!(hex(byte), digit.ok_or(Error::Frame), "digit {byte}");
            let mut parser = Parser::new();
            let event = parser.push(byte);
            match byte {
                b'>' => check_eq!(event, Ok(Event::Prompt)),
                b'\r' | b'\n' => check_eq!(event, Ok(Event::None)),
                0x20..=0x7E => {
                    check_eq!(event, Ok(Event::None));
                    let line = parser.push(b'\r');
                    check!(matches!(line, Ok(Event::Line(data)) if data.as_slice() == [byte]));
                }
                _ => {
                    check_eq!(event, Err(Error::Ascii));
                    check_eq!(parser.push(b'\r'), Err(Error::Frame));
                }
            }
        }
        let mut partial = Parser::new();
        for &byte in b"private" {
            check_eq!(partial.push(byte), Ok(Event::None));
        }
        let summary = format!("{partial:?}");
        check!(summary.contains("line_len: 7"));
        check!(!summary.contains("private"));
        check_eq!(partial.push(b'>'), Err(Error::Frame));
        check_eq!(partial.push(b'\n'), Err(Error::Frame));
        check!(format!("{partial:?}").contains("line_len: 0"));
        Ok(())
    }
}
