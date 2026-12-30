//! Ephemeral loopback test origin for the existing Rust/Wasm scenarios. No directory listing or dynamic file reads.
use alloc::collections::{BTreeMap, VecDeque};
use core::time::Duration;
use std::fs;
use std::io::{self, ErrorKind};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::Path;
use std::thread::sleep;
use std::time::Instant;

use httparse::{EMPTY_HEADER, Request, Status};

use super::owned::Control;
use super::wire;
use crate::{event, files};

#[cfg(test)]
mod tests;

/// Per-origin startup snapshot maximum, including both Wasm binaries.
const ASSET_LIMIT: usize = 32 * 1024 * 1024;
/// No script consumes an 8192-byte or larger browser report.
const MESSAGE_LIMIT: usize = 8191;
/// Maximum speculative connections retained while waiting for the first byte.
const SOCKET_LIMIT: usize = 16;
/// Maximum seconds per request, including headers and all response bytes.
const REQUEST_LIMIT: Duration = Duration::from_secs(10);
/// Success requires this exact final response after the browser requested its environment marker.
const PASS: &str = "PASS browser failure suite";

/// Return the MIME type for a single flat Trunk file `name`, rejecting unsafe names and unrelated files.
///
/// The test serves HTML, JavaScript and Wasm while leaving unrelated files inaccessible.
/// See [`browser::server::tests::routes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/browser/server/tests.rs).
fn mime(name: &str) -> Option<&'static str> {
    if name.starts_with('.')
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
    {
        return None;
    }
    match name.rsplit_once('.')?.1 {
        "html" if name == "index.html" => Some("text/html; charset=utf-8"),
        "js" => Some("application/javascript"),
        "css" => Some("text/css"),
        "wasm" => Some("application/wasm"),
        _ => None,
    }
}

/// Write one fixed `status`, `kind` and `payload` to `stream` before `deadline`. No keepalive or chunking.
///
/// The silent worker receives a successful JavaScript response with no body.
/// See [`browser::server::tests::routes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/browser/server/tests.rs).
///
/// # Errors
/// Return a socket or deadline failure.
fn reply(
    stream: &mut TcpStream,
    deadline: Instant,
    status: &str,
    kind: &str,
    payload: &[u8],
) -> io::Result<()> {
    let head = format!(
        "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: \
         no-store\r\n\r\n",
        payload.len()
    );
    wire::send(stream, head.as_bytes(), deadline)?;
    wire::send(stream, payload, deadline)
}

/// Emit deliberate transport failures expected by the Rust browser suite over `stream` before `deadline`.
/// Only `partial` sends a successful header and one incomplete byte before disconnecting.
///
/// A partial reply advertises 100 bytes but delivers only its opening brace.
/// See [`browser::server::tests::routes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/browser/server/tests.rs).
///
/// # Errors
/// Return socket failures, without fabricating a simulated browser observation.
fn disconnect(
    stream: &mut TcpStream,
    deadline: Instant,
    partial: bool,
) -> io::Result<()> {
    if partial {
        wire::send(
            stream,
            b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\n{",
            deadline,
        )?;
        sleep(Duration::from_millis(50));
    }
    stream.shutdown(Shutdown::Both)
}

/// Immutable startup snapshot. No access to files outside the selected Trunk distribution.
pub(super) struct Server {
    /// Exact basename to MIME type and bytes, without user-derived path concatenation.
    assets: BTreeMap<String, (&'static str, Vec<u8>)>,
}

/// A fresh test result accumulator. A second result or a result without the marker is never a pass.
#[derive(Default)]
struct Reports {
    /// Set when this origin has served the isolated environment marker.
    handshake: bool,
    /// Set after one exact successful final report.
    passed: Option<Instant>,
}

impl Reports {
    /// Accept one `message` for `path` and log bounded progress.
    ///
    /// An early, repeated or inexact success report is refused.
    /// See [`browser::server::tests::framing`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/browser/server/tests.rs).
    ///
    /// # Errors
    /// Return missing handshake, malformed UTF-8, duplicate delivery, test failure or logging errors.
    fn record(
        &mut self,
        path: &str,
        message: &[u8],
    ) -> Result<(), String> {
        if !self.handshake || self.passed.is_some() {
            return Err("unexpected or repeated browser report".into());
        }
        let text = str::from_utf8(message).map_err(|_invalid| "invalid browser report encoding")?;
        if path == "/__progress" {
            return event("browser-tests", "progress", format_args!("{text}"));
        }
        if text != PASS {
            return Err(format!("browser suite failed: {text}"));
        }
        self.passed = Some(Instant::now());
        Ok(())
    }
}

impl Server {
    /// Return an immutable snapshot of `dist` within fixed input and file-count limits.
    ///
    /// Files remain available after the fixture directory has been deleted.
    /// See [`browser::server::tests::routes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/browser/server/tests.rs).
    ///
    /// # Errors
    /// Return any unreadable, missing, linked, oversized, duplicate or incomplete distribution.
    pub(super) fn load(dist: &Path) -> Result<Self, String> {
        if !dist.symlink_metadata().is_ok_and(|meta| meta.is_dir()) {
            return Err("missing or linked browser test distribution".into());
        }
        let mut files = BTreeMap::new();
        let mut budget = ASSET_LIMIT;
        for (index, entry) in fs::read_dir(dist).map_err(|error| error.to_string())?.enumerate() {
            if index >= 128 {
                return Err("too many browser distribution entries".into());
            }
            let item = entry.map_err(|error| error.to_string())?;
            let name = item.file_name().into_string().map_err(|_name| "invalid asset name")?;
            let Some(kind) = mime(&name) else {
                continue;
            };
            if !item.path().symlink_metadata().is_ok_and(|metadata| metadata.is_file()) {
                return Err("linked or non-file browser asset".into());
            }
            let bytes = files::read(&item.path(), budget, "browser asset")?;
            budget = budget
                .checked_sub(bytes.len())
                .ok_or("browser distribution too large")?;
            if bytes.is_empty() || files.insert(name, (kind, bytes)).is_some() {
                return Err("empty or duplicate browser asset".into());
            }
        }
        if !files.contains_key("index.html") || !files.values().any(|entry| entry.0 == "application/wasm") {
            return Err("browser test distribution lacks index.html or Wasm".into());
        }
        Ok(Self { assets: files })
    }

    /// Serve one static or failure `path` to `stream` by `deadline` and update `reports` on handshake.
    ///
    /// The root query serves the index, while traversal attempts always return 404.
    /// See [`browser::server::tests::routes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/browser/server/tests.rs).
    ///
    /// # Errors
    /// Return socket failures without logging the requested path.
    fn get(
        &self,
        stream: &mut TcpStream,
        deadline: Instant,
        path: &str,
        reports: &mut Reports,
    ) -> io::Result<()> {
        match path {
            "/__test_environment" => {
                reply(
                    stream,
                    deadline,
                    "200 OK",
                    "text/plain",
                    b"dashboard-studio-isolated-browser-tests-v1",
                )?;
                reports.handshake = true;
                Ok(())
            }
            "/__disconnect" | "/__partial" => disconnect(stream, deadline, path == "/__partial"),
            "/__silent_worker" => reply(stream, deadline, "200 OK", "application/javascript", b""),
            _ => {
                let name = match path {
                    "/" | "/?browser-tests=1" => "index.html",
                    _ => path.strip_prefix('/').unwrap_or_default(),
                };
                if let Some(asset) = self.assets.get(name) {
                    reply(stream, deadline, "200 OK", asset.0, &asset.1)
                } else {
                    reply(stream, deadline, "404 Not Found", "text/plain", b"")
                }
            }
        }
    }

    /// Check authority and framing before serving `stream` under `deadline` for this `authority` and `reports`.
    ///
    /// A foreign POST cannot report success even with a valid body.
    /// See [`browser::server::tests::framing`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/browser/server/tests.rs).
    ///
    /// # Errors
    /// Return protocol, output, timeout and report failures. No absolute request target is accepted.
    fn respond(
        &self,
        stream: &mut TcpStream,
        deadline: Instant,
        authority: &str,
        reports: &mut Reports,
    ) -> Result<(), String> {
        stream.set_nonblocking(false).map_err(|error| error.to_string())?;
        let raw = wire::head(stream, deadline)
            .map_err(|error| format!("browser request: {error}"))?
            .ok_or("missing browser request")?;
        let mut headers = [EMPTY_HEADER; 64];
        let mut request = Request::new(&mut headers);
        let Status::Complete(start) = request.parse(&raw).map_err(|error| error.to_string())? else {
            return Err("incomplete browser request".into());
        };
        let path = request
            .path
            .filter(|target| target.starts_with('/'))
            .ok_or("invalid browser route")?;
        let method = request.method.ok_or("missing browser method")?;
        let origin = format!("http://{authority}");
        let denied = wire::field(request.headers, "host")? != Some(authority)
            || (method == "POST" && wire::field(request.headers, "origin")? != Some(origin.as_str()));
        let size = wire::length(request.headers)?;
        if denied {
            return reply(stream, deadline, "403 Forbidden", "text/plain", b"").map_err(|error| error.to_string());
        }
        if method == "GET" && size == 0 {
            return self
                .get(stream, deadline, path, reports)
                .map_err(|error| format!("browser response: {error}"));
        }
        if method != "POST" || !matches!(path, "/__result" | "/__progress") {
            return reply(stream, deadline, "404 Not Found", "text/plain", b"").map_err(|error| error.to_string());
        }
        if !(1..=MESSAGE_LIMIT).contains(&size) {
            return reply(stream, deadline, "413 Payload Too Large", "text/plain", b"")
                .map_err(|error| error.to_string());
        }
        let prefix = raw.get(start..).ok_or("invalid request boundary")?;
        let message = wire::body(stream, prefix, size, deadline).map_err(|error| format!("browser report: {error}"))?;
        reply(stream, deadline, "204 No Content", "text/plain", b"").map_err(|error| error.to_string())?;
        reports.record(path, &message)
    }

    /// Return success after the isolated `listener` has observed the exact report before `control` expires.
    /// Keep speculative Chromium connections separate so an unused preconnect cannot block the active request.
    ///
    /// An idle preconnect remains open while a separate connection reports success.
    /// See [`browser::server::tests::speculative_socket`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/browser/server/tests.rs).
    ///
    /// # Errors
    /// Return socket, protocol, duplicate result, deadline or process errors.
    pub(super) fn serve(
        &self,
        listener: &TcpListener,
        control: &Control,
    ) -> Result<(), String> {
        let authority = listener.local_addr().map_err(|error| error.to_string())?.to_string();
        listener.set_nonblocking(true).map_err(|error| error.to_string())?;
        let mut pending = VecDeque::new();
        let mut reports = Reports::default();
        loop {
            control.live()?;
            while pending.len() < SOCKET_LIMIT {
                match listener.accept() {
                    Ok((socket, _)) => {
                        socket.set_nonblocking(true).map_err(|error| error.to_string())?;
                        let deadline = Instant::now()
                            .checked_add(REQUEST_LIMIT)
                            .ok_or("request deadline overflow")?
                            .min(control.deadline());
                        pending.push_back((socket, deadline));
                    }
                    Err(error) if error.kind() == ErrorKind::WouldBlock => break,
                    Err(error) => return Err(format!("browser accept: {error}")),
                }
            }
            for _ in 0..pending.len() {
                let (mut socket, deadline) = pending.pop_front().ok_or("missing browser connection")?;
                match socket.peek(&mut [0_u8]) {
                    Ok(0) => {}
                    Ok(_) => self.respond(&mut socket, deadline, &authority, &mut reports)?,
                    Err(error) if error.kind() == ErrorKind::WouldBlock => {
                        if Instant::now() < deadline {
                            pending.push_back((socket, deadline));
                        }
                    }
                    Err(error) if error.kind() == ErrorKind::ConnectionReset => {}
                    Err(error) => return Err(format!("browser request readiness: {error}")),
                }
            }
            if reports
                .passed
                .is_some_and(|time| time.elapsed() >= Duration::from_millis(100))
            {
                return Ok(());
            }
            sleep(Duration::from_millis(2));
        }
    }
}
