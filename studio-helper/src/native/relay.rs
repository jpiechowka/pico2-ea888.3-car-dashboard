//! Optional browser context sink. Admission never waits for terminal output.
//!
//! # Examples
//!
//! ```
//! use studio_helper::relay::Relay;
//!
//! let relay=Relay::new();
//! let request=br#"{"version":1,"events":[{"severity":"Warn","category":"Storage",
//! "code":"storage.failed","workspace":"Diagnostics","sequence":"2","client_elapsed_ms":"1",
//! "accepted_revision":"0"}]}"#;
//! assert!(matches!(relay.admit(request),Ok(response) if matches!((response.admitted,response.dropped),(1,0)|(0,1))),"account for the entire batch even if the terminal is unavailable");
//! ```
use alloc::sync::Arc;
use core::fmt;
use core::sync::atomic::{AtomicU64, Ordering};
use std::io::{self, Write as _};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::sync::{Mutex, TryLockError};
use std::thread::Builder;
use std::time::Instant;

use dashboard_helper_protocol::diagnostics::{RateGate, Request, Response, Severity};
use dashboard_helper_protocol::{Error, decode};

use crate::jobs::logs::StreamFramer;
/// Maximum sanitized terminal lines waiting for the detached sink thread.
const MAILBOX: usize = 32;
/// Private terminal message assembled solely from validated diagnostic metadata.
struct Line {
    /// Warn/error classification selecting optional terminal colour.
    severity: Severity,
    /// Sanitized metadata line; excludes browser message/subject payloads.
    text: String,
}
/// Optional nonblocking browser-diagnostic mailbox with independent ten-per-second admission.
///
/// # Examples
///
/// ```
/// use dashboard_helper_protocol::Error;
/// use studio_helper::relay::Relay;
///
/// let relay = Relay::new();
///
/// assert_eq!(
///     relay.admit(br#"{"message":"private"}"#),
///     Err(Error::Schema),
///     "free-form text stays local"
/// );
/// ```
pub struct Relay {
    /// Bounded channel; full or disconnected receivers count as explicit drops.
    sender: SyncSender<Line>,
    /// Rate state acquired with `try_lock` so HTTP admission never waits for another batch.
    gate: Mutex<RateGate>,
    /// Helper-relative monotonic ingress clock origin.
    origin: Instant,
    /// Saturating count of actual stderr write failures, separate from mailbox drops.
    failures: Arc<AtomicU64>,
}

impl fmt::Debug for Relay {
    /// Write bounded state metadata for `Relay` to `f`.
    ///
    /// The idle representation exposes only the zero write-failure count in
    /// [`relay_debug_is_bounded`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/relay.rs).
    ///
    /// # Errors
    ///
    /// Return the first formatting error from `f`.
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("Relay")
            .field("failed_writes", &self.failed_writes())
            .finish_non_exhaustive()
    }
}
impl Default for Relay {
    /// Returns a new relay and attempts to start its detached terminal sink.
    ///
    /// A fresh mailbox begins with zero failed writes in
    /// [`relay_debug_is_bounded`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/relay.rs).
    #[inline]
    fn default() -> Self { Self::new() }
}
impl Relay {
    /// Returns an empty relay and starts a detached stderr writer, coloured only for a terminal without `NO_COLOR`.
    ///
    /// Thread creation failure leaves a disconnected mailbox: later admission reports drops. Dropping the relay
    /// closes its sender but does not join the sink or guarantee pending lines reached the terminal.
    ///
    /// # Examples
    ///
    /// ```
    /// use studio_helper::relay::Relay;
    ///
    /// let relay = Relay::new();
    ///
    /// assert_eq!(
    ///     relay.failed_writes(),
    ///     0_u64,
    ///     "an idle relay has attempted no writes"
    /// );
    /// ```
    #[inline]
    #[must_use = "Keep the relay to admit browser diagnostics."]
    pub fn new() -> Self {
        let (sender, receiver) = sync_channel::<Line>(MAILBOX);
        let failures = Arc::new(AtomicU64::new(0));
        let failed = Arc::clone(&failures);
        let color = super::terminal::use_color();
        if let Err(error) = Builder::new().name("studio-diagnostic-relay".into()).spawn(move || {
            while let Ok(line) = receiver.recv() {
                let mut out = io::stderr().lock();
                let result = if color {
                    writeln!(
                        out,
                        "\x1b[{}m{}\x1b[0m",
                        if line.severity == Severity::Error { 31_u8 } else { 33_u8 },
                        line.text
                    )
                } else {
                    writeln!(out, "{}", line.text)
                };
                if result.is_err() {
                    let _previous_count =
                        failed.update(Ordering::Relaxed, Ordering::Relaxed, |count| count.saturating_add(1));
                }
            }
        }) {
            super::terminal::event(
                true,
                "relay",
                &format!("Failed to start diagnostic sink: {}", error.kind()),
            );
        }
        Self {
            sender,
            gate: Mutex::new(RateGate::default()),
            origin: Instant::now(),
            failures,
        }
    }

    /// Returns the relaxed, saturating stderr-write failure count; excludes queue/rate drops and spawn failure.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_helper_protocol::Error;
    /// use studio_helper::relay::Relay;
    ///
    /// let relay = Relay::new();
    ///
    /// assert_eq!(relay.admit(b""), Err(Error::Schema), "missing batch");
    /// assert_eq!(
    ///     relay.failed_writes(),
    ///     0_u64,
    ///     "schema errors bypass the writer"
    /// );
    /// ```
    #[inline]
    #[must_use = "Inspect the write failure count to detect lost diagnostics."]
    pub fn failed_writes(&self) -> u64 { self.failures.load(Ordering::Relaxed) }

    /// Decodes validated diagnostic `bytes`; returns mailbox-admitted/dropped counts using helper elapsed milliseconds.
    ///
    /// # Errors
    /// Returns wire or framing errors or `Error::Busy` for a contended/poisoned rate lock. Admission does not prove
    /// terminal display or job evidence.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_helper_protocol::Error;
    /// use studio_helper::relay::Relay;
    ///
    /// let relay = Relay::new();
    ///
    /// let empty = br#"{"version":1,"events":[]}"#;
    /// assert_eq!(
    ///     relay.admit(empty),
    ///     Err(Error::Schema),
    ///     "a batch needs at least one event"
    /// );
    /// ```
    #[inline]
    pub fn admit(
        &self,
        bytes: &[u8],
    ) -> Result<Response, Error> {
        self.admit_at(
            bytes,
            u64::try_from(self.origin.elapsed().as_millis()).unwrap_or(u64::MAX),
        )
    }

    /// Returns admission/drop counts for wire `bytes` at helper-relative `now` milliseconds, clamped by `RateGate`.
    ///
    /// A full mailbox consumes a slot before the next rate window in
    /// [`nonblocking_mailbox_and_rate_drops_are_explicit`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/relay.rs).
    ///
    /// # Errors
    /// Decode, lock or framing failures return `Err`. Earlier sends and consumed slots are retained.
    fn admit_at(
        &self,
        bytes: &[u8],
        now: u64,
    ) -> Result<Response, Error> {
        let request: Request = decode(bytes)?;
        let mut gate = self.gate.try_lock().map_err(|failure| {
            match failure {
                TryLockError::WouldBlock | TryLockError::Poisoned(_) => Error::Busy,
            }
        })?;
        let mut reply = Response {
            version: 1,
            admitted: 0,
            dropped: 0,
        };
        // Validation limits the batch to four events, each counted once in a u8.
        for event in request.events.iter() {
            if !gate.admit(now) {
                reply.dropped = reply.dropped.strict_add(1);
                continue;
            }
            let raw = format!(
                "[Studio browser {:?}] ingress+{}ms client#{} client+{}ms {:?}/{} workspace={:?} \
                 accepted-revision={}; inspect browser history for local message",
                event.severity,
                now,
                event.sequence.as_str(),
                event.client_elapsed_ms.as_str(),
                event.category,
                event.code.label(),
                event.workspace,
                event.accepted_revision.as_str()
            );
            // Use the same framing/sanitizing boundary as native job output. The DTO
            // contains only closed enums and canonical integers, never user text.
            let mut framer = StreamFramer::new(&[])?;
            let mut text = String::new();
            framer.push(raw.as_bytes(), |line, _| text.push_str(&line))?;
            framer.finish(|line, _| text.push_str(&line))?;
            if self
                .sender
                .try_send(Line {
                    severity: event.severity,
                    text,
                })
                .is_ok()
            {
                reply.admitted = reply.admitted.strict_add(1);
            } else {
                reply.dropped = reply.dropped.strict_add(1);
            }
        }
        drop(gate);
        Ok(reply)
    }
}
#[cfg(test)]
/// Deterministic mailbox/rate and private-payload rejection tests without terminal threads.
mod tests {
    use std::sync::mpsc::TryRecvError;

    use dashboard_helper_protocol::diagnostics::{Category, Code, Event, Workspace};
    use dashboard_helper_protocol::{BoundedVec, Text, encode};

    use super::{Arc, AtomicU64, Instant, Mutex, RateGate, Relay, Request, Response, Severity, sync_channel};
    use crate::fixture_checks::{Checked as _, check, check_eq};
    /// Returns four valid metadata events retaining a sequence above `JavaScript`'s exact-integer range.
    ///
    /// # Errors
    /// Return a fixture validation or encoding error.
    fn bytes() -> Result<Vec<u8>, String> {
        encode(&Request {
            version: 1,
            events: BoundedVec::new(vec![
                Event {
                    severity: Severity::Warn,
                    category: Category::Storage,
                    code: Code::StorageFailed,
                    workspace: Workspace::Diagnostics,
                    sequence: Text::new("9007199254740993").checked()?,
                    client_elapsed_ms: Text::new("7").checked()?,
                    accepted_revision: Text::new("4").checked()?
                };
                4
            ])
            .checked()?,
        })
        .checked()
    }
    #[test]
    /// Full mailboxes report drops, consume rate slots, preserve integer text and reopen exactly at the time boundary.
    ///
    /// # Errors
    /// Return a failed operation or a violated assertion with its location.
    fn nonblocking_mailbox_and_rate_drops_are_explicit() -> Result<(), String> {
        let (sender, receiver) = sync_channel(1);
        let relay = Relay {
            sender,
            gate: Mutex::new(RateGate::default()),
            origin: Instant::now(),
            failures: Arc::new(AtomicU64::new(0)),
        };
        check_eq!(
            relay.admit_at(&bytes()?, 0).checked()?,
            Response {
                version: 1,
                admitted: 1,
                dropped: 3
            }
        );
        let line = receiver.try_recv().checked()?;
        check!(line.text.contains("client#9007199254740993"));
        check!(!line.text.contains('\x1b'));
        check_eq!(relay.admit_at(&bytes()?, 0).checked()?.admitted, 1);
        check_eq!(relay.admit_at(&bytes()?, 0).checked()?.dropped, 4);
        check_eq!(receiver.try_recv().checked()?.text, line.text);
        check_eq!(relay.admit_at(&bytes()?, 999).checked()?.dropped, 4);
        check_eq!(relay.admit_at(&bytes()?, 1000).checked()?.admitted, 1);
        Ok(())
    }
    #[test]
    /// Arbitrary message-shaped JSON is rejected before any terminal line is queued.
    ///
    /// # Errors
    /// Return a failed operation or a violated assertion with its location.
    fn malformed_input_never_reaches_sink() -> Result<(), String> {
        let (sender, receiver) = sync_channel(1);
        let relay = Relay {
            sender,
            gate: Mutex::new(RateGate::default()),
            origin: Instant::now(),
            failures: Arc::new(AtomicU64::new(0)),
        };
        check!(matches!(
            relay.admit(b"{\"message\":\"secret\"}"),
            Err(super::Error::Schema)
        ));
        check_eq!(receiver.try_recv().err(), Some(TryRecvError::Empty));
        Ok(())
    }

    /// The default idle relay displays the counter without its queue or rate state.
    ///
    /// # Errors
    /// Return an error if initial state or the bounded debug fields change.
    #[test]
    fn relay_debug_is_bounded() -> Result<(), String> {
        let relay = Relay::default();
        check_eq!(relay.failed_writes(), 0_u64);
        check_eq!(format!("{relay:?}"), "Relay { failed_writes: 0, .. }");
        Ok(())
    }
}
