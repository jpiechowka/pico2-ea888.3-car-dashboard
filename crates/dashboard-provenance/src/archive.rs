//! Nonextracting gzip/tar verification with exact compressed and original-member byte identities.
//! [Raw tar iteration](https://docs.rs/tar/0.4.46/tar/struct.Entries.html#method.raw)
//! exposes extension headers for rejection rather than applying path/sparse rewrites.
use alloc::collections::BTreeSet;
use core::str::from_utf8;
use std::io::{self, BufRead as _, BufReader, Read};
use std::path::Path;

use flate2::bufread::GzDecoder;

use crate::{ENTRY_LIMIT, FILE_LIMIT, Maps, TOTAL_LIMIT, canonical, checked_archive, hash_reader, parse};

/// Verify gzip/tar `path` against compressed `expected_hash` and original-file map in bounded `json`.
///
/// `prefix` must be one canonical root component. Overlay hashes are parsed but do not replace
/// upstream bytes here. Accept regular files and empty directories only.
///
/// # Errors
/// Reject duplicate paths, links, extensions, sparse entries, foreign roots,
/// extra or missing files, digest mismatches and resource excess.
/// Require exact gzip EOF, aligned tar EOF with two zero blocks after the last member, and valid
/// trailer/checksums. Return success without extracting/executing anything. Files must remain
/// unchanged; a second compressed digest checks consumed bytes, not an atomic filesystem snapshot.
///
/// # Examples
///
/// The checked-in fixture stores `abc` as `demo-1/abc.txt`. A different root
/// must fail even when the compressed bytes and member digest both match.
///
/// ```
/// use std::path::Path;
///
/// use dashboard_provenance::verify_archive;
///
/// let archive = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/demo.tar.gz");
/// let digest = "3ecf7badba593e5a5f465009a2a304e92c870a86e1a8016b0a52141e9faeae96";
/// let manifest = br#"{
///   "original": {"abc.txt":"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"},
///   "modified": {}
/// }"#;
/// assert_eq!(
///     verify_archive(&archive, "demo-1", digest, manifest),
///     Ok(()),
///     "verify original member"
/// );
/// let wrong_root = verify_archive(&archive, "demo-2", digest, manifest);
/// assert_eq!(
///     wrong_root,
///     Err(String::from("unexpected archive root")),
///     "check member prefix"
/// );
/// ```
#[inline]
pub fn verify_archive(
    path: &Path,
    prefix: &str,
    expected_hash: &str,
    json: &[u8],
) -> Result<(), String> {
    canonical(prefix)?;
    if prefix.contains('/') {
        return Err("archive prefix".into());
    }
    let maps: Maps = parse(json)?;
    if maps.original.0.is_empty() {
        return Err("empty original map".into());
    }
    let file = checked_archive(path, expected_hash)?;
    let decoder = GzDecoder::new(BufReader::new(Compressed {
        inner: file.take(FILE_LIMIT + 1),
        hash: sha2_const_stable::Sha256::new(),
    }));
    let mut bounded = Bounded {
        inner: decoder,
        total: 0,
        tail: [1; 1024],
    };
    let mut expected = maps.original.0;
    let mut seen = BTreeSet::new();
    let mut end_of_members = 0;
    {
        let mut archive = tar::Archive::new(&mut bounded);
        for item in archive.entries().map_err(|error| format!("tar: {error}"))?.raw(true) {
            let mut entry = item.map_err(|error| format!("tar entry: {error}"))?;
            if entry.size() > FILE_LIMIT {
                return Err("archive entry size".into());
            }
            end_of_members = entry
                .raw_file_position()
                .checked_add(
                    entry
                        .size()
                        .checked_next_multiple_of(512)
                        .ok_or("archive offset overflow")?,
                )
                .ok_or("archive offset overflow")?;
            if seen.len() >= ENTRY_LIMIT {
                return Err("archive entry limit".into());
            }
            let path_bytes = entry.path_bytes().into_owned();
            let raw_name = from_utf8(&path_bytes).map_err(|error| format!("tar path: {error}"))?;
            let kind = entry.header().entry_type();
            let name = if kind.is_dir() {
                raw_name.strip_suffix('/').unwrap_or(raw_name)
            } else {
                raw_name
            };
            canonical(name)?;
            if !seen.insert(name.to_owned()) {
                return Err("duplicate archive entry".into());
            }
            if name == prefix && kind.is_dir() {
                if entry.size() != 0 {
                    return Err("nonempty archive directory".into());
                }
                continue;
            }
            let relative = name
                .strip_prefix(&format!("{prefix}/"))
                .ok_or("unexpected archive root")?;
            canonical(relative)?;
            if kind.is_dir() {
                if entry.size() != 0 {
                    return Err("nonempty archive directory".into());
                }
                continue;
            }
            // Raw iteration prevents extension/sparse metadata from silently rewriting paths.
            if !kind.is_file() || entry.size() > FILE_LIMIT {
                return Err("archive entry type or size".into());
            }
            let want = expected.remove(relative).ok_or("extra archive file")?;
            let (actual, size) = hash_reader(&mut entry, FILE_LIMIT)?;
            if size != entry.size() || actual != want {
                return Err(format!("original archive mismatch: {relative}"));
            }
        }
    }
    verify_end(&mut bounded, end_of_members)?;
    let mut compressed = bounded.inner.into_inner();
    if !compressed.fill_buf().map_err(|error| error.to_string())?.is_empty() {
        return Err("trailing gzip data".into());
    }
    // Recheck the exact compressed bytes consumed, not merely the first pass.
    if crate::hex(compressed.into_inner().hash.finalize())? != expected_hash {
        return Err("archive changed during verification".into());
    }
    if !expected.is_empty() {
        return Err("missing original archive files".into());
    }
    Ok(())
}
/// Drain `bounded` through the gzip trailer, requiring two zero blocks after `end_of_members`.
///
/// Return success only for a complete terminator with valid gzip framing.
/// The test [`zero_file_data_cannot_substitute_for_tar_end_blocks`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-provenance/tests/verification.rs)
/// rejects a 1024-byte all-zero file followed by just one 512-byte terminator.
///
/// # Errors
/// Reject decoder failures, offset overflow, missing blocks, partial blocks and nonzero trailing data.
fn verify_end(
    bounded: &mut Bounded<impl Read>,
    end_of_members: u64,
) -> Result<(), String> {
    // Drain through gzip CRC/trailer verification. After tar EOF only zero padding is valid.
    let mut bytes = [0_u8; 8192];
    loop {
        let count = bounded
            .read(&mut bytes)
            .map_err(|error| format!("gzip trailer: {error}"))?;
        if count == 0 {
            break;
        }
        if bytes
            .get(..count)
            .ok_or("invalid trailer length")?
            .iter()
            .any(|byte| *byte != 0)
        {
            return Err("trailing tar data".into());
        }
    }
    // Zero-valued member data must not stand in for the two terminator blocks.
    let minimum_end = end_of_members.checked_add(1024).ok_or("archive offset overflow")?;
    if bounded.total < minimum_end || !bounded.total.is_multiple_of(512) || bounded.tail.iter().any(|byte| *byte != 0) {
        return Err("missing tar end blocks".into());
    }
    Ok(())
}
/// Decompressed-byte ceiling and rolling tar-terminator evidence around reader `R`.
struct Bounded<R> {
    /// Single-member gzip decoder; buffered compressed leftovers are inspected after tar EOF.
    inner: R,
    /// Bytes returned so far, maintained at or below `TOTAL_LIMIT`.
    total: u64,
    /// Last 1024 decoded bytes modulo this array, initialized nonzero to reject missing EOF blocks.
    tail: [u8; 1024],
}
impl<R: Read> Read for Bounded<R> {
    /// Fill `buf` up to the remaining decoded allowance and return the number read.
    ///
    /// A final byte of 42 occupies slot 1023 in
    /// [`decoded_reader_caps_requested_buffer_to_remaining_allowance`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-provenance/src/archive.rs).
    ///
    /// # Errors
    /// At the limit, consume one probe byte to distinguish EOF from excess data; excess returns
    /// an error without changing total/tail. Empty destinations and underlying errors follow Read.
    fn read(
        &mut self,
        buf: &mut [u8],
    ) -> io::Result<usize> {
        let remaining = TOTAL_LIMIT
            .checked_sub(self.total)
            .ok_or_else(|| io::Error::other("decoded byte limit"))?;
        let allowance = usize::try_from(remaining).map_err(io::Error::other)?.min(buf.len());
        if allowance == 0 && !buf.is_empty() {
            let mut probe = [0];
            if self.inner.read(&mut probe)? != 0 {
                return Err(io::Error::other("decoded byte limit"));
            }
            return Ok(0);
        }
        let window = buf
            .get_mut(..allowance)
            .ok_or_else(|| io::Error::other("invalid decoded allowance"))?;
        let count = self.inner.read(window)?;
        let chunk = window
            .get(..count)
            .ok_or_else(|| io::Error::other("invalid decoded count"))?;
        // Index modulo two 512-byte blocks. Wrapping the machine word
        // preserves the low ten bits on every supported host.
        let start = usize::try_from(self.total).map_err(io::Error::other)?;
        for (index, &byte) in chunk.iter().enumerate() {
            let slot = start.wrapping_add(index) & 0x03FF;
            *self
                .tail
                .get_mut(slot)
                .ok_or_else(|| io::Error::other("invalid tail offset"))? = byte;
        }
        self.total = self
            .total
            .checked_add(u64::try_from(count).map_err(io::Error::other)?)
            .ok_or_else(|| io::Error::other("decoded byte limit"))?;
        Ok(count)
    }
}

/// Exact compressed-byte digest while the bounded underlying reader is consumed.
struct Compressed<R> {
    /// Archive file capped at `FILE_LIMIT` + 1, independent of decompressed-byte limits.
    inner: R,
    /// SHA256 state over bytes returned by successful reads, including buffer read-ahead.
    hash: sha2_const_stable::Sha256,
}
impl<R: Read> Read for Compressed<R> {
    /// Fill `buf` from the underlying reader; return its count and hash only returned bytes.
    ///
    /// Reading `abc` into two bytes hashes `ab` then `c` without reusing the stale second byte.
    /// See [`compressed_digest_tracks_consumed_bytes_only`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-provenance/src/archive.rs).
    ///
    /// # Errors
    /// Read errors propagate without advancing the digest; no rewind is supported by this wrapper.
    fn read(
        &mut self,
        buf: &mut [u8],
    ) -> io::Result<usize> {
        let count = self.inner.read(buf)?;
        self.hash = self.hash.clone().update(
            buf.get(..count)
                .ok_or_else(|| io::Error::other("invalid compressed count"))?,
        );
        Ok(count)
    }
}

#[cfg(test)]
/// Decoded-limit EOF discrimination and digest accounting at reader boundaries.
mod tests {
    use std::io::Cursor;

    use super::*;

    /// Exact decoded limit still admits EOF; one additional byte is consumed only to reject excess.
    ///
    /// # Panics
    /// Fails if the excess probe mutates the history or consumes the wrong number of bytes.
    #[test]
    fn decoded_limit_distinguishes_empty_buffer_eof_and_excess() {
        let mut bounded = Bounded {
            inner: Cursor::new([42]),
            total: TOTAL_LIMIT,
            tail: [0; 1024],
        };
        assert!(matches!(bounded.read(&mut []), Ok(0)));
        assert_eq!(bounded.inner.position(), 0);
        assert!(
            bounded
                .read(&mut [0])
                .is_err_and(|error| error.to_string().contains("decoded byte limit"))
        );
        assert_eq!(bounded.inner.position(), 1);
        assert_eq!(bounded.total, TOTAL_LIMIT);
        assert_eq!(bounded.tail, [0; 1024]);
        assert!(matches!(bounded.read(&mut [0]), Ok(0)));
    }

    /// Last-byte allowance bounds each read and preserves exact trailing bytes before subsequent EOF.
    ///
    /// # Panics
    /// Fails if the final byte is lost or the read overwrites the destination sentinel.
    #[test]
    fn decoded_reader_caps_requested_buffer_to_remaining_allowance() {
        let mut bounded = Bounded {
            inner: Cursor::new([42]),
            total: TOTAL_LIMIT - 1,
            tail: [0; 1024],
        };
        let mut guarded = [0xA5; 3];
        assert!(matches!(bounded.read(&mut guarded[1..]), Ok(1)));
        assert_eq!(guarded, [0xA5, 42, 0xA5]);
        assert_eq!(bounded.total, TOTAL_LIMIT);
        assert_eq!(bounded.tail.last(), Some(&42));
        assert!(matches!(bounded.read(&mut guarded), Ok(0)));
    }

    /// Hashing includes exactly bytes returned across partial reads, excluding unused destination space.
    ///
    /// # Panics
    /// Fails if the reported lengths or resulting digest differ from the three-byte input.
    #[test]
    fn compressed_digest_tracks_consumed_bytes_only() {
        let mut reader = Compressed {
            inner: Cursor::new(b"abc"),
            hash: sha2_const_stable::Sha256::new(),
        };
        let mut buffer = [0xA5; 2];
        assert!(matches!(reader.read(&mut []), Ok(0)));
        assert!(matches!(reader.read(&mut buffer), Ok(2)));
        assert!(matches!(reader.read(&mut buffer), Ok(1)));
        assert!(matches!(reader.read(&mut buffer), Ok(0)));
        assert_eq!(
            reader.hash.finalize(),
            sha2_const_stable::Sha256::new().update(b"abc").finalize()
        );
    }
}
