//! Retain Windows deny-write/delete files and deny-delete ancestor directories.
//! Sharing flags follow [`OpenOptionsExt`](https://doc.rust-lang.org/std/os/windows/fs/trait.OpenOptionsExt.html)
//! and [CreateFileW](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-createfilew).
use alloc::collections::BTreeSet;
#[cfg(windows)]
use std::fs::OpenOptions;
use std::fs::{self, DirBuilder, File};
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
#[cfg(windows)]
use std::{
    io::Error,
    os::windows::{
        fs::{MetadataExt as _, OpenOptionsExt as _},
        io::AsRawHandle as _,
    },
};

#[cfg(windows)]
use windows_sys::Win32::{
    Foundation::GENERIC_READ,
    Storage::FileSystem::{
        DELETE,
        FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_READ_ATTRIBUTES,
        FILE_SHARE_READ,
        FILE_SHARE_WRITE,
    },
};
/// Returns a read handle for `path`, rejecting a final symlink/reparse point first.
///
/// Windows permits other readers but denies write/delete sharing until drop;
/// non-Windows only performs the preliminary link check and ordinary open.
/// Errors are metadata/open diagnostics. Callers retain ancestor handles separately.
///
/// # Errors
/// Reject inaccessible files, links and Windows handles of the wrong type.
///
/// Holding the artifact blocks replacement. See
/// [`held_file_and_parent_reject_overwrite_and_relocation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/file_locks.rs).
pub(super) fn read_file(path: &Path) -> Result<File, String> {
    reject_reparse(path)?;
    #[cfg(windows)]
    {
        let file = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .map_err(|error| error.to_string())?;
        let opened = file.metadata().map_err(|error| error.to_string())?;
        if !opened.is_file() || opened.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err("Not a regular held file".into());
        }
        Ok(file)
    }
    #[cfg(not(windows))]
    {
        File::open(path).map_err(|error| error.to_string())
    }
}
/// Returns `Ok(())` if `path` metadata is neither a symlink nor Windows reparse point.
///
/// Reports missing/inaccessible metadata or link rejection; this pathname check
/// alone does not pin identity against replacement between check and open.
///
/// # Errors
/// Reject missing metadata and symbolic or reparse links.
///
/// The ordinary temporary artifact is admitted for reading. See
/// [`held_file_and_parent_reject_overwrite_and_relocation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/file_locks.rs).
fn reject_reparse(path: &Path) -> Result<(), String> {
    let metadata = fs::symlink_metadata(path).map_err(|error| error.to_string())?;
    if metadata.file_type().is_symlink() {
        return Err("Symbolic link not admitted".into());
    }
    #[cfg(windows)]
    {
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err("Reparse point not admitted".into());
        }
    }
    Ok(())
}
/// Returns held, deduplicated ancestor-directory handles for `paths`, excluding
/// each supplied path itself.
///
/// Windows handles permit read/write but deny deletion;
/// drop releases them. Metadata/open errors release any partially acquired handles.
/// On non-Windows, validates ancestor links then returns an empty vector with no locks.
///
/// # Errors
/// Return the first rejected path or unavailable handle.
///
/// The retained parent resists relocation. See
/// [`held_file_and_parent_reject_overwrite_and_relocation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/file_locks.rs).
pub(super) fn ancestors(paths: &[PathBuf]) -> Result<Vec<File>, String> {
    let mut parents = BTreeSet::new();
    for path in paths {
        parents.extend(path.ancestors().skip(1).map(Path::to_path_buf));
    }
    #[cfg(windows)]
    let mut files = Vec::new();
    #[cfg(not(windows))]
    let files = Vec::new();
    for parent in parents {
        #[cfg(not(windows))]
        reject_reparse(&parent)?;
        #[cfg(windows)]
        files.push(directory_file(&parent)?);
    }
    Ok(files)
}

/// A selected regular file or directory retained with DELETE access; deletion targets
/// this handle, not a subsequently resolved path. Construction is Windows-only.
pub(super) struct DeleteFile(
    /// Owned read/delete handle, denying concurrent write/delete sharing.
    File,
);
impl DeleteFile {
    /// Returns a held regular file for `path`; rejects links, wrong types and open errors.
    /// Non-Windows returns unsupported. Opening does not delete the file.
    ///
    /// # Errors
    /// Reject non-files, links, sharing conflicts and unsupported hosts.
    ///
    /// A retained reader prevents admission for deletion. See
    /// [`preflight_all_refuses_unknown_members_replacements_readers_and_protected`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/build_storage.rs).
    pub(super) fn open(path: &Path) -> Result<Self, String> { Self::open_kind(path, false) }

    /// Returns a held directory for `path`, rejecting links/wrong types/open errors.
    /// Non-Windows returns unsupported. Removal later requires an empty directory.
    ///
    /// # Errors
    /// Reject non-directories, links, sharing conflicts and unsupported hosts.
    ///
    /// The attempt root is opened before pruning scratch. See
    /// [`failure_disposes_generated_source_retains_diagnostics_and_frees_explicitly`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/build_storage.rs).
    pub(super) fn directory(path: &Path) -> Result<Self, String> { Self::open_kind(path, true) }

    /// Open `path` without traversing its final reparse point and validate handle
    /// metadata against `directory`.
    ///
    /// Returns owned deletion capability or a platform,
    /// metadata/type/sharing error. Ancestor pinning remains the caller's responsibility.
    ///
    /// # Errors
    /// Reject a type mismatch or a missing, shared or linked object.
    ///
    /// A conflicting reader aborts the whole batch. See
    /// [`preflight_all_refuses_unknown_members_replacements_readers_and_protected`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/build_storage.rs).
    fn open_kind(
        path: &Path,
        #[cfg(windows)] directory: bool,
        #[cfg(not(windows))] _: bool,
    ) -> Result<Self, String> {
        reject_reparse(path)?;
        #[cfg(windows)]
        {
            let file = OpenOptions::new()
                .access_mode(GENERIC_READ | DELETE)
                .share_mode(FILE_SHARE_READ)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
                .open(path)
                .map_err(|error| error.to_string())?;
            let metadata = file.metadata().map_err(|error| error.to_string())?;
            if metadata.is_dir() != directory
                || (!directory && !metadata.is_file())
                || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
            {
                return Err("Cleanup accepts regular files only".into());
            }
            Ok(Self(file))
        }
        #[cfg(not(windows))]
        {
            Err("Native cleanup requires Windows".into())
        }
    }

    /// Returns the held volume/file identity or its OS query failure.
    ///
    /// # Errors
    /// Report a failed handle query or unsupported platform.
    ///
    /// A same-size replacement has a different identity. See
    /// [`preflight_all_refuses_unknown_members_replacements_readers_and_protected`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/build_storage.rs).
    pub(super) fn identity(&self) -> Result<String, String> { file_identity(&self.0) }

    /// Returns held-file length in bytes, or the metadata query error.
    ///
    /// # Errors
    /// Report unavailable file metadata.
    ///
    /// Both metadata lengths enter the retained charge. See
    /// [`altered_record_charge_blocks_cleanup`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/build_storage.rs).
    pub(super) fn len(&self) -> Result<u64, String> {
        self.0
            .metadata()
            .map(|metadata| metadata.len())
            .map_err(|error| error.to_string())
    }

    /// Returns at most 65,536 bytes from the current file cursor, advancing it.
    /// Propagates read errors or rejects excess bytes; does not rewind for a second read.
    ///
    /// # Errors
    /// Reject a failed read or a record beyond 64 KiB.
    ///
    /// A rejected sentinel leaves the original manifest readable. See
    /// [`sentinel_overflow_leaves_the_cursor_untouched`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/file_locks.rs).
    pub(super) fn bytes(&self) -> Result<Vec<u8>, String> { self.bytes_bounded(0x0001_0000) }

    /// Returns bytes from the held handle's current cursor up to `limit`, advancing
    /// it even on error. Reads at most `limit + 1` to detect excess; errors report
    /// read failure or oversized records. Internal callers must keep `limit` below
    /// `usize::MAX` to leave space for the sentinel.
    ///
    /// # Errors
    /// Reject an unrepresentable bound, read failure or oversized record.
    ///
    /// The maximum input limit is rejected before a read. See
    /// [`sentinel_overflow_leaves_the_cursor_untouched`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/file_locks.rs).
    pub(super) fn bytes_bounded(
        &self,
        limit: usize,
    ) -> Result<Vec<u8>, String> {
        read_bounded(&self.0, limit, "Flash record bound")
    }

    /// Mark the held object for deletion and release this handle; returns `Ok(())`
    /// when Windows accepted disposition, or its OS error.
    ///
    /// A directory must be empty;
    /// other handles can defer final deletion. Non-Windows is unsupported.
    /// Uses [handle disposition](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-setfileinformationbyhandle).
    ///
    /// # Errors
    /// Report a refused deletion or unsupported host.
    ///
    /// Only the selected closed attempt disappears. See
    /// [`failure_disposes_generated_source_retains_diagnostics_and_frees_explicitly`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/build_storage.rs).
    pub(super) fn remove(self) -> Result<(), String> {
        #[cfg(windows)]
        {
            use windows_sys::Win32::Storage::FileSystem::{
                FILE_DISPOSITION_INFO,
                FileDispositionInfo,
                SetFileInformationByHandle,
            };
            // FILE_DISPOSITION_INFO uses a one-byte Windows BOOLEAN.
            let info = FILE_DISPOSITION_INFO { DeleteFile: 1_u8 };
            // SAFETY: self owns a live DELETE-capable handle; the matching structure
            // and byte size remain valid throughout this synchronous Win32 call.
            if unsafe {
                SetFileInformationByHandle(
                    self.0.as_raw_handle(),
                    FileDispositionInfo,
                    (&raw const info).cast(),
                    u32::try_from(size_of_val(&info)).map_err(|_size| "Disposition structure too large")?,
                )
            } == 0
            {
                return Err(Error::last_os_error().to_string());
            }
            Ok(())
        }
        #[cfg(not(windows))]
        {
            // Release the owned file without making a pathname-based deletion attempt.
            drop(self);
            Err("Native cleanup requires Windows".into())
        }
    }
}

/// Stable volume/file identity from a held handle, not a pathname or modification time.
///
/// Returns fixed-width hexadecimal volume serial and file index for `file`, or an
/// OS query error. Non-Windows returns unsupported; identity is not a content hash.
///
/// # Errors
/// Report an OS query failure or unsupported host.
///
/// A same-size file replacement invalidates the plan. See
/// [`preflight_all_refuses_unknown_members_replacements_readers_and_protected`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/build_storage.rs).
pub(super) fn file_identity(
    #[cfg(windows)] file: &File,
    #[cfg(not(windows))] _: &File,
) -> Result<String, String> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle};
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: file owns a live handle and info is writable for the synchronous call.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &raw mut info) } == 0 {
            return Err(Error::last_os_error().to_string());
        }
        Ok(format!(
            "{:08x}{:08x}{:08x}",
            info.dwVolumeSerialNumber, info.nFileIndexHigh, info.nFileIndexLow
        ))
    }
    #[cfg(not(windows))]
    {
        Err("Storage ownership requires Windows".into())
    }
}
/// Returns a checked directory identity for `path`, releasing its temporary handle
/// after the query. Propagates directory admission and identity errors.
///
/// # Errors
/// Report directory admission and identity failures.
///
/// Fresh reservations retain distinct attempt roots. See
/// [`artifact_count_and_exact_accounting_release_only_selected_capacity`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/build_storage.rs).
pub(super) fn directory_identity(path: &Path) -> Result<String, String> { file_identity(&directory_file(path)?) }
/// Returns a Windows directory handle for `path`, denying delete sharing while held.
///
/// Rejects links/reparse points using both pathname and opened-handle metadata,
/// wrong types and OS failures. Non-Windows returns unsupported.
///
/// # Errors
/// Reject inaccessible, linked or non-directory paths and unsupported hosts.
///
/// The temporary parent stays locked during file use. See
/// [`held_file_and_parent_reject_overwrite_and_relocation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/file_locks.rs).
pub(super) fn directory_file(
    #[cfg(windows)] path: &Path,
    #[cfg(not(windows))] _: &Path,
) -> Result<File, String> {
    #[cfg(windows)]
    {
        reject_reparse(path)?;
        let file = OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .map_err(|error| error.to_string())?;

        let meta = file.metadata().map_err(|error| error.to_string())?;
        if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err("Directory identity is not a regular directory".into());
        }
        Ok(file)
    }
    #[cfg(not(windows))]
    {
        Err("Storage ownership requires Windows".into())
    }
}

/// Read at most `limit` bytes from the current cursor of `file`, using `bound`
/// for a rejected length. Return the bytes and advance by at most one extra byte.
///
/// # Errors
/// Reject an unrepresentable sentinel before reading. Report I/O or size failures.
///
/// An invalid length must leave the cursor untouched. See
/// [`sentinel_overflow_leaves_the_cursor_untouched`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/file_locks.rs).
pub(super) fn read_bounded(
    file: &File,
    limit: usize,
    bound: &str,
) -> Result<Vec<u8>, String> {
    let probe = limit
        .checked_add(1)
        .and_then(|size| u64::try_from(size).ok())
        .ok_or(bound)?;
    let mut bytes = Vec::new();
    if file
        .take(probe)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?
        > limit
    {
        return Err(bound.to_owned());
    }
    Ok(bytes)
}

/// Reserve exactly one new directory at `path` under an existing parent.
/// Recursive creation would also accept an existing, possibly unowned directory.
///
/// # Errors
/// Return the filesystem error on an existing path or inaccessible parent.
///
/// The temporary root starts as a new directory. See
/// [`held_file_and_parent_reject_overwrite_and_relocation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/file_locks.rs).
pub(super) fn create_exclusive(path: &Path) -> io::Result<()> { DirBuilder::new().recursive(false).create(path) }
#[cfg(test)]
#[cfg(windows)]
/// Windows sharing regressions using isolated temporary files and directories.
mod tests {
    use core::slice::from_ref;
    use std::env::temp_dir;
    use std::fs::{self, File};
    use std::process::id;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::{DeleteFile, ancestors, create_exclusive, read_file};
    use crate::fixture_checks::{Checked as _, check, check_eq};

    /// The one-byte overflow probe must fit before the held cursor is touched.
    ///
    /// # Errors
    /// Return a fixture failure if the impossible limit reads any bytes.
    #[test]
    fn sentinel_overflow_leaves_the_cursor_untouched() -> Result<(), String> {
        let file = DeleteFile(File::open("Cargo.toml").checked()?);
        check!(file.bytes_bounded(usize::MAX).is_err());
        check_eq!(file.bytes()?, fs::read("Cargo.toml").checked()?);
        Ok(())
    }

    #[test]
    /// Assert held file/ancestor handles reject overwrite and directory relocation.
    ///
    /// # Errors
    /// Return the failing fixture operation or any unexpected write or relocation.
    fn held_file_and_parent_reject_overwrite_and_relocation() -> Result<(), String> {
        let root = temp_dir().join(format!(
            "studio-file-lock-{}-{}",
            id(),
            SystemTime::now().duration_since(UNIX_EPOCH).checked()?.as_nanos()
        ));
        create_exclusive(&root).checked()?;
        let file = root.join("artifact");
        fs::write(&file, b"immutable").checked()?;
        let parents = ancestors(from_ref(&file)).checked()?;
        let held = read_file(&file).checked()?;
        check!(fs::write(&file, b"replacement").is_err());
        check!(fs::rename(&root, root.with_extension("moved")).is_err());
        drop(held);
        drop(parents);
        check!(root.starts_with(temp_dir()));
        fs::remove_file(file).checked()?;
        fs::remove_dir(root).checked()?;
        Ok(())
    }
}

#[cfg(not(windows))]
#[cfg(test)]
mod portable_tests {
    //! Ordinary portable file reads confer no identity or deletion authority.
    use std::env::temp_dir;
    use std::fs;
    use std::process::id;

    use super::{DeleteFile, create_exclusive, directory_file, file_identity, read_file};
    use crate::fixture_checks::{Checked as _, check, check_eq};

    /// Return unit when a held regular file cannot supply a Windows identity or be disposed by path.
    ///
    /// # Errors
    /// Return unexpected platform admission, lost bytes or a fixture I/O failure.
    #[test]
    fn portable_reader_cannot_delete() -> Result<(), String> {
        let root = temp_dir().join(format!("studio-readonly-{}", id()));
        create_exclusive(&root).checked()?;
        let path = root.join("sample");
        fs::write(&path, b"kept").checked()?;
        let reader = read_file(&path)?;
        let identity = file_identity(&reader);
        let directory = directory_file(&root);
        let deletion = DeleteFile::open(&path);
        let disposal = DeleteFile(reader).remove();
        let retained = fs::read(&path).checked()?;
        fs::remove_file(path).checked()?;
        fs::remove_dir(root).checked()?;
        check!(identity.is_err() && directory.is_err());
        check!(deletion.is_err() && disposal.is_err());
        check_eq!(retained, b"kept");
        Ok(())
    }
}
