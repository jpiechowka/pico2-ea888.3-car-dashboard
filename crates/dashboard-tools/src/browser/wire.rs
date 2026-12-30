//! Single-use loopback HTTP/1 connections with per-message deadlines and fixed header and body limits.
use core::time::Duration;
use std::io::{self, Read as _, Write as _};
use std::net::TcpStream;
use std::time::Instant;

use httparse::Header;

/// Inclusive maximum header size, matching the native helper.
const HEAD_LIMIT: usize = 16 * 1024;

/// Return the unique UTF-8 field `name` in `headers`. HTTP field names are case-insensitive.
///
/// A duplicate case-insensitive length field fails before a body is read.
/// See [`browser::server::tests::framing`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/browser/server/tests.rs).
///
/// # Errors
/// Return a duplicate or decoding error without logging a capability or untrusted payload.
pub(super) fn field<'bytes>(
    headers: &[Header<'bytes>],
    name: &str,
) -> Result<Option<&'bytes str>, String> {
    let mut values = headers.iter().filter(|header| header.name.eq_ignore_ascii_case(name));
    let found = values
        .next()
        .map(|header| str::from_utf8(header.value))
        .transpose()
        .map_err(|_invalid| "invalid HTTP field encoding")?;
    if values.next().is_some() {
        return Err("duplicate HTTP field".into());
    }
    Ok(found)
}

/// Return the only permitted body length in bytes in `headers`. A missing length means zero bytes.
///
/// Chunked responses and conflicting length declarations are refused.
/// See [`browser::helper::tests::response_transport`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/browser/helper/tests.rs).
///
/// # Errors
/// Reject ambiguous, encoded, signed or overflowing lengths, transfer coding and compression.
pub(super) fn length(headers: &[Header<'_>]) -> Result<usize, String> {
    if field(headers, "transfer-encoding")?.is_some() || field(headers, "content-encoding")?.is_some() {
        return Err("unexpected HTTP body encoding".into());
    }
    let text = field(headers, "content-length")?.unwrap_or("0");
    if text.is_empty() || !text.bytes().all(|digit| digit.is_ascii_digit()) {
        return Err("invalid HTTP content length".into());
    }
    text.parse().map_err(|_overflow| "HTTP content length overflow".into())
}

/// Return a nonzero remaining socket timeout until `deadline`. Includes connect and previous read/write operations.
///
/// An expired absolute deadline cannot become a fresh socket timeout.
/// See [`browser::server::tests::framing`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/browser/server/tests.rs).
///
/// # Errors
/// Return an expired deadline.
pub(super) fn remaining(deadline: Instant) -> io::Result<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|delay| !delay.is_zero())
        .ok_or_else(|| io::ErrorKind::TimedOut.into())
}

/// Write all `bytes` to `stream`, renewing only the unspent part of `deadline` on each short write.
///
/// Disposable local sockets deliver complete responses and deliberate transport failures.
/// See [`browser::server::tests::routes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/browser/server/tests.rs).
///
/// # Errors
/// Return a deadline, socket or zero-progress error.
pub(super) fn send(
    stream: &mut TcpStream,
    mut bytes: &[u8],
    deadline: Instant,
) -> io::Result<()> {
    while !bytes.is_empty() {
        stream.set_write_timeout(Some(remaining(deadline)?))?;
        let count = stream.write(bytes)?;
        if count == 0 {
            return Err(io::ErrorKind::WriteZero.into());
        }
        bytes = bytes.get(count..).ok_or(io::ErrorKind::InvalidData)?;
    }
    Ok(())
}

/// Read a single bounded header from `stream` before `deadline`. Return `None` for an unused speculative connection.
/// Leave any body prefix after the final CRLF in the returned buffer.
///
/// Reading headers and a JSON prefix together must preserve the entire response.
/// See [`browser::helper::tests::response_transport`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/browser/helper/tests.rs).
///
/// # Errors
/// Return a partial header, deadline, socket or byte limit error.
pub(super) fn head(
    stream: &mut TcpStream,
    deadline: Instant,
) -> io::Result<Option<Vec<u8>>> {
    let mut bytes = Vec::new();
    let mut chunk = [0_u8; 4096];
    loop {
        stream.set_read_timeout(Some(remaining(deadline)?))?;
        let count = stream.read(&mut chunk)?;
        if count == 0 {
            return if bytes.is_empty() {
                Ok(None)
            } else {
                Err(io::ErrorKind::UnexpectedEof.into())
            };
        }
        let start = bytes.len().saturating_sub(3);
        bytes.extend_from_slice(chunk.get(..count).ok_or(io::ErrorKind::InvalidData)?);
        if let Some(position) = bytes
            .get(start..)
            .and_then(|tail| tail.windows(4).position(|part| part == b"\r\n\r\n"))
            && start.saturating_add(position).saturating_add(4) <= HEAD_LIMIT
        {
            return Ok(Some(bytes));
        }
        if bytes.len() >= HEAD_LIMIT {
            return Err(io::ErrorKind::InvalidData.into());
        }
    }
}

/// Return exactly `size` bytes, completing `prefix` from `stream` before `deadline`. Caller checks the applicable
/// quota.
///
/// A declared two-byte reply containing one byte fails on premature EOF.
/// See [`browser::helper::tests::response_transport`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/browser/helper/tests.rs).
///
/// # Errors
/// Return overflow, premature EOF, extra buffered data, deadline or socket failures.
pub(super) fn body(
    stream: &mut TcpStream,
    prefix: &[u8],
    size: usize,
    deadline: Instant,
) -> io::Result<Vec<u8>> {
    if prefix.len() > size {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut bytes = vec![0_u8; size];
    bytes
        .get_mut(..prefix.len())
        .ok_or(io::ErrorKind::InvalidData)?
        .copy_from_slice(prefix);
    let mut tail = bytes.get_mut(prefix.len()..).ok_or(io::ErrorKind::InvalidData)?;
    while !tail.is_empty() {
        stream.set_read_timeout(Some(remaining(deadline)?))?;
        let count = stream.read(tail)?;
        if count == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        tail = tail.get_mut(count..).ok_or(io::ErrorKind::InvalidData)?;
    }
    Ok(bytes)
}
