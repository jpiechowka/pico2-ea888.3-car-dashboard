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
#![deny(clippy::print_stderr, clippy::print_stdout, unsafe_code, unused_crate_dependencies)]
//! Prepare an immutable configuration snapshot for a host build.
//!
//! [`prepare`] validates the selection once and binds the resulting binary to a
//! fingerprint. The caller decides when to publish the snapshot. An absent
//! selection requests the built-in defaults. An explicit empty path is an error.
//!
//! # Examples
//!
//! Check the default binary and its fingerprint in memory, then verify that
//! an empty selection cannot silently choose those defaults.
//!
//! ```rust
//! use std::ffi::OsStr;
//! use std::path::Path;
//!
//! use dashboard_config::{decode, default_config};
//! use dashboard_config_tools::{Error, prepare, sha256_hex};
//!
//! let manifest = Path::new(".");
//! let prepared = prepare(None, manifest);
//! let verified = prepared.is_ok_and(|snapshot| {
//!     snapshot.source().is_none()
//!         && snapshot.sha256_hex() == sha256_hex(snapshot.bytes())
//!         && decode(snapshot.bytes()).is_ok_and(|config| config.config() == &default_config())
//! });
//! assert!(
//!     verified,
//!     "the fingerprint and decoded defaults must match the same bytes"
//! );
//!
//! let empty = prepare(Some(OsStr::new("")), manifest);
//! assert!(
//!     matches!(empty, Err(Error::EmptySelection)),
//!     "reject an explicit empty path"
//! );
//! ```
extern crate alloc;
pub mod build_options;
pub mod clocks;
use core::fmt;
use std::ffi::OsStr;
use std::fs::{File, write};
use std::io;
use std::io::Read as _;
use std::path::{Path, PathBuf};

use dashboard_config::{
    ConfigError,
    MAX_FILE_BYTES,
    MAX_JSON_BYTES,
    ValidatedConfig,
    decode,
    default_config,
    encode,
    from_json_bytes,
    validate,
};
use sha2_const_stable::Sha256;

/// Lowercase SHA-256 of `picotool/picotool.exe` from the official
/// [Windows x64 2.3.1 release](https://github.com/raspberrypi/pico-sdk-tools/releases/tag/v2.3.1-0).
///
/// Verify this digest before running the converter or inspecting its capabilities.
/// The release archive has a separate digest checked by Studio Setup.
///
/// # Examples
///
/// ```
/// use dashboard_config_tools::{PICOTOOL_SHA256, sha256_hex};
///
/// assert_ne!(
///     sha256_hex(b"unexpected converter"),
///     PICOTOOL_SHA256,
///     "untrusted executable bytes cannot match the pin"
/// );
/// ```
pub const PICOTOOL_SHA256: &str = "7c1bf5b49b3b1c3b8094ca300c9aac45d15d205adbc54fcc6d6d209f6f69e60d";

/// Host snapshot/import failure. Invalid input never yields a validated configuration.
///
/// # Examples
///
/// ```
/// use std::ffi::OsStr;
/// use std::path::Path;
///
/// use dashboard_config_tools::{Error, prepare};
/// assert!(
///     matches!(
///         prepare(Some(OsStr::new("")), Path::new(".")),
///         Err(Error::EmptySelection)
///     ),
///     "no fallback"
/// );
/// ```
#[derive(Debug, thiserror::Error)]
pub enum SnapshotError {
    /// Explicitly empty environment selection; absence has different default semantics.
    #[error("DASHBOARD_CONFIG is explicitly empty")]
    EmptySelection,
    /// Non-file input or a path spelling unsafe for Cargo line directives.
    #[error("configuration path must name a regular file and contain no control characters")]
    Path,
    /// Filesystem/open/read/write failure with the original operating-system cause.
    #[error("configuration file: {0}")]
    Io(
        /// Underlying I/O error.
        #[from]
        io::Error,
    ),
    /// Read consumed the permitted byte limit plus its overflow sentinel.
    #[error("configuration exceeds the format size limit")]
    TooLarge,
    /// Configuration decode, migration, validation or encode rejection.
    #[error("invalid configuration: {0:?}")]
    Config(
        /// Shared format/validation failure.
        ConfigError,
    ),
}

/// Compatibility name for host import and snapshot errors.
pub use self::SnapshotError as Error;

/// Return `bytes` as lowercase two-digit hexadecimal, with no separators or prefix.
///
/// Empty input returns an empty string; output owns exactly two characters per byte.
///
/// # Examples
///
/// ```
/// use dashboard_config_tools::hex_bytes;
/// assert_eq!(hex_bytes(&[0x01, 0xAF]), "01af", "two digits per byte");
/// assert_eq!(hex_bytes(&[]), "", "no prefix");
/// ```
#[inline]
#[must_use = "use the encoded bytes"]
pub fn hex_bytes(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len().saturating_mul(2));
    for byte in bytes {
        for nibble in [byte >> 4_u32, byte & 15] {
            let ascii = if nibble < 10 {
                b'0'.saturating_add(nibble)
            } else {
                b'a'.saturating_add(nibble.saturating_sub(10))
            };
            text.push(char::from(ascii));
        }
    }
    text
}

/// Return the SHA-256 of `bytes` as 64 lowercase hex characters, including empty input.
///
/// # Examples
///
/// ```
/// use dashboard_config_tools::sha256_hex;
/// assert_eq!(
///     sha256_hex(b"abc"),
///     "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
///     "SHA-256 vector"
/// );
/// ```
#[inline]
#[must_use = "compare the digest with the expected identity"]
pub fn sha256_hex(bytes: &[u8]) -> String { hex_bytes(&Sha256::new().update(bytes).finalize()) }

/// Read regular file `path` with at most `limit` bytes; return owned bytes or an error.
///
/// Reads one extra byte to reject oversized input, saturating at the largest read
/// limit. Zero accepts only an empty file. Checks path and opened-handle metadata;
/// symlinks to regular files are allowed, and this is not a path-confinement API.
/// Callers must select a practical allocation bound. I/O failure returns no bytes.
///
/// # Errors
///
/// Reject non-files, excessive lengths and I/O failures. No partial data is returned.
///
/// # Examples
///
/// ```
/// use std::path::Path;
///
/// use dashboard_config_tools::{Error, read_bounded};
/// let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
/// assert!(
///     matches!(read_bounded(&manifest, 0), Err(Error::TooLarge)),
///     "nonempty manifest"
/// );
/// assert!(
///     read_bounded(&manifest, 65536)?.starts_with(b"[package]"),
///     "manifest header"
/// );
/// # Ok::<(), dashboard_config_tools::Error>(())
/// ```
#[inline]
pub fn read_bounded(
    path: &Path,
    limit: usize,
) -> Result<Vec<u8>, Error> {
    // Reject ordinary non-files before open (a FIFO could otherwise block on
    // Unix). Recheck the opened handle as well in case the path was replaced.
    if !path.metadata()?.is_file() {
        return Err(Error::Path);
    }
    let file = File::open(path)?;
    if !file.metadata()?.is_file() {
        return Err(Error::Path);
    }
    let mut bytes = Vec::new();
    let read_limit = u64::try_from(limit)
        .map_err(|_limit_too_large| Error::TooLarge)?
        .saturating_add(1);
    let consumed = file.take(read_limit).read_to_end(&mut bytes)?;
    if consumed > limit {
        return Err(Error::TooLarge);
    }
    Ok(bytes)
}

/// Encode validated `config`; return only its current-schema bytes, without buffer padding.
///
/// Allocates at most the shared format capacity and propagates encoder errors.
///
/// # Errors
///
/// Return the shared encoder error if the bounded destination cannot hold the payload.
///
/// # Examples
///
/// ```
/// use std::path::Path;
///
/// use dashboard_config_tools::{compile, import};
/// let input = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../configs/default.eav");
/// let bytes = compile(&import(&input)?)?;
/// assert!(bytes.starts_with(b"EAV1"), "current binary envelope");
/// # Ok::<(), dashboard_config_tools::Error>(())
/// ```
#[inline]
pub fn compile(config: &ValidatedConfig) -> Result<Vec<u8>, Error> {
    let mut bytes = vec![0; MAX_FILE_BYTES];
    let len = encode(config, &mut bytes).map_err(Error::Config)?.len();
    bytes.truncate(len);
    Ok(bytes)
}

/// Import `path`; return a decoded, migrated and validated configuration or an error.
///
/// A case-insensitive `.json` extension selects bounded JSON; every other extension
/// selects the bounded binary format. No content guessing or fallback occurs.
///
/// # Errors
///
/// Reject unreadable, oversized and invalid files without trying another decoder.
///
/// # Examples
///
/// ```
/// use std::path::Path;
///
/// use dashboard_config_tools::import;
/// let directory = Path::new(env!("CARGO_MANIFEST_DIR"));
/// let config = import(&directory.join("../../configs/default.eav"))?;
/// assert_eq!(config.config().views.len(), 1, "shipped dashboard");
/// assert!(
///     import(directory).is_err(),
///     "directories are not configurations"
/// );
/// # Ok::<(), dashboard_config_tools::Error>(())
/// ```
#[inline]
pub fn import(path: &Path) -> Result<ValidatedConfig, Error> {
    let json = path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("json"));
    let bytes = read_bounded(path, if json { MAX_JSON_BYTES } else { MAX_FILE_BYTES })?;
    if json { from_json_bytes(&bytes) } else { decode(&bytes) }.map_err(Error::Config)
}

/// Owns the validated configuration re-encoded in the current binary schema.
///
/// Legacy input bytes may differ. Publication never reopens the input path,
/// preventing validation/copy disagreement.
///
/// # Examples
///
/// ```
/// use std::path::Path;
///
/// use dashboard_config_tools::prepare;
/// let snapshot = prepare(None, Path::new("."))?;
/// assert_eq!(snapshot.source(), None, "built-in defaults");
/// assert_eq!(
///     snapshot.sha256_hex(),
///     dashboard_config_tools::sha256_hex(snapshot.bytes()),
///     "fingerprint"
/// );
/// # Ok::<(), dashboard_config_tools::Error>(())
/// ```
pub struct Prepared {
    /// Requested path joined to the manifest directory; absent for built-in defaults.
    source: Option<PathBuf>,
    /// Canonical input path captured before reading; not reopened during publication.
    canonical_source: Option<PathBuf>,
    /// Validated configuration re-encoded into the current binary schema.
    bytes: Vec<u8>,
    /// Lowercase SHA-256 of exactly `bytes`, not the original legacy input file.
    fingerprint: String,
}

impl fmt::Debug for Prepared {
    /// Return the result of writing a summary to `f` without paths, data or fingerprints.
    ///
    /// # Errors
    ///
    /// Propagates failure to write the source kind or encoded length.
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("Prepared")
            .field("from_file", &self.source.is_some())
            .field("encoded_bytes", &self.bytes.len())
            .finish_non_exhaustive()
    }
}

impl Prepared {
    /// Return the requested source path, or `None` for built-in defaults.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::path::Path;
    ///
    /// use dashboard_config_tools::prepare;
    /// let snapshot = prepare(None, Path::new("."))?;
    /// assert_eq!(snapshot.source(), None, "no explicit input");
    /// # Ok::<(), dashboard_config_tools::Error>(())
    /// ```
    #[inline]
    #[must_use = "track the requested Cargo dependency"]
    pub fn source(&self) -> Option<&Path> { self.source.as_deref() }

    /// Return the canonical path observed during preparation; it may later change on disk.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::path::Path;
    ///
    /// use dashboard_config_tools::prepare;
    /// let snapshot = prepare(None, Path::new("."))?;
    /// assert_eq!(
    ///     snapshot.canonical_source(),
    ///     None,
    ///     "no filesystem dependency"
    /// );
    /// # Ok::<(), dashboard_config_tools::Error>(())
    /// ```
    #[inline]
    #[must_use = "track the resolved Cargo dependency"]
    pub fn canonical_source(&self) -> Option<&Path> { self.canonical_source.as_deref() }

    /// Return the immutable current-schema snapshot; no filesystem read is performed.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::path::Path;
    ///
    /// use dashboard_config_tools::prepare;
    /// let snapshot = prepare(None, Path::new("."))?;
    /// assert!(snapshot.bytes().starts_with(b"EAV1"), "binary envelope");
    /// # Ok::<(), dashboard_config_tools::Error>(())
    /// ```
    #[inline]
    #[must_use = "use the admitted snapshot for publication"]
    pub fn bytes(&self) -> &[u8] { &self.bytes }

    /// Return the stored 64-character fingerprint of the prepared binary snapshot.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::path::Path;
    ///
    /// use dashboard_config_tools::prepare;
    /// let snapshot = prepare(None, Path::new("."))?;
    /// assert_eq!(snapshot.sha256_hex().len(), 64, "hex digits");
    /// # Ok::<(), dashboard_config_tools::Error>(())
    /// ```
    #[inline]
    #[must_use = "compare the digest with the expected identity"]
    pub fn sha256_hex(&self) -> &str { &self.fingerprint }

    /// Write snapshot and fingerprint into existing directory `out`; return I/O failures.
    ///
    /// Writes `dashboard.eav` then `dashboard.sha256` with a trailing newline. This
    /// build-output pair is not transactional: a second-write failure can leave the
    /// binary replaced and an older fingerprint. Callers must fail the build on error.
    ///
    /// # Errors
    ///
    /// Propagate either write failure. A failed second write leaves the first file in place.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::path::Path;
    ///
    /// use dashboard_config_tools::prepare;
    /// let snapshot = prepare(None, Path::new("."))?;
    /// use std::{env, fs, process};
    /// let dir = env::temp_dir().join(format!("config-example-{}", process::id()));
    /// fs::DirBuilder::new().create(&dir)?;
    /// snapshot.write_to(&dir)?;
    /// assert_eq!(
    ///     fs::read(dir.join("dashboard.eav"))?,
    ///     snapshot.bytes(),
    ///     "exact copy"
    /// );
    /// assert!(
    ///     snapshot.write_to(&dir.join("dashboard.eav")).is_err(),
    ///     "a file is not a directory"
    /// );
    /// fs::remove_dir_all(dir)?;
    /// # Ok::<(), dashboard_config_tools::Error>(())
    /// ```
    #[inline]
    pub fn write_to(
        &self,
        out: &Path,
    ) -> Result<(), Error> {
        write(out.join("dashboard.eav"), &self.bytes)?;
        write(out.join("dashboard.sha256"), format!("{}\n", self.fingerprint))?;
        Ok(())
    }
}

/// Freeze binary `selection` relative to `manifest_dir`; return a current-schema snapshot.
///
/// `None` selects built-in defaults; an empty explicit selection is an error. Absolute
/// selections are allowed. Reject non-Unicode/control-containing Cargo path spellings,
/// then canonicalize, read once, decode and re-encode supported legacy formats.
/// Errors never fall back to defaults. Returned bytes and hash stay coherent even if
/// the source changes later. An invalid compiled-in default also fails admission.
///
/// # Errors
///
/// Reject invalid selections, unreadable input or failed migration, validation and encoding.
///
/// # Examples
///
/// ```
/// use std::path::Path;
///
/// use dashboard_config_tools::prepare;
/// let snapshot = prepare(None, Path::new("."))?;
/// use std::ffi::OsStr;
/// assert_eq!(snapshot.canonical_source(), None, "no path");
/// assert!(
///     prepare(Some(OsStr::new("")), Path::new(".")).is_err(),
///     "empty is explicit"
/// );
/// # Ok::<(), dashboard_config_tools::Error>(())
/// ```
#[inline]
pub fn prepare(
    selection: Option<&OsStr>,
    manifest_dir: &Path,
) -> Result<Prepared, Error> {
    let (source, canonical_source, bytes) = if let Some(selected) = selection {
        if selected.is_empty() {
            return Err(Error::EmptySelection);
        }
        // Paths are used in Cargo line directives. Reject controls before any
        // I/O and require an unambiguous Unicode spelling on every host.
        if selected.to_str().is_none_or(|text| text.chars().any(char::is_control)) {
            return Err(Error::Path);
        }
        let requested = manifest_dir.join(selected);
        if requested.to_str().is_none_or(|text| text.chars().any(char::is_control)) {
            return Err(Error::Path);
        }
        let canonical = requested.canonicalize()?;
        if canonical.to_str().is_none_or(|text| text.chars().any(char::is_control)) {
            return Err(Error::Path);
        }
        let bytes = read_bounded(&canonical, MAX_FILE_BYTES)?;
        let config = decode(&bytes).map_err(Error::Config)?;
        // Re-encode all supported legacy inputs into the canonical current format.
        // Never reopen the source between validation and compilation.
        (Some(requested), Some(canonical), compile(&config)?)
    } else {
        let default = validate(default_config())
            .map_err(ConfigError::Validation)
            .map_err(Error::Config)?;
        (None, None, compile(&default)?)
    };
    let fingerprint = sha256_hex(&bytes);
    Ok(Prepared {
        source,
        canonical_source,
        bytes,
        fingerprint,
    })
}
pub mod project;
