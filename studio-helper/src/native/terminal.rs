//! Best-effort bounded diagnostics. Pipe draining never waits for terminal I/O.
//!
//! `line_recovery` verifies that a failed write marks the next visible line exactly once.
use core::sync::atomic::{AtomicBool, Ordering};
use std::env;
use std::io::{self, IsTerminal as _};
use std::sync::OnceLock;
use std::sync::mpsc::{SyncSender, sync_channel};
use std::thread::Builder;

/// Lazily created 64-message terminal queue. The flag selects error colouring.
static LOG: OnceLock<Option<SyncSender<(bool, String)>>> = OnceLock::new();
/// Report missing diagnostics on the next writable line without blocking producers.
static DROPPED: AtomicBool = AtomicBool::new(false);

/// Return whether stderr is interactive and the user has not set `NO_COLOR`.
///
/// The default relay reads terminal colour policy before any write in
/// [`relay_debug_is_bounded`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/relay.rs).
pub(super) fn use_color() -> bool { io::stderr().is_terminal() && env::var_os("NO_COLOR").is_none() }

/// Return the bounded sender after detaching the sink, or `None` if thread creation fails.
///
/// The first build event initializes the queue before the missing-tool failure in
/// [`build_rejects_stale_token_and_closes_prerequisite_failure_without_artifact`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/server/tests.rs).
fn start() -> Option<SyncSender<(bool, String)>> {
    let (sender, receiver) = sync_channel::<(bool, String)>(64);
    let color = use_color();
    let worker = Builder::new().name("studio-terminal".into()).spawn(move || {
        while let Ok((error, text)) = receiver.recv() {
            line(&mut io::stderr().lock(), &DROPPED, color, error, &text);
        }
    });
    match worker {
        Ok(handle) => {
            drop(handle);
            Some(sender)
        }
        Err(_spawn_failure) => None,
    }
}

/// Write one sanitized `text` line to `output`. Use `error` severity only with `color`.
/// Consume the prior `dropped` marker and restore it on failure, including partial writes.
///
/// A closed writer marks the next visible line exactly once in
/// [`line_recovery`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/terminal.rs).
fn line<Writer>(
    output: &mut Writer,
    dropped: &AtomicBool,
    color: bool,
    error: bool,
    text: &str,
) where
    Writer: io::Write,
{
    let gap = if dropped.swap(false, Ordering::Relaxed) {
        "[earlier output lost] "
    } else {
        ""
    };
    let write = if color {
        writeln!(output, "\x1b[{}m{gap}{text}\x1b[0m", if error { 31_u8 } else { 36_u8 })
    } else {
        writeln!(output, "{gap}{text}")
    };
    if write.is_err() {
        dropped.store(true, Ordering::Relaxed);
    }
}

/// Return at most 512 non-control characters of the `error` label, `context` and `message`.
/// Clip during collection so large inputs need no intermediate formatted copy.
///
/// A Unicode message is clipped after control removal in
/// [`line_recovery`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/terminal.rs).
fn sanitized(
    error: bool,
    context: &str,
    message: &str,
) -> String {
    let prefix = if error { "[Studio error] " } else { "[Studio info] " };
    prefix
        .chars()
        .chain(context.chars())
        .chain(": ".chars())
        .chain(message.chars())
        .filter(|character| !character.is_control())
        .take(512)
        .collect()
}

/// Queue sanitized `context` and `message` with `error` severity for best-effort stderr.
///
/// A full or disconnected queue or a thread or write failure drops output.
/// Callers never block on terminal writes. This function performs no secret redaction.
///
/// A missing converter produces a local failure event as the build closes in
/// [`build_rejects_stale_token_and_closes_prerequisite_failure_without_artifact`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/server/tests.rs).
pub(super) fn event(
    error: bool,
    context: &str,
    message: &str,
) {
    if LOG
        .get_or_init(start)
        .as_ref()
        .is_none_or(|sender| sender.try_send((error, sanitized(error, context, message))).is_err())
    {
        DROPPED.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
/// In-memory sink tests without writing to the real terminal.
mod tests {
    use super::{AtomicBool, line, sanitized};
    use crate::fixture_checks::check_eq;

    /// A failed line causes a visible warning once. Controls are removed before Unicode clipping.
    ///
    /// # Errors
    /// Return a failure if the marker, colours, filtering or length differs.
    #[test]
    fn line_recovery() -> Result<(), String> {
        let dropped = AtomicBool::new(false);
        let mut closed: &mut [u8] = &mut [];
        line(&mut closed, &dropped, false, false, "lost");
        let mut output = Vec::new();
        line(&mut output, &dropped, false, true, &sanitized(true, "a\r", "\x1b\nb"));
        line(&mut output, &dropped, true, false, "info");
        line(&mut output, &dropped, true, true, "err");
        check_eq!(
            output,
            b"[earlier output lost] [Studio error] a: b\n\x1b[36minfo\x1b[0m\n\x1b[31merr\x1b[0m\n"
        );
        check_eq!(sanitized(false, "x", &"\u{e9}".repeat(600)).chars().count(), 512_usize);
        Ok(())
    }
}
