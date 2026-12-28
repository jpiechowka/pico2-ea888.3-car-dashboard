//! Bounded incremental UTF-8 decoding, terminal-control removal, secret redaction and log framing.
//!
//! # Examples
//!
//! ```rust
//! use studio_helper::jobs::logs::StreamFramer;
//! let mut output = Vec::new();
//! let result = StreamFramer::new(&[]).and_then(|mut stream| {
//!     stream.push(b"ready\r\n", |text, progress| output.push((text, progress)))?;
//!     stream.finish(|text, progress| output.push((text, progress)))
//! });
//! assert_eq!(result, Ok(()), "complete stream");
//! assert_eq!(output, vec![("ready".to_owned(), true)], "CRLF counts once");
//! ```
use core::{fmt, mem, str};

use dashboard_helper_protocol::{Error, Source, StageId};
/// Trusted native ingestion data. Process output must be produced by `StreamFramer`;
/// no raw pipe or control-frame bytes may bypass that single sanitizer.
///
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::{ProbeStage, Source, StageId};
/// use studio_helper::jobs::ingress::process_log_channel;
/// use studio_helper::jobs::logs::LogInput;
/// let item = LogInput {
///     stage: StageId::Probe(ProbeStage::DeviceDetection),
///     source: Source::Internal,
///     text: "ready".into(),
///     progress: false,
/// };
/// let (sender, receiver) = process_log_channel();
/// assert_eq!(sender.try_send(item.clone()), Ok(true), "queued");
/// assert_eq!(receiver.try_recv(), Ok(Some(item)), "already sanitized");
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogInput {
    /// Job stage owning this already-sanitized message.
    pub stage: StageId,
    /// stdout, stderr or helper-produced source classification.
    pub source: Source,
    /// Sanitized bounded text; native tool output must pass through `StreamFramer` first.
    pub text: String,
    /// Carriage-return progress update rather than an ordinary newline record.
    pub progress: bool,
}
#[derive(Clone, Copy)]
/// Incremental terminal escape parser, retained across raw chunks so split controls cannot bypass sanitization.
enum Escape {
    /// Ordinary printable content or a new escape introducer.
    Text,
    /// ESC received, awaiting its sequence discriminator.
    Esc,
    /// ESC intermediate-byte sequence, consumed through its final byte.
    EscIntermediate,
    /// CSI control sequence, consumed through its final byte.
    Csi,
    /// OSC/DCS/SOS/PM/APC string, consumed through BEL or string terminator.
    String,
    /// ESC inside a control string, awaiting backslash termination.
    StringEsc,
}
/// One stream's bounded decoder/sanitizer/redactor. No Debug: secret patterns are private.
///
/// # Examples
///
/// ```rust
/// use studio_helper::jobs::logs::StreamFramer;
/// let mut output = Vec::new();
/// let result = StreamFramer::new(&[]).and_then(|mut stream| {
///     stream.push(b"o\x1b[31m", |text, _| output.push(text))?;
///     stream.push(b"k\n", |text, _| output.push(text))?;
///     stream.finish(|text, _| output.push(text))
/// });
/// assert_eq!(result, Ok(()), "decode");
/// assert_eq!(output, vec!["ok".to_owned()], "strip terminal sequence");
/// ```
pub struct StreamFramer {
    /// At most three exact 64-byte lowercase hexadecimal secret patterns, excluded from Debug output.
    secrets: Vec<[u8; 64]>,
    /// Pending incomplete UTF-8 scalar bytes, at most the decoder's four-byte scalar bound.
    utf8: Vec<u8>,
    /// Current escape-removal state.
    escape: Escape,
    /// Sanitized characters withheld to detect secrets split across chunks/lines, normally below 64 bytes.
    lookbehind: String,
    /// Current sanitized line fragment, at most 256 UTF-8 bytes.
    line: String,
    /// Previous framed character was CR, so a following LF is suppressed as the same delimiter.
    last_cr: bool,
    /// finish completed; further pushes, registrations and finish calls are rejected.
    closed: bool,
}

impl fmt::Debug for StreamFramer {
    /// Write the pending byte count and close state without log text or secrets to `f`.
    ///
    /// # Errors
    ///
    /// Return the first formatting error from `f`.
    ///
    /// A diagnostic during a split secret never includes its spelling.
    /// See [`split_log_replay_handles_invalid_utf8_and_redaction`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/jobs/logs.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("StreamFramer")
            .field("utf8_bytes", &self.utf8.len())
            .field("closed", &self.closed)
            .finish_non_exhaustive()
    }
}
impl StreamFramer {
    /// Register on every associated stream before delivering a newly generated nonce.
    /// Existing decoder/redactor state is retained; patterns live through output closure.
    /// Returns success for unique lowercase 64-hex-byte `secret`; closed, fourth-pattern and malformed/duplicate inputs
    /// fail without changing registered patterns. Already-emitted text cannot be retroactively redacted.
    ///
    /// # Errors
    ///
    /// A closed stream, fourth secret, duplicate or noncanonical secret leaves the pattern set unchanged.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_helper_protocol::Error;
    /// use studio_helper::jobs::logs::StreamFramer;
    /// let pattern = "a".repeat(64);
    /// let result = StreamFramer::new(&[]).and_then(|mut stream| {
    ///     StreamFramer::register_secret(&mut stream, &pattern)?;
    ///     StreamFramer::register_secret(&mut stream, &pattern)
    /// });
    /// assert_eq!(result, Err(Error::Schema), "duplicate secret");
    /// ```
    #[inline]
    pub fn register_secret(
        &mut self,
        secret: &str,
    ) -> Result<(), Error> {
        if self.closed {
            return Err(Error::Closed);
        }
        if self.secrets.len() == 3 {
            return Err(Error::Bounds);
        }
        if secret.len() != 64
            || !secret
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(Error::Schema);
        }
        let mut pattern = [0; 64];
        pattern.copy_from_slice(secret.as_bytes());
        if self.secrets.contains(&pattern) {
            return Err(Error::Schema);
        }
        self.secrets.push(pattern);
        Ok(())
    }

    /// Returns an open framer with at most three validated unique `patterns`; malformed/duplicate/bounds errors reject
    /// construction.
    ///
    /// # Errors
    ///
    /// Rejects more than three entries, duplicates or any pattern other than 64 lowercase hexadecimal characters.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_helper_protocol::Error;
    /// use studio_helper::jobs::logs::StreamFramer;
    /// assert!(
    ///     matches!(StreamFramer::new(&["bad"]), Err(Error::Schema)),
    ///     "not 64 hexadecimal characters"
    /// );
    /// ```
    #[inline]
    pub fn new(patterns: &[&str]) -> Result<Self, Error> {
        if patterns.len() > 3 {
            return Err(Error::Bounds);
        }
        let mut frame = Self {
            secrets: Vec::new(),
            utf8: Vec::with_capacity(4),
            escape: Escape::Text,
            lookbehind: String::with_capacity(68),
            line: String::with_capacity(256),
            last_cr: false,
            closed: false,
        };
        for secret in patterns {
            frame.register_secret(secret)?;
        }
        Ok(frame)
    }

    /// Returns pending decoder/lookbehind/line byte lengths, excluding allocated capacity and secret patterns.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use studio_helper::jobs::logs::StreamFramer;
    /// let mut output = Vec::new();
    /// let result = StreamFramer::new(&[]).and_then(|mut stream| {
    ///     stream.push(&[0xE2], |text, _| output.push(text))?;
    ///     Ok(StreamFramer::retained_bytes(&stream))
    /// });
    /// assert_eq!(result, Ok(1), "incomplete scalar");
    /// assert!(output.is_empty(), "no premature replacement");
    /// ```
    #[must_use = "check the pending byte count before closure"]
    #[inline]
    pub const fn retained_bytes(&self) -> usize {
        self.utf8
            .len()
            .strict_add(self.lookbehind.len())
            .strict_add(self.line.len())
    }

    /// Consumes up to 4096 raw `bytes`, delivering bounded owned `(text, progress)` fragments through `emit`.
    /// Returns closed/bounds errors before consuming input; malformed UTF-8 becomes replacement characters,
    /// incomplete scalars/escapes remain pending. Callback panics propagate after partial state/output effects.
    ///
    /// # Errors
    ///
    /// Fails before processing any bytes when closed or given more than 4096 bytes.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_helper_protocol::Error;
    /// use studio_helper::jobs::logs::StreamFramer;
    /// let mut output = Vec::new();
    /// let result = StreamFramer::new(&[]).and_then(|mut stream| {
    ///     StreamFramer::push(&mut stream, &[0; 4097], |text, _| output.push(text))
    /// });
    /// assert_eq!(result, Err(Error::Bounds), "oversized input");
    /// assert!(output.is_empty(), "no partial output");
    /// ```
    #[inline]
    pub fn push<Emit>(
        &mut self,
        bytes: &[u8],
        mut emit: Emit,
    ) -> Result<(), Error>
    where
        Emit: FnMut(String, bool),
    {
        if self.closed {
            return Err(Error::Closed);
        }
        if bytes.len() > 4096 {
            return Err(Error::Bounds);
        }
        for &byte in bytes {
            self.utf8.push(byte);
            loop {
                match str::from_utf8(&self.utf8) {
                    Ok(valid) => {
                        // The preceding prefix was empty or a single incomplete scalar.
                        // A new byte can finish only one character.
                        let decoded = valid.chars().next();
                        self.utf8.clear();
                        if let Some(scalar) = decoded {
                            self.sanitize(scalar, &mut emit);
                        }
                        break;
                    }
                    Err(error) => {
                        let Some(width) = error.error_len() else {
                            break;
                        };
                        drop(self.utf8.drain(..width));
                        self.sanitize('\u{fffd}', &mut emit);
                        if self.utf8.is_empty() {
                            break;
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Removes terminal escapes/control characters from decoded `scalar`, forwarding printable text and CR/LF/tab to
    /// `emit` through redaction/framing. Escape state survives chunk boundaries and unclosed strings suppress following
    /// payload.
    ///
    /// A terminal title and colour sequence disappear before redaction.
    /// See [`split_log_replay_handles_invalid_utf8_and_redaction`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/jobs/logs.rs).
    fn sanitize(
        &mut self,
        scalar: char,
        emit: &mut impl FnMut(String, bool),
    ) {
        use Escape::{Csi, Esc, EscIntermediate, String, StringEsc, Text};
        match self.escape {
            Esc => {
                self.escape = match scalar {
                    '[' => Csi,
                    ']' | 'P' | 'X' | '^' | '_' => String,
                    '\u{20}'..='\u{2f}' => EscIntermediate,
                    _ => Text,
                };
                return;
            }
            EscIntermediate => {
                if ('\u{30}'..='\u{7e}').contains(&scalar) {
                    self.escape = Text;
                }
                return;
            }
            Csi => {
                if ('\u{40}'..='\u{7e}').contains(&scalar) {
                    self.escape = Text;
                }
                return;
            }
            String => {
                self.escape = match scalar {
                    '\u{7}' | '\u{9c}' => Text,
                    '\u{1b}' => StringEsc,
                    _ => String,
                };
                return;
            }
            StringEsc => {
                self.escape = if scalar == '\\' { Text } else { String };
                return;
            }
            Text => {}
        }
        match scalar {
            '\u{1b}' => self.escape = Esc,
            '\u{9b}' => self.escape = Csi,
            '\u{90}' | '\u{98}' | '\u{9d}' | '\u{9e}' | '\u{9f}' => self.escape = String,
            '\r' | '\n' | '\t' => self.redact(scalar, emit),
            _ if scalar.is_control() => {}
            _ => self.redact(scalar, emit),
        }
    }

    /// Checks sanitized `scalar` against registered secret prefixes before framing output through `emit`.
    /// Keeps a bounded suffix for cross-chunk matches and substitutes `[redacted]` for each complete exact pattern.
    ///
    /// A 64-character secret split by an escape emits only the replacement marker.
    /// See [`split_log_replay_handles_invalid_utf8_and_redaction`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/jobs/logs.rs).
    fn redact(
        &mut self,
        scalar: char,
        emit: &mut impl FnMut(String, bool),
    ) {
        if self.secrets.is_empty() {
            self.frame(scalar, emit);
            return;
        }
        self.lookbehind.push(scalar);
        while self.lookbehind.len() >= 64
            && let Some(first) = self.lookbehind.chars().next()
        {
            if self
                .secrets
                .iter()
                .any(|pattern| self.lookbehind.as_bytes().starts_with(pattern))
            {
                self.lookbehind.replace_range(..64, "");
                for marker in "[redacted]".chars() {
                    self.frame(marker, emit);
                }
            } else {
                self.lookbehind.replace_range(..first.len_utf8(), "");
                self.frame(first, emit);
            }
        }
    }

    /// Adds sanitized/redacted `scalar` to a <=256-byte UTF-8 fragment, delivering completed fragments through `emit`.
    /// CR emits progress, LF emits ordinary text, CRLF emits once; empty delimiter-only lines are omitted.
    ///
    /// A carriage return followed by a line feed emits a single progress line.
    /// See [`split_log_replay_handles_invalid_utf8_and_redaction`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/jobs/logs.rs).
    fn frame(
        &mut self,
        scalar: char,
        emit: &mut impl FnMut(String, bool),
    ) {
        if scalar == '\n' && self.last_cr {
            self.last_cr = false;
            return;
        }
        self.last_cr = scalar == '\r';
        if scalar == '\r' || scalar == '\n' {
            if !self.line.is_empty() {
                emit(mem::take(&mut self.line), scalar == '\r');
            }
            return;
        }
        if self.line.len().strict_add(scalar.len_utf8()) > 256 {
            emit(mem::take(&mut self.line), false);
        }
        self.line.push(scalar);
    }

    /// Flushes pending decoder/redaction/line state through `emit`, then closes the stream; returns Closed if already
    /// finished. A partial UTF-8 scalar becomes replacement text unless inside a discarded escape sequence; a
    /// partial secret prefix is emitted because it cannot form a complete registered secret. Callback panics can
    /// leave partial output/state.
    ///
    /// # Errors
    ///
    /// A repeated close returns `Closed` without emitting the final fragment again.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_helper_protocol::Error;
    /// use studio_helper::jobs::logs::StreamFramer;
    /// let mut output = Vec::new();
    /// let result = StreamFramer::new(&[]).and_then(|mut stream| {
    ///     stream.push(b"tail", |text, _| output.push(text))?;
    ///     StreamFramer::finish(&mut stream, |text, _| output.push(text))?;
    ///     StreamFramer::finish(&mut stream, |text, _| output.push(text))
    /// });
    /// assert_eq!(result, Err(Error::Closed), "second finish");
    /// assert_eq!(output, vec!["tail".to_owned()], "emit trailing text once");
    /// ```
    #[inline]
    pub fn finish<Emit>(
        &mut self,
        mut emit: Emit,
    ) -> Result<(), Error>
    where
        Emit: FnMut(String, bool),
    {
        if self.closed {
            return Err(Error::Closed);
        }
        if !self.utf8.is_empty() {
            self.utf8.clear();
            self.sanitize('\u{fffd}', &mut emit);
        }
        let pending = mem::take(&mut self.lookbehind);
        for scalar in pending.chars() {
            self.frame(scalar, &mut emit);
        }
        if !self.line.is_empty() {
            emit(mem::take(&mut self.line), false);
        }
        self.closed = true;
        Ok(())
    }
}

#[cfg(test)]
/// Byte-stream replay with synthetic inputs only.
mod tests {
    use super::{Error, StreamFramer};
    use crate::fixture_checks::{Checked as _, check, check_eq};

    /// Returns unit when every split reconstructs the same text without exposing the secret.
    ///
    /// # Errors
    ///
    /// Reports a changed scalar, incomplete escape filtering, leaked secret or duplicated final output.
    #[test]
    fn split_log_replay_handles_invalid_utf8_and_redaction() -> Result<(), String> {
        let secret = "a".repeat(64);
        let input = format!(
            "before\x1b]title\x07{}\x1b[0m{}\r\n\u{20ac}",
            "a".repeat(31),
            "a".repeat(33)
        );
        let mut bytes = input.into_bytes();
        bytes.extend_from_slice(&[0xE2, 0x82, b'!', 0xC2]);
        for split in 0..=bytes.len() {
            let fragments = bytes.split_at_checked(split).checked()?;
            let mut framer = StreamFramer::new(&[&secret]).checked()?;
            let mut output = Vec::new();
            for fragment in <[_; 2]>::from(fragments) {
                framer
                    .push(fragment, |line, progress| output.push((line, progress)))
                    .checked()?;
                check!(framer.retained_bytes() <= 323);
                check!(!format!("{framer:?}").contains(&secret));
            }
            framer
                .finish(|line, progress| output.push((line, progress)))
                .checked()?;
            check_eq!(
                framer.finish(|line, progress| output.push((line, progress))),
                Err(Error::Closed)
            );
            check_eq!(
                output,
                vec![
                    ("before[redacted]".to_owned(), true),
                    ("\u{20ac}\u{fffd}!\u{fffd}".to_owned(), false)
                ],
                "split {split}"
            );
            check_eq!(framer.retained_bytes(), 0);
        }
        Ok(())
    }
}
