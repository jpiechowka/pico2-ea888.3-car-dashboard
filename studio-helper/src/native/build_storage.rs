//! Private generated build-attempt ownership, bounded retained accounting and cleanup.
use alloc::collections::BTreeSet;
use core::iter::once;
use core::slice::from_ref;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Write as _};
use std::path::{Component, Path, PathBuf};
#[cfg(windows)]
use std::{
    io::Error,
    os::windows::{ffi::OsStrExt as _, fs::MetadataExt as _},
};

use dashboard_config_tools::hex_bytes;
use dashboard_helper_protocol::{
    AttemptId,
    BoundedVec,
    BuildAttemptState,
    BuildAttemptSummary,
    BuildStorage,
    CleanupRequest,
    Text,
    Wire as _,
};
use serde_json::{Value, from_slice, json, to_vec};
#[cfg(windows)]
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT,
    GetDiskFreeSpaceExW,
    MOVEFILE_REPLACE_EXISTING,
    MOVEFILE_WRITE_THROUGH,
    MoveFileExW,
};

use super::file_locks::{self, DeleteFile, create_exclusive};
/// Bytes per binary gibibyte used for retained and scratch budgets.
pub(super) const GIB: u64 = 1024 * 1024 * 1024;
/// Maximum files/directories in one inventory or combined cleanup batch.
const MAX_ENTRIES: usize = 0x0001_0000;
/// Maximum serialized manifest bytes, also the combined cleanup-manifest allowance.
const MAX_INDEX: usize = 32 * 1024 * 1024;
/// Returns generated attempt and ownership-index directories beneath `repo`; creates neither.
///
/// Unindexed legacy storage cannot be adopted. See
/// [`unknown_legacy_storage_is_never_adopted`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/build_storage.rs).
fn roots(repo: &Path) -> (PathBuf, PathBuf) {
    (
        repo.join("target/studio-helper/attempts"),
        repo.join("target/studio-helper/attempt-index"),
    )
}
/// Returns JSON from regular `path` within `max` bytes; rejects open/read, size and syntax failures.
/// Private callers use 4096; `max` must leave room for a one-byte overflow sentinel.
///
/// # Errors
/// Reject unavailable, oversized or malformed JSON files.
///
/// A JSON charge mismatch prevents cleanup. See
/// [`altered_record_charge_blocks_cleanup`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/build_storage.rs).
fn read(
    path: &Path,
    max: usize,
) -> Result<Value, String> {
    let bytes = file_locks::read_bounded(&file_locks::read_file(path)?, max, "Storage metadata bound")?;
    from_slice(&bytes).map_err(|error| format!("Invalid storage metadata: {error}"))
}
/// Publishes `value` at `path` via exclusive `.pending` write, sync and replacement rename.
/// Returns serialization, 32 MiB bound or filesystem errors; a failed write/rename can retain pending evidence.
///
/// Existing pending files refuse retries. Windows requests write-through replacement; this is not a disk guarantee.
///
/// # Errors
/// Reject serialization, exclusive creation, write, sync or replacement failure.
///
/// A stale pending file preserves the committed record. See
/// [`interrupted_metadata_publication_preserves_committed_file_and_quarantines_storage`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/build_storage.rs).
fn publish(
    path: &Path,
    value: &Value,
) -> Result<(), String> {
    let raw = to_vec(value).map_err(|error| error.to_string())?;
    if raw.len() > MAX_INDEX {
        return Err("Storage metadata bound".into());
    }
    let pending = path.with_extension("pending");
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&pending)
        .map_err(|error| error.to_string())?;
    file.write_all(&raw)
        .and_then(|()| file.sync_all())
        .map_err(|error| error.to_string())?;
    drop(file);
    #[cfg(windows)]
    {
        let source: Vec<u16> = pending.as_os_str().encode_wide().chain(Some(0)).collect();
        let destination: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        // SAFETY: Both NUL-terminated UTF-16 paths remain live during synchronous
        // replacement. The pending file was closed after its durable write.
        if unsafe {
            MoveFileExW(
                source.as_ptr(),
                destination.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        } == 0_i32
        {
            return Err(Error::last_os_error().to_string());
        }
    }
    #[cfg(not(windows))]
    {
        fs::rename(pending, path).map_err(|error| error.to_string())?;
    }
    Ok(())
}
/// Returns up to `limit` surviving immediate children of `path`, rejecting links/reparse points and I/O errors.
///
/// Holds ancestors during enumeration; vanished entries are skipped. Private `limit` values are at most 65,536,
/// leaving one overflow sentinel; this does not retain child handles after returning.
///
/// # Errors
/// Reject links, unrepresentable capacity, excessive entries or enumeration failures.
///
/// An unexpected note blocks explicit cleanup. See
/// [`preflight_all_refuses_unknown_members_replacements_readers_and_protected`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/build_storage.rs).
fn checked_children(
    path: &Path,
    limit: usize,
) -> Result<Vec<PathBuf>, String> {
    let hold = file_locks::ancestors(&[path.join("sentinel")])?;
    let mut entries = Vec::new();
    for entry in fs::read_dir(path)
        .map_err(|error| error.to_string())?
        .take(limit.checked_add(1).ok_or("Storage entry bound")?)
    {
        let child = entry.map_err(|error| error.to_string())?.path();
        let metadata = match fs::symlink_metadata(&child) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => return Err(error.to_string()),
        };
        #[cfg(windows)]
        {
            if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return Err("Storage reparse point is quarantined".into());
            }
        }
        if metadata.file_type().is_symlink() {
            return Err("Storage link is quarantined".into());
        }
        entries.push(child);
    }
    drop(hold);
    if entries.len() > limit {
        return Err("Storage entry bound".into());
    }
    Ok(entries)
}
/// Retained inventory serialized as the original ordered four-element JSON arrays.
struct Inventory {
    /// Total regular-file bytes, excluding directory entries and manifests.
    bytes: u64,
    /// Relative name, directory flag, length and held identity in lexical name order.
    rows: Vec<(String, bool, u64, String)>,
}

/// Returns file-byte total and sorted `[path, directory, length, identity]` rows below generated `root`.
///
/// `identities` obtains handle identities and treats disappearance as failure; false permits vanished entries
/// during active-build polling and emits empty identities. Rejects over 65,536 entries, 64 path components,
/// 1024 platform path units, 16 GiB, non-UTF-8 paths, links and unsupported members; creates/deletes nothing.
///
/// # Errors
/// Reject over-budget paths, identities, traversal failures and invalid members.
///
/// A seven-byte payload is charged with both metadata files. See
/// [`artifact_count_and_exact_accounting_release_only_selected_capacity`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/build_storage.rs).
fn inventory(
    root: &Path,
    identities: bool,
) -> Result<Inventory, String> {
    let mut queue = vec![root.to_path_buf()];
    let mut rows = Vec::new();
    let mut bytes = 0_u64;
    while let Some(dir) = queue.pop() {
        let children = match checked_children(&dir, MAX_ENTRIES.saturating_sub(rows.len())) {
            Ok(children) => children,
            Err(_) if !identities && matches!(dir.try_exists(), Ok(false)) => continue,
            Err(error) => return Err(error),
        };
        for path in children {
            let relative = path.strip_prefix(root).map_err(|_outside| "Storage escape")?;
            if relative.components().count() > 64 || relative.as_os_str().len() > 1024 {
                return Err("Storage path bound".into());
            }
            let metadata = match fs::symlink_metadata(&path) {
                Ok(metadata) => metadata,
                Err(error) if !identities && error.kind() == ErrorKind::NotFound => continue,
                Err(error) => return Err(error.to_string()),
            };
            let identity = if identities {
                if metadata.is_dir() {
                    file_locks::directory_identity(&path)?
                } else {
                    file_locks::file_identity(&file_locks::read_file(&path)?)?
                }
            } else {
                String::new()
            };
            if metadata.is_dir() {
                queue.push(path.clone());
            } else if metadata.is_file() {
                bytes = bytes.checked_add(metadata.len()).ok_or("Storage size overflow")?;
            } else {
                return Err("Unexpected storage member".into());
            }
            if bytes > 16 * GIB {
                return Err("Storage accounting bound exceeded".into());
            }
            rows.push((
                relative.to_str().ok_or("Invalid storage path")?.to_owned(),
                metadata.is_dir(),
                metadata.len(),
                identity,
            ));
        }
    }
    rows.sort_by(|first, second| first.0.cmp(&second.0));
    Ok(Inventory { bytes, rows })
}
/// Returns at most 21 ownership records under `repo`, or empty when both storage roots are absent.
///
/// Rejects legacy/unowned entries, pending publications, malformed records and changed directory identities;
/// this validates ownership metadata, not the contents of each closed attempt.
///
/// # Errors
/// Reject unknown, interrupted or conflicting ownership metadata.
///
/// An unindexed directory leaves admission blocked. See
/// [`unknown_legacy_storage_is_never_adopted`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/build_storage.rs).
fn records(repo: &Path) -> Result<Vec<Value>, String> {
    let (attempts, index) = roots(repo);
    let indexed = index.try_exists().map_err(|error| error.to_string())?;
    if !indexed && !attempts.try_exists().map_err(|error| error.to_string())? {
        return Ok(vec![]);
    }
    if !indexed {
        return Err("Legacy build directories have no ownership index; review them manually before building".into());
    }
    let mut records = Vec::new();
    let mut ids = BTreeSet::new();
    let mut manifests = BTreeSet::new();
    for path in checked_children(&index, 42)? {
        if path.extension().and_then(|name| name.to_str()) == Some("files") {
            if !fs::symlink_metadata(&path)
                .map_err(|error| error.to_string())?
                .is_file()
            {
                return Err("Invalid storage manifest".into());
            }
            if !manifests.insert(
                path.file_stem()
                    .and_then(|name| name.to_str())
                    .ok_or("Invalid storage manifest")?
                    .to_owned(),
            ) {
                return Err("Duplicate storage manifest".into());
            }
            continue;
        }
        if path.extension().and_then(|name| name.to_str()) != Some("json") {
            return Err("Interrupted storage metadata publication; review cached files".into());
        }
        let id = path
            .file_stem()
            .and_then(|name| name.to_str())
            .ok_or("Invalid storage ID")?;
        let identity = AttemptId::new(id).map_err(|_invalid| "Invalid storage ID")?;
        let record = read(&path, 4096)?;
        if record.get("schema").and_then(Value::as_u64) != Some(1)
            || record.get("id").and_then(Value::as_str) != Some(id)
            || record.get("root_identity").and_then(Value::as_str)
                != Some(&file_locks::directory_identity(&attempts.join(id))?)
        {
            return Err("Storage ownership changed; quarantined".into());
        }
        if !ids.insert(identity.as_str().to_owned()) {
            return Err("Duplicate storage ID".into());
        }
        records.push(record);
    }
    if !manifests.is_subset(&ids) {
        return Err("Unowned storage manifest quarantined".into());
    }
    if records.len() > 21 {
        return Err("Storage record bound".into());
    }
    for path in checked_children(&attempts, 21)? {
        if !ids.contains(
            path.file_name()
                .and_then(|name| name.to_str())
                .ok_or("Invalid attempt path")?,
        ) {
            return Err("Unknown build directory quarantined; manual review required".into());
        }
    }
    Ok(records)
}
/// Returns validated storage summaries for `repo`, marking IDs in `protected` and all active records protected.
///
/// Byte counts are published charges, not a new disk scan. Returns ownership/schema/protocol errors without mutation.
///
/// # Errors
/// Report any ownership validation, size or protocol error.
///
/// The failed attempt disappears from the list only after cleanup. See
/// [`failure_disposes_generated_source_retains_diagnostics_and_frees_explicitly`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/build_storage.rs).
pub(super) fn list(
    repo: &Path,
    protected: &BTreeSet<String>,
) -> Result<BuildStorage, String> {
    let mut attempts = Vec::new();
    for record in records(repo)? {
        let id = record.get("id").and_then(Value::as_str).ok_or("Missing storage ID")?;
        let state = match record.get("state").and_then(Value::as_str) {
            Some("artifact") => BuildAttemptState::Artifact,
            Some("failed") => BuildAttemptState::Failed,
            Some("active") => BuildAttemptState::Incomplete,
            _ => return Err("Invalid storage state".into()),
        };
        attempts.push(BuildAttemptSummary {
            attempt_id: AttemptId::new(id).map_err(|error| error.to_string())?,
            state,
            bytes: record
                .get("bytes")
                .and_then(Value::as_u64)
                .ok_or("Missing storage size")?,
            protected: protected.contains(id) || state == BuildAttemptState::Incomplete,
        });
    }
    let report = BuildStorage {
        attempts: BoundedVec::new(attempts).map_err(|error| error.to_string())?,
        reason: Text::new(
            "16 artifacts / 8 GiB; 4 failures / 1 GiB; one 4 GiB active reservation plus 256 MiB free headroom. \
             Incomplete records remain quarantined.",
        )
        .map_err(|error| error.to_string())?,
    };
    report.validate().map_err(|error| error.to_string())?;
    Ok(report)
}
/// Single generated build attempt with durable active record and held ancestry; dropping does not close or delete it.
pub(super) struct Reservation {
    /// Exclusive generated directory receiving frozen inputs, compiler scratch and evidence.
    path: PathBuf,
    /// Mutable ownership record; publication failure can leave memory ahead of disk.
    record: Value,
    /// Generated `.json` ownership record beside the `.files` manifest.
    index: PathBuf,
    /// Attempt-directory hold released after close inventory before deletion/publication.
    root_lock: Option<File>,
    /// Ancestor handles retained for the reservation lifetime.
    _parents: Vec<File>,
}
/// Returns a new active attempt beneath `repo` after ownership, retained-quota and Windows free-space checks.
///
/// Requires no incomplete record, fewer than 16 artifacts/4 failures, artifact charge at most 4 GiB minus
/// 64 MiB and failure charge below 1 GiB; Windows also requires 4 GiB plus 256 MiB available.
/// Errors can leave newly created directories or active/pending metadata quarantined; no automatic rollback/adoption.
///
/// # Errors
/// Report unavailable capacity, failed identity checks or incomplete publication.
///
/// Sixteen artifacts block a further reservation. See
/// [`artifact_count_and_exact_accounting_release_only_selected_capacity`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/build_storage.rs).
pub(super) fn reserve(repo: &Path) -> Result<Reservation, String> {
    let report = list(repo, &BTreeSet::new())?;
    let mut count = 0_usize;
    let mut bytes = 0_u64;
    let mut failed = 0_usize;
    let mut failure_bytes = 0_u64;
    for attempt in report.attempts.iter() {
        match attempt.state {
            BuildAttemptState::Artifact => {
                count = count.strict_add(1);
                bytes = bytes.strict_add(attempt.bytes);
            }
            BuildAttemptState::Failed => {
                failed = failed.strict_add(1);
                failure_bytes = failure_bytes.strict_add(attempt.bytes);
            }
            BuildAttemptState::Incomplete => {
                return Err("Incomplete build reservation requires manual review; no new build admitted".into());
            }
        }
    }
    if count >= 16 || bytes > 4 * GIB - 64 * 1024 * 1024 || failed >= 4 || failure_bytes >= GIB {
        return Err("Build storage quota reached; explicitly remove eligible closed attempts".into());
    }
    #[cfg(windows)]
    if available_space(repo)? < 4 * GIB + 256 * 1024 * 1024 {
        return Err("Build requires 4 GiB scratch reservation and 256 MiB free-space headroom".into());
    }
    let (attempts, index) = roots(repo);
    for path in [
        repo.join("target"),
        repo.join("target/studio-helper"),
        attempts.clone(),
        index.clone(),
    ] {
        if !path.try_exists().map_err(|error| error.to_string())? {
            create_exclusive(&path).map_err(|error| error.to_string())?;
        }
        // Validation only. The reservation below owns the final directory locks.
        drop(file_locks::ancestors(&[path.join("sentinel")])?);
    }
    let mut random = [0; 16];
    getrandom::fill(&mut random).map_err(|error| format!("Entropy unavailable: {error}"))?;
    let id = hex_bytes(&random);
    let path = attempts.join(&id);
    create_exclusive(&path).map_err(|error| error.to_string())?;
    let record = json!({"schema":1_u8,"id":id,"root_identity":file_locks::directory_identity(&path)?,"state":"active","bytes":4*GIB});
    let record_path = index.join(format!("{id}.json"));
    publish(&record_path, &record)?;
    let parents = file_locks::ancestors(&[path.clone(), record_path.clone()])?;
    let root_lock = Some(file_locks::directory_file(&path)?);
    Ok(Reservation {
        path,
        record,
        index: record_path,
        root_lock,
        _parents: parents,
    })
}
impl Reservation {
    /// Return this reservation's unique attempt root for snapshot creation.
    ///
    /// The protected fixture belongs under its attempt root. See
    /// [`altered_record_charge_blocks_cleanup`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/build_storage.rs).
    pub(super) fn path(&self) -> &Path { &self.path }

    /// Writes and syncs at most 256 KiB of `bytes` to an exclusively created diagnostic file.
    /// Returns oversize/open/write/sync errors; failures can retain a partial file and retries never overwrite it.
    ///
    /// # Errors
    /// Reject an oversized log, an existing destination or a failed write.
    ///
    /// An existing log cannot be replaced. See
    /// [`failure_disposes_generated_source_retains_diagnostics_and_frees_explicitly`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/build_storage.rs).
    pub(super) fn write_diagnostics(
        &self,
        bytes: &[u8],
    ) -> Result<(), String> {
        if bytes.len() > 256 * 1024 {
            return Err("Build diagnostics exceed 256 KiB".into());
        }
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(self.path.join("build-diagnostics.log"))
            .map_err(|error| error.to_string())?;
        output
            .write_all(bytes)
            .and_then(|()| output.sync_all())
            .map_err(|error| error.to_string())
    }

    /// Copies the fixed capture diagnostic file into retained evidence, if present.
    /// Returns link/read, over-256-KiB or exclusive-create/write/sync errors; failures can retain partial output.
    ///
    /// # Errors
    /// Reject a linked or oversized log or failed copy.
    ///
    /// An oversized log prevents scratch disposal. See
    /// [`oversized_failure_diagnostics_quarantine_without_pruning_source`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/build_storage.rs).
    fn retain_cargo_diagnostics(&self) -> Result<(), String> {
        // The fixed capture path belongs to this closed attempt, never a caller path.
        let source = self
            .path
            .join("source/firmware/target/bench-captures/native/cargo-diagnostics.log");
        match fs::symlink_metadata(&source) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.to_string()),
            Ok(_) => {}
        }
        let _parents = file_locks::ancestors(from_ref(&source))?;
        let bytes = file_locks::read_bounded(
            &file_locks::read_file(&source)?,
            256 * 1024,
            "Cargo failure diagnostics exceed 256 KiB; quarantined",
        )?;
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(self.path.join("cargo-diagnostics.log"))
            .map_err(|error| error.to_string())?;
        output
            .write_all(&bytes)
            .and_then(|()| output.sync_all())
            .map_err(|error| error.to_string())
    }

    /// Closes this stopped attempt as an `artifact` or failure; `reason` supplies failure text (first 1024 chars),
    /// with a default when absent. Call only after compiler cleanup and, for failure, frozen-reader release.
    /// Returns identity/budget/filesystem/publication errors; prior pruning and writes are not rolled back.
    /// Artifacts retain at most 4 GiB; failures prune generated source/scratch and retain at most 16 MiB of
    /// inputs/diagnostics/evidence. Publishes identity manifest then charged record, including metadata bytes.
    /// No cancellation is polled inside close; a failed close remains quarantined and is not safely retryable.
    ///
    /// # Errors
    /// Reject any repeated close. Storage, identity or publication failures leave the reservation quarantined.
    ///
    /// Repeated closure leaves the published artifact intact. See
    /// [`closing_twice_cannot_prune_a_published_artifact`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/build_storage.rs).
    pub(super) fn close(
        &mut self,
        artifact: bool,
        reason: Option<&str>,
    ) -> Result<(), String> {
        // A reservation owns exactly one close attempt. Holding this handle
        // locally keeps the root pinned until the same pre-prune boundary.
        let root_lock = self
            .root_lock
            .take()
            .ok_or("Build reservation already closed or quarantined")?;
        if file_locks::directory_identity(&self.path)?.as_str()
            != self
                .record
                .get("root_identity")
                .and_then(Value::as_str)
                .ok_or("Missing root identity")?
        {
            return Err("Build storage root identity changed".into());
        }
        let diagnostics = self.path.join("build-diagnostics.log");
        if diagnostics.exists() {
            let file = file_locks::read_file(&diagnostics)?;
            if file.metadata().map_err(|error| error.to_string())?.len() > 256 * 1024 {
                return Err("Build diagnostics exceed 256 KiB; quarantined".into());
            }
        }
        if !artifact {
            self.retain_cargo_diagnostics()?;
        }
        let before = inventory(&self.path, true)?;
        drop(root_lock);
        if artifact && before.bytes > 4 * GIB {
            return Err("Closed build exceeds its 4 GiB scratch reservation; quarantined".into());
        }
        if !artifact {
            // The compiler has closed and the frozen lease has been released. Keep input
            // and bounded diagnostics/source manifest, remove generated source/build intermediates.
            let prepared = Tree::prepare(
                &self.path,
                self.record
                    .get("root_identity")
                    .and_then(Value::as_str)
                    .ok_or("Missing root identity")?,
                &before.rows,
            )?;
            prepared.remove_scratch()?;
            let failure_reason = reason
                .unwrap_or("Build failed or was cancelled")
                .chars()
                .take(1024)
                .collect::<String>();
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(self.path.join("failure.json"))
                .map_err(|error| error.to_string())?;
            let failure = to_vec(&json!({"schema":1_u8,"reason":failure_reason,"scratch_disposed":true}))
                .map_err(|error| error.to_string())?;
            file.write_all(&failure)
                .and_then(|()| file.sync_all())
                .map_err(|error| error.to_string())?;
        }
        let after = inventory(&self.path, true)?;
        if artifact && after.bytes > 4 * GIB {
            return Err("Closed build exceeds its 4 GiB scratch reservation; quarantined".into());
        }
        if !artifact && after.bytes > 16 * 1024 * 1024 {
            return Err("Failure evidence exceeds 16 MiB; quarantined".into());
        }
        let manifest = self.index.with_extension("files");
        publish(&manifest, &json!(after.rows))?;
        *self.record.get_mut("state").ok_or("Missing storage state")? =
            json!(if artifact { "artifact" } else { "failed" });
        let base = after
            .bytes
            .checked_add(fs::metadata(manifest).map_err(|error| error.to_string())?.len())
            .ok_or("Storage size overflow")?;
        // The serialized charge includes its own decimal digits. Starting with
        // the non-index bytes converges once adding the record no longer changes width.
        let mut charged = base;
        loop {
            *self.record.get_mut("bytes").ok_or("Missing storage size")? = json!(charged);
            let length = u64::try_from(to_vec(&self.record).map_err(|error| error.to_string())?.len())
                .map_err(|_overflow| "Storage size overflow")?;
            let next = base.checked_add(length).ok_or("Storage size overflow")?;
            if charged == next {
                break;
            }
            charged = next;
        }
        publish(&self.index, &self.record)
    }
}
/// Return available bytes on the Windows volume containing `path`.
///
/// # Errors
/// Return the OS error when the volume or space cannot be queried.
///
/// The reservation checks available space before creating each attempt. See
/// [`artifact_count_and_exact_accounting_release_only_selected_capacity`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/build_storage.rs).
#[cfg(windows)]
fn available_space(path: &Path) -> Result<u64, String> {
    use core::ptr::null_mut;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut available = 0_u64;
    // SAFETY: The UTF-16 directory is terminated and lives through this
    // synchronous call. The aligned output is writable and both optional
    // volume-wide totals are omitted as permitted by GetDiskFreeSpaceExW.
    if unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &raw mut available, null_mut(), null_mut()) } == 0_i32 {
        return Err(Error::last_os_error().to_string());
    }
    Ok(available)
}

/// Check the active attempt `path` against its reservation and free-space margin.
/// The caller stops the owned process on failure. Polling is not an instantaneous quota.
///
/// # Errors
/// Return traversal or volume failures and reject scratch above 4 GiB or free space below 256 MiB.
/// A polling tick rejects an absent attempt directory. See
/// [`scratch_scope_stops_polling_after_drop`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/process.rs).
#[cfg(windows)]
pub(super) fn check_scratch(path: &Path) -> Result<(), String> {
    if inventory(path, false)?.bytes > 4 * GIB {
        return Err("Build scratch exceeds 4 GiB; owned process will be stopped".into());
    }
    if available_space(path)? < 256 * 1024 * 1024 {
        return Err("Build free-space headroom fell below 256 MiB; owned process will be stopped".into());
    }
    Ok(())
}
/// Closed manifest bound to held volume/file identities; preparation rejects incompatible active readers.
struct Tree {
    /// Held generated directory, removed only by whole-tree cleanup.
    root: DeleteFile,
    /// Relative name, directory flag and deletion handle, ordered parents before descendants.
    members: Vec<(String, bool, DeleteFile)>,
}
impl Tree {
    /// Returns a held deletion tree for `root` matching `identity` and complete manifest `rows`.
    /// Rejects malformed/duplicate/escaping paths, changed identity/length, unexpected/missing entries and
    /// handle conflicts before deleting anything; rows are limited to 65,536 and names to 1024 UTF-8 bytes.
    ///
    /// # Errors
    /// Reject any unsupported, unowned, changed or protected selection before removal.
    ///
    /// A same-length substitution is rejected before deletion. See
    /// [`preflight_all_refuses_unknown_members_replacements_readers_and_protected`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/build_storage.rs).
    fn prepare(
        root: &Path,
        identity: &str,
        rows: &[(String, bool, u64, String)],
    ) -> Result<Self, String> {
        if rows.len() > MAX_ENTRIES {
            return Err("Cleanup entry bound".into());
        }
        let held = DeleteFile::directory(root)?;
        if held.identity()? != identity {
            return Err("Cleanup root identity changed".into());
        }
        let mut ordered = rows.iter().collect::<Vec<_>>();
        ordered.sort_by_key(|row| (Path::new(&row.0).components().count(), !row.1));
        let mut members = Vec::new();
        let mut expected = BTreeSet::new();
        for row in ordered {
            let name = row.0.as_str();
            let relative = Path::new(name);
            if name.is_empty()
                || name.len() > 1024
                || relative.components().any(|part| !matches!(part, Component::Normal(_)))
                || name.contains(':')
                || !expected.insert(name.to_owned())
            {
                return Err("Invalid cleanup member".into());
            }
            let is_dir = row.1;
            let path = root.join(relative);
            let file = if is_dir {
                DeleteFile::directory(&path)?
            } else {
                DeleteFile::open(&path)?
            };
            if file.identity()? != row.3 || (!is_dir && file.len()? != row.2) {
                return Err("Cleanup member changed".into());
            }
            members.push((name.to_owned(), is_dir, file));
        }
        // Enumerate each already-held directory, bounded by the manifest, detecting
        // unknown children without following or deleting them.
        let mut observed = BTreeSet::new();
        for directory in once(root.to_path_buf()).chain(
            members
                .iter()
                .filter(|member| member.1)
                .map(|member| root.join(&member.0)),
        ) {
            for entry in fs::read_dir(directory)
                .map_err(|error| error.to_string())?
                .take(MAX_ENTRIES + 1)
            {
                let path = entry.map_err(|error| error.to_string())?.path();
                let name = path
                    .strip_prefix(root)
                    .map_err(|_outside| "Cleanup escape")?
                    .to_str()
                    .ok_or("Invalid member name")?
                    .to_owned();
                if !expected.contains(&name) || !observed.insert(name) {
                    return Err("Unexpected cleanup member; nothing removed".into());
                }
            }
        }
        if observed != expected {
            return Err("Cleanup inventory changed".into());
        }
        Ok(Self { root: held, members })
    }

    /// Remove generated scratch bottom-up. Keep input, source manifest and diagnostics.
    ///
    /// # Errors
    /// Return the first unlink failure. Earlier scratch entries may already be gone.
    ///
    /// The short scratch path disappears while retained input survives. See
    /// [`failure_disposes_generated_source_retains_diagnostics_and_frees_explicitly`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/build_storage.rs).
    fn remove_scratch(self) -> Result<(), String> {
        for (name, _, file) in self.members.into_iter().rev() {
            if !Path::new(&name).starts_with("input")
                && !matches!(
                    name.as_str(),
                    "source-manifest.json" | "cargo-diagnostics.log" | "build-diagnostics.log"
                )
            {
                file.remove()?;
            }
        }
        Ok(())
    }

    /// Removes held members descendants first, then root; returns the first error with earlier deletions retained.
    ///
    /// # Errors
    /// Report the first failed handle deletion. Earlier deletions remain effective.
    ///
    /// The selected attempt is removed after its children. See
    /// [`failure_disposes_generated_source_retains_diagnostics_and_frees_explicitly`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/build_storage.rs).
    fn remove(self) -> Result<(), String> {
        for (_, _, file) in self.members.into_iter().rev() {
            file.remove()?;
        }
        self.root.remove()
    }
}
/// Fully preflighted closed attempt and metadata held until explicit removal or nonmutating drop.
pub(super) struct Prepared {
    /// Complete owned content with deletion handles.
    tree: Tree,
    /// Held manifest then ownership-record handles, deleted only after content removal.
    metadata: Vec<DeleteFile>,
    /// Ancestors pinned throughout preflight/removal.
    _parents: Vec<File>,
}
impl Prepared {
    /// Removes the prepared tree then metadata; returns the first error without rolling back earlier deletions.
    /// Cancellation is checked by the caller between attempts, not within this deletion sequence.
    ///
    /// # Errors
    /// Report the first failed handle deletion. Earlier deletions remain effective.
    ///
    /// Removing one charged attempt releases capacity for one replacement. See
    /// [`artifact_count_and_exact_accounting_release_only_selected_capacity`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/build_storage.rs).
    pub(super) fn remove(self) -> Result<(), String> {
        self.tree.remove()?;
        for file in self.metadata {
            file.remove()?;
        }
        Ok(())
    }
}
/// Returns held cleanup plans for every ID in validated `request` beneath `repo`, preserving request order.
///
/// Rejects IDs in `protected`, nonclosed attempts, changed ownership/content, active readers and combined
/// limits of 65,536 entries/32 MiB manifest bytes. Errors drop all holds without deleting any requested attempt.
///
/// # Errors
/// Reject any unsupported, unowned, changed or protected selection before removal.
///
/// An altered byte charge blocks cleanup even with unchanged members. See
/// [`altered_record_charge_blocks_cleanup`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/build_storage.rs).
pub(super) fn prepare(
    repo: &Path,
    request: &CleanupRequest,
    protected: &BTreeSet<String>,
) -> Result<Vec<Prepared>, String> {
    request.validate().map_err(|error| error.to_string())?;
    let owned = records(repo)?;
    let (attempts, index) = roots(repo);
    let mut result = Vec::new();
    let mut entries = 0_usize;
    let mut metadata_bytes = 0_u64;
    for id in request.attempts.iter() {
        let record = owned
            .iter()
            .find(|item| item.get("id").and_then(Value::as_str) == Some(id.as_str()))
            .ok_or("Unknown build attempt")?;
        if protected.contains(id.as_str())
            || !matches!(record.get("state").and_then(Value::as_str), Some("artifact" | "failed"))
        {
            return Err("Build attempt is retained or not closed; nothing removed".into());
        }
        let path = attempts.join(id.as_str());
        let meta = index.join(format!("{}.json", id.as_str()));
        let files = meta.with_extension("files");
        let parents = file_locks::ancestors(&[path.clone(), meta.clone()])?;
        let held_meta = DeleteFile::open(&meta)?;
        let held_files = DeleteFile::open(&files)?;
        if from_slice::<Value>(&held_meta.bytes_bounded(4096)?).map_err(|error| error.to_string())? != *record {
            return Err("Build ownership index changed".into());
        }
        metadata_bytes = metadata_bytes
            .checked_add(held_files.len()?)
            .ok_or("Cleanup metadata bound")?;
        if metadata_bytes > u64::try_from(MAX_INDEX).map_err(|_overflow| "Cleanup metadata bound")? {
            return Err("Cleanup metadata budget exceeded; choose fewer attempts".into());
        }
        let rows: Vec<(String, bool, u64, String)> =
            from_slice(&held_files.bytes_bounded(MAX_INDEX)?).map_err(|error| error.to_string())?;
        entries = entries.checked_add(rows.len()).ok_or("Cleanup entry bound")?;
        if entries > MAX_ENTRIES {
            return Err("Cleanup batch exceeds entry budget; choose fewer attempts".into());
        }
        // A selected record must account for the exact bytes that would
        // be removed, including both metadata files and all non-directory members.
        let charge = rows
            .iter()
            .filter(|row| !row.1)
            .try_fold(
                held_meta
                    .len()?
                    .checked_add(held_files.len()?)
                    .ok_or("Cleanup metadata bound")?,
                |total, row| total.checked_add(row.2),
            )
            .ok_or("Cleanup size overflow")?;
        if record.get("bytes").and_then(Value::as_u64) != Some(charge) {
            return Err("Cleanup byte charge changed; nothing removed".into());
        }
        let tree = Tree::prepare(
            &path,
            record
                .get("root_identity")
                .and_then(Value::as_str)
                .ok_or("Missing root identity")?,
            &rows,
        )?;
        result.push(Prepared {
            tree,
            metadata: vec![held_files, held_meta],
            _parents: parents,
        });
    }
    Ok(result)
}

#[cfg(test)]
#[cfg(windows)]
/// Windows identity/handle and retained-quota regressions using private temporary directories.
mod tests {
    use core::sync::atomic::{AtomicUsize, Ordering};
    use std::env::temp_dir;
    use std::process::id;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::{
        AttemptId,
        BTreeSet,
        BoundedVec,
        CleanupRequest,
        PathBuf,
        Reservation,
        Value,
        create_exclusive,
        file_locks,
        fs,
        json,
        list,
        prepare,
        publish,
        reserve,
    };
    use crate::fixture_checks::{Checked as _, check, check_eq};

    /// Return an exclusively created temporary repository.
    ///
    /// # Errors
    /// Report clock or directory creation failure.
    fn fixture() -> Result<PathBuf, String> {
        /// Process-local discriminator for concurrent temporary fixtures.
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = temp_dir().join(format!(
            "studio-storage-{}-{}-{}",
            id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
            SystemTime::now().duration_since(UNIX_EPOCH).checked()?.as_nanos()
        ));
        create_exclusive(&root).checked()?;
        Ok(root)
    }
    /// Return first cleanup request in the same order as `reservations`.
    ///
    /// # Errors
    /// Reject missing or invalid IDs and oversized batches.
    fn request(reservations: &[&Reservation]) -> Result<CleanupRequest, String> {
        let mut ids = Vec::new();
        for reservation in reservations {
            let name = reservation.record.get("id").and_then(Value::as_str).checked()?;
            ids.push(AttemptId::new(name).checked()?);
        }
        Ok(CleanupRequest {
            attempts: BoundedVec::new(ids).checked()?,
        })
    }
    /// Remove test-owned `repo` beneath the temporary root.
    ///
    /// # Errors
    /// Return an error for a non-fixture path or filesystem refusal.
    fn cleanup_fixture(repo: PathBuf) -> Result<(), String> {
        check!(repo.starts_with(temp_dir()));
        check!(
            repo.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("studio-storage-"))
        );
        fs::remove_dir_all(repo).checked()
    }
    #[test]
    /// Failure close preserves bounded diagnostics/inputs, prunes both scratch layouts and permits explicit removal.
    ///
    /// # Errors
    /// Return fixture failures or incorrect scratch disposal, retained evidence or accounting.
    fn failure_disposes_generated_source_retains_diagnostics_and_frees_explicitly() -> Result<(), String> {
        let repo = fixture()?;
        let mut reservation = reserve(&repo).checked()?;
        fs::create_dir_all(reservation.path.join("source/nested")).checked()?;
        fs::write(reservation.path.join("source/nested/object"), b"compiler output").checked()?;
        for name in ["f", "h", "n"] {
            let scratch = reservation.path.join("b").join(name);
            fs::create_dir_all(&scratch).checked()?;
            fs::write(scratch.join("object"), b"short-path compiler output").checked()?;
        }
        create_exclusive(&reservation.path.join("input")).checked()?;
        fs::write(reservation.path.join("input/project"), b"accepted").checked()?;
        let diagnostics = reservation
            .path
            .join("source/firmware/target/bench-captures/native/cargo-diagnostics.log");
        fs::create_dir_all(diagnostics.parent().checked()?).checked()?;
        fs::write(&diagnostics, b"error: fixture missing linker\n").checked()?;
        check!(reservation.write_diagnostics(&vec![b'x'; 256 * 1024 + 1]).is_err());
        reservation
            .write_diagnostics(b"Validation stderr: actual validator failure\n")
            .checked()?;
        check!(reservation.write_diagnostics(b"replacement").is_err());
        reservation.close(false, Some("fixture compiler failure")).checked()?;
        check_eq!(
            fs::read(reservation.path.join("build-diagnostics.log")).checked()?,
            b"Validation stderr: actual validator failure\n"
        );
        check_eq!(
            fs::read(reservation.path.join("cargo-diagnostics.log")).checked()?,
            b"error: fixture missing linker\n"
        );
        check!(!reservation.path.join("source").exists());
        check!(!reservation.path.join("b").exists());
        check!(reservation.path.join("input/project").exists());
        check!(reservation.path.join("failure.json").exists());
        check_eq!(list(&repo, &BTreeSet::new()).checked()?.attempts.len(), 1);
        for plan in prepare(&repo, &request(&[&reservation])?, &BTreeSet::new()).checked()? {
            plan.remove().checked()?;
        }
        check_eq!(list(&repo, &BTreeSet::new()).checked()?.attempts.len(), 0);
        drop(reservation);
        cleanup_fixture(repo)?;
        Ok(())
    }
    #[test]
    /// Oversize captured diagnostics fail before source pruning and retain the original failure evidence.
    ///
    /// # Errors
    /// Return an error if oversized diagnostics allow pruning or are republished.
    fn oversized_failure_diagnostics_quarantine_without_pruning_source() -> Result<(), String> {
        let repo = fixture()?;
        let mut reservation = reserve(&repo).checked()?;
        let diagnostics = reservation
            .path
            .join("source/firmware/target/bench-captures/native/cargo-diagnostics.log");
        fs::create_dir_all(diagnostics.parent().checked()?).checked()?;
        fs::write(&diagnostics, vec![b'x'; 256 * 1024 + 1]).checked()?;
        check!(
            reservation
                .close(false, Some("fixture failure"))
                .err()
                .checked()?
                .contains("256 KiB")
        );
        check!(diagnostics.exists());
        check!(!reservation.path.join("cargo-diagnostics.log").exists());
        drop(reservation);
        cleanup_fixture(repo)?;
        Ok(())
    }
    #[test]
    /// Batch preflight leaves earlier attempts intact for protection, readers, extra files and same-length replacement.
    ///
    /// # Errors
    /// Return a fixture failure or unexpected admission of any conflicting cleanup batch.
    fn preflight_all_refuses_unknown_members_replacements_readers_and_protected() -> Result<(), String> {
        let repo = fixture()?;
        let mut first = reserve(&repo).checked()?;
        fs::write(first.path.join("artifact"), b"first").checked()?;
        first.close(true, None).checked()?;
        let mut second = reserve(&repo).checked()?;
        fs::write(second.path.join("artifact"), b"second").checked()?;
        second.close(true, None).checked()?;
        let req = request(&[&first, &second])?;
        let protected = BTreeSet::from([second.record.get("id").and_then(Value::as_str).checked()?.to_owned()]);
        check!(prepare(&repo, &req, &protected).is_err());
        let held = file_locks::read_file(&second.path.join("artifact")).checked()?;
        check!(prepare(&repo, &req, &BTreeSet::new()).is_err());
        drop(held);
        fs::write(second.path.join("user-note"), b"do not delete").checked()?;
        check!(prepare(&repo, &req, &BTreeSet::new()).is_err());
        check!(first.path.join("artifact").exists());
        fs::remove_file(second.path.join("user-note")).checked()?;
        fs::rename(second.path.join("artifact"), second.path.join("old")).checked()?;
        fs::write(second.path.join("artifact"), b"second").checked()?;
        fs::remove_file(second.path.join("old")).checked()?;
        check!(prepare(&repo, &req, &BTreeSet::new()).is_err());
        check!(first.path.join("artifact").exists());
        drop((first, second));
        cleanup_fixture(repo)?;
        Ok(())
    }
    #[test]
    /// Four retained failures block admission until explicit removal; an active reservation cannot be cleaned or
    /// bypassed.
    ///
    /// # Errors
    /// Return a failure if the quota or incomplete-attempt protections are bypassed.
    fn failure_cap_requires_explicit_cleanup_and_active_restart_is_quarantined() -> Result<(), String> {
        let repo = fixture()?;
        let mut all = Vec::new();
        for _ in 0_u8..4 {
            let mut reservation = reserve(&repo).checked()?;
            reservation.close(false, None).checked()?;
            all.push(reservation);
        }
        check!(reserve(&repo).err().checked()?.contains("quota"));
        for plan in prepare(&repo, &request(&[all.first().checked()?])?, &BTreeSet::new()).checked()? {
            plan.remove().checked()?;
        }
        let active = reserve(&repo).checked()?;
        check!(reserve(&repo).err().checked()?.contains("Incomplete"));
        check!(prepare(&repo, &request(&[&active])?, &BTreeSet::new()).is_err());
        drop((active, all));
        cleanup_fixture(repo)?;
        Ok(())
    }
    /// Repeating a failed-build close must not reclassify a closed artifact
    /// or remove the attempt's retained output.
    ///
    /// # Errors
    /// Return fixture failures or unexpected repeated admission.
    #[test]
    fn closing_twice_cannot_prune_a_published_artifact() -> Result<(), String> {
        let repo = fixture()?;
        let mut attempt = reserve(&repo)?;
        let artifact = attempt.path().join("artifact");
        fs::write(&artifact, b"protected").checked()?;
        attempt.close(true, None)?;
        let original = fs::read(&attempt.index).checked()?;
        let result = attempt.close(false, Some("duplicate close"));
        let present = artifact.exists();
        let same = original == fs::read(&attempt.index).checked()?;
        drop(attempt);
        cleanup_fixture(repo)?;
        check!(result.is_err(), "a closed reservation cannot close again");
        check!(
            same && present,
            "a second close modified the retained identity or bytes"
        );
        Ok(())
    }

    /// A corrupted byte charge must stop cleanup before creating a deletion plan.
    ///
    /// # Errors
    /// Return the first unexpected fixture failure or unsafe admission.
    #[test]
    fn altered_record_charge_blocks_cleanup() -> Result<(), String> {
        let repo = fixture()?;
        let mut attempt = reserve(&repo)?;
        let artifact = attempt.path.join("artifact");
        fs::write(&artifact, b"protected").checked()?;
        attempt.close(true, None)?;
        let mut invalid = attempt.record.clone();
        *invalid.get_mut("bytes").checked()? = json!(0_u64);
        publish(&attempt.index, &invalid)?;
        check!(
            prepare(&repo, &request(&[&attempt])?, &BTreeSet::new()).is_err(),
            "incorrect charge"
        );
        check!(artifact.exists());
        drop(attempt);
        cleanup_fixture(repo)?;
        Ok(())
    }
    #[test]
    /// Sixteen artifacts exhaust count quota, charges include both metadata files, and selected removal frees one slot.
    ///
    /// # Errors
    /// Return a mismatch in charged bytes, retained count or released capacity.
    fn artifact_count_and_exact_accounting_release_only_selected_capacity() -> Result<(), String> {
        let repo = fixture()?;
        let mut all = Vec::new();
        for _ in 0_u8..16 {
            let mut reservation = reserve(&repo).checked()?;
            fs::write(reservation.path.join("artifact"), b"payload").checked()?;
            reservation.close(true, None).checked()?;
            let expected = 7_u64
                .strict_add(fs::metadata(&reservation.index).checked()?.len())
                .strict_add(fs::metadata(reservation.index.with_extension("files")).checked()?.len());
            check_eq!(reservation.record.get("bytes").and_then(Value::as_u64), Some(expected));
            all.push(reservation);
        }
        check!(reserve(&repo).err().checked()?.contains("quota"));
        for plan in prepare(&repo, &request(&[all.first().checked()?])?, &BTreeSet::new()).checked()? {
            plan.remove().checked()?;
        }
        let next = reserve(&repo).checked()?;
        check_eq!(list(&repo, &BTreeSet::new()).checked()?.attempts.len(), 16);
        drop((next, all));
        cleanup_fixture(repo)?;
        Ok(())
    }
    #[test]
    /// Unindexed legacy directories block reservation and remain untouched.
    ///
    /// # Errors
    /// Return an error if unindexed legacy files are admitted or removed.
    fn unknown_legacy_storage_is_never_adopted() -> Result<(), String> {
        let repo = fixture()?;
        fs::create_dir_all(repo.join("target/studio-helper/attempts/legacy")).checked()?;
        check!(reserve(&repo).is_err());
        check!(repo.join("target/studio-helper/attempts/legacy").exists());
        cleanup_fixture(repo)?;
        Ok(())
    }
}

#[cfg(test)]
#[cfg(windows)]
/// Interrupted metadata publication must preserve committed evidence and block further admission.
mod publication_failure_tests {
    use std::env::temp_dir;
    use std::process::id;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::{BTreeSet, create_exclusive, fs, json, list, publish, reserve};
    use crate::fixture_checks::{Checked as _, check, check_eq};

    #[test]
    /// An existing partial pending file is neither overwritten nor adopted; listing and reservation reject the store.
    ///
    /// # Errors
    /// Return a failure if pending evidence is altered or listing succeeds.
    fn interrupted_metadata_publication_preserves_committed_file_and_quarantines_storage() -> Result<(), String> {
        let repo = temp_dir().join(format!(
            "studio-publication-{}-{}",
            id(),
            SystemTime::now().duration_since(UNIX_EPOCH).checked()?.as_nanos()
        ));
        create_exclusive(&repo).checked()?;
        let mut reservation = reserve(&repo).checked()?;
        reservation.close(false, None).checked()?;
        let committed = fs::read(&reservation.index).checked()?;
        let pending = reservation.index.with_extension("pending");
        fs::write(&pending, b"{\"schema\":").checked()?;
        check!(publish(&reservation.index, &json!({"schema":1_u8,"state":"artifact"})).is_err());
        check_eq!(fs::read(&reservation.index).checked()?, committed);
        check_eq!(fs::read(&pending).checked()?, b"{\"schema\":");
        check!(list(&repo, &BTreeSet::new()).is_err());
        check!(reserve(&repo).is_err());
        check!(reservation.path.exists());
        drop(reservation);
        check!(repo.starts_with(temp_dir()));
        check!(
            repo.file_name()
                .checked()?
                .to_str()
                .checked()?
                .starts_with("studio-publication-")
        );
        fs::remove_dir_all(repo).checked()?;
        Ok(())
    }
}
