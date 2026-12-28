//! Publication of user-selected CLI outputs.
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write as _};
use std::path::Path;
use std::process;

/// Publish `bytes` at selected `path`; return write/sync/rename/cleanup errors.
///
/// Writes an exclusively created sibling and renames only after successful sync;
/// failures before rename retain the old destination. This is not crash-durable
/// directory metadata synchronization or a sandbox for attacker-controlled parents.
///
/// # Errors
///
/// Return a failed destination check, sibling write, flush, replacement or cleanup.
pub(super) fn publish(
    path: &Path,
    bytes: &[u8],
) -> io::Result<()> {
    publish_with(path, |file| file.write_all(bytes))
}

/// Invoke `write` on an owned sibling then replace `path`; return the first failure.
///
/// Reject existing symlinks/non-files/read-only outputs; try at most 32 exclusive
/// sibling names. Preserve destination permissions when present. A cleanup failure
/// reports the retained sibling path alongside the original error. No automatic retry
/// follows a write/rename failure; callbacks must not panic if cleanup is required.
///
/// # Errors
///
/// Propagate invalid metadata and I/O failures. Include the temporary name when cleanup fails.
fn publish_with<Writer>(
    path: &Path,
    write: Writer,
) -> io::Result<()>
where
    Writer: FnOnce(&mut File) -> io::Result<()>,
{
    use core::sync::atomic::{AtomicU64, Ordering};
    /// Best-effort unique suffix; exclusive creation, not this wrapping counter, prevents clobbering.
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let permissions = match fs::symlink_metadata(path) {
        Ok(meta) => {
            if !meta.is_file() || meta.file_type().is_symlink() || meta.permissions().readonly() {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Output must be a writable regular file",
                ));
            }
            Some(meta.permissions())
        }
        Err(failure) if failure.kind() == io::ErrorKind::NotFound => None,
        Err(failure) => return Err(failure),
    };
    let parent = path
        .parent()
        .filter(|directory| !directory.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    // Exclusive creation prevents a concurrent invocation or a preexisting file
    // from being truncated. Keep the sibling on the destination filesystem.
    let (temporary, mut file) = (0_u8..32)
        .find_map(|_| {
            let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
            let temporary = parent.join(format!(".dashboard-config-{}-{sequence}.tmp", process::id()));
            match OpenOptions::new().write(true).create_new(true).open(&temporary) {
                Ok(file) => Some(Ok((temporary, file))),
                Err(failure) if failure.kind() == io::ErrorKind::AlreadyExists => None,
                Err(failure) => Some(Err(failure)),
            }
        })
        .unwrap_or_else(|| {
            Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "Cannot reserve output temporary",
            ))
        })?;
    let result = (|| {
        if let Some(original) = permissions {
            file.set_permissions(original)?;
        }
        write(&mut file)?;
        file.sync_all()?;
        Ok(())
    })();
    drop(file);
    let publication = result.and_then(|()| fs::rename(&temporary, path));
    if let Err(error) = publication {
        // Only this invocation's exclusively created sibling is eligible here.
        if let Err(cleanup) = fs::remove_file(&temporary) {
            return Err(io::Error::other(format!(
                "{}; temporary retained at {}: {cleanup}",
                error,
                temporary.display()
            )));
        }
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    //! Inject partial-write and Windows sharing failures at the publication boundary.

    use std::env::temp_dir;
    use std::io::Write as _;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::{fs, io, process, publish_with};

    /// Check that a failed `result` retained `previous` bytes in `actual` without a temporary sibling.
    ///
    /// # Panics
    ///
    /// Unexpected publication, changed bytes or a directory `count` other than one fails the test.
    fn verify_failure(
        result: &io::Result<()>,
        actual: &[u8],
        previous: &[u8],
        count: usize,
    ) {
        assert!(result.is_err(), "write must fail");
        assert_eq!(actual, previous, "original bytes");
        assert_eq!(count, 1, "temporary sibling must be removed");
    }

    /// Return success when a partially written sibling leaves the old destination intact.
    ///
    /// # Errors
    ///
    /// Return clock, setup, read and cleanup failures.
    ///
    /// # Panics
    ///
    /// Unexpected publication, changed bytes or retained siblings fail the test.
    #[test]
    fn failed_write_preserves_existing_configuration() -> io::Result<()> {
        let dir = temp_dir().join(format!(
            "config-publication-{}-{}",
            process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(io::Error::other)?
                .as_nanos()
        ));
        fs::DirBuilder::new().create(&dir)?;
        let target = dir.join("r\u{e9}sum\u{e9} config.eav");
        fs::write(&target, b"previous configuration")?;
        let result = publish_with(&target, |file| {
            file.write_all(b"partial replacement")?;
            Err(io::Error::other("injected write failure"))
        });
        verify_failure(
            &result,
            &fs::read(&target)?,
            b"previous configuration",
            fs::read_dir(&dir)?.count(),
        );
        fs::remove_file(target)?;
        fs::remove_dir(dir)
    }

    /// Return success after sharing denial retains old output and an explicit retry succeeds.
    ///
    /// # Errors
    ///
    /// Return setup, retry, read and cleanup errors.
    ///
    /// # Panics
    ///
    /// Unexpected publication, changed bytes or retained siblings fail the test.
    #[cfg(windows)]
    #[test]
    fn denied_replace_keeps_original_then_explicit_retry_succeeds() -> io::Result<()> {
        use std::os::windows::fs::OpenOptionsExt as _;

        use super::{OpenOptions, publish};
        let dir = temp_dir().join(format!("config-publication-replace-{}", process::id()));
        fs::DirBuilder::new().create(&dir)?;
        let target = dir.join("configuration.eav");
        fs::write(&target, b"old")?;
        let held = OpenOptions::new().read(true).share_mode(1).open(&target)?;
        let result = publish(&target, b"replacement");
        verify_failure(&result, &fs::read(&target)?, b"old", fs::read_dir(&dir)?.count());
        drop(held);
        publish(&target, b"replacement")?;
        if fs::read(&target)? != b"replacement" {
            return Err(io::Error::other("retry did not publish replacement bytes"));
        }
        fs::remove_file(target)?;
        fs::remove_dir(dir)
    }
}
