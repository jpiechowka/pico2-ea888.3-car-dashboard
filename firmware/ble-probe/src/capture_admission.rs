//! Capture-format policy layered over the opaque journal. The caller exclusively
//! owns storage across inspection and save; no other journal owner may interleave.
use dashboard_core::discovery::names::SavedIdentity;
use dashboard_core::discovery::{capture, capture_store as journal, capture_ui as ui};

#[derive(Debug)]
/// Journal failure or capture-format policy preventing admission.
pub(crate) enum Error<E> {
    /// Physical storage, journal integrity, generation or slot-bound failure.
    Journal(
        /// Original journal error, including the storage-specific cause.
        journal::Error<E>,
    ),
    /// At least one persisted copy uses an unknown journal or capture version.
    Unsupported,
    /// A supported capture is malformed or an input payload fails decoding.
    Corrupt,
    /// A save expected an empty slot but inspection found retained data.
    Changed,
}
#[derive(Clone, Copy)]
/// Inspection result covering both journal copies while the caller retains storage ownership.
pub(crate) struct Admission {
    /// UI state distinguishing readable-but-blocked, unsupported, corrupt and empty slots.
    slot: ui::Slot,
    /// Newest supported header-valid copy, which can remain readable when writes are blocked.
    selected: Option<journal::StoredCapture>,
    /// Either copy has an unknown journal schema or capture header version.
    unsupported: bool,
    /// A journal-valid copy contains a malformed supported capture header.
    malformed: bool,
    /// Both physical copies are entirely empty according to the journal scan.
    empty: bool,
}
impl Admission {
    /// Returns the directory state for the inspected copies without authorizing a replacement.
    pub(crate) const fn slot(&self) -> ui::Slot { self.slot }
}
/// Inspects both copies of `slot` through exclusive `storage`. Returns readable
/// metadata plus replacement policy; it validates capture headers, not full bodies.
///
/// Unknown inactive copies also block replacement. An exhausted generation remains readable.
/// No writes are issued.
///
/// # Errors
/// Returns journal errors or rejects a length the host cannot represent.
pub(crate) async fn inspect<S>(
    storage: &mut S,
    slot: u8,
) -> Result<Admission, Error<S::Error>>
where
    S: journal::Storage,
{
    let info = journal::inspect_slot(storage, slot).await.map_err(Error::Journal)?;
    let mut selected: Option<journal::StoredCapture> = None;
    let mut unsupported = false;
    let mut malformed = false;
    for &copy in info.copies() {
        match copy {
            Err(journal::CopyIssue::UnsupportedSchema(_)) => unsupported = true,
            Ok(meta) => {
                let mut prefix = [0; capture::HEADER_BYTES];
                let length = usize::try_from(meta.length).map_err(|_overflow| Error::Corrupt)?;
                let wanted = length.min(prefix.len());
                let header = prefix.get_mut(..wanted).ok_or(Error::Corrupt)?;
                journal::read_prefix(storage, meta, header)
                    .await
                    .map_err(Error::Journal)?;
                match capture::check_header(header, length) {
                    Ok(()) => {
                        if selected.is_none_or(|old| meta.generation > old.generation) {
                            selected = Some(meta);
                        }
                    }
                    Err(capture::CaptureError::Version) => unsupported = true,
                    Err(_) => malformed = true,
                }
            }
            _ => {}
        }
    }
    let empty = info.copies() == &[Err(journal::CopyIssue::Empty); 2];
    let state = match selected {
        Some(meta)
            if unsupported || malformed || info.selected().is_some_and(|newest| newest.generation == u64::MAX) =>
        {
            ui::Slot::SavedBlocked {
                generation: meta.generation,
            }
        }
        Some(meta) => {
            ui::Slot::Saved {
                generation: meta.generation,
            }
        }
        None if unsupported => ui::Slot::Unsupported,
        None if empty => ui::Slot::Empty,
        None => ui::Slot::Corrupt,
    };
    Ok(Admission {
        slot: state,
        selected,
        unsupported,
        malformed,
        empty,
    })
}

/// Selects the newest supported header-valid copy in `slot` and reads it into
/// `destination` via `storage`. Returns the selected copy metadata.
///
/// The caller must decode the full returned payload before use. An unknown sibling
/// does not hide a readable supported copy.
///
/// # Errors
/// Reports empty, unsupported or corrupt slots and journal failures. A failed
/// read can partially modify the destination without providing a usable payload.
pub(crate) async fn load<S>(
    storage: &mut S,
    slot: u8,
    destination: &mut [u8],
) -> Result<journal::StoredCapture, Error<S::Error>>
where
    S: journal::Storage,
{
    let admitted = inspect(storage, slot).await?;
    let selected = admitted.selected.ok_or(if admitted.unsupported {
        Error::Unsupported
    } else if admitted.empty {
        Error::Journal(journal::Error::Empty)
    } else {
        Error::Corrupt
    })?;
    journal::load_copy(storage, selected, destination)
        .await
        .map_err(Error::Journal)
}

/// Derive a directory label only after loading and fully decoding the selected
/// supported copy. The caller lends its existing payload buffer exclusively.
///
/// `storage` scans `slot`, `bytes` receives its selected payload, and `decoder`
/// validates the complete capture. Returns slot state and optional saved identity;
/// unsupported/corrupt data never supplies a label. Empty/unreadable selections
/// return their state with no identity.
///
/// # Errors
/// Reports storage failures and invalid or unsupported selected payloads.
/// Discard the scratch contents after a failed read or decode.
pub(crate) async fn directory_entry<S>(
    storage: &mut S,
    decoder: &mut capture::Decoder,
    slot: u8,
    bytes: &mut [u8],
) -> Result<(ui::Slot, Option<SavedIdentity>), Error<S::Error>>
where
    S: journal::Storage,
{
    let admitted = inspect(storage, slot).await?;
    let Some(selected) = admitted.selected else {
        return Ok((admitted.slot(), None));
    };
    let loaded = journal::load_copy(storage, selected, bytes)
        .await
        .map_err(Error::Journal)?;
    let length = usize::try_from(loaded.length).map_err(|_overflow| Error::Corrupt)?;
    let payload = bytes.get(..length).ok_or(Error::Corrupt)?;
    let view = decoder.decode(payload).map_err(|error| {
        if error == capture::CaptureError::Version {
            Error::Unsupported
        } else {
            Error::Corrupt
        }
    })?;
    Ok((admitted.slot(), Some(SavedIdentity::from_capture(&view))))
}

/// Reinspects both copies of `slot` in `storage`, fully validates `payload` with
/// `decoder`, then returns metadata for the committed/readback-verified copy.
///
/// `overwrite` permits replacing nonempty known data. Never cancel an active mutation.
///
/// # Errors
/// Rejects unknown schemas, malformed saved headers, invalid input and a nonempty
/// slot without overwrite permission. A journal failure can leave a torn inactive
/// copy while preserving the prior committed copy.
pub(crate) async fn save<S>(
    storage: &mut S,
    decoder: &mut capture::Decoder,
    slot: u8,
    payload: &[u8],
    overwrite: bool,
) -> Result<journal::StoredCapture, Error<S::Error>>
where
    S: journal::Storage,
{
    // Recheck both persisted copies immediately before entering the journal's
    // mutation path, including the inactive copy that the journal would erase.
    let admitted = inspect(storage, slot).await?;
    if admitted.unsupported {
        return Err(Error::Unsupported);
    }
    if admitted.malformed {
        return Err(Error::Corrupt);
    }
    if !overwrite && !admitted.empty {
        return Err(Error::Changed);
    }
    if decoder.decode(payload).is_err() {
        return Err(Error::Corrupt);
    }
    journal::save_slot(storage, slot, payload).await.map_err(Error::Journal)
}
