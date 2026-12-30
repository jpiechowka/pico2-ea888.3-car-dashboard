//! Strict accepted input and frozen repository source. No compilation or artifact admission.
//!
//! # Examples
//!
//! ```
//! use studio_helper::build_input;
//! let digest = build_input::digest(b"abc");
//! assert_eq!(
//!     digest, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
//!     "SHA-256 of three bytes"
//! );
//! ```
use alloc::collections::BTreeMap;
use core::fmt;
use core::str::from_utf8;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};

use dashboard_config::MAX_FILE_BYTES;
use dashboard_config::startup::StartupProfile;
use dashboard_config_tools::hex_bytes;
use dashboard_config_tools::project::{ExportMode, Project};
use dashboard_helper_protocol::{
    BuildRequest,
    NormalizedBuildOptions,
    PROJECT_UPLOAD_BYTES,
    ProjectBuildRequest,
    ProjectId,
    ProjectUploadResponse,
    SessionId,
    Sha256,
    Wire as _,
    normalize,
};
use serde_json::{json, to_vec, to_vec_pretty};
use sha2::{Digest as _, Sha256 as Hasher};

use super::file_locks;
use super::prerequisites::runner;
use super::process::{Output, ProcessContext};
/// Maximum aggregate bytes in one admitted repository source snapshot.
const MAX_SOURCE_BYTES: usize = 128 * 1024 * 1024;
/// Maximum bytes per copied source or reread frozen input file.
const MAX_SOURCE_FILE: usize = 8 * 1024 * 1024;
/// Maximum source files admitted across all fixed inventory roots.
const MAX_SOURCE_FILES: usize = 10_000;
/// Returns lowercase SHA-256 hexadecimal for exact `bytes`, including the standard digest of an empty slice.
///
/// # Examples
///
/// ```
/// use studio_helper::build_input::digest;
/// assert_eq!(
///     digest(b""),
///     "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
///     "empty startup asset"
/// );
/// ```
#[inline]
#[must_use = "compare the digest with a trusted identity"]
pub fn digest(bytes: &[u8]) -> String { hex_bytes(&Hasher::digest(bytes)) }
#[derive(Clone)]
/// Canonical validated configuration/project and normalized options accepted before filesystem or build work.
///
/// # Examples
///
/// ```
/// use dashboard_config::{default_config, validate};
/// use dashboard_config_tools::{compile, hex_bytes, sha256_hex};
/// use dashboard_helper_protocol::{BuildOptions, BuildRequest, Sha256, Text};
/// use studio_helper::build_input::AcceptedInput;
/// let canonical = validate(default_config())
///     .map_err(|error| format!("{error:?}"))
///     .and_then(|config| compile(&config).map_err(|error| format!("{error:?}")));
/// assert!(canonical.is_ok(), "default configuration compiles");
/// if let Ok(bytes) = canonical {
///     let digest = Sha256::new(sha256_hex(&bytes));
///     let payload = Text::new(hex_bytes(&bytes));
///     assert!(
///         digest.is_ok() && payload.is_ok(),
///         "canonical input fits the wire limits"
///     );
///     if let (Ok(config_sha256), Ok(eav_hex)) = (digest, payload) {
///         let request = BuildRequest {
///             editor_revision: 7,
///             config_sha256,
///             eav_hex,
///             options: BuildOptions::default(),
///             retry_of: None,
///         };
///         assert!(
///             AcceptedInput::from_request(&request).is_ok(),
///             "admitted dashboard"
///         );
///     }
/// }
/// ```
pub struct AcceptedInput {
    /// Encoded startup profile bytes; dashboard-only request admission supplies reviewed defaults.
    profile: Vec<u8>,
    /// Converted bounded startup artwork bytes, or empty when absent.
    asset: Vec<u8>,
    /// Canonical converted-only project bytes; empty for dashboard-only legacy request admission.
    project: Vec<u8>,
    /// Canonical current-version validated dashboard EAV bytes.
    eav: Vec<u8>,
    /// Shared normalized clock/features/optimization build choices.
    options: NormalizedBuildOptions,
    /// Editor accepted publication revision captured in the request.
    revision: u64,
    /// Lowercase SHA-256 of canonical dashboard bytes.
    config_digest: String,
}

impl fmt::Debug for AcceptedInput {
    /// Write bounded state metadata for `AcceptedInput` to `f`.
    ///
    /// Revision 42 and byte counts appear without contents in
    /// [`uploaded_identifiers_cannot_be_substituted`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/build_input.rs).
    ///
    /// # Errors
    ///
    /// Return the first formatting error from `f`.
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("AcceptedInput")
            .field("revision", &self.revision)
            .field("eav_bytes", &self.eav.len())
            .field("project_bytes", &self.project.len())
            .finish_non_exhaustive()
    }
}
impl AcceptedInput {
    /// Return the immutable accepted startup profile bytes.
    ///
    /// The profile digest stays bound to the uploaded bytes. See
    /// [`uploaded_identifiers_cannot_be_substituted`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/build_input.rs).
    pub(super) fn profile(&self) -> &[u8] { &self.profile }

    /// Return converted artwork bytes or an empty slice without artwork.
    ///
    /// An absent asset has the digest of empty input. See
    /// [`uploaded_identifiers_cannot_be_substituted`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/build_input.rs).
    pub(super) fn asset(&self) -> &[u8] { &self.asset }

    /// Return the uploaded project bytes or an empty slice for legacy dashboard-only input.
    ///
    /// Substituting a token cannot replace the accepted project bytes. See
    /// [`uploaded_identifiers_cannot_be_substituted`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/build_input.rs).
    pub(super) fn project(&self) -> &[u8] { &self.project }

    /// Return the canonical validated dashboard bytes.
    ///
    /// The receipt identifies the exact dashboard bytes. See
    /// [`uploaded_identifiers_cannot_be_substituted`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/build_input.rs).
    pub(super) fn eav(&self) -> &[u8] { &self.eav }

    /// Return a borrow of the normalized options reviewed at admission.
    ///
    /// Refusing a modified receipt leaves the options unchanged. See
    /// [`uploaded_identifiers_cannot_be_substituted`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/build_input.rs).
    pub(super) const fn options(&self) -> &NormalizedBuildOptions { &self.options }

    /// Return the accepted editor revision without re-reading live state.
    ///
    /// Revision 42 survives admission. See
    /// [`uploaded_identifiers_cannot_be_substituted`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/build_input.rs).
    pub(super) const fn revision(&self) -> u64 { self.revision }

    /// Return dashboard-only input from `request` with reviewed startup defaults.
    ///
    /// # Errors
    /// Reject invalid hexadecimal, a digest mismatch, noncanonical dashboard bytes,
    /// invalid options or failure to encode the default profile.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_config_tools::{compile, hex_bytes, sha256_hex};
    /// use dashboard_helper_protocol::{BuildOptions, BuildRequest, Sha256, Text};
    /// use studio_helper::build_input::AcceptedInput;
    /// let canonical = validate(default_config())
    ///     .map_err(|error| format!("{error:?}"))
    ///     .and_then(|config| compile(&config).map_err(|error| format!("{error:?}")));
    /// assert!(canonical.is_ok(), "default configuration compiles");
    /// if let Ok(bytes) = canonical {
    ///     let digest = Sha256::new(sha256_hex(&bytes));
    ///     let payload = Text::new(hex_bytes(&bytes));
    ///     assert!(
    ///         digest.is_ok() && payload.is_ok(),
    ///         "canonical input fits the wire limits"
    ///     );
    ///     if let (Ok(config_sha256), Ok(eav_hex)) = (digest, payload) {
    ///         let mut request = BuildRequest {
    ///             editor_revision: 7,
    ///             config_sha256,
    ///             eav_hex,
    ///             options: BuildOptions::default(),
    ///             retry_of: None,
    ///         };
    ///         assert!(
    ///             AcceptedInput::from_request(&request).is_ok(),
    ///             "admitted dashboard"
    ///         );
    ///         let empty = Text::new("");
    ///         assert!(empty.is_ok(), "an empty string fits the byte budget");
    ///         if let Ok(blank) = empty {
    ///             request.eav_hex = blank;
    ///             assert!(
    ///                 AcceptedInput::from_request(&request).is_err(),
    ///                 "empty payload"
    ///             );
    ///         }
    ///     }
    /// }
    /// ```
    #[inline]
    pub fn from_request(request: &BuildRequest) -> Result<Self, String> {
        request.validate().map_err(|error| error.to_string())?;
        let (pairs, trailing) = request.eav_hex.as_bytes().as_chunks::<2>();
        if !trailing.is_empty() {
            return Err("Incomplete hexadecimal byte".into());
        }
        let mut eav = Vec::with_capacity(pairs.len());
        for pair in pairs {
            let digits = from_utf8(pair).map_err(|error| error.to_string())?;
            eav.push(u8::from_str_radix(digits, 16).map_err(|error| error.to_string())?);
        }
        let config_digest = digest(&eav);
        if config_digest != request.config_sha256.as_str() {
            return Err("Configuration digest mismatch".into());
        }
        let config = dashboard_config::decode(&eav).map_err(|error| format!("Configuration rejected: {error:?}"))?;
        let mut canonical = vec![0; MAX_FILE_BYTES];
        let encoded = dashboard_config::encode(&config, &mut canonical)
            .map_err(|error| format!("Configuration encoding failed: {error:?}"))?;
        if encoded != eav {
            return Err("Configuration is not canonical current-version EAV".into());
        }
        Ok(Self {
            profile: StartupProfile::default()
                .encode()
                .ok_or("Invalid default startup profile")?
                .to_vec(),
            asset: Vec::new(),
            project: Vec::new(),
            eav,
            options: normalize(&request.options).map_err(|error| error.to_string())?,
            revision: request.editor_revision,
            config_digest,
        })
    }
}
/// Returns the snapshot observer documentation shared by the opaque handle and its accessors.
///
/// The Windows fixture [`snapshot_is_independent_and_detects_input_mutation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/build_input.rs)
/// runs the same observer on the held files and on a changed inventory.
macro_rules! frozen_example {
    () => {
        concat!(
            "\n# Examples\n\nOnly the reservation owner can supply a live handle. The linked Windows test runs ",
            "this check before freezing, after freezing and after an unexpected source file appears.\n\n",
            "```\nuse studio_helper::build_input::FrozenInput;\n\n",
            include_str!("frozen_observation.rs"),
            "\nassert!(inspect_snapshot(None).is_none(), \"no verification without a reservation\");\n```"
        )
    };
}

/// Owned source/input snapshot retained against Windows writes/relocation and verified by content inventory.
///
/// Only the helper's reservation owner can create this handle. External
/// callers cannot construct it or obtain it from a public operation.
/// The executable [`snapshot_is_independent_and_detects_input_mutation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/build_input.rs)
/// uses a two-member Cargo workspace to verify the retained sources.
#[doc = frozen_example!()]
pub struct FrozenInput {
    /// Source/input file and ancestor handles retained for this snapshot's lifetime.
    _locks: Vec<fs::File>,
    /// Generated attempt directory supplied by the storage reservation owner.
    attempt: PathBuf,
    /// Isolated source checkout beneath the attempt.
    source: PathBuf,
    /// Installed command held against replacement after checking its receipt against this frozen checkout.
    runner: PathBuf,
    /// Ordered relative source path to SHA-256 inventory.
    files: BTreeMap<String, String>,
    /// Relative frozen input paths and expected SHA-256 values.
    inputs: BTreeMap<String, String>,
    /// SHA-256 of deterministic serialized source path/hash inventory.
    source_digest: String,
}

impl fmt::Debug for FrozenInput {
    /// Write file counts without paths or source contents to `f`.
    ///
    /// Only the two inventory counts appear in
    /// [`snapshot_is_independent_and_detects_input_mutation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/build_input.rs).
    ///
    /// # Errors
    ///
    /// Return the first formatting error from `f`.
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("FrozenInput")
            .field("files_count", &self.files.len())
            .field("inputs_count", &self.inputs.len())
            .finish_non_exhaustive()
    }
}
impl FrozenInput {
    /// Returns the isolated source root; callers must not substitute the live repository after capture.
    ///
    /// Cargo can load both workspace members from this path. See
    /// [`snapshot_is_independent_and_detects_input_mutation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/build_input.rs).
    #[doc = frozen_example!()]
    #[inline]
    #[must_use = "use the frozen source location"]
    pub fn source_root(&self) -> &Path { &self.source }

    /// Return the executable pinned to the frozen source, independent of later PATH and live source changes.
    ///
    /// Its executable and receipt deny replacement until this reservation is released. See
    /// [`snapshot_is_independent_and_detects_input_mutation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/build_input.rs).
    pub(super) fn runner(&self) -> &Path { &self.runner }

    /// Returns the generated attempt root owning frozen inputs, scratch and retained evidence.
    ///
    /// The attempt owns the admission report under `input`. See
    /// [`snapshot_is_independent_and_detects_input_mutation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/build_input.rs).
    #[doc = frozen_example!()]
    #[inline]
    #[must_use = "use the reserved attempt location"]
    pub fn attempt_root(&self) -> &Path { &self.attempt }

    /// Returns the deterministic source-manifest SHA-256 recorded at freezing.
    ///
    /// The digest matches the exact serialized manifest bytes. See
    /// [`snapshot_is_independent_and_detects_input_mutation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/build_input.rs).
    #[doc = frozen_example!()]
    #[inline]
    #[must_use = "compare the source identity"]
    pub fn source_digest(&self) -> &str { &self.source_digest }

    /// Returns success only after re-inventorying every fixed source input and checking every frozen input hash.
    ///
    /// # Errors
    /// Filesystem/link/size, added/missing source and content mismatches return errors; no bytes are repaired or
    /// replaced.
    ///
    /// Adding an unlisted file to `crates` invalidates verification. See
    /// [`snapshot_is_independent_and_detects_input_mutation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/build_input.rs).
    #[doc = frozen_example!()]
    #[inline]
    pub fn verify(&self) -> Result<(), String> {
        let current = inventory(&self.source)?;
        if current.len() != self.files.len() {
            return Err("Frozen source inventory changed".into());
        }
        for (name, bytes) in current {
            if self.files.get(&name) != Some(&digest(&bytes)) {
                return Err(format!("Frozen source changed: {name}"));
            }
        }
        for (name, hash) in &self.inputs {
            let bytes = read_bounded(&self.attempt.join(name))?;
            if digest(&bytes) != *hash {
                return Err(format!("Frozen input changed: {name}"));
            }
        }
        Ok(())
    }
}
/// Returns non-following metadata for `path`, rejecting symlinks/Windows reparse points and filesystem errors.
///
/// This check alone does not lock against path replacement; frozen snapshots later retain file/ancestor handles.
///
/// # Errors
/// Reject links, Windows reparse points and unavailable metadata.
///
/// The workspace includes both regular Cargo manifests. See
/// [`snapshot_is_independent_and_detects_input_mutation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/build_input.rs).
fn safe_metadata(path: &Path) -> Result<fs::Metadata, String> {
    let metadata = fs::symlink_metadata(path).map_err(|error| error.to_string())?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        if metadata.file_attributes() & 0x400 != 0 {
            return Err("Source reparse point is not admitted".into());
        }
    }
    if metadata.file_type().is_symlink() {
        return Err("Source symbolic link is not admitted".into());
    }
    Ok(metadata)
}
/// Adds regular bounded `path` beneath `root` to ordered `files`, increasing aggregate byte `total`.
///
/// Rejects links, unsupported types, >8 MiB files, >512-byte relative names, 10,000-file cap or >128 MiB total.
/// Returns errors before adding this file; caller supplies unique traversal paths and a total already within bounds.
///
/// # Errors
/// Reject invalid names, repeated members, read failures and budget overflow.
///
/// The probe manifest is copied even when only the dashboard is selected. See
/// [`snapshot_is_independent_and_detects_input_mutation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/build_input.rs).
fn add_file(
    root: &Path,
    path: &Path,
    files: &mut BTreeMap<String, Vec<u8>>,
    total: &mut usize,
) -> Result<(), String> {
    let metadata = safe_metadata(path)?;
    if !metadata.is_file()
        || metadata.len() > u64::try_from(MAX_SOURCE_FILE).map_err(|_overflow| "Source size limit not representable")?
    {
        return Err("Source file type or size is unsupported".into());
    }
    let name = path
        .strip_prefix(root)
        .map_err(|_outside| "Source outside repository")?
        .to_str()
        .ok_or("Non-UTF8 source path")?
        .replace('\\', "/");
    if name.len() > 512 || files.len() >= MAX_SOURCE_FILES {
        return Err("Source inventory exceeds bounds".into());
    }
    let bytes = read_bounded(path)?;
    let next = total.checked_add(bytes.len()).ok_or("Source size overflow")?;
    if bytes.len() > MAX_SOURCE_FILE || next > MAX_SOURCE_BYTES {
        return Err("Source snapshot exceeds byte bound".into());
    }
    *total = next;
    if files.insert(name, bytes).is_some() {
        return Err("Duplicate source path".into());
    }
    Ok(())
}
/// Traverses directory `path` beneath inventory `root`, adding bounded source bytes to `files`/`total`.
///
/// Skips target/.git/__pycache__, rejects links and depth beyond 32; I/O/type/budget errors may leave partial caller
/// collections. Returns success after every admitted child has been copied into the inventory.
///
/// # Errors
/// Report directory traversal or nested member rejection.
///
/// A nested vendor radio file is included in the hash inventory. See
/// [`snapshot_is_independent_and_detects_input_mutation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/build_input.rs).
fn tree(
    root: &Path,
    path: &Path,
    files: &mut BTreeMap<String, Vec<u8>>,
    total: &mut usize,
) -> Result<(), String> {
    if path.components().count().saturating_sub(root.components().count()) > 32 {
        return Err("Source depth exceeds bound".into());
    }
    if !safe_metadata(path)?.is_dir() {
        return Err("Expected source directory".into());
    }
    for item in fs::read_dir(path).map_err(|error| error.to_string())? {
        let entry = item.map_err(|error| error.to_string())?;
        let name = entry.file_name();
        if matches!(name.to_str(), Some("target" | ".git" | "__pycache__")) {
            continue;
        }
        let child = entry.path();
        let metadata = safe_metadata(&child)?;
        if metadata.is_dir() {
            tree(root, &child, files, total)?;
        } else {
            add_file(root, &child, files, total)?;
        }
    }
    Ok(())
}
/// Returns deterministic bounded source bytes from fixed manifests/toolchain configs and build/script/vendor trees
/// under `root`.
///
/// Includes unselected firmware member sources needed by Cargo resolution; any
/// missing/link/type/depth/budget error rejects all.
///
/// # Errors
/// Reject missing, unsupported or oversized source entries.
///
/// A new file under `crates` invalidates the snapshot. See
/// [`snapshot_is_independent_and_detects_input_mutation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/build_input.rs).
fn inventory(root: &Path) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let mut files = BTreeMap::new();
    let mut total = 0;
    for relative in [
        ".cargo/config.toml",
        "Cargo.toml",
        "Cargo.lock",
        "rust-toolchain.toml",
        "firmware/Cargo.toml",
        "firmware/Cargo.lock",
        "firmware/rust-toolchain.toml",
        "firmware/.cargo/config.toml",
        "host/Cargo.toml",
        "host/Cargo.lock",
        "host/rust-toolchain.toml",
    ] {
        add_file(root, &root.join(relative), &mut files, &mut total)?;
    }
    for relative in [
        "crates",
        "firmware/pico2",
        // Cargo resolves every member manifest, including unselected images.
        "firmware/ble-probe",
        "firmware/vendor",
        "firmware/scripts",
        "host/scripts",
        "host/src",
        "host/benches",
        "host/tests",
        "host/examples",
    ] {
        tree(root, &root.join(relative), &mut files, &mut total)?;
    }
    let host_config = root.join("host/.cargo");
    match host_config.symlink_metadata() {
        Ok(_) => tree(root, &host_config, &mut files, &mut total)?,
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error.to_string()),
    }
    Ok(files)
}
/// Creates missing parent directories and exclusively writes/syncs exact `bytes` to generated `path`.
///
/// Returns filesystem errors without replacing existing files; failure can retain parents or a partially written file.
/// Caller owns the reserved destination tree and path admission.
///
/// # Errors
/// Reject existing paths, directory creation, incomplete writes or sync failure.
///
/// The admission record contains the digest of the published manifest. See
/// [`snapshot_is_independent_and_detects_input_mutation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/build_input.rs).
fn write_new(
    path: &Path,
    bytes: &[u8],
) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|error| error.to_string())?;
    file.write_all(bytes).map_err(|error| error.to_string())?;
    file.sync_all().map_err(|error| error.to_string())?;
    Ok(())
}
/// Returns a held source/input snapshot of `repo` and admitted `input` inside exclusively reserved `attempt`.
///
/// Two complete live inventories must agree before copying; source/input hashes are rechecked after acquiring Windows
/// holds. Filesystem/source-drift/bounds/serialization errors return no snapshot but can retain partial attempt
/// evidence for accounting. Caller must own `attempt` through a storage reservation; this performs no compilation or
/// hardware operation.
///
/// # Errors
/// Reject source drift and any failed copy, lock, verification or metadata operation.
///
/// Live source edits leave the frozen workspace unchanged. See
/// [`snapshot_is_independent_and_detects_input_mutation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/build_input.rs).
pub(super) fn freeze_at(
    repo: &Path,
    input: &AcceptedInput,
    attempt: &Path,
) -> Result<FrozenInput, String> {
    let canonical = repo.canonicalize().map_err(|error| error.to_string())?;
    let contents = inventory(&canonical)?;
    if inventory(&canonical)? != contents {
        return Err("Repository sources changed during snapshot".into());
    }

    let source = attempt.join("source");
    file_locks::create_exclusive(&source).map_err(|error| error.to_string())?;
    let mut files = BTreeMap::new();
    for (name, data) in contents {
        write_new(&source.join(&name), &data)?;
        if files.insert(name, digest(&data)).is_some() {
            return Err("Duplicate source digest".into());
        }
    }
    let manifest_bytes = to_vec(&files).map_err(|error| error.to_string())?;
    let source_digest = digest(&manifest_bytes);

    let mut inputs = BTreeMap::new();
    let options = to_vec(input.options()).map_err(|error| error.to_string())?;
    let admission = json!({"schema_version":1_u8,"editor_revision":input.revision,"config_sha256":input.config_digest,"source_manifest_sha256":source_digest,"scope":"frozen_build_input_only","artifact_admitted":false});
    let metadata = to_vec_pretty(&admission).map_err(|error| error.to_string())?;
    for (name, bytes) in [
        ("source-manifest.json", manifest_bytes.as_slice()),
        ("input/dashboard.eav", input.eav()),
        ("input/startup.easp", input.profile()),
        ("input/startup.easa", input.asset()),
        ("input/project.eavp", input.project()),
        ("input/options.json", options.as_slice()),
        ("input/admission.json", metadata.as_slice()),
    ] {
        write_new(&attempt.join(name), bytes)?;
        if inputs.insert(name.to_owned(), digest(bytes)).is_some() {
            return Err("Duplicate input digest".into());
        }
    }
    let paths = files
        .keys()
        .map(|name| source.join(name))
        .chain(inputs.keys().map(|name| attempt.join(name)))
        .collect::<Vec<_>>();
    let mut locks = file_locks::ancestors(&paths)?;
    for path in paths {
        locks.push(file_locks::read_file(&path)?);
    }
    let runner = runner::bind(&canonical, &source, &mut locks)?;
    let result = FrozenInput {
        _locks: locks,
        attempt: attempt.to_path_buf(),
        source,
        runner,
        files,
        inputs,
        source_digest,
    };
    result.verify()?;
    Ok(result)
}

/// Returns at most 8 MiB from `path`, reading one excess sentinel byte to reject larger files; propagates open/read
/// errors.
///
/// The final path must pass the shared read-handle admission. Ancestor holds remain the caller's responsibility.
///
/// # Errors
/// Reject failed opens or reads and files exceeding 8 MiB.
///
/// Each held vendor source retains the original byte digest. See
/// [`snapshot_is_independent_and_detects_input_mutation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/build_input.rs).
fn read_bounded(path: &Path) -> Result<Vec<u8>, String> {
    file_locks::read_bounded(&file_locks::read_file(path)?, MAX_SOURCE_FILE, "File exceeds bound")
}
#[derive(Clone)]
/// Canonical converted-only project upload bound to one helper session and opaque upload identity.
///
/// # Examples
///
/// ```
/// use dashboard_config::startup::StartupProfile;
/// use dashboard_config::{default_config, validate};
/// use dashboard_config_tools::project::{ExportMode, Project};
/// use dashboard_helper_protocol::SessionId;
/// use studio_helper::build_input::UploadedProject;
/// let setup = validate(default_config())
///     .map_err(|error| format!("{error:?}"))
///     .and_then(|config| {
///         let project = Project::new(&config, StartupProfile::default(), None)
///             .map_err(|error| format!("{error:?}"))?;
///         let bytes = project
///             .encode(ExportMode::ConvertedOnly)
///             .map_err(|error| format!("{error:?}"))?;
///         let session = SessionId::new("a".repeat(32)).map_err(|error| error.to_string())?;
///         Ok((session, bytes))
///     });
/// assert!(setup.is_ok(), "converted project and session");
/// if let Ok((session, bytes)) = setup {
///     let result = UploadedProject::admit(session.clone(), bytes);
///     assert!(result.is_ok(), "valid upload");
///     if let Ok(upload) = result {
///         assert_eq!(
///             upload.response().session_id,
///             session,
///             "receipt belongs to this upload session"
///         );
///     }
/// }
/// ```
pub struct UploadedProject {
    /// Session/project identity and exact project/dashboard/profile/asset digests returned to Studio.
    response: ProjectUploadResponse,
    /// Independent receipt recorded at admission. A later mismatch with the
    /// serialized response invalidates the upload for build requests.
    admitted: ProjectUploadResponse,
    /// Immutable admitted project bytes without original artwork.
    bytes: Vec<u8>,
}

impl fmt::Debug for UploadedProject {
    /// Write bounded state metadata for `UploadedProject` to `f`.
    ///
    /// Only the uploaded byte count is exposed in
    /// [`uploaded_identifiers_cannot_be_substituted`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/build_input.rs).
    ///
    /// # Errors
    ///
    /// Return the first formatting error from `f`.
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("UploadedProject")
            .field("bytes_bytes", &self.bytes.len())
            .finish_non_exhaustive()
    }
}
impl UploadedProject {
    /// Borrow the session, upload token and four digests returned to Studio.
    ///
    /// Editing a copy cannot change the retained receipt. [`Self::accepted`] rechecks
    /// the request against the original admission before it returns build input.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::startup::StartupProfile;
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_config_tools::project::{ExportMode, Project};
    /// use dashboard_helper_protocol::SessionId;
    /// use studio_helper::build_input::{UploadedProject, digest};
    ///
    /// let setup = validate(default_config())
    ///     .map_err(|error| format!("{error:?}"))
    ///     .and_then(|config| {
    ///         let project = Project::new(&config, StartupProfile::default(), None)
    ///             .map_err(|error| format!("{error:?}"))?;
    ///         let bytes = project
    ///             .encode(ExportMode::ConvertedOnly)
    ///             .map_err(|error| format!("{error:?}"))?;
    ///         let expected = digest(&bytes);
    ///         let session = SessionId::new("a".repeat(32)).map_err(|error| error.to_string())?;
    ///         let upload = UploadedProject::admit(session, bytes)?;
    ///         Ok((upload, expected))
    ///     });
    /// assert!(setup.is_ok(), "admit converted project");
    /// if let Ok((upload, expected)) = setup {
    ///     let receipt = UploadedProject::response(&upload);
    ///     assert_eq!(
    ///         receipt.project_sha256.as_str(),
    ///         expected,
    ///         "exact uploaded bytes"
    ///     );
    /// }
    /// ```
    #[inline]
    #[must_use = "use the receipt to identify the admitted upload"]
    pub const fn response(&self) -> &ProjectUploadResponse { &self.response }

    /// Returns an upload bound to `session` only if `bytes` satisfy upload size, complete project validation,
    /// no-original-artwork and exact converted-only canonical encoding. Entropy/admission errors retain no upload.
    ///
    /// # Errors
    /// Reject oversized, noncanonical, invalid or original-bearing projects and unavailable entropy.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::startup::StartupProfile;
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_config_tools::project::{ExportMode, Project};
    /// use dashboard_helper_protocol::SessionId;
    /// use studio_helper::build_input::UploadedProject;
    /// let setup = validate(default_config())
    ///     .map_err(|error| format!("{error:?}"))
    ///     .and_then(|config| {
    ///         let project = Project::new(&config, StartupProfile::default(), None)
    ///             .map_err(|error| format!("{error:?}"))?;
    ///         let bytes = project
    ///             .encode(ExportMode::ConvertedOnly)
    ///             .map_err(|error| format!("{error:?}"))?;
    ///         let session = SessionId::new("a".repeat(32)).map_err(|error| error.to_string())?;
    ///         Ok((session, bytes))
    ///     });
    /// assert!(setup.is_ok(), "converted project and session");
    /// if let Ok((session, bytes)) = setup {
    ///     let result = UploadedProject::admit(session.clone(), bytes);
    ///     assert!(result.is_ok(), "valid upload");
    ///     if let Ok(upload) = result {
    ///         assert_eq!(
    ///             upload.response().session_id,
    ///             session,
    ///             "session remains bound"
    ///         );
    ///         assert!(
    ///             UploadedProject::admit(session, Vec::new()).is_err(),
    ///             "empty project"
    ///         );
    ///     }
    /// }
    /// ```
    #[inline]
    pub fn admit(
        session: SessionId,
        bytes: Vec<u8>,
    ) -> Result<Self, String> {
        if bytes.len() > PROJECT_UPLOAD_BYTES {
            return Err("Project exceeds reduced upload bound".into());
        }
        let project = Project::decode(&bytes).map_err(|error| format!("Project rejected: {error:?}"))?;
        if project.artwork().is_some_and(|art| art.has_original()) {
            return Err("Upload must omit original artwork".into());
        }
        if project
            .encode(ExportMode::ConvertedOnly)
            .map_err(|error| format!("{error:?}"))?
            != bytes
        {
            return Err("Project must be canonical converted-only EAVP".into());
        }
        let mut id = [0_u8; 16];
        getrandom::fill(&mut id).map_err(|error| format!("OS entropy unavailable: {error}"))?;
        let response = ProjectUploadResponse {
            session_id: session,
            project_id: ProjectId::new(hex_bytes(&id)).map_err(|error| error.to_string())?,
            project_sha256: identity(&bytes)?,
            config_sha256: identity(project.dashboard_bytes())?,
            startup_profile_sha256: identity(&project.profile().encode().ok_or("Invalid profile")?)?,
            startup_asset_sha256: identity(project.artwork().map_or::<&[u8], _>(&[], |art| art.converted()))?,
        };
        Ok(Self {
            admitted: response.clone(),
            response,
            bytes,
        })
    }

    /// Returns immutable build input for `request` only when its project token/digest matches this upload and
    /// `session`. The response must still match its original admission.
    ///
    /// Request/schema/project/options failures return errors; uploaded bytes are decoded again and never
    /// replaced from live editor state.
    ///
    /// # Errors
    /// Reject a substituted receipt, stale session or token, invalid project or options.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::startup::StartupProfile;
    /// use dashboard_config::{default_config, validate};
    /// use dashboard_config_tools::project::{ExportMode, Project};
    /// use dashboard_helper_protocol::{BuildOptions, ProjectBuildRequest, SessionId};
    /// use studio_helper::build_input::UploadedProject;
    /// let setup = validate(default_config())
    ///     .map_err(|error| format!("{error:?}"))
    ///     .and_then(|config| {
    ///         let project = Project::new(&config, StartupProfile::default(), None)
    ///             .map_err(|error| format!("{error:?}"))?;
    ///         let bytes = project
    ///             .encode(ExportMode::ConvertedOnly)
    ///             .map_err(|error| format!("{error:?}"))?;
    ///         let session = SessionId::new("a".repeat(32)).map_err(|error| error.to_string())?;
    ///         Ok((session, bytes))
    ///     });
    /// assert!(setup.is_ok(), "converted project and session");
    /// if let Ok((session, bytes)) = setup {
    ///     let result = UploadedProject::admit(session.clone(), bytes);
    ///     assert!(result.is_ok(), "valid upload");
    ///     if let Ok(upload) = result {
    ///         let request = ProjectBuildRequest {
    ///             editor_revision: 1,
    ///             project_id: upload.response().project_id.clone(),
    ///             project_sha256: upload.response().project_sha256.clone(),
    ///             options: BuildOptions::default(),
    ///             retry_of: None,
    ///         };
    ///         assert!(
    ///             UploadedProject::accepted(&upload, &session, &request).is_ok(),
    ///             "same session"
    ///         );
    ///         let other = SessionId::new("b".repeat(32));
    ///         assert!(other.is_ok(), "second session");
    ///         if let Ok(other_session) = other {
    ///             assert!(
    ///                 UploadedProject::accepted(&upload, &other_session, &request).is_err(),
    ///                 "unrelated session"
    ///             );
    ///         }
    ///     }
    /// }
    /// ```
    #[inline]
    pub fn accepted(
        &self,
        session: &SessionId,
        request: &ProjectBuildRequest,
    ) -> Result<AcceptedInput, String> {
        request.validate().map_err(|error| error.to_string())?;
        if self.response != self.admitted
            || *session != self.admitted.session_id
            || request.project_id != self.admitted.project_id
            || request.project_sha256 != self.admitted.project_sha256
        {
            return Err("Project token or digest does not match this session".into());
        }
        let project = Project::decode(&self.bytes).map_err(|error| format!("{error:?}"))?;
        Ok(AcceptedInput {
            eav: project.dashboard_bytes().to_vec(),
            profile: project.profile().encode().ok_or("Invalid profile")?.to_vec(),
            asset: project.artwork().map_or_else(Vec::new, |art| art.converted().to_vec()),
            project: self.bytes.clone(),
            options: normalize(&request.options).map_err(|error| error.to_string())?,
            revision: request.editor_revision,
            config_digest: self.admitted.config_sha256.as_str().to_owned(),
        })
    }
}

/// Run the retained Rust build command in `frozen` using owned `process`, delivering sanitized output through `sink`.
///
/// Returns child output for any exit after before/after source/input verification; caller checks exit and independently
/// admits artifacts. Creates one attempt-local short scratch directory; source, path, tool, process and verification
/// errors can leave owned outputs. Sink must not panic/block; cancellation/time/output/scratch budgets are enforced by
/// the process supervisor.
///
/// # Errors
/// Report input drift, missing tools, scratch conflicts, process or validation failures.
///
/// An unlisted source aborts capture before creating scratch. See
/// [`snapshot_is_independent_and_detects_input_mutation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/build_input.rs).
pub(super) fn capture(
    process: &mut ProcessContext,
    frozen: &FrozenInput,
    sink: &mut dyn FnMut(bool, &str),
) -> Result<Output, String> {
    frozen.verify()?;
    // A fixed sibling keeps MSVC outputs below MAX_PATH without a shared cache.
    let scratch = frozen.attempt.join("b");
    file_locks::create_exclusive(&scratch).map_err(|error| format!("Reserve native build scratch: {error}"))?;
    let _scratch_locks = file_locks::ancestors(&[scratch.join("owned")])?;
    let args = build_arguments(&frozen.attempt.join("input"))?;
    let output = process.capture(
        frozen.runner(),
        &args.iter().map(String::as_str).collect::<Vec<_>>(),
        &frozen.source,
        false,
        sink,
    )?;
    frozen.verify()?;
    Ok(output)
}

/// Return fixed native build arguments from the held `input` directory. Only nonempty artwork gets a path.
///
/// The profile and dashboard file are required even when the asset is empty. See
/// [`native_build_uses_only_frozen_input_paths`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/build_input.rs).
///
/// # Errors
/// Reject missing or unreadable options, non-Unicode paths and unavailable asset lengths.
fn build_arguments(input: &Path) -> Result<Vec<String>, String> {
    let options = String::from_utf8(read_bounded(&input.join("options.json"))?)
        .map_err(|error| format!("Invalid options encoding: {error}"))?;
    let config = input.join("dashboard.eav");
    let profile = input.join("startup.easp");
    let asset = input.join("startup.easa");
    let mut args = vec![
        "dashboard-build".to_owned(),
        "native".into(),
        "--firmware".into(),
        "--native-scratch".into(),
        "--options-json".into(),
        options,
        "--dashboard-config".into(),
        config.to_str().ok_or("Non-UTF8 input path")?.into(),
        "--startup-profile".into(),
        profile.to_str().ok_or("Non-UTF8 input path")?.into(),
    ];
    if fs::metadata(&asset).map_err(|error| error.to_string())?.len() > 0 {
        args.extend([
            "--startup-asset".into(),
            asset.to_str().ok_or("Non-UTF8 input path")?.into(),
        ]);
    }
    Ok(args)
}

/// Return the protocol digest of `bytes`, including the canonical empty input digest.
///
/// # Errors
/// Return the protocol error if the digest encoding cannot be represented.
///
/// The profile hash matches a direct digest of its encoding. See
/// [`uploaded_identifiers_cannot_be_substituted`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/native/build_input.rs).
pub(super) fn identity(bytes: &[u8]) -> Result<Sha256, String> {
    Sha256::new(digest(bytes)).map_err(|error| error.to_string())
}
#[cfg(test)]
#[cfg(windows)]
mod tests {
    //! Windows snapshot retention and Cargo workspace-loadability fixture without compilation/device operations.
    use alloc::collections::BTreeSet;
    use std::env::temp_dir;
    use std::fs;
    use std::path::Path;
    use std::process::{Command, id};
    use std::time::{SystemTime, UNIX_EPOCH};

    use dashboard_config::MAX_FILE_BYTES;
    use dashboard_config_tools::hex_bytes;
    use dashboard_helper_protocol::{
        BuildAttemptState,
        BuildOptions,
        BuildRequest,
        ProjectBuildRequest,
        ProjectId,
        SessionId,
        Sha256,
        Text,
    };
    use serde_json::{Value, from_slice, json};

    use super::super::build_storage::{list, reserve};
    use super::super::prerequisites::runner;
    use super::file_locks::create_exclusive;
    use super::{
        AcceptedInput,
        FrozenInput,
        ProcessContext,
        UploadedProject,
        build_arguments,
        capture,
        digest,
        freeze_at,
    };
    use crate::fixture_checks::{Checked as _, check, check_eq};

    // Execute the same observer shown in the public docs with real, privately held inputs.
    include!("frozen_observation.rs");

    /// Validate argument boundaries, including spaces, preserved options and the optional artwork pair.
    ///
    /// # Errors
    /// Return missing inputs, wrong command shape, silent omission or malformed options acceptance.
    #[test]
    fn native_build_uses_only_frozen_input_paths() -> Result<(), String> {
        use crate::native::random_hex;
        let input = temp_dir().join(format!("studio native {}", random_hex::<12>()?));
        create_exclusive(&input).checked()?;
        let options = input.join("options.json");
        let asset = input.join("startup.easa");
        let json = r#"{"example":"one argument"}"#;
        fs::write(&options, json).checked()?;
        check!(build_arguments(&input).is_err());
        fs::write(&asset, []).checked()?;
        let mut expected = [
            "dashboard-build",
            "native",
            "--firmware",
            "--native-scratch",
            "--options-json",
            json,
            "--dashboard-config",
        ]
        .map(str::to_owned)
        .to_vec();
        expected.push(input.join("dashboard.eav").to_str().checked()?.to_owned());
        expected.push("--startup-profile".into());
        expected.push(input.join("startup.easp").to_str().checked()?.to_owned());
        check_eq!(build_arguments(&input)?, expected);
        fs::write(&asset, b"artwork").checked()?;
        expected.push("--startup-asset".into());
        expected.push(asset.to_str().checked()?.to_owned());
        check_eq!(build_arguments(&input)?, expected);
        fs::write(&options, [0xFF_u8]).checked()?;
        check!(build_arguments(&input).is_err());
        fs::remove_file(asset).checked()?;
        fs::remove_file(options).checked()?;
        fs::remove_dir(input).checked()
    }

    /// Even an internal change to the response must never rebind the admitted bytes.
    ///
    /// # Errors
    /// Return any unexpected fixture failure or successful rebind.
    #[test]
    fn uploaded_identifiers_cannot_be_substituted() -> Result<(), String> {
        use dashboard_config::startup::StartupProfile;
        use dashboard_config_tools::project::{ExportMode, Project};

        let config = dashboard_config::validate(dashboard_config::default_config()).checked()?;
        let bytes = Project::new(&config, StartupProfile::default(), None)
            .checked()?
            .encode(ExportMode::ConvertedOnly)
            .checked()?;
        let session = SessionId::new("0".repeat(32)).checked()?;
        let project = UploadedProject::admit(session.clone(), bytes)?;
        let request = ProjectBuildRequest {
            editor_revision: 42,
            project_id: project.response().project_id.clone(),
            project_sha256: project.response().project_sha256.clone(),
            options: BuildOptions::default(),
            retry_of: None,
        };
        let original = project.accepted(&session, &request)?;
        check_eq!(original.revision(), 42);
        check_eq!(
            format!("{project:?}"),
            format!("UploadedProject {{ bytes_bytes: {}, .. }}", original.project().len())
        );
        check_eq!(
            format!("{original:?}"),
            format!(
                "AcceptedInput {{ revision: 42, eav_bytes: {}, project_bytes: {}, .. }}",
                original.eav().len(),
                original.project().len()
            )
        );
        check_eq!(original.project(), project.bytes.as_slice());
        check_eq!(digest(original.eav()), project.response().config_sha256.as_str());
        check_eq!(
            digest(original.profile()),
            project.response().startup_profile_sha256.as_str()
        );
        check_eq!(
            digest(original.asset()),
            project.response().startup_asset_sha256.as_str()
        );
        check_eq!(digest(original.project()), project.response().project_sha256.as_str());
        for field in 0_u8..6 {
            let mut altered = project.clone();
            let wrong = Sha256::new("f".repeat(64)).checked()?;
            match field {
                0 => altered.response.session_id = SessionId::new("1".repeat(32)).checked()?,
                1 => {
                    let replacement = if altered.response.project_id.as_str().starts_with('e') {
                        "d"
                    } else {
                        "e"
                    };
                    altered.response.project_id = ProjectId::new(replacement.repeat(32)).checked()?;
                }
                2 => altered.response.project_sha256 = wrong,
                3 => altered.response.config_sha256 = wrong,
                4 => altered.response.startup_asset_sha256 = wrong,
                _ => altered.response.startup_profile_sha256 = wrong,
            }
            let mut rebound = request.clone();
            rebound.project_id = altered.response.project_id.clone();
            rebound.project_sha256 = altered.response.project_sha256.clone();
            check!(
                altered.accepted(&altered.response.session_id, &rebound).is_err(),
                "changed upload field {field}"
            );
            altered.response.clone_from(&project.response);
            let restored = altered.accepted(&session, &request)?;
            check_eq!(
                restored.project(),
                original.project(),
                "refusal preserves bytes for field {field}"
            );
            check_eq!(
                restored.options(),
                original.options(),
                "refusal preserves options for field {field}"
            );
        }
        Ok(())
    }
    /// Returns a canonical reviewed-default dashboard request with matching digest and default build options.
    ///
    /// # Errors
    /// Report invalid defaults, encoding failure or a rejected protocol field.
    fn request() -> Result<BuildRequest, String> {
        let config = dashboard_config::validate(dashboard_config::default_config()).checked()?;
        let mut buf = vec![0; MAX_FILE_BYTES];
        let bytes = dashboard_config::encode(&config, &mut buf).checked()?;
        Ok(BuildRequest {
            editor_revision: 1,
            config_sha256: Sha256::new(digest(bytes)).checked()?,
            eav_hex: Text::new(hex_bytes(bytes)).checked()?,
            options: BuildOptions::default(),
            retry_of: None,
        })
    }
    #[test]
    /// Frozen source includes all firmware members/vendors, resists writes and remains independent of live checkout
    /// edits.
    ///
    /// # Errors
    /// Return fixture failures or any drift between retained and admitted bytes.
    fn snapshot_is_independent_and_detects_input_mutation() -> Result<(), String> {
        let repo = temp_dir().join(format!(
            "studio-frozen-{}-{}",
            id(),
            SystemTime::now().duration_since(UNIX_EPOCH).checked()?.as_nanos()
        ));
        create_exclusive(&repo).checked()?;
        write_workspace(&repo)?;
        let installed = runner::fixture(&repo)?;
        let mut reservation = reserve(&repo).checked()?;
        let input = AcceptedInput::from_request(&request()?).checked()?;
        check_eq!(inspect_snapshot(None), None);
        let frozen = freeze_at(&repo, &input, reservation.path()).checked()?;
        verify_runner_locks(&frozen, &installed)?;
        check_eq!(inspect_snapshot(Some(&frozen)), Some(Ok(())));
        check_eq!(
            format!("{frozen:?}"),
            format!(
                "FrozenInput {{ files_count: {}, inputs_count: {}, .. }}",
                frozen.files.len(),
                frozen.inputs.len()
            )
        );
        let metadata = Command::new("cargo")
            .args(["metadata", "--offline", "--no-deps", "--format-version", "1"])
            .current_dir(frozen.source_root().join("firmware"))
            .output()
            .checked()?;
        check!(
            metadata.status.success(),
            "Frozen workspace must remain loadable: {}",
            String::from_utf8_lossy(&metadata.stderr)
        );
        let report: Value = from_slice(&metadata.stdout).checked()?;
        let packages = report.get("packages").and_then(Value::as_array).checked()?;
        check_eq!(packages.len(), 2);
        let dashboard_id = packages
            .iter()
            .find(|package| package.get("name").and_then(Value::as_str) == Some("dashboard-pico2"))
            .and_then(|package| package.get("id"))
            .checked()?;
        check_eq!(report.get("workspace_default_members"), Some(&json!([dashboard_id])));
        for name in [
            ".cargo/config.toml",
            "firmware/ble-probe/Cargo.toml",
            "firmware/ble-probe/src/main.rs",
            "host/.cargo/config.toml",
            "host/benches/performance.rs",
            "host/src/lib.rs",
            "host/tests/inputs.rs",
            "host/examples/report.rs",
        ] {
            check!(frozen.files.contains_key(name), "{name}");
            check!(fs::write(frozen.source_root().join(name), b"mutated member").is_err());
        }
        for name in [
            "firmware/vendor/cyw43/src/lib.rs",
            "firmware/vendor/trouble-host/Cargo.toml",
            "firmware/vendor/cyw43-firmware/nested/radio.bin",
            "firmware/vendor/cyw43-provenance.json",
            "firmware/vendor/trouble-host-provenance.json",
        ] {
            check_eq!(frozen.files.get(name), Some(&digest(b"source")), "{name}");
            check!(fs::write(frozen.source_root().join(name), b"mutated vendor input").is_err());
        }
        fs::write(repo.join("crates/example/src/lib.rs"), b"changed live source").checked()?;
        check!(frozen.verify().is_ok());
        check!(
            fs::write(
                frozen.attempt_root().join("input/dashboard.eav"),
                b"changed frozen input"
            )
            .is_err()
        );
        check!(frozen.verify().is_ok());
        check!(
            fs::write(frozen.attempt_root().join("input/admission.json"), b"tamper").is_err(),
            "admission metadata must remain locked"
        );
        check!(
            fs::write(frozen.attempt_root().join("source-manifest.json"), b"tamper").is_err(),
            "source manifest must remain locked"
        );
        verify_source_binding(&frozen)?;
        super::super::artifacts::check_fixture_lease(frozen, &input)?;
        fs::write(&installed, b"changed executable").checked()?;
        reservation.close(false, Some("Snapshot fixture completed")).checked()?;
        let records = list(&repo, &BTreeSet::new()).checked()?;
        check_eq!(records.attempts.first().checked()?.state, BuildAttemptState::Failed);
        // Closure must release the active reservation for another explicit attempt.
        let mut next = reserve(&repo).checked()?;
        let failure = freeze_at(&repo, &input, next.path()).err().checked()?;
        check!(
            failure.contains("Stale or changed dashboard-tools"),
            "do not freeze a stale build tool"
        );
        next.close(false, Some("Follow-up fixture completed")).checked()?;
        drop((next, reservation));
        // Fixture path was created above under the OS temporary directory.
        check!(repo.starts_with(temp_dir()));
        fs::remove_dir_all(repo).checked()?;
        Ok(())
    }

    /// Verify that `frozen` holds the exact `installed` command and its receipt against replacement.
    ///
    /// # Errors
    /// Return a path resolution error, missing lock or substituted tool.
    fn verify_runner_locks(
        frozen: &FrozenInput,
        installed: &Path,
    ) -> Result<(), String> {
        check_eq!(frozen.runner(), installed.canonicalize().checked()?);
        check!(fs::write(installed, b"tamper").is_err(), "command must stay held");
        check!(
            fs::write(installed.with_extension("sha256"), b"tamper").is_err(),
            "receipt must stay held"
        );
        Ok(())
    }

    /// Verify `frozen` metadata and insert an unlisted source to confirm
    /// that capture rejects drift before allocating scratch or starting a tool.
    ///
    /// # Errors
    /// Return fixture I/O failures or incorrect source identity or admission.
    fn verify_source_binding(frozen: &FrozenInput) -> Result<(), String> {
        let manifest = fs::read(frozen.attempt_root().join("source-manifest.json")).checked()?;
        check_eq!(digest(&manifest), frozen.source_digest());
        let admission: Value =
            from_slice(&fs::read(frozen.attempt_root().join("input/admission.json")).checked()?).checked()?;
        check_eq!(
            admission.get("source_manifest_sha256").and_then(Value::as_str),
            Some(frozen.source_digest())
        );
        let extra = frozen.source_root().join("crates/extra.txt");
        fs::write(&extra, b"new unlisted file").checked()?;
        check_eq!(
            inspect_snapshot(Some(frozen)),
            Some(Err("Frozen source inventory changed".to_owned()))
        );
        let mut observed = false;
        let error = capture(&mut ProcessContext::default(), frozen, &mut |_, _| observed = true)
            .err()
            .checked()?;
        check_eq!(error, "Frozen source inventory changed");
        check!(
            !observed && !frozen.attempt_root().join("b").exists(),
            "no capture before verification"
        );
        fs::remove_file(extra).checked()?;
        frozen.verify()
    }

    /// Populate a synthetic `repo` with two loadable firmware members and nested vendor inputs.
    ///
    /// # Errors
    /// Return the first failed fixture write or path construction.
    fn write_workspace(repo: &Path) -> Result<(), String> {
        for name in [
            ".cargo/config.toml",
            "Cargo.toml",
            "Cargo.lock",
            "rust-toolchain.toml",
            "firmware/Cargo.toml",
            "firmware/Cargo.lock",
            "firmware/rust-toolchain.toml",
            "firmware/.cargo/config.toml",
            "crates/example/Cargo.toml",
            "crates/example/src/lib.rs",
            "firmware/pico2/src/main.rs",
            "firmware/ble-probe/src/main.rs",
            "firmware/vendor/embassy-rp/src/lib.rs",
            "firmware/vendor/cyw43/src/lib.rs",
            "firmware/vendor/trouble-host/Cargo.toml",
            "firmware/vendor/cyw43-firmware/nested/radio.bin",
            "firmware/vendor/cyw43-provenance.json",
            "firmware/vendor/trouble-host-provenance.json",
            "firmware/scripts/Build-Dashboard.ps1",
            "host/scripts/README.md",
            "host/Cargo.toml",
            "host/Cargo.lock",
            "host/rust-toolchain.toml",
            "host/.cargo/config.toml",
            "host/benches/performance.rs",
            "host/src/lib.rs",
            "host/tests/inputs.rs",
            "host/examples/report.rs",
        ] {
            let path = repo.join(name);
            fs::create_dir_all(path.parent().checked()?).checked()?;
            fs::write(path, b"source").checked()?;
        }
        // Cargo loads every workspace member, even when only pico2 is selected.
        fs::write(repo.join("Cargo.toml"), "[workspace]\nmembers=[]\nresolver=\"3\"\n").checked()?;
        fs::write(
            repo.join("firmware/Cargo.toml"),
            "[workspace]\nmembers=[\"pico2\",\"ble-probe\"]\ndefault-members=[\"pico2\"]\nresolver=\"3\"\n",
        )
        .checked()?;
        for (directory, package) in [("pico2", "dashboard-pico2"), ("ble-probe", "dashboard-ble-probe")] {
            fs::write(
                repo.join("firmware").join(directory).join("Cargo.toml"),
                format!("[package]\nname=\"{package}\"\nversion=\"0.1.0\"\nedition=\"2024\"\n"),
            )
            .checked()?;
        }
        for name in ["rust-toolchain.toml", "firmware/rust-toolchain.toml"] {
            fs::write(repo.join(name), include_str!("../../../rust-toolchain.toml")).checked()?;
        }
        fs::write(repo.join("firmware/.cargo/config.toml"), "").checked()?;
        fs::write(repo.join(".cargo/config.toml"), "").checked()?;
        fs::write(repo.join("firmware/Cargo.lock"), "version = 4\n").checked()?;

        Ok(())
    }
}
