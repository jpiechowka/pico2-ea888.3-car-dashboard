//! Direct loopback requests to a disposable server, including malformed framing and disabled routes.
use core::net::Ipv4Addr;
use core::time::Duration;
use std::io::{ErrorKind, Read as _};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::time::Instant;
use std::{fs, thread};

use super::{Control, PASS, Reports, Server, wire};
use crate::checks::{Checked as _, check, check_eq};

/// Submit `message` from a new test-only connection to `server` with the current `reports`. Return response bytes.
///
/// # Errors
/// Return I/O, deadline and admission failures.
fn exchange(
    server: &Server,
    reports: &mut Reports,
    message: &str,
) -> Result<String, String> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).checked()?;
    let address = listener.local_addr().checked()?;
    let deadline = Instant::now().checked_add(Duration::from_secs(3)).checked()?;
    let mut client = TcpStream::connect_timeout(&address, wire::remaining(deadline).checked()?).checked()?;
    let (mut socket, _peer) = listener.accept().checked()?;
    let authority = address.to_string();
    wire::send(&mut client, message.replace("%HOST%", &authority).as_bytes(), deadline).checked()?;
    client.shutdown(Shutdown::Write).checked()?;
    server.respond(&mut socket, deadline, &authority, reports)?;
    drop(socket);
    client
        .set_read_timeout(Some(wire::remaining(deadline).checked()?))
        .checked()?;
    let mut result = String::new();
    let _read = client.take(4096).read_to_string(&mut result).checked()?;
    Ok(result)
}

/// Return a complete bounded GET request for `path` on the fresh listener.
fn get(path: &str) -> String { format!("GET {path} HTTP/1.1\r\nHost: %HOST%\r\n\r\n") }

/// Return a loopback POST with `body` and the independently supplied `headers`.
fn post(
    headers: &str,
    body: &str,
) -> String {
    format!("POST /__result HTTP/1.1\r\nHost: %HOST%\r\nOrigin: http://%HOST%\r\n{headers}\r\n\r\n{body}")
}

/// Return an immutable miniature Trunk snapshot after deleting the staging directory.
/// This proves there are no request-driven filesystem reads.
///
/// # Errors
/// Return a missing test fixture or unexpected acceptance of an incomplete distribution.
fn setup() -> Result<Server, String> {
    let directory = tempfile::tempdir().checked()?;
    let root = directory.path();
    check!(Server::load(root).is_err());
    fs::write(root.join("index.html"), "index").checked()?;
    check!(Server::load(root).is_err());
    fs::write(root.join("main.wasm"), "wasm").checked()?;
    fs::write(root.join("private.txt"), "secret").checked()?;
    let origin = Server::load(root)?;
    directory.close().checked()?;
    Ok(origin)
}

/// Keep exact MIME types, incomplete transport, silent worker and handshake behavior for the Wasm tests.
///
/// # Errors
/// Return a transport, incorrect response or unauthorized path disclosure.
#[test]
fn routes() -> Result<(), String> {
    let server = setup()?;
    let mut reports = Reports::default();
    for (name, kind, last) in [
        ("/?browser-tests=1", "text/html", "index"),
        ("/main.wasm", "application/wasm", "wasm"),
        ("/__silent_worker", "application/javascript", "\r\n\r\n"),
        ("/__partial", "Content-Length: 100", "{"),
        (
            "/__test_environment",
            "text/plain",
            "dashboard-studio-isolated-browser-tests-v1",
        ),
    ] {
        let response = exchange(&server, &mut reports, &get(name))?;
        check!(response.starts_with("HTTP/1.1 200 ") && response.contains(kind) && response.ends_with(last));
    }
    check!(reports.handshake);
    check!(exchange(&server, &mut reports, &get("/__disconnect"))?.is_empty());
    for name in ["/private.txt", "/../index.html", "//index.html", "/%2e%2e/index.html"] {
        let result = exchange(&server, &mut reports, &get(name))?;
        check!(result.starts_with("HTTP/1.1 404 ") && !result.contains("secret"));
    }
    Ok(())
}

/// Reject duplicates, overflowing declarations, premature EOF, missing handshake and nonmatching origins.
///
/// # Errors
/// Return unexpected report admission, response code or duplicate success.
#[test]
fn framing() -> Result<(), String> {
    let server = setup()?;
    let mut reports = Reports::default();
    let accepted = post(&format!("Content-Length: {}", PASS.len()), PASS);
    check!(exchange(&server, &mut reports, &accepted).is_err());
    let _marker = exchange(&server, &mut reports, &get("/__test_environment"))?;
    for headers in [
        "Content-Length: +1",
        "Content-Length: 1\r\ncontent-length: 1",
        "Transfer-Encoding: chunked",
        "Content-Length: 123456789012345678901234567890",
        "Content-Encoding: gzip",
        "Content-Length: 2",
        "Host: evil.example",
    ] {
        check!(exchange(&server, &mut reports, &post(headers, "x")).is_err());
    }
    for size in [0_u16, 8192] {
        let oversized = post(&format!("Content-Length: {size}"), "");
        check!(exchange(&server, &mut reports, &oversized)?.starts_with("HTTP/1.1 413 "));
    }
    let foreign = accepted.replace("http://%HOST%", "https://evil.example");
    check!(exchange(&server, &mut reports, &foreign)?.starts_with("HTTP/1.1 403 "));
    for bad in ["PASS", "FAIL unexpected", "PASS browser failure suite\n"] {
        let text = post(&format!("Content-Length: {}", bad.len()), bad);
        check!(exchange(&server, &mut reports, &text).is_err());
    }
    check!(reports.passed.is_none());
    check!(exchange(&server, &mut reports, &accepted)?.starts_with("HTTP/1.1 204 "));
    check!(reports.passed.is_some());
    check!(exchange(&server, &mut reports, &accepted).is_err());
    check_eq!(
        wire::remaining(Instant::now()).err().checked()?.kind(),
        ErrorKind::TimedOut
    );
    Ok(())
}

/// A speculative open connection must never block Chromium's next fetch or prevent timely server shutdown.
///
/// # Errors
/// Return missed marker or report delivery, deadline, socket or thread errors.
#[test]
fn speculative_socket() -> Result<(), String> {
    let server = setup()?;
    let control = Control::new(Duration::from_secs(3))?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).checked()?;
    let addr = listener.local_addr().checked()?;
    let idle = TcpStream::connect_timeout(&addr, Duration::from_secs(1)).checked()?;
    thread::scope(|scope| {
        let worker = thread::Builder::new()
            .spawn_scoped(scope, || server.serve(&listener, &control))
            .checked()?;
        for (request, status) in [
            (get("/__test_environment"), "HTTP/1.1 200 "),
            (post(&format!("Content-Length: {}", PASS.len()), PASS), "HTTP/1.1 204 "),
        ] {
            let mut socket = TcpStream::connect_timeout(&addr, Duration::from_secs(1)).checked()?;
            let payload = request.replace("%HOST%", &addr.to_string());
            wire::send(&mut socket, payload.as_bytes(), control.deadline()).checked()?;
            let response = wire::head(&mut socket, control.deadline()).checked()?.checked()?;
            check!(response.starts_with(status.as_bytes()));
        }
        worker.join().map_err(|_panic| "server panicked")?
    })?;
    drop(idle);
    Ok(())
}
