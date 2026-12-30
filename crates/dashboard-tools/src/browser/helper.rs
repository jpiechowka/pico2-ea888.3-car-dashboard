//! Opt-in HTTP exercise for a freshly launched Studio helper. No contact occurs during test discovery.
use core::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use core::time::Duration;
use std::ffi::OsString;
use std::io;
use std::net::TcpStream;
use std::path::Path;
use std::process::Command;
use std::thread::sleep;
use std::time::Instant;

use httparse::{EMPTY_HEADER, Response, Status};
use serde_json::Value;

use super::owned::{self, Control, Program};
use super::wire;
use crate::{event, evidence, files};

#[cfg(test)]
mod tests;

/// Cap JSON before allocation or deserialization.
const RESPONSE_LIMIT: usize = 8 * 1024 * 1024;
/// The only supported address. The browser test server never uses this port.
const ENDPOINT: SocketAddr = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 8765));

/// Origin and authentication combinations used in the contract tests. Never format the capability.
#[derive(Clone, Copy)]
enum Access<'session> {
    /// Explicit connect with a permitted origin.
    Connect,
    /// Explicit connect with a disallowed origin.
    Foreign,
    /// No credentials.
    Guest,
    /// A lowercase hex capability returned by this helper.
    Authenticated(
        /// Private per-session token.
        &'session str,
    ),
}

/// Return an HTTP request frame for `method` and `path` including `access` credentials.
/// The result includes a private capability when authenticated. Never publish or cache it.
///
/// Every mock exchange checks the method, authority, origin and permitted credential headers.
/// See [`browser::helper::tests::happy_paths`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/browser/helper/tests.rs).
fn message(
    method: &str,
    path: &str,
    access: Access<'_>,
) -> String {
    let origin = if matches!(access, Access::Foreign) {
        "https://evil.example"
    } else {
        "http://127.0.0.1:8080"
    };
    let authorization = match access {
        Access::Connect | Access::Foreign => String::from("X-Studio-Connect: 1\r\n"),
        Access::Guest => String::new(),
        Access::Authenticated(token) => format!("X-Studio-Capability: {token}\r\n"),
    };
    format!(
        "{method} /api/v1/{path} HTTP/1.1\r\nHost: {ENDPOINT}\r\nOrigin: {origin}\r\n{authorization}Content-Length: \
         0\r\nConnection: close\r\n\r\n"
    )
}

/// Decode `body` or an empty rejection response and return the validated JSON value.
///
/// A response exactly at the byte limit is accepted before a single extra byte is rejected.
/// See [`browser::helper::tests::body_and_identity`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/browser/helper/tests.rs).
///
/// # Errors
/// Return length, duplicate-key, encoding or syntax errors without printing the input.
fn decode(body: &[u8]) -> Result<Value, String> {
    if body.len() > RESPONSE_LIMIT {
        return Err("helper HTTP response exceeds byte bound".into());
    }
    if body.is_empty() {
        Ok(Value::Null)
    } else {
        evidence::parse(body, "helper HTTP response")
    }
}

/// Return HTTP status and JSON for a single `method` request to `path` with `access`.
/// Only `connect` to the loopback helper whose bind is observed by `control`. No redirects, retries or proxies.
///
/// A disposable peer exercises successful framing, duplicate lengths and premature EOF.
/// See [`browser::helper::tests::response_transport`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/browser/helper/tests.rs).
///
/// # Errors
/// Return ownership loss, timeout, transport, framing, size or JSON errors.
fn request<Connect>(
    control: &Control,
    method: &str,
    path: &str,
    access: Access<'_>,
    connect: Connect,
) -> Result<(u16, Value), String>
where
    Connect: FnOnce(Duration) -> io::Result<TcpStream>,
{
    control.live()?;
    let deadline = control.deadline().min(
        Instant::now()
            .checked_add(Duration::from_secs(10))
            .ok_or("HTTP deadline overflow")?,
    );
    let remaining = wire::remaining(deadline).map_err(|error| error.to_string())?;
    let mut socket = connect(remaining).map_err(|error| format!("helper connect: {error}"))?;
    control.live()?;
    wire::send(&mut socket, message(method, path, access).as_bytes(), deadline)
        .map_err(|error| format!("helper request: {error}"))?;
    let raw = wire::head(&mut socket, deadline)
        .map_err(|error| format!("helper headers: {error}"))?
        .ok_or("missing HTTP response")?;
    let mut headers = [EMPTY_HEADER; 64];
    let mut reply = Response::new(&mut headers);
    let Status::Complete(start) = reply
        .parse(&raw)
        .map_err(|error| format!("helper HTTP response: {error}"))?
    else {
        return Err("incomplete HTTP response".into());
    };
    let code = reply.code.ok_or("HTTP status missing")?;
    let size = wire::length(reply.headers)?;
    if size > RESPONSE_LIMIT {
        return Err("helper HTTP response exceeds byte bound".into());
    }
    let bytes = wire::body(
        &mut socket,
        raw.get(start..).ok_or("invalid HTTP header boundary")?,
        size,
        deadline,
    )
    .map_err(|error| format!("helper body: {error}"))?;
    control.live()?;
    Ok((code, decode(&bytes)?))
}

/// Return the checked job ID in `job` before composing an HTTP path.
///
/// A path traversal or an oversized job ID cannot enter the events route.
/// See [`browser::helper::tests::body_and_identity`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/browser/helper/tests.rs).
///
/// # Errors
/// Return an error for missing, oversized or noncanonical identifiers.
fn identity(job: &Value) -> Result<&str, String> {
    job.get("job_id")
        .and_then(Value::as_str)
        .filter(|id| {
            !id.is_empty()
                && id.len() <= 64
                && id
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || byte.is_ascii_lowercase() || byte == b'-')
        })
        .ok_or_else(|| "invalid job identity".into())
}

/// Validate `result` against `expected` for `stage` and return the JSON payload.
///
/// A wrong status ends the exchange immediately without exposing credentials.
/// See [`browser::helper::tests::capability`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/browser/helper/tests.rs).
///
/// # Errors
/// Return transport, parsing or status failures without reflecting a credential or response.
fn expect(
    result: Result<(u16, Value), String>,
    expected: u16,
    stage: &str,
) -> Result<Value, String> {
    let (status, body) = result?;
    if status != expected {
        return Err(format!("{stage}: HTTP {status}, expected {expected}"));
    }
    Ok(body)
}

/// Return the final event batch for `job` through `client` using `access` within 25 seconds.
///
/// Both initial prerequisite outcomes must still be followed by verified cancellation.
/// See [`browser::helper::tests::happy_paths`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/browser/helper/tests.rs).
///
/// # Errors
/// Return invalid job, status, event, timeout or transport errors.
fn poll<Client>(
    client: &mut Client,
    access: Access<'_>,
    job: &Value,
) -> Result<Value, String>
where
    Client: FnMut(&str, &str, Access<'_>) -> Result<(u16, Value), String>,
{
    let path = format!("jobs/{}/events?after=0&limit=128", identity(job)?);
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(25) {
        let batch = expect(client("GET", &path, access), 200, "job events")?;
        match batch.pointer("/summary/events_closed").and_then(Value::as_bool) {
            Some(true) if started.elapsed() < Duration::from_secs(25) => return Ok(batch),
            Some(true) => break,
            Some(false) => sleep(Duration::from_millis(50)),
            None => return Err("invalid job closed state".into()),
        }
    }
    Err("job exceeded 25 second check window".into())
}

/// Check the read-only `snapshot` and return the number of unverified descriptors.
///
/// The 16-descriptor boundary is tested with inert unverified snapshots.
/// See [`browser::helper::tests::descriptors`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/browser/helper/tests.rs).
///
/// # Errors
/// Return invalid schema, size, capacity or readiness claims.
fn candidates(snapshot: &Value) -> Result<usize, String> {
    let list = snapshot
        .get("devices")
        .and_then(Value::as_array)
        .ok_or("invalid device list")?;
    if snapshot.get("schema_version").and_then(Value::as_u64) != Some(1) || list.len() > 16 {
        return Err("invalid device snapshot contract".into());
    }
    for device in list {
        if device.get("flash_ready").and_then(Value::as_bool) != Some(false)
            || device.pointer("/capacity/state").and_then(Value::as_str) != Some("unverified")
            || !device.pointer("/capacity/bytes").is_some_and(Value::is_null)
        {
            return Err("descriptor claimed flash readiness or a capacity".into());
        }
    }
    Ok(list.len())
}

/// Exercise one fresh session through `client`. Only `devices` enables the optional descriptor refresh.
/// Never issue an installed-tool setup, a valid build request or any flash operation.
///
/// The default 13-request sequence excludes device enumeration.
/// See [`browser::helper::tests::happy_paths`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/browser/helper/tests.rs).
///
/// # Errors
/// Return the first unexpected contract observation. A missing or malformed credential stops further requests.
fn exercise<Client>(
    client: &mut Client,
    devices: bool,
) -> Result<(), String>
where
    Client: FnMut(&str, &str, Access<'_>) -> Result<(u16, Value), String>,
{
    let connected = expect(client("POST", "connect", Access::Connect), 200, "helper connection")?;
    let token = connected
        .get("capability")
        .and_then(Value::as_str)
        .filter(|text| {
            text.len() == 64
                && text
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        })
        .ok_or("invalid helper capability")?;
    let access = Access::Authenticated(token);
    let _denied = expect(client("GET", "jobs", Access::Guest), 403, "unauthenticated jobs")?;
    let _foreign = expect(client("POST", "connect", Access::Foreign), 403, "foreign origin")?;
    let session = expect(client("GET", "session", access), 200, "fresh session")?;
    if session.get("ready").and_then(Value::as_bool) != Some(false) {
        return Err("fresh helper unexpectedly reports ready".into());
    }
    let jobs = expect(client("GET", "jobs", access), 200, "fresh jobs")?;
    if !jobs.as_array().is_some_and(Vec::is_empty) {
        return Err("fresh helper has jobs".into());
    }
    event(
        "helper-http",
        "session",
        format_args!("origin, authentication and fresh state checked"),
    )?;
    let first = expect(client("POST", "prerequisites/check", access), 202, "prerequisite check")?;
    let _conflict = expect(
        client("POST", "prerequisites/check", access),
        409,
        "overlapping prerequisite check",
    )?;
    let batch = poll(client, access, &first)?;
    if !matches!(
        batch.pointer("/summary/terminal_cause").and_then(Value::as_str),
        Some("failed" | "succeeded")
    ) {
        return Err("unexpected prerequisite terminal cause".into());
    }
    let records = batch
        .get("records")
        .and_then(Value::as_array)
        .filter(|rows| (1..=128).contains(&rows.len()))
        .ok_or("job record count outside bounds")?;
    let report = expect(client("GET", "prerequisites", access), 200, "cached report")?;
    if report.get("readiness_scope").and_then(Value::as_str) != Some("installed_tool_versions_only") {
        return Err("prerequisite qualification differs".into());
    }
    event(
        "helper-http",
        "report",
        format_args!("records={} single active job and cached report checked", records.len()),
    )?;
    let second = expect(
        client("POST", "prerequisites/check", access),
        202,
        "second prerequisite check",
    )?;
    let _accepted = expect(
        client("POST", &format!("jobs/{}/cancel", identity(&second)?), access),
        200,
        "job cancellation",
    )?;
    let cancelled = poll(client, access, &second)?;
    if cancelled.pointer("/summary/terminal_cause").and_then(Value::as_str) != Some("cancelled") {
        return Err("job did not cancel".into());
    }
    let _invalid = expect(client("POST", "builds", access), 415, "unsupported build content type")?;
    if devices {
        let job = expect(client("POST", "devices/refresh", access), 202, "device refresh")?;
        let _events = poll(client, access, &job)?;
        let snapshot = expect(client("GET", "devices", access), 200, "device snapshot")?;
        let count = candidates(&snapshot)?;
        event(
            "helper-http",
            "descriptors",
            format_args!("candidates={count} flash_ready=0"),
        )?;
    }
    Ok(())
}

/// Start a disposable checked server only on explicit CLI invocation with `args`.
///
/// Invalid CLI options are rejected before an owned server can start.
/// See [`browser::helper::tests::response_transport`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/browser/helper/tests.rs).
///
/// # Errors
/// Return invalid options, checkout failures and all interaction and cleanup errors.
pub(crate) fn run(args: &[OsString]) -> Result<(), String> {
    let devices = args.iter().eq(["--devices"]);
    if !devices && !args.is_empty() {
        return Err("usage: dashboard-tools helper-http [--devices]".into());
    }
    let root = files::repo(Path::new("."))?;
    let mut command = Command::new(root.join("studio-helper/target/debug/studio-helper.exe"));
    let _invocation = command.current_dir(&root).args(["serve", "--repo"]).arg(&root);
    owned::exercise(Program::Helper, &mut command, Duration::from_secs(180), |control| {
        exercise(
            &mut |method, path, access| {
                request(control, method, path, access, |time| {
                    TcpStream::connect_timeout(&ENDPOINT, time)
                })
            },
            devices,
        )
    })?;
    event(
        "helper-http",
        "complete",
        format_args!("cancel, join and unsupported build media type checked"),
    )
}
