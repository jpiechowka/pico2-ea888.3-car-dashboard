//! Scripted contracts and local framing checks. Never contact an existing helper.
use core::net::Ipv4Addr;
use core::time::Duration;
use std::io::ErrorKind;
use std::net::{Shutdown, TcpListener, TcpStream};
use std::time::Instant;

use serde_json::{Value, json};

use super::{Access, Control, RESPONSE_LIMIT, candidates, decode, exercise, identity, message, request, run, wire};
use crate::checks::{Checked as _, check, check_eq};

/// Stop after the first invalid response and never turn private or invalid values into headers.
///
/// # Errors
/// Return a missing error, unexpected request or disclosure.
#[test]
fn capability() -> Result<(), String> {
    let private = "d".repeat(64);
    for (status, body) in [
        (500, json!({"capability":private})),
        (200, Value::Null),
        (200, json!({"capability":64_u8})),
        (200, json!({"capability":"a".repeat(63)})),
        (200, json!({"capability":format!("{}\r\n","a".repeat(62))})),
    ] {
        let mut count = 0_usize;
        let error = exercise(
            &mut |_, _, _| {
                count = count.saturating_add(1);
                Ok((status, body.clone()))
            },
            false,
        )
        .err()
        .checked()?;
        check_eq!(count, 1_usize);
        check!(!error.contains(&private));
    }
    let mut replies = [(200, json!({"capability":private})), (200, json!([]))].into_iter();
    let error = exercise(&mut |_, _, _| replies.next().checked(), false)
        .err()
        .checked()?;
    check!(error.contains("unauthenticated"));
    check_eq!(replies.len(), 0_usize);
    Ok(())
}

/// Check all 13 mandatory exchanges for both prerequisite outcomes. Never request device I/O by default.
///
/// # Errors
/// Return changed method, route, privilege, response contract or incomplete sequence.
#[test]
fn happy_paths() -> Result<(), String> {
    for cause in ["failed", "succeeded"] {
        let token = "d".repeat(64);
        let mut replies = [
            ("POST", "connect", 200, json!({"capability":token})),
            ("GET", "jobs", 403, Value::Null),
            ("POST", "connect", 403, Value::Null),
            ("GET", "session", 200, json!({"ready":false})),
            ("GET", "jobs", 200, json!([])),
            ("POST", "prerequisites/check", 202, json!({"job_id":"job-1"})),
            ("POST", "prerequisites/check", 409, Value::Null),
            (
                "GET",
                "jobs/job-1/events?after=0&limit=128",
                200,
                json!({"summary":{"events_closed":true,"terminal_cause":cause},"records":[{}]}),
            ),
            (
                "GET",
                "prerequisites",
                200,
                json!({"readiness_scope":"installed_tool_versions_only"}),
            ),
            ("POST", "prerequisites/check", 202, json!({"job_id":"job-2"})),
            ("POST", "jobs/job-2/cancel", 200, Value::Null),
            (
                "GET",
                "jobs/job-2/events?after=0&limit=128",
                200,
                json!({"summary":{"events_closed":true,"terminal_cause":"cancelled"}}),
            ),
            ("POST", "builds", 415, Value::Null),
        ]
        .into_iter()
        .enumerate();
        exercise(
            &mut |method, path, access| {
                let (index, (expected_method, expected_path, code, body)) = replies.next().checked()?;
                check_eq!((method, path), (expected_method, expected_path));
                let wire = message(method, path, access);
                check!(wire.starts_with(&format!("{method} /api/v1/{path} HTTP/1.1\r\nHost: 127.0.0.1:8765\r\n")));
                check!(wire.ends_with("Content-Length: 0\r\nConnection: close\r\n\r\n"));
                check_eq!(wire.contains("X-Studio-Capability:"), index >= 3);
                check_eq!(wire.contains("X-Studio-Connect: 1\r\n"), matches!(index, 0 | 2));
                check_eq!(wire.contains("Origin: https://evil.example"), index == 2);
                check!(match index {
                    0 => matches!(access, Access::Connect),
                    1 => matches!(access, Access::Guest),
                    2 => matches!(access, Access::Foreign),
                    _ => matches!(access,Access::Authenticated(key) if key==token),
                });
                Ok((code, body))
            },
            false,
        )?;
        check_eq!(replies.len(), 0_usize);
    }
    Ok(())
}

/// Check exact response cap, malformed UTF-8/JSON, and every job identity boundary.
///
/// # Errors
/// Return incorrect admission, rejection or body classification.
#[test]
fn body_and_identity() -> Result<(), String> {
    let mut payload = b"null".to_vec();
    payload.resize(RESPONSE_LIMIT, b' ');
    check_eq!(decode(&payload)?, Value::Null);
    payload.push(b' ');
    check!(decode(&payload).err().checked()?.contains("byte bound"));
    check_eq!(decode(b"")?, Value::Null);
    for bad in [b"{".as_slice(), b"\xff", br#"{"ok":1,"ok":2}"#] {
        check!(decode(bad).err().checked()?.contains("JSON"));
    }
    for job in [
        Value::Null,
        json!([]),
        json!({}),
        json!({"job_id":""}),
        json!({"job_id":"../jobs"}),
        json!({"job_id":1_u8}),
        json!({"job_id":"a".repeat(65)}),
        json!({"job_id":"A"}),
    ] {
        check!(identity(&job).is_err());
    }
    check_eq!(identity(&json!({"job_id":"job-123"}))?, "job-123");
    check_eq!(identity(&json!({"job_id":"a".repeat(64)}))?.len(), 64_usize);
    Ok(())
}

/// A descriptor may never carry flash readiness or a claimed capacity. Test with inert JSON only.
///
/// # Errors
/// Return any incorrect descriptor admission.
#[test]
fn descriptors() -> Result<(), String> {
    let safe = json!({"flash_ready":false,"capacity":{"state":"unverified","bytes":null}});
    check_eq!(
        candidates(&json!({"schema_version":1_u8,"devices":vec![safe.clone();16]}))?,
        16_usize
    );
    for bad in [
        json!({"schema_version":true,"devices":[]}),
        json!({"schema_version":1_u8,"devices":vec![safe;17]}),
        json!({"schema_version":1_u8,"devices":[{"flash_ready":true,"capacity":{"state":"unverified","bytes":null}}]}),
        json!({"schema_version":1_u8,"devices":[{"flash_ready":false,"capacity":{"state":"unverified","bytes":0_u8}}]}),
        json!({"schema_version":1_u8,"devices":[{"flash_ready":false,"capacity":{"state":"unverified"}}]}),
    ] {
        check!(candidates(&bad).is_err());
    }
    Ok(())
}

/// An invalid CLI never starts a helper. An expired session stops before connect. Exercise the real HTTP parser
/// using only sockets owned by this test, including early closure and malformed declarations.
///
/// # Errors
/// Return an unexpected launch, attempted contact, socket failure or accepted malformed response.
#[test]
fn response_transport() -> Result<(), String> {
    check!(run(&["--unknown".into()]).err().checked()?.contains("usage"));
    let expired = Control::new(Duration::ZERO)?;
    let mut attempted = false;
    let refused = request(&expired, "GET", "jobs", Access::Guest, |_time| {
        attempted = true;
        Err(ErrorKind::ConnectionRefused.into())
    });
    check!(refused.is_err() && !attempted);
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).checked()?;
    let address = listener.local_addr().checked()?;
    let active = Control::new(Duration::from_secs(5))?;
    let connect = |response: &[u8]| -> Result<(u16, Value), String> {
        let client = TcpStream::connect_timeout(&address, Duration::from_secs(2)).checked()?;
        let (mut endpoint, _peer) = listener.accept().checked()?;
        let deadline = Instant::now().checked_add(Duration::from_secs(2)).checked()?;
        wire::send(&mut endpoint, response, deadline).checked()?;
        endpoint.shutdown(Shutdown::Write).checked()?;
        let result = request(&active, "GET", "jobs", Access::Guest, |_time| Ok(client));
        let sent = wire::head(&mut endpoint, deadline).checked()?.checked()?;
        check_eq!(sent, message("GET", "jobs", Access::Guest).as_bytes());
        result
    };
    check_eq!(
        connect(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n[]")?,
        (200_u16, json!([]))
    );
    for bad in [
        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n[".as_slice(),
        b"HTTP/1.1 200 OK\r\nContent-Length: 8388609\r\n\r\n",
        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nContent-Length: 2\r\n\r\n[]",
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n",
    ] {
        check!(connect(bad).is_err());
    }
    Ok(())
}
