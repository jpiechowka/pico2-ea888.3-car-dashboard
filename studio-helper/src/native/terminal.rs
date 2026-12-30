//! Best-effort bounded diagnostics. Pipe draining never waits for terminal I/O.
//!
//! `line_recovery` verifies that a failed write marks the next visible line exactly once.
use core::sync::atomic::{AtomicBool, Ordering};
use std::env;
use std::io::{self, IsTerminal as _};
use std::sync::OnceLock;
use std::sync::mpsc::{SyncSender, sync_channel};
use std::thread::Builder;
use std::time::Instant;

/// Trusted terminal label and colour, independent of child-provided text.
#[derive(Clone, Copy)]
pub(super) enum Tone {
    /// Admission or observed progress.
    Info,
    /// Confirmed successful terminal job.
    Success,
    /// Cancellation, rejection or incomplete output.
    Warning,
    /// Failed operation or ownership fault.
    Error,
}

/// Lazily created 64-message terminal queue, independent of browser relay traffic.
static LOG: OnceLock<Option<SyncSender<(Tone, String)>>> = OnceLock::new();
/// Report missing diagnostics on the next writable line without blocking producers.
static DROPPED: AtomicBool = AtomicBool::new(false);

/// Return whether stderr is interactive with neither `NO_COLOR` nor `TERM=dumb`.
///
/// The default relay reads terminal colour policy before any write in
/// [`relay_debug_is_bounded`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/relay.rs).
pub(super) fn use_color() -> bool {
    io::stderr().is_terminal()
        && env::var_os("NO_COLOR").is_none()
        && env::var_os("TERM").is_none_or(|term| term != "dumb")
}

/// Return the bounded sender after detaching the sink, or `None` if thread creation fails.
///
/// The first build event initializes the queue before the missing-tool failure in
/// [`build_rejects_stale_token_and_closes_prerequisite_failure_without_artifact`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/tests.rs).
fn start() -> Option<SyncSender<(Tone, String)>> {
    let (sender, receiver) = sync_channel::<(Tone, String)>(64);
    let color = use_color();
    let worker = Builder::new().name("studio-terminal".into()).spawn(move || {
        while let Ok((tone, text)) = receiver.recv() {
            line(&mut io::stderr().lock(), &DROPPED, color, tone, &text);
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

/// Write one sanitized `text` line to `output`. Use the `tone` palette only with `color`.
/// Consume the prior `dropped` marker and restore it on failure, including partial writes.
///
/// A closed writer marks the next visible line exactly once in
/// [`line_recovery`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/terminal.rs).
fn line<Writer>(
    output: &mut Writer,
    dropped: &AtomicBool,
    color: bool,
    tone: Tone,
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
        let ansi = match tone {
            Tone::Info => 36_u8,
            Tone::Success => 32,
            Tone::Warning => 33,
            Tone::Error => 31,
        };
        writeln!(output, "\x1b[{ansi}m{gap}{text}\x1b[0m")
    } else {
        writeln!(output, "{gap}{text}")
    };
    if write.is_err() {
        dropped.store(true, Ordering::Relaxed);
    }
}

/// Return a bounded single line for `tone`, `context`, `message` and milliseconds
/// since the first queued diagnostic (`elapsed`). Mark clipped text and neutralize controls.
///
/// A Unicode message is clipped after control removal in
/// [`line_recovery`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/terminal.rs).
fn sanitized(
    tone: Tone,
    context: &str,
    message: &str,
    elapsed: u128,
) -> String {
    let label = match tone {
        Tone::Info => "info",
        Tone::Success => "ok",
        Tone::Warning => "warn",
        Tone::Error => "error",
    };
    let prefix = format!("[Studio {label}] +{elapsed}ms ");
    let mut chars = prefix
        .chars()
        .chain(context.chars())
        .chain(": ".chars())
        .chain(message.chars())
        .map(|symbol| {
            if symbol.is_control()
                || matches!(symbol, '\u{2028}'|'\u{2029}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
            {
                ' '
            } else {
                symbol
            }
        });
    let mut text: String = chars.by_ref().take(512).collect();
    if chars.next().is_some() {
        text = text.chars().take(500).collect();
        text.push_str(" [truncated]");
    }
    text
}

/// Queue sanitized `context` and `message` with `error` severity for best-effort stderr.
///
/// A full or disconnected queue or a thread or write failure drops output.
/// Callers never block on terminal writes. This function performs no secret redaction.
///
/// A missing converter produces a local failure event as the build closes in
/// [`build_rejects_stale_token_and_closes_prerequisite_failure_without_artifact`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/server/tests.rs).
pub(super) fn event(
    error: bool,
    context: &str,
    message: &str,
) {
    record(if error { Tone::Error } else { Tone::Info }, context, message);
}

/// Try to enqueue a bounded `message` under `context` at `tone`. No retries or sensitive input.
/// Queue or sink failure marks a gap on the next writable line, as in
/// [`line_recovery`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/terminal.rs).
pub(super) fn record(
    tone: Tone,
    context: &str,
    message: &str,
) {
    /// Monotonic time origin shared across concurrent producers.
    static START: OnceLock<Instant> = OnceLock::new();
    let elapsed = START.get_or_init(Instant::now).elapsed().as_millis();
    if LOG.get_or_init(start).as_ref().is_none_or(|sender| {
        sender
            .try_send((tone, sanitized(tone, context, message, elapsed)))
            .is_err()
    }) {
        DROPPED.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
/// In-memory sink tests without writing to the real terminal.
mod tests {
    use super::{AtomicBool, Tone, line, sanitized};
    use crate::fixture_checks::{check, check_eq};

    /// A failed line causes a visible warning once. Controls are removed before Unicode clipping.
    ///
    /// # Errors
    /// Return a failure if the marker, colours, filtering or length differs.
    #[test]
    fn line_recovery() -> Result<(), String> {
        let dropped = AtomicBool::new(false);
        let mut closed: &mut [u8] = &mut [];
        line(&mut closed, &dropped, false, Tone::Info, "lost");
        let mut output = Vec::new();
        line(
            &mut output,
            &dropped,
            false,
            Tone::Error,
            &sanitized(Tone::Error, "a\r", "\x1b\nb", 7),
        );
        line(&mut output, &dropped, true, Tone::Info, "info");
        line(&mut output, &dropped, true, Tone::Warning, "warn");
        line(&mut output, &dropped, true, Tone::Success, "ok");
        line(&mut output, &dropped, true, Tone::Error, "err");
        check_eq!(
            output,
            b"[earlier output lost] [Studio error] +7ms a :   b\n\x1b[36minfo\x1b[0m\n\x1b[33mwarn\x1b[0m\n\x1b[32mok\x1b[0m\n\x1b[31merr\x1b[0m\n"
        );
        let clipped = sanitized(Tone::Info, "x\u{202e}", &"\u{e9}".repeat(600), u128::MAX);
        check_eq!(clipped.chars().count(), 512_usize);
        check!(clipped.ends_with(" [truncated]") && !clipped.contains('\u{202e}'));
        Ok(())
    }
}
