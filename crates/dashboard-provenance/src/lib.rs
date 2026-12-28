#![feature(
    marked_unchecked_type_aliases,
    multiple_supertrait_upcastable,
    must_not_suspend,
    non_exhaustive_omitted_patterns_lint,
    strict_provenance_lints,
    supertrait_item_shadowing,
    unqualified_local_imports
)]
#![cfg_attr(doc, feature(rustdoc_missing_doc_code_examples))]
#![cfg_attr(doc, deny(rustdoc::missing_doc_code_examples))]
#![doc(test(attr(deny(warnings))))]
#![deny(
    clippy::big_endian_bytes,
    clippy::float_arithmetic,
    clippy::little_endian_bytes,
    clippy::print_stderr,
    clippy::print_stdout,
    unused_crate_dependencies
)]
//! Host-only, bounded source-tree and gzip/tar provenance verification; no extraction or execution.
//!
//! Reviewed manifests define byte identity, not software correctness or publisher authentication.
//! Keep inputs unchanged while checking: filesystem inspections and hashing are not an atomic
//! snapshot. Symlinks, Windows reparse points and multi-link regular files are rejected; Windows
//! link counts use [GetFileInformationByHandle](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-getfileinformationbyhandle).
//!
//! # Examples
//!
//! Check both reviewed source trees from the repository root without downloading archives.
//!
//! ```
//! use std::path::Path;
//!
//! use dashboard_provenance::{check_hal, check_radio};
//!
//! let vendor = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../firmware/vendor");
//! assert!(
//!     check_hal(&vendor, None).is_ok_and(|report| report.ends_with("archive=not supplied")),
//!     "verify HAL overlay"
//! );
//! assert!(
//!     check_radio(&vendor).is_ok_and(|report| report.contains("bt-hci 0.10.1")),
//!     "verify Bluetooth interface"
//! );
//! ```
extern crate alloc;
mod archive;
mod manifests;
use alloc::collections::BTreeMap;
use core::fmt::{self, Write as _};
use std::env::current_dir;
use std::fs::{self, File, Metadata};
use std::io::{Read, Seek as _};
use std::path::Path;

use serde::de::{self, DeserializeOwned, MapAccess};
use serde::{Deserialize, Deserializer};
use sha2_const_stable::Sha256;

pub use self::archive::verify_archive;
pub use self::manifests::{check_hal, check_radio};

/// Maximum JSON manifest bytes, enforced before deserialization.
pub const MANIFEST_LIMIT: usize = 1024 * 1024;
/// Maximum bytes in each regular source file, compressed archive or uncompressed member.
pub const FILE_LIMIT: u64 = 64 * 1024 * 1024;
/// Maximum aggregate source-file bytes or all decompressed tar bytes, including padding.
pub const TOTAL_LIMIT: u64 = 512 * 1024 * 1024;
/// Maximum entries per hash map/tree/archive; directory entries count for traversals.
pub const ENTRY_LIMIT: usize = 10_000;
/// Maximum descended directory depth, with the supplied root at depth zero.
const DEPTH_LIMIT: usize = 64;
/// Maximum canonical relative path length in UTF-8 bytes.
const PATH_LIMIT: usize = 4096;
/// Duplicate-rejecting map of validated slash-separated relative paths to lowercase SHA256 digests.
#[derive(Debug, Default, Deserialize)]
#[serde(transparent)]
pub(crate) struct Hashes(
    /// Sorted validated entries; constructors inside this crate must preserve path/hash invariants.
    #[serde(deserialize_with = "unique_hashes")]
    pub BTreeMap<String, String>,
);
/// Deserialize `de` into at most `ENTRY_LIMIT` unique canonical path/digest pairs.
///
/// Two `a` keys are rejected even if both claim the same digest.
/// See [`manifest_rejects_noncanonical_paths_bad_hashes_duplicates_and_empty_original`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-provenance/tests/verification.rs).
///
/// # Errors
/// Return the deserializer's error for bad paths/hashes, duplicate keys or excessive entries.
fn unique_hashes<'de, Decoder>(de: Decoder) -> Result<BTreeMap<String, String>, Decoder::Error>
where
    Decoder: Deserializer<'de>,
{
    /// Map visitor that validates before insertion so duplicate JSON keys cannot overwrite evidence.
    struct Visitor;
    impl<'de> de::Visitor<'de> for Visitor {
        /// Owned, sorted canonical source path to lowercase SHA256 map.
        type Value = BTreeMap<String, String>;

        /// Write the accepted map description to `formatter`; return any formatting-sink error.
        fn expecting(
            &self,
            formatter: &mut fmt::Formatter<'_>,
        ) -> fmt::Result {
            formatter.write_str("unique canonical paths and SHA256 hashes")
        }

        /// Consume `map`; return its validated entries or a parse/duplicate/limit error.
        /// Errors discard the local partially collected map.
        fn visit_map<Access>(
            self,
            mut map: Access,
        ) -> Result<Self::Value, Access::Error>
        where
            Access: MapAccess<'de>,
        {
            let mut result = BTreeMap::new();
            while let Some((path, hash)) = map.next_entry::<String, String>()? {
                canonical(&path).map_err(de::Error::custom)?;
                valid_hash(&hash).map_err(de::Error::custom)?;
                if result.len() >= ENTRY_LIMIT || result.insert(path, hash).is_some() {
                    return Err(de::Error::custom("duplicate path or manifest entry limit"));
                }
            }
            Ok(result)
        }
    }
    de.deserialize_map(Visitor)
}
/// Generic original/overlay manifest; unknown JSON fields are rejected.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Maps {
    /// Required nonempty upstream file inventory, also used for archive comparison.
    pub original: Hashes,
    /// Reviewed replacements/additions, taking precedence only for current-tree verification.
    pub modified: Hashes,
}
/// Return the requested `Value` decoded from bounded JSON `bytes` without filesystem access.
///
/// An input one byte above `MANIFEST_LIMIT` fails before JSON parsing.
/// See [`resource_limits_fail_before_reading_unbounded_inputs`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-provenance/tests/verification.rs).
///
/// # Errors
/// Reports oversize input or failed decoding.
/// Individual schemas enforce their own unknown-field, duplicate-key and semantic constraints.
pub(crate) fn parse<Value>(bytes: &[u8]) -> Result<Value, String>
where
    Value: DeserializeOwned,
{
    if bytes.len() > MANIFEST_LIMIT {
        return Err("manifest size limit".into());
    }
    serde_json::from_slice(bytes).map_err(|error| format!("manifest: {error}"))
}
/// Return success for a nonempty relative slash-separated `path` of at most 4096 bytes.
///
/// The path `a/../b` fails even when both names exist.
/// See [`manifest_rejects_noncanonical_paths_bad_hashes_duplicates_and_empty_original`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-provenance/tests/verification.rs).
///
/// # Errors
/// Reject empty/dot/dot-dot components, backslash, colon and NUL. This checks lexical syntax,
/// not filesystem case equivalence, Windows reserved names or containment against concurrent edits.
pub(crate) fn canonical(path: &str) -> Result<(), String> {
    if path.is_empty()
        || path.len() > PATH_LIMIT
        || path.contains(['\\', ':', '\0'])
        || path
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return Err(format!("noncanonical source path: {path:?}"));
    }
    Ok(())
}
/// Return success only for a lowercase SHA256 digest in `hash`.
///
/// A 64-character uppercase `A` digest is invalid.
/// See [`manifest_rejects_noncanonical_paths_bad_hashes_duplicates_and_empty_original`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-provenance/tests/verification.rs).
///
/// # Errors
/// Rejects anything other than 64 lowercase ASCII hexadecimal characters.
pub(crate) fn valid_hash(hash: &str) -> Result<(), String> {
    if hash.len() != 64
        || !hash
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err("invalid SHA256".into());
    }
    Ok(())
}
/// Return success for `metadata` without symlink or reparse-point markers.
///
/// Even a top-level `target` link fails before Cargo output can be skipped.
/// See [`windows_junction_root_ancestor_and_ignored_target_are_rejected`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-provenance/tests/verification.rs)
/// and [`symlink_root_ancestor_source_and_ignored_target_are_rejected`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-provenance/tests/verification.rs).
///
/// # Errors
/// Reject symlinks and Windows reparse points.
/// Hard-link multiplicity requires the later open-file checks and is not established here.
fn reject_link(metadata: &Metadata) -> Result<(), String> {
    if metadata.file_type().is_symlink() {
        return Err("symlink rejected".into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        if metadata.file_attributes() & 0x400 != 0 {
            return Err("reparse point rejected".into());
        }
    }
    Ok(())
}
/// Inspect `path` and every lexical ancestor without first normalizing away linked components.
///
/// A linked ancestor of `link/src` fails even if the source contents match.
/// See [`windows_junction_root_ancestor_and_ignored_target_are_rejected`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-provenance/tests/verification.rs)
/// and [`symlink_root_ancestor_source_and_ignored_target_are_rejected`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-provenance/tests/verification.rs).
///
/// # Errors
/// Relative paths resolve against `current_dir`. Missing/unreadable components or links return an error.
/// Successful inspection is a point-in-time observation, not a lock against path replacement.
pub(crate) fn checked_path(path: &Path) -> Result<(), String> {
    // Inspect lexical ancestors before any normalization can erase a linked component.
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        current_dir().map_err(|error| error.to_string())?.join(path)
    };
    for ancestor in absolute.ancestors() {
        reject_link(&fs::symlink_metadata(ancestor).map_err(|error| format!("{}: {error}", ancestor.display()))?)?;
    }
    Ok(())
}
/// Return a read-only regular file for `path` after checking its ancestors, type, link count and size.
///
/// Two directory entries sharing one file fail even with identical expected hashes.
/// See [`hard_linked_source_is_rejected_even_when_its_bytes_match`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-provenance/tests/verification.rs).
///
/// # Errors
/// Reject multi-link files; Unix also compares device/inode across open. Windows obtains the handle's
/// link count but does not compare a pre-open file ID. Callers must keep the tree unchanged while
/// verifying; concurrent replacement/writes are not made impossible by these checks.
/// Return contextual filesystem/identity errors; maximum admitted size is `FILE_LIMIT`.
pub(crate) fn open_regular(path: &Path) -> Result<File, String> {
    checked_path(path)?;
    let before = fs::symlink_metadata(path).map_err(|error| error.to_string())?;
    if !before.is_file() {
        return Err(format!("nonregular file: {}", path.display()));
    }
    let file = File::open(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let metadata = file.metadata().map_err(|error| error.to_string())?;
    reject_link(&metadata)?;
    if !metadata.is_file() || metadata.len() > FILE_LIMIT {
        return Err("file type or size limit".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if metadata.nlink() != 1 || metadata.dev() != before.dev() || metadata.ino() != before.ino() {
            return Err("hardlink or changed file identity".into());
        }
    }
    #[cfg(windows)]
    {
        use core::mem::MaybeUninit;
        use std::io::Error;
        use std::os::windows::io::AsRawHandle as _;

        use windows_sys::Win32::Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle};
        let mut information = MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::uninit();
        // SAFETY: File owns the live handle and information points to aligned, writable output storage.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), information.as_mut_ptr()) } == 0_i32 {
            return Err(format!("file identity: {}", Error::last_os_error()));
        }
        // SAFETY: The successful handle query initialized the entire output record.
        if unsafe { information.assume_init() }.nNumberOfLinks != 1 {
            return Err("hardlink rejected".into());
        }
    }
    checked_path(path)?;
    Ok(file)
}
/// Consume `reader` through EOF and return (lowercase SHA256, total bytes), bounded by `limit`.
///
/// Changing the final LF in `patched` to CRLF changes the digest.
/// See [`exact_overlay_preserves_original_additions_and_rejects_changed_missing_extra_files`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-provenance/tests/verification.rs).
///
/// # Errors
/// Return read/overflow/limit errors; a failed limit check may already have consumed an 8192-byte
/// chunk. Interrupted reads are propagated, not retried; no partial digest is returned.
pub(crate) fn hash_reader(
    reader: &mut impl Read,
    limit: u64,
) -> Result<(String, u64), String> {
    let mut hash = Sha256::new();
    let mut total = 0_u64;
    let mut buffer = [0_u8; 8192];
    loop {
        let count = reader.read(&mut buffer).map_err(|error| format!("read: {error}"))?;
        if count == 0 {
            break;
        }
        total = total
            .checked_add(u64::try_from(count).map_err(|error| error.to_string())?)
            .filter(|&size_so_far| size_so_far <= limit)
            .ok_or("byte limit")?;
        hash = hash.update(buffer.get(..count).ok_or("invalid read count")?);
    }
    Ok((hex(hash.finalize())?, total))
}
/// Return all 32 digest `bytes` as exactly 64 lowercase hexadecimal characters.
///
/// The three bytes `abc` produce a 64-digit hash beginning `ba7816bf`.
/// See [`sample_tree_and_archive_cover_the_same_bytes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-provenance/tests/verification.rs).
///
/// # Errors
/// Returns an error if formatting into the output string fails.
pub(crate) fn hex(bytes: [u8; 32]) -> Result<String, String> {
    let mut output = String::with_capacity(64);
    for byte in bytes {
        write!(output, "{byte:02x}").map_err(|error| error.to_string())?;
    }
    Ok(output)
}
/// Return bounded bytes from a checked regular file at `path` without parsing them.
///
/// A readable HAL manifest with an altered release decodes before identity rejection.
/// See [`pinned_release_and_overlay_inventory_cannot_be_changed_by_the_manifest`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-provenance/tests/verification.rs).
///
/// # Errors
///
/// Rejects invalid filesystem identities, failed reads and oversized inputs.
pub(crate) fn read_manifest(path: &Path) -> Result<Vec<u8>, String> { read_manifest_bytes(open_regular(path)?) }

/// Read up to [`MANIFEST_LIMIT`] bytes from `input`, probing one extra byte for excess.
///
/// # Errors
///
/// Returns a diagnostic for an unrepresentable bound, a read failure or excess input.
/// The reader can have advanced through the extra byte. Discard the partial input on failure.
///
/// # Examples
///
/// ```
/// use std::io::repeat;
///
/// use dashboard_provenance::read_manifest_bytes;
///
/// let bytes = b"{}";
/// assert_eq!(
///     read_manifest_bytes(bytes.as_slice()),
///     Ok(bytes.to_vec()),
///     "preserve JSON bytes"
/// );
/// let excess = repeat(0);
/// let result = read_manifest_bytes(excess);
/// assert!(
///     result.is_err(),
///     "unbounded input must stop at the size limit"
/// );
/// ```
#[inline]
pub fn read_manifest_bytes<Input>(input: Input) -> Result<Vec<u8>, String>
where
    Input: Read,
{
    let mut bytes = Vec::new();
    let probe_limit = u64::try_from(MANIFEST_LIMIT)
        .map_err(|overflow| overflow.to_string())?
        .checked_add(1)
        .ok_or("manifest limit is not representable")?;
    let count = input
        .take(probe_limit)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if count > MANIFEST_LIMIT {
        return Err("manifest size limit".into());
    }
    Ok(bytes)
}
/// Verify current files below `root` against original-plus-overlay maps in bounded `json`.
///
/// `ignore_target` skips only a real top-level target directory after link inspection; nested
/// target paths remain source. Return success only for exact file inventory and hashes, within
/// entry/depth/per-file/total limits. Empty directories need not appear in the manifest.
///
/// # Errors
/// Rejects invalid manifests, extra/missing/changed files, links and filesystem failures.
/// Inputs must remain unchanged throughout; no extraction, mutation or execution occurs.
///
/// # Examples
///
/// The fixture contains exactly `abc` without a newline. Its manifest must
/// specify a nonempty original inventory.
///
/// ```
/// use std::path::Path;
///
/// use dashboard_provenance::verify_tree;
///
/// let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tree");
/// let manifest = br#"{
///   "original": {"abc.txt":"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"},
///   "modified": {}
/// }"#;
/// assert_eq!(
///     verify_tree(&root, manifest, false),
///     Ok(()),
///     "exact source inventory"
/// );
/// let empty = br#"{"original":{},"modified":{}}"#;
/// assert!(
///     verify_tree(&root, empty, false).is_err(),
///     "empty originals cannot establish provenance"
/// );
/// ```
#[inline]
pub fn verify_tree(
    root: &Path,
    json: &[u8],
    ignore_target: bool,
) -> Result<(), String> {
    let maps: Maps = parse(json)?;
    tree(root, &maps.original, &maps.modified, ignore_target)
}
/// Verify `root` using validated `original` and `modified` maps; overlay entries replace/add files.
///
/// A modified `src/lib.rs` and added `helper.rs` are accepted only together.
/// See [`exact_overlay_preserves_original_additions_and_rejects_changed_missing_extra_files`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-provenance/tests/verification.rs).
///
/// # Errors
/// `ignore_target` admits one real top-level Cargo output directory, never links or nested targets.
/// Return success only after consuming every expected file and enforcing resource/type/hash bounds.
/// Directory entries count toward `ENTRY_LIMIT`, while only file bytes count toward `TOTAL_LIMIT`.
pub(crate) fn tree(
    root: &Path,
    original: &Hashes,
    modified: &Hashes,
    ignore_target: bool,
) -> Result<(), String> {
    checked_path(root)?;
    if !root.is_dir() || original.0.is_empty() {
        return Err("vendor root or empty original map".into());
    }
    let mut expected = original.0.clone();
    expected.extend(modified.0.clone());
    if original
        .0
        .keys()
        .chain(modified.0.keys())
        .any(|key| ignore_target && key.split('/').next() == Some("target"))
    {
        return Err("source cannot be Cargo output".into());
    }
    let mut pending = vec![(root.to_path_buf(), 0_usize)];
    let mut count = 0_usize;
    let mut total = 0_u64;
    while let Some((directory, depth)) = pending.pop() {
        if depth > DEPTH_LIMIT {
            return Err("directory depth limit".into());
        }
        for item in fs::read_dir(directory).map_err(|error| format!("directory: {error}"))? {
            let entry = item.map_err(|error| error.to_string())?;
            let path = entry.path();
            count = count.checked_add(1).ok_or("tree entry limit")?;
            if count > ENTRY_LIMIT {
                return Err("tree entry limit".into());
            }
            let metadata = fs::symlink_metadata(&path).map_err(|error| error.to_string())?;
            reject_link(&metadata)?;
            let relative = path.strip_prefix(root).map_err(|error| error.to_string())?;
            let key = relative
                .components()
                .map(|part| part.as_os_str().to_str().ok_or("non-UTF8 source path"))
                .collect::<Result<Vec<_>, _>>()?
                .join("/");
            canonical(&key)?;
            if ignore_target && key == "target" {
                if !metadata.is_dir() {
                    return Err("Cargo target must be a real directory".into());
                }
                continue;
            }
            if metadata.is_dir() {
                pending.push((path, depth.checked_add(1).ok_or("directory depth limit")?));
            } else if metadata.is_file() {
                let want = expected
                    .remove(&key)
                    .ok_or_else(|| format!("vendor mismatch: extra {key}"))?;
                let (got, size) = hash_reader(&mut open_regular(&path)?, FILE_LIMIT)?;
                total = total
                    .checked_add(size)
                    .filter(|&size_so_far| size_so_far <= TOTAL_LIMIT)
                    .ok_or("tree byte limit")?;
                if got != want {
                    return Err(format!("vendor mismatch: changed {key}"));
                }
            } else {
                return Err(format!("nonregular source: {key}"));
            }
        }
    }
    if !expected.is_empty() {
        return Err(format!(
            "vendor mismatch: missing {:?}",
            expected.keys().collect::<Vec<_>>()
        ));
    }
    Ok(())
}
/// Return checked regular archive `path` rewound to byte zero after matching lowercase `expected` SHA256.
///
/// A valid gzip with a claimed digest of 64 zeros fails before decoding.
/// See [`archive_checks_original_not_overlay_and_rejects_duplicates_foreign_roots_links_and_bad_gzip`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-provenance/tests/verification.rs).
///
/// # Errors
/// Reject malformed hashes, file/link/size/read mismatches or seek failure; no decompression occurs.
/// Archive verification rehashes consumed compressed bytes separately to detect intervening changes.
pub(crate) fn checked_archive(
    path: &Path,
    expected: &str,
) -> Result<File, String> {
    valid_hash(expected)?;
    let mut file = open_regular(path)?;
    if hash_reader(&mut file, FILE_LIMIT)?.0 != expected {
        return Err("archive checksum mismatch".into());
    }
    file.rewind().map_err(|error| error.to_string())?;
    Ok(file)
}
