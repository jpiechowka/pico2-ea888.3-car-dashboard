//! Explicit removal of selected local flash observations, never device state.
use core::slice::from_ref;
use std::fs;
use std::path::Path;

use dashboard_helper_protocol::{AttemptId, JobId};

use super::file_locks::{DeleteFile, ancestors};
use super::flash_intent::{MAX_ATTEMPT_FILES, MAX_RECORD, Published, record_name, root};
/// Remove only local records for `attempt` below `repo`'s helper flash-attempt root.
///
/// Returns `Ok(())` after held-handle removal of all recognized members and the empty
/// directory. Preflights at most 16 files named 0–7 `.json`/`.pending`, bounded to
/// 65,536 bytes; each published record must pass the complete historical decoder. Preflight failure
/// removes nothing; later disposition errors can leave a partially removed attempt.
/// This Windows-only path never writes a device or recursively deletes unknown files.
///
/// # Errors
/// Reject changed or malformed evidence before removal. Report the first failed handle deletion.
///
/// Even a later malformed observation protects earlier files and pending evidence. See
/// [`preflight_preserves_every_member_on_bad_exit_or_changed_request`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/flash_cleanup.rs).
pub(super) fn remove(
    repo: &Path,
    attempt: &AttemptId,
) -> Result<(), String> {
    let parent = root(repo);
    let job = JobId::new(attempt.as_str()).map_err(|error| error.to_string())?;
    let mut history = Published::default();
    let directory = parent.join(attempt.as_str());
    // Hold ancestors against relocation; held_directory below pins the selected directory.
    let _parents = ancestors(from_ref(&directory))?;
    let held_directory = DeleteFile::directory(&directory)?;
    let entries = fs::read_dir(&directory)
        .map_err(|error| error.to_string())?
        .take(MAX_ATTEMPT_FILES + 1)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    if entries.len() > MAX_ATTEMPT_FILES {
        return Err("Unexpected flash record count; nothing removed".into());
    }
    let mut files = Vec::new();
    for entry in entries {
        let filename = entry.file_name();
        let name = filename.to_str().ok_or("Invalid flash record name")?;
        let (generation, published) = record_name(name).ok_or("Unexpected flash record member; nothing removed")?;
        let file = DeleteFile::open(&entry.path())?;
        if file.len()? > u64::try_from(MAX_RECORD).map_err(|_overflow| "Flash record bound")? {
            return Err("Oversized flash record; nothing removed".into());
        }
        // Pending files can be partial after interruption. Published identities must match.
        if published {
            let _observation = history.decode(&file.bytes()?, &job, generation)?;
        }
        files.push(file);
    }
    // All members are preflighted and held before the first deletion. No recursion.
    for file in files {
        file.remove()?;
    }
    // Empty-directory disposition also targets the original held identity.
    held_directory.remove()
}

#[cfg(test)]
#[cfg(windows)]
/// Local deletion preflight/ownership regressions; no connected device is accessed.
mod tests {
    use core::sync::atomic::{AtomicUsize, Ordering};
    use std::env::temp_dir;
    use std::path::PathBuf;
    use std::process;
    use std::time::{SystemTime, UNIX_EPOCH};

    use serde_json::{Value, from_slice, json, to_vec};

    use super::super::file_locks::{create_exclusive, read_file};
    use super::super::flash_intent::history;
    use super::{AttemptId, fs, remove, root};
    use crate::fixture_checks::{Checked as _, check, check_eq};

    /// Returns an isolated temporary repository, attempt ID and directory containing
    /// one real frozen legacy record. Tests own temporary directory cleanup.
    ///
    /// # Errors
    /// Return clock, identity, directory or fixture write failures.
    fn fixture() -> Result<(PathBuf, AttemptId, PathBuf), String> {
        /// Distinguish parallel fixtures even when wall-clock readings coincide.
        static NEXT: AtomicUsize = AtomicUsize::new(0);

        let repo = temp_dir().join(format!(
            "studio-cleanup-{}-{}-{}",
            process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
            SystemTime::now().duration_since(UNIX_EPOCH).checked()?.as_nanos()
        ));
        let id = AttemptId::new("f".repeat(32)).checked()?;
        create_exclusive(&repo).checked()?;
        let dir = root(&repo).join(id.as_str());
        fs::create_dir_all(&dir).checked()?;
        fs::write(
            dir.join("0.json"),
            include_bytes!("../../tests/fixtures/flash-journal-v1-pico2.json"),
        )
        .checked()?;
        Ok((repo, id, dir))
    }
    #[test]
    /// An identity-only JSON object cannot authorize removing an attempt.
    ///
    /// # Errors
    /// Return fixture failures or unexpected admission of incomplete evidence.
    fn minimal_identity_cannot_authorize_cleanup() -> Result<(), String> {
        let (repo, id, dir) = fixture()?;
        let path = dir.join("0.json");
        fs::write(&path, to_vec(&json!({"schema_version":1_u8,"job_id":id})).checked()?).checked()?;
        let removed = remove(&repo, &id);
        let preserved = path.exists();
        cleanup(repo)?;
        check!(removed.is_err() && preserved);
        Ok(())
    }
    #[test]
    /// Assert explicit cleanup removes the chosen attempt while preserving its neighbor.
    ///
    /// # Errors
    /// Return fixture failures or unexpected changes to selected or protected files.
    fn removes_only_selected_members_and_releases_capacity() -> Result<(), String> {
        let (repo, id, dir) = fixture()?;
        let neighbor = dir.parent().checked()?.join("b".repeat(32));
        create_exclusive(&neighbor).checked()?;
        fs::write(neighbor.join("0.pending"), b"keep").checked()?;
        fs::write(dir.join("1.pending"), b"partial crash record").checked()?;
        remove(&repo, &id).checked()?;
        check!(!dir.exists());
        check_eq!(fs::read(neighbor.join("0.pending")).checked()?, b"keep");
        check_eq!(fs::read_dir(neighbor.parent().checked()?).checked()?.count(), 1);
        cleanup(repo)?;
        Ok(())
    }
    #[test]
    /// Assert unknown files and mismatched JSON block deletion before any member is lost.
    ///
    /// # Errors
    /// Return fixture failures or unexpected changes to selected or protected files.
    fn refuses_unknown_member_or_mismatched_identity_before_any_delete() -> Result<(), String> {
        let (repo, id, dir) = fixture()?;
        fs::write(dir.join("notes.txt"), b"owned by user").checked()?;
        check!(remove(&repo, &id).is_err());
        check!(dir.join("0.json").exists());
        fs::remove_file(dir.join("notes.txt")).checked()?;
        fs::write(dir.join("1.json"), br#"{"schema_version":1,"job_id":"other"}"#).checked()?;
        check!(remove(&repo, &id).is_err());
        check!(dir.join("0.json").exists());
        cleanup(repo)?;
        Ok(())
    }
    #[test]
    /// Assert an active read lease prevents cleanup until its handle is released.
    ///
    /// # Errors
    /// Return fixture failures or unexpected changes to selected or protected files.
    fn held_record_prevents_cleanup_without_losing_data() -> Result<(), String> {
        let (repo, id, dir) = fixture()?;
        let held = read_file(&dir.join("0.json")).checked()?;
        check!(remove(&repo, &id).is_err());
        check!(dir.join("0.json").exists());
        drop(held);
        remove(&repo, &id).checked()?;
        cleanup(repo)?;
        Ok(())
    }

    /// Remove test-owned `repo` under the temporary cleanup prefix.
    ///
    /// # Errors
    /// Return a fixture mismatch or a failed removal.
    fn cleanup(repo: PathBuf) -> Result<(), String> {
        check!(repo.starts_with(temp_dir()));
        check!(
            repo.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("studio-cleanup-"))
        );
        fs::remove_dir_all(repo).checked()
    }

    /// The history reader and cleanup preflight reject the same malformed
    /// second generation, preserving prior records and a torn pending file.
    ///
    /// # Errors
    /// Return a validation mismatch, partial removal or an I/O failure.
    #[test]
    fn preflight_preserves_every_member_on_bad_exit_or_changed_request() -> Result<(), String> {
        let (repo, id, dir) = fixture()?;
        let first = fs::read(dir.join("0.json")).checked()?;
        let original: Value = from_slice(&first).checked()?;
        let pending = dir.join("2.pending");
        fs::write(&pending, b"{torn").checked()?;
        let second = dir.join("1.json");
        for (field, change) in [
            ("/interpreted_exit", json!(0_i32)),
            ("/raw_exit", json!(1_i32)),
            ("/request/editor_revision", json!(7_u8)),
            ("/request/board_acknowledgement/board", json!("genuine_pico2_w")),
            ("/hardware_qualified", json!(true)),
            ("/running_firmware_observed", json!(true)),
            ("/generation", json!(0_u8)),
        ] {
            let mut record = original.clone();
            *record.get_mut("generation").checked()? = json!(1_u8);
            *record.pointer_mut(field).checked()? = change;
            let encoded = to_vec(&record).checked()?;
            fs::write(&second, &encoded).checked()?;
            check!(history(&repo).is_err(), "recovery accepted {field}");
            check!(remove(&repo, &id).is_err(), "cleanup accepted {field}");
            check_eq!(fs::read(dir.join("0.json")).checked()?, first);
            check_eq!(fs::read(&second).checked()?, encoded);
            check_eq!(fs::read(&pending).checked()?, b"{torn");
        }
        fs::remove_file(second).checked()?;
        remove(&repo, &id)?;
        check!(!dir.exists(), "legacy record and pending file must remain removable");
        cleanup(repo)
    }
}
