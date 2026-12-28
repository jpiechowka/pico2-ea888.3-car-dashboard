//! Best-effort bounded diagnostics; pipe draining never waits for terminal I/O.
use std::io::{IsTerminal, Write};
use std::sync::OnceLock;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{SyncSender, sync_channel};
/// Lazily created 64-message terminal queue; `bool` selects error colouring.
static LOG: OnceLock<Option<SyncSender<(bool, String)>>> = OnceLock::new();
/// Report missing diagnostics on the next writable line without blocking producers.
static DROPPED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Queue sanitized `context`/`message` with `error` severity for best-effort stderr.
/// Removes control characters and keeps at most 512 Unicode scalar values after
/// formatting. A full/disconnected queue or thread/I/O failure drops output;
/// callers never block on terminal writes. This function performs no secret redaction.
pub(super) fn event(
    error: bool,
    context: &str,
    message: &str,
) {
    let Some(sender) = LOG.get_or_init(|| {
        let (sender, receiver) = sync_channel::<(bool, String)>(64);
        let color = std::io::stderr().is_terminal() && std::env::var_os("NO_COLOR").is_none();
        let worker = std::thread::Builder::new()
            .name("studio-terminal".into())
            .spawn(move || {
                while let Ok((error, text)) = receiver.recv() {
                    let mut stderr = std::io::stderr().lock();
                    let gap = if DROPPED.swap(false, Ordering::Relaxed) {
                        "[earlier output lost] "
                    } else {
                        ""
                    };
                    let write = if color {
                        writeln!(stderr, "\x1b[{}m{gap}{text}\x1b[0m", if error { 31 } else { 36 })
                    } else {
                        writeln!(stderr, "{gap}{text}")
                    };
                    if write.is_err() {
                        DROPPED.store(true, Ordering::Relaxed);
                    }
                }
            });
        // The worker is deliberately detached. Dropping the sender closes the queue.
        worker.ok().map(|_worker| sender)
    }) else {
        DROPPED.store(true, Ordering::Relaxed);
        return;
    };
    let text = format!(
        "[Studio {}] {}: {}",
        if error { "error" } else { "info" },
        context,
        message
    )
    .chars()
    .filter(|c| !c.is_control())
    .take(512)
    .collect();
    if sender.try_send((error, text)).is_err() {
        DROPPED.store(true, Ordering::Relaxed);
    }
}
