//! Bounded raw collection evidence; no transport permits, decoding qualification or I/O.
//!
//! # Examples
//!
//! ```
//! use dashboard_core::discovery::collection::{Evidence, Update};
//! let mut evidence = Evidence::new(4);
//! assert!(
//!     evidence.apply(Update::Voltage {
//!         millivolts: 12_500,
//!         at_ms: 5
//!     }),
//!     "first report"
//! );
//! assert_eq!(
//!     evidence.summary().adapter_mv,
//!     Some(12_500),
//!     "adapter millivolts"
//! );
//! assert!(!evidence.successful(), "no diagnostic replies yet");
//! ```
use core::fmt;

use super::Payload;
use crate::ble::canyonero::CleanupOutcome;
use crate::ble::canyonero::collection::{
    Command,
    Error,
    EvidenceKind,
    ReadStatus,
    SendState,
    Submission,
    matches_close,
};
use crate::ble::canyonero::reads::{ReadId, Reply};
use crate::ble::canyonero::trace::{Step, Trace};

/// Counts of actual DID attempts and fully retained replies for live and saved evidence.
pub mod counts;

/// Maximum retained complete UDS response including its three-byte service/DID prefix.
pub const RAW_MAX: usize = 67;

/// Small capture metadata; raw responses remain separately borrowed records.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::collection::{Evidence, Summary};
/// let summary: Summary = *Evidence::new(7).summary();
/// assert_eq!(summary.adapter_mv, None, "no voltage observation");
/// assert!(!summary.valid(6), "cannot precede the start");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Summary {
    /// Collection authorization observation in boot-relative milliseconds.
    pub started_at_ms: u64,
    /// Latest nonreversing update in boot-relative milliseconds.
    pub updated_at_ms: u64,
    /// Terminal observation in boot-relative milliseconds, absent while active.
    pub ended_at_ms: Option<u64>,
    /// Adapter-reported supply in millivolts, not ECU or battery-post voltage.
    pub adapter_mv: Option<u16>,
    /// Fresh OPEN handle observation, not a reusable saved capability.
    pub handle: Option<u8>,
    /// The fixed arbitration configuration received its expected acknowledgment.
    pub configured: bool,
    /// Matching final CLOSE received; physical cleanup is recorded separately.
    pub completed: bool,
    /// First terminal failure, without erasing submission uncertainty.
    /// Transport failures require a frozen v7 trace.
    pub fault: Option<Error>,
    /// Actual final connection-cleanup outcome; Pending while unfinished.
    pub cleanup: CleanupOutcome,
    /// Last command submission including partial/unknown local write outcome.
    pub last_submission: Option<Submission>,
    /// Meaning of latest terminal raw prefix, absent before explicit publication.
    pub terminal_kind: Option<EvidenceKind>,
    /// Announced terminal prefix length in bytes, at most 245; not a full wire transcript.
    pub terminal_len: u16,
    /// Frozen transport diagnostics, absent until published and in all pre-v7 captures.
    pub trace: Option<Trace>,
}

/// Borrowed row, independent of standard GATT read records; bytes never become live measurements.
///
/// # Examples
///
/// ```
/// use dashboard_core::ble::canyonero::reads::ReadId;
/// use dashboard_core::discovery::collection::RowRef;
/// let row = RowRef::new(
///     ReadId::ActiveSession,
///     [Some(0), None, None],
///     None,
///     0,
///     0,
///     &[],
/// );
/// assert_eq!(row.attempted_at_ms(), Some(0), "attempt at boot");
/// assert_eq!(row.submitted_at_ms(), None, "no write confirmation");
/// ```
#[derive(Clone, Copy, Debug)]
pub struct RowRef<'evidence> {
    /// Exact closed manifest entry; the capture also checks canonical ordering.
    id: ReadId,
    /// Attempt, local submission and reply times in boot-relative milliseconds.
    /// Absent slots contain zero; presence is independent of every stored value.
    times: [u64; 3],
    /// Low three bits record timestamp presence in `times` order; other bits are zero.
    time_flags: u8,
    /// Correlated raw result, absent before a complete transport response.
    status: Option<ReadStatus>,
    /// Accepted pending NRC78 count for this request, from zero through three.
    pending: u8,
    /// Full UDS response length announced before chunks, at most 67.
    declared_len: u8,
    /// Exact retained UDS prefix; shorter than `declared_len` explicitly means incomplete evidence.
    raw: &'evidence [u8],
}

/// One bounded row; compact timestamps use explicit presence flags instead of sentinel zero.
///
/// # Examples
///
/// ```
/// use dashboard_core::ble::canyonero::reads::ReadId;
/// use dashboard_core::discovery::collection::Row;
/// let empty = Row::EMPTY;
/// let first = empty.view(ReadId::ActiveSession);
/// assert_eq!(first.status(), None, "no response");
/// assert!(first.raw().is_empty(), "no measurement bytes");
/// ```
#[derive(Clone, Copy, Debug)]
pub struct Row {
    /// Attempt, submission and result times in boot-relative milliseconds.
    times: [u64; 3],
    /// Presence flags for attempt and submission; result presence follows status.
    flags: u8,
    /// Correlated result before raw publication, absent while pending/unattempted.
    status: Option<ReadStatus>,
    /// Accepted NRC78 count, no more than three.
    pending: u8,
    /// Announced complete application length, at most 67.
    declared_len: u8,
    /// Initialized raw prefix length, never larger than `declared_len`.
    raw_len: u8,
    /// Exact UDS response prefix, never sanitized or decoded in place.
    raw: [u8; RAW_MAX],
}
impl Row {
    /// Unattempted row with no timestamps, measurements or authority to acquire data.
    pub const EMPTY: Self = Self {
        times: [0; 3],
        flags: 0,
        status: None,
        pending: 0,
        declared_len: 0,
        raw_len: 0,
        raw: [0; RAW_MAX],
    };

    /// Returns a small borrowed view labelled by owning manifest `id`; performs no read.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ble::canyonero::reads::ReadId;
    /// use dashboard_core::discovery::collection::Row;
    /// let row = Row::EMPTY;
    /// let view = row.view(ReadId::OdxIdentifier);
    /// assert_eq!(
    ///     view.id(),
    ///     ReadId::OdxIdentifier,
    ///     "caller selects the manifest identity"
    /// );
    /// assert_eq!(view.attempted_at_ms(), None, "no traffic");
    /// ```
    #[must_use = "Inspect the row and its retained reply bytes."]
    #[inline]
    pub fn view(
        &self,
        id: ReadId,
    ) -> RowRef<'_> {
        RowRef {
            id,
            times: self.times,
            time_flags: self.flags | (u8::from(self.status.is_some()) << 2),
            status: self.status,
            pending: self.pending,
            declared_len: self.declared_len,
            raw: self.raw.get(..usize::from(self.raw_len)).unwrap_or_default(),
        }
    }
}

/// Small copied cross-core events; no whole evidence array is placed on an event queue.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::collection::{Evidence, Update};
/// let mut evidence = Evidence::new(3);
/// let opened = Update::Opened {
///     handle: 1,
///     at_ms: 4,
/// };
/// assert!(!evidence.apply(opened), "missing adapter voltage");
/// assert_eq!(evidence.summary().handle, None, "no handle admitted");
/// ```
#[derive(Clone, Copy, Debug)]
pub enum Update {
    /// Initialize exactly once before any collection command can be submitted.
    Start {
        /// Boot-relative authorization time in milliseconds.
        at_ms: u64,
    },
    /// Adapter-local supply reply, not a vehicle measurement.
    Voltage {
        /// Raw millivolts from the adapter.
        millivolts: u16,
        /// Boot-relative reply time.
        at_ms: u64,
    },
    /// Fresh channel-open acknowledgment.
    Opened {
        /// Fresh channel handle; saved handles grant no authority.
        handle: u8,
        /// Boot-relative reply time.
        at_ms: u64,
    },
    /// Exact fixed arbitration acknowledgment.
    Configured {
        /// Boot-relative acknowledgment time.
        at_ms: u64,
    },
    /// Writer is about to start one read; effects may remain unknown if interrupted.
    Attempt {
        /// Compiled read identity.
        id: ReadId,
        /// Boot-relative attempt time.
        at_ms: u64,
    },
    /// Full read SDU locally submitted, without claiming adapter/CAN delivery.
    Submitted {
        /// Compiled read identity.
        id: ReadId,
        /// Boot-relative local completion time.
        at_ms: u64,
    },
    /// Announce a terminal row before publishing its raw bytes in ordered chunks.
    RowHeader {
        /// Compiled read identity.
        id: ReadId,
        /// Boot-relative complete-response time.
        at_ms: u64,
        /// Raw protocol result, never decoded validity.
        status: ReadStatus,
        /// Complete application response length in 1..=67.
        length: u8,
        /// Accepted NRC78 count in 0..=3.
        pending: u8,
    },
    /// Append one exact contiguous raw response prefix fragment.
    Chunk {
        /// Compiled read identity.
        id: ReadId,
        /// Required current prefix length, in 0..=66.
        offset: u8,
        /// One through 64 bytes; truncated chunks are rejected.
        bytes: Payload<64>,
    },
    /// Announces the latest bounded envelope/diagnostic prefix before final cleanup publication.
    TerminalHeader {
        /// Prefix provenance; no interpretation as a complete transcript.
        kind: EvidenceKind,
        /// Prefix length in 0..=245, or 0..=67 for a diagnostic payload.
        length: u16,
    },
    /// Appends exact contiguous terminal prefix bytes before End.
    TerminalChunk {
        /// Required current prefix offset in bytes.
        offset: u16,
        /// One through 64 untruncated bytes.
        bytes: Payload<64>,
    },
    /// Freezes diagnostics once after the last evidence bytes. Only End may follow.
    Trace(
        /// Entire bounded observation for this operation. It grants no command authority.
        Trace,
    ),
    /// Terminal collection/cleanup observation; never grants live measurement validity.
    End {
        /// Boot-relative final observation time.
        at_ms: u64,
        /// True only after matching final CLOSE acknowledgment.
        completed: bool,
        /// First terminal protocol failure, if any.
        fault: Option<Error>,
        /// Final cleanup must not remain Pending.
        cleanup: CleanupOutcome,
        /// Latest command submission, including unknown partial effects.
        last_submission: Option<Submission>,
    },
}

/// Optional evidence in one resident allocation; activation never moves the full row array.
/// Borrowing accessors preserve absent/present semantics for renderers and capture serializers.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::collection::Storage;
/// let mut storage = Storage::new();
/// assert!(storage.start(10), "vacant slot");
/// assert!(
///     !storage.start(11),
///     "live observations must survive duplicate starts"
/// );
/// assert_eq!(
///     storage.as_ref().map(|value| value.summary().started_at_ms),
///     Some(10),
///     "original start"
/// );
/// ```
pub struct Storage {
    /// Whether an explicit Start has initialized the resident evidence for this inspection.
    active: bool,
    /// Resident capacity with no initialized rows while inactive; never exposed until all 28 exist.
    evidence: Evidence,
}

impl Default for Storage {
    /// Returns inactive initialized storage; runtime reuse should call clear rather than replace it.
    #[inline]
    fn default() -> Self { Self::new() }
}

impl Storage {
    /// Returns inactive storage for initial construction; no collection is authorized or visible.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::collection::Storage;
    /// let storage = Storage::new();
    /// assert!(storage.is_none(), "no collection on boot");
    /// ```
    #[must_use = "Use the fresh evidence or row to retain observations."]
    #[inline]
    pub const fn new() -> Self {
        Self {
            active: false,
            evidence: Evidence::vacant(),
        }
    }

    /// Returns whether an explicit collection Start has been accepted since the last clear.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::collection::Storage;
    /// let mut storage = Storage::new();
    /// assert!(!storage.is_some(), "inactive");
    /// assert!(storage.start(4), "first activation");
    /// assert!(storage.is_some(), "active even before any response");
    /// ```
    #[must_use = "Check whether a collection is active."]
    #[inline]
    pub const fn is_some(&self) -> bool { self.active }

    /// Returns whether collection evidence is absent, including after clear.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::collection::Storage;
    /// let mut storage = Storage::new();
    /// assert!(storage.start(1), "start");
    /// assert!(!storage.is_none(), "live collection");
    /// storage.clear();
    /// assert!(storage.is_none(), "no longer accessible");
    /// ```
    #[must_use = "Check whether the resident slot is vacant."]
    #[inline]
    pub const fn is_none(&self) -> bool { !self.active }

    /// Returns borrowed evidence only while active; never copies the fixed row or terminal arrays.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::collection::Storage;
    /// let mut storage = Storage::new();
    /// assert!(storage.as_ref().is_none(), "no borrowed observations");
    /// assert!(storage.start(9), "start");
    /// assert_eq!(
    ///     storage.as_ref().map(|entry| entry.summary().started_at_ms),
    ///     Some(9),
    ///     "resident metadata"
    /// );
    /// ```
    #[must_use = "Inspect the active collection if present."]
    #[inline]
    pub fn as_ref(&self) -> Option<&Evidence> { self.active.then_some(&self.evidence) }

    /// Returns exclusive borrowed evidence only while active; no implicit initialization occurs.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::collection::{Storage, Update};
    /// let mut storage = Storage::new();
    /// assert!(storage.as_mut().is_none(), "inactive");
    /// assert!(storage.start(2), "first activation");
    /// let accepted = storage.as_mut().map(|entry| {
    ///     entry.apply(Update::Voltage {
    ///         millivolts: 0,
    ///         at_ms: 3,
    ///     })
    /// });
    /// assert_eq!(accepted, Some(true), "an observed zero is present");
    /// ```
    #[must_use = "Use the borrowed slot to update active evidence."]
    #[inline]
    pub fn as_mut(&mut self) -> Option<&mut Evidence> { self.active.then_some(&mut self.evidence) }

    /// Starts resident evidence at boot-relative `at_ms`; returns true after an in-place reset.
    /// Returns false without changing evidence when already active, even after terminal End.
    /// Inspection admission separately validates the timestamp against its own start.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::collection::Storage;
    /// let mut storage = Storage::new();
    /// assert!(storage.start(8), "first activation");
    /// assert!(!storage.start(9), "cannot erase a resident result");
    /// storage.clear();
    /// assert!(storage.start(10), "explicitly cleared");
    /// ```
    #[must_use = "Check for duplicate starts before publishing observations."]
    #[inline]
    pub fn start(
        &mut self,
        at_ms: u64,
    ) -> bool {
        if self.active {
            return false;
        }
        self.active = self.evidence.reset(at_ms);
        self.active
    }

    /// Clears all retained collection metadata and bytes in place and makes evidence absent.
    /// Repeated calls remain empty; this does not authorize traffic or acknowledge cleanup.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::collection::Storage;
    /// let mut storage = Storage::new();
    /// assert!(storage.start(0), "start");
    /// storage.clear();
    /// storage.clear();
    /// assert!(
    ///     storage.as_ref().is_none(),
    ///     "repeated clears keep evidence inaccessible"
    /// );
    /// ```
    #[inline]
    pub fn clear(&mut self) {
        self.active = false;
        self.evidence.clear();
    }
}

/// One explicit collection with a fixed row for every manifest entry, including unattempted reads.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::collection::{Evidence, Update};
/// let mut evidence = Evidence::new(50);
/// assert!(
///     !evidence.apply(Update::Voltage {
///         millivolts: 12_000,
///         at_ms: 49
///     }),
///     "time reversed"
/// );
/// assert_eq!(
///     evidence.summary().adapter_mv,
///     None,
///     "no observation retained"
/// );
/// ```
pub struct Evidence {
    /// Small lifecycle and adapter-local metadata, independent of raw rows.
    summary: Summary,
    /// Capacity 28, with exactly 28 initialized rows whenever Evidence is publicly accessible.
    /// Only private inactive Storage leaves this empty; callers cannot change its length.
    rows: heapless::Vec<Row, 28>,
    /// Latest terminal envelope/payload prefix, shared across failure and cleanup outcomes.
    terminal: [u8; 245],
    /// Number of initialized terminal prefix bytes, never exceeding the announced length.
    terminal_len: u16,
}
impl Evidence {
    /// Return lifecycle and adapter observations by reference without copying raw evidence.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::collection::Evidence;
    /// assert_eq!(
    ///     Evidence::new(7).summary().started_at_ms,
    ///     7,
    ///     "boot milliseconds"
    /// );
    /// ```
    #[must_use = "Inspect the collection lifecycle and adapter observations."]
    #[inline]
    pub const fn summary(&self) -> &Summary { &self.summary }

    /// Return mutable summary fields without exposing row storage or the initialized terminal length.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::collection::Evidence;
    /// let mut evidence = Evidence::new(7);
    /// evidence.summary_mut().configured = true;
    /// assert!(
    ///     !evidence.successful(),
    ///     "configuration alone is insufficient"
    /// );
    /// ```
    #[inline]
    pub const fn summary_mut(&mut self) -> &mut Summary { &mut self.summary }

    /// Returns an empty collection authorized at boot-relative `at_ms`, with all 28 rows available.
    /// Runtime Storage activation instead initializes resident rows individually, avoiding this large value.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::collection::Evidence;
    /// let evidence = Evidence::new(0);
    /// assert_eq!(evidence.summary().started_at_ms, 0, "boot-relative origin");
    /// assert_eq!(evidence.summary().ended_at_ms, None, "still active");
    /// ```
    #[must_use = "Use the fresh evidence or row to retain observations."]
    #[inline]
    pub const fn new(at_ms: u64) -> Self {
        Self {
            summary: Summary::new(at_ms),
            rows: heapless::Vec::from_array([Row::EMPTY; 28]),
            terminal: [0; 245],
            terminal_len: 0,
        }
    }

    /// Returns inaccessible inactive backing with reserved row capacity but no initialized rows.
    /// Only Storage uses this constructor; public Evidence construction always includes all 28 rows.
    ///
    /// An inactive slot exposes no resident rows. See
    /// [`inactive_backing_initializes_rows_only_on_start`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/collection.rs).
    const fn vacant() -> Self {
        Self {
            summary: Summary::new(0),
            rows: heapless::Vec::new(),
            terminal: [0; 245],
            terminal_len: 0,
        }
    }

    /// Wipes initialized rows/terminal bytes and metadata, then leaves the row capacity empty.
    /// Storage hides this private state before calling; no public borrow can observe missing rows.
    ///
    /// Clearing the first collection removes all initialized rows. See
    /// [`inactive_backing_initializes_rows_only_on_start`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/collection.rs).
    #[inline(never)]
    fn clear(&mut self) {
        self.summary = Summary::new(0);
        self.rows.fill(Row::EMPTY);
        self.rows.clear();
        self.terminal.fill(0);
        self.terminal_len = 0;
    }

    /// Resets this resident buffer for boot-relative `at_ms`, clearing every row and terminal byte.
    /// Only small metadata or one row is assigned at a time; no whole Evidence temporary is formed.
    /// Returns false if the resident rows cannot hold the full manifest.
    ///
    /// Each activation initializes all 28 entries without timestamps. See
    /// [`inactive_backing_initializes_rows_only_on_start`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/collection.rs).
    #[inline(never)]
    fn reset(
        &mut self,
        at_ms: u64,
    ) -> bool {
        self.rows.clear();
        if self.rows.resize(ReadId::ALL.len(), Row::EMPTY).is_err() {
            return false;
        }
        self.summary = Summary::new(at_ms);
        self.terminal.fill(0);
        self.terminal_len = 0;
        true
    }

    /// Returns the immutable row for closed manifest `id`; no data is copied.
    /// Public construction/Storage activation ensure all 28 rows exist before access.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ble::canyonero::reads::ReadId;
    /// use dashboard_core::discovery::collection::Evidence;
    /// let evidence = Evidence::new(0);
    /// let row = evidence.row(ReadId::ActiveSession);
    /// assert_eq!(row.id().did(), 0xF186, "session DID");
    /// assert_eq!(row.attempted_at_ms(), None, "not attempted");
    /// ```
    #[must_use = "Inspect the requested manifest entry."]
    #[inline]
    pub fn row(
        &self,
        id: ReadId,
    ) -> RowRef<'_> {
        self.rows.get(id.index()).unwrap_or(&Row::EMPTY).view(id)
    }

    /// Returns exact retained terminal bytes, possibly shorter than the declared prefix length.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ble::canyonero::collection::EvidenceKind;
    /// use dashboard_core::discovery::Payload;
    /// use dashboard_core::discovery::collection::{Evidence, Update};
    /// let mut evidence = Evidence::new(0);
    /// assert!(
    ///     evidence.apply(Update::TerminalHeader {
    ///         kind: EvidenceKind::Envelope,
    ///         length: 3
    ///     }),
    ///     "announced three bytes"
    /// );
    /// assert!(
    ///     evidence.apply(Update::TerminalChunk {
    ///         offset: 0,
    ///         bytes: Payload::new(&[1, 2])
    ///     }),
    ///     "two bytes retained"
    /// );
    /// assert_eq!(evidence.terminal(), &[1, 2], "no padding for missing tail");
    /// ```
    #[must_use = "Read the retained prefix before inferring completion."]
    #[inline]
    pub fn terminal(&self) -> &[u8] { self.terminal.get(..usize::from(self.terminal_len)).unwrap_or_default() }

    /// Returns the recorded completion with all 28 positive, fully retained responses.
    /// This also supports legacy summaries without a trace. Live indication additionally
    /// requires the matching CLOSE bytes, local submission and frozen trace. No numeric
    /// schema or vehicle state is qualified by this result.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ble::canyonero::CleanupOutcome;
    /// use dashboard_core::discovery::collection::{Evidence, Update};
    /// let mut evidence = Evidence::new(0);
    /// assert!(
    ///     evidence.apply(Update::End {
    ///         at_ms: 2,
    ///         completed: false,
    ///         fault: None,
    ///         cleanup: CleanupOutcome::Clean,
    ///         last_submission: None
    ///     }),
    ///     "record interrupted attempt"
    /// );
    /// assert!(
    ///     !evidence.successful(),
    ///     "cleanup alone cannot complete the manifest"
    /// );
    /// ```
    #[must_use = "Check all replies and cleanup before indicating success."]
    #[inline]
    pub fn successful(&self) -> bool {
        self.summary.ended_at_ms.is_some()
            && self.summary.completed
            && self.summary.fault.is_none()
            && self.summary.cleanup == CleanupOutcome::Clean
            && usize::from(self.terminal_len) == usize::from(self.summary.terminal_len)
            && ReadId::ALL.iter().all(|&id| {
                let row = self.row(id);
                row.complete() && row.status == Some(ReadStatus::Positive)
            })
            && self.row(ReadId::ActiveSession).raw == [0x62, 0xF1, 0x86, 1]
    }

    /// Returns whether current firmware retained a coherent, completed CLOSE after
    /// the last read. A saved completion flag alone cannot authorize live green.
    pub(super) fn live_successful(&self) -> bool {
        let summary = &self.summary;
        let Some(submission) = summary.last_submission.as_ref() else {
            return false;
        };
        submission.command == Command::Close
            && submission.state == SendState::LocallyComplete
            && summary.trace.as_ref().is_some_and(|trace| trace.step == Step::Closed && trace.valid())
            && summary.terminal_kind == Some(EvidenceKind::Envelope)
            && matches_close(self.terminal(), summary.handle)
            && summary.valid(summary.updated_at_ms)
            && self.successful()
            // Every row is already complete and positive. Borrow the final resident
            // timestamp directly, avoiding another RowRef on the UI publication path.
            && self.rows.last().is_some_and(|row| {
                submission.attempted_at_ms.is_some_and(|close| row.times[2] <= close)
            })
    }

    /// Applies ordered bounded `update` without emitting traffic. A lossless trace freezes all
    /// observations except the final End. Legacy producers may finish without a trace.
    /// Returns true only after accepting the observation; false leaves evidence unchanged.
    // Keep the live row candidate in the caller's existing scratch frame.
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::collection::{Evidence, Update};
    /// let mut evidence = Evidence::new(0);
    /// let update = Update::Voltage {
    ///     at_ms: 1,
    ///     millivolts: 12_300,
    /// };
    /// assert!(evidence.apply(update), "first voltage");
    /// assert!(!evidence.apply(update), "duplicate");
    /// assert_eq!(
    ///     evidence.summary().adapter_mv,
    ///     Some(12_300),
    ///     "original retained"
    /// );
    /// ```
    #[must_use = "Check whether the observation was accepted."]
    #[inline]
    pub fn apply(
        &mut self,
        update: Update,
    ) -> bool {
        self.apply_ref(&update)
    }

    /// Validate one borrowed cross-core `update`. Returns false without changing the resident
    /// prefix or timestamps. Borrowing avoids copying the largest event on the render stack.
    #[inline]
    pub(super) fn apply_ref(
        &mut self,
        update: &Update,
    ) -> bool {
        if self.summary.ended_at_ms.is_some() {
            return false;
        }
        if self.summary.trace.is_some() && !update.is_end() {
            return false;
        }
        let previous = self.summary.updated_at_ms;
        let id = match *update {
            Update::End {
                at_ms,
                completed,
                fault,
                cleanup,
                last_submission,
            } => {
                if at_ms < previous || cleanup == CleanupOutcome::Pending {
                    return false;
                }
                let end = EndRef {
                    completed,
                    fault,
                    cleanup,
                    last_submission: last_submission.as_ref(),
                };
                if !self.summary.valid_state(at_ms, at_ms, Some(at_ms), &end) {
                    return false;
                }
                self.summary.ended_at_ms = Some(at_ms);
                self.summary.completed = completed;
                self.summary.fault = fault;
                self.summary.cleanup = cleanup;
                self.summary.last_submission = last_submission;
                self.summary.updated_at_ms = at_ms;
                return true;
            }
            Update::Start { at_ms: _ } => return false,
            Update::Trace(trace) => {
                if !trace.valid() {
                    return false;
                }
                self.summary.trace = Some(trace);
                return true;
            }
            Update::TerminalHeader { kind, length } => {
                if self.summary.terminal_kind.is_some()
                    || length > 245
                    || (kind == EvidenceKind::DiagnosticPayload && length > 67)
                {
                    return false;
                }
                self.summary.terminal_kind = Some(kind);
                self.summary.terminal_len = length;
                return true;
            }
            Update::TerminalChunk { offset, bytes } => return self.append_terminal(offset, &bytes),
            Update::Voltage { millivolts, at_ms } => {
                if at_ms < previous || self.summary.adapter_mv.is_some() || self.summary.handle.is_some() {
                    return false;
                }
                self.summary.adapter_mv = Some(millivolts);
                self.summary.updated_at_ms = at_ms;
                return true;
            }
            Update::Opened { handle, at_ms } => {
                if at_ms < previous || self.summary.adapter_mv.is_none() || self.summary.handle.is_some() {
                    return false;
                }
                self.summary.handle = Some(handle);
                self.summary.updated_at_ms = at_ms;
                return true;
            }
            Update::Configured { at_ms } => {
                if at_ms < previous || self.summary.handle.is_none() || self.summary.configured {
                    return false;
                }
                self.summary.configured = true;
                self.summary.updated_at_ms = at_ms;
                return true;
            }
            Update::Attempt { id, at_ms: _ }
            | Update::Submitted { id, at_ms: _ }
            | Update::RowHeader {
                id,
                at_ms: _,
                status: _,
                length: _,
                pending: _,
            }
            | Update::Chunk {
                id,
                offset: _,
                bytes: _,
            } => id,
        };
        self.update_row(id, update)
    }

    /// Appends contiguous terminal `bytes` at byte `offset` in the announced prefix.
    /// Returns true after copying 1–64 bytes or false without changing the prior prefix.
    #[inline]
    fn append_terminal(
        &mut self,
        offset: u16,
        bytes: &Payload<64>,
    ) -> bool {
        let Some(end) = offset.checked_add(u16::from(bytes.len)) else {
            return false;
        };
        if self.summary.terminal_kind.is_none()
            || offset != self.terminal_len
            || bytes.len == 0
            || bytes.len > 64
            || bytes.truncated
            || end > self.summary.terminal_len
        {
            return false;
        }
        let Some(range) = self.terminal.get_mut(usize::from(offset)..usize::from(end)) else {
            return false;
        };
        range.copy_from_slice(bytes.as_slice());
        self.terminal_len = end;
        true
    }

    /// Returns whether configured evidence can still accept data for manifest entry `id`.
    /// Later entries require a default session and a complete previous reply.
    ///
    /// A two-byte session prefix cannot authorize the next read. See
    /// [`row_publication_is_ordered_and_preserves_incomplete_evidence`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/collection.rs).
    #[inline]
    fn current(
        &self,
        id: ReadId,
    ) -> bool {
        let index = id.index();
        if !self.summary.configured {
            return false;
        }
        // Borrow metadata directly instead of materializing two complete RowRef
        // timestamp snapshots for every fragment.
        if let Some(previous) = index.checked_sub(1)
            && (self
                .rows
                .first()
                .is_none_or(|row| row.raw_len != 4 || !row.raw.starts_with(&[0x62, 0xF1, 0x86, 1]))
                || self
                    .rows
                    .get(previous)
                    .is_none_or(|prior| prior.status.is_none() || prior.declared_len != prior.raw_len))
        {
            return false;
        }
        !self.rows.iter().skip(index.strict_add(1)).any(|entry| entry.flags != 0)
    }

    /// Stage a single manifest row for `id` and commit its boot timestamp only if `change`
    /// preserves chronology, contiguous prefixes and the final reply classification.
    /// Return true only after committing one validated row. Failure leaves even the
    /// unused tail unchanged. Stage only one row on the render stack.
    #[inline]
    fn update_row(
        &mut self,
        id: ReadId,
        change: &Update,
    ) -> bool {
        if !self.current(id) {
            return false;
        }
        let Some(row) = self.rows.get_mut(id.index()) else {
            return false;
        };
        let mut candidate = *row;
        let at_ms = match *change {
            Update::Attempt { id: _, at_ms } => {
                if row.flags != 0 {
                    return false;
                }
                candidate.flags = 1;
                candidate.times[0] = at_ms;
                at_ms
            }
            Update::Submitted { id: _, at_ms } => {
                if row.flags != 1 || row.status.is_some() {
                    return false;
                }
                candidate.flags = 3;
                candidate.times[1] = at_ms;
                at_ms
            }
            Update::RowHeader {
                id: _,
                at_ms,
                status,
                length,
                pending,
            } => {
                if row.flags != 3 || row.status.is_some() {
                    return false;
                }
                candidate.status = Some(status);
                candidate.times[2] = at_ms;
                candidate.declared_len = length;
                candidate.pending = pending;
                at_ms
            }
            Update::Chunk { id: _, offset, bytes } => {
                let Some(end) = offset.checked_add(bytes.len) else {
                    return false;
                };
                if row.status.is_none()
                    || offset != row.raw_len
                    || bytes.len == 0
                    || bytes.len > 64
                    || bytes.truncated
                    || end > row.declared_len
                {
                    return false;
                }
                let Some(target) = candidate.raw.get_mut(usize::from(offset)..usize::from(end)) else {
                    return false;
                };
                target.copy_from_slice(bytes.as_slice());
                candidate.raw_len = end;
                self.summary.updated_at_ms
            }
            Update::Start { at_ms: _ }
            | Update::Trace(_)
            | Update::Voltage {
                at_ms: _,
                millivolts: _,
            }
            | Update::Opened { at_ms: _, handle: _ }
            | Update::Configured { at_ms: _ }
            | Update::TerminalHeader { kind: _, length: _ }
            | Update::TerminalChunk { offset: _, bytes: _ }
            | Update::End {
                at_ms: _,
                completed: _,
                fault: _,
                cleanup: _,
                last_submission: _,
            } => return false,
        };
        if at_ms < self.summary.updated_at_ms || !candidate.view(id).valid_at(&self.summary, at_ms) {
            return false;
        }
        *row = candidate;
        self.summary.updated_at_ms = at_ms;
        true
    }
}

impl Update {
    /// Return true for the sole record allowed after a frozen transport trace.
    #[inline]
    const fn is_end(&self) -> bool {
        matches!(
            *self,
            Self::End {
                at_ms: _,
                completed: _,
                fault: _,
                cleanup: _,
                last_submission: _
            }
        )
    }
}

/// Borrowed prospective terminal fields; setup/raw metadata stays in its resident Summary.
/// Absent submission remains absent and never implies that no bytes were sent.
struct EndRef<'evidence> {
    /// Matching CLOSE result, checked against the resident configuration observation.
    completed: bool,
    /// First terminal failure, or absent while no failure was recorded.
    fault: Option<Error>,
    /// Actual cleanup observation; Pending is valid only before a terminal timestamp.
    cleanup: CleanupOutcome,
    /// Optional borrowed latest command with unchanged unknown-send semantics.
    last_submission: Option<&'evidence Submission>,
}

impl Summary {
    /// Returns empty metadata at boot-relative `at_ms`; no timestamps imply transport submission.
    ///
    /// Starting at zero retains that exact boot time. See
    /// [`inactive_backing_initializes_rows_only_on_start`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/collection.rs).
    pub(super) const fn new(at_ms: u64) -> Self {
        Self {
            started_at_ms: at_ms,
            updated_at_ms: at_ms,
            ended_at_ms: None,
            adapter_mv: None,
            handle: None,
            configured: false,
            completed: false,
            fault: None,
            cleanup: CleanupOutcome::Pending,
            last_submission: None,
            terminal_kind: None,
            terminal_len: 0,
            trace: None,
        }
    }

    /// Returns whether summary timestamps, setup order and final submission are coherent at `captured_at_ms`.
    /// A true result preserves uncertainty; it does not establish default ECU session or clean completion.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::collection::{Evidence, Summary};
    /// let summary: Summary = *Evidence::new(10).summary();
    /// assert!(summary.valid(10), "captured at start");
    /// assert!(!summary.valid(9), "future observation");
    /// ```
    #[must_use = "Check consistency before admitting saved evidence."]
    #[inline]
    pub fn valid(
        &self,
        captured_at_ms: u64,
    ) -> bool {
        self.valid_state(
            captured_at_ms,
            self.updated_at_ms,
            self.ended_at_ms,
            &EndRef {
                completed: self.completed,
                fault: self.fault,
                cleanup: self.cleanup,
                last_submission: self.last_submission.as_ref(),
            },
        )
    }

    /// Checks resident setup/raw bounds with prospective `updated_at_ms`, `ended_at_ms`
    /// and borrowed terminal `end`, all against boot-relative `captured_at_ms`.
    /// Shared by stored-summary admission and End; returns false without changing evidence.
    ///
    /// Ending before cleanup finishes cannot publish the end time. See
    /// [`invalid_end_keeps_summary_and_terminal_prefix_atomic`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/collection.rs).
    fn valid_state(
        &self,
        captured_at_ms: u64,
        updated_at_ms: u64,
        ended_at_ms: Option<u64>,
        end: &EndRef<'_>,
    ) -> bool {
        if self.started_at_ms > updated_at_ms
            || updated_at_ms > captured_at_ms
            || ended_at_ms.is_some_and(|time| time != updated_at_ms)
            || (ended_at_ms.is_none()
                && (end.cleanup != CleanupOutcome::Pending
                    || end.completed
                    || end.fault.is_some()
                    || end.last_submission.is_some()))
            || (ended_at_ms.is_some() && end.cleanup == CleanupOutcome::Pending)
            || (end.fault == Some(Error::Transport) && self.trace.is_none())
            || (end.completed && !self.configured)
            || self.terminal_len > 245
            || (self.terminal_kind.is_none() && self.terminal_len != 0)
            || (self.terminal_kind == Some(EvidenceKind::DiagnosticPayload) && self.terminal_len > 67)
            || (self.configured && self.handle.is_none())
            || (self.handle.is_some() && self.adapter_mv.is_none())
        {
            return false;
        }
        if let Some(submission) = end.last_submission {
            if submission
                .attempted_at_ms
                .is_some_and(|time| time < self.started_at_ms || time > updated_at_ms)
                || submission.completed_at_ms.is_some_and(|time| {
                    submission.attempted_at_ms.is_none_or(|attempted| time < attempted) || time > updated_at_ms
                })
            {
                return false;
            }
            if !match submission.state {
                SendState::NotAttempted => submission.attempted_at_ms.is_none() && submission.completed_at_ms.is_none(),
                SendState::InFlightUnknown => {
                    submission.attempted_at_ms.is_some() && submission.completed_at_ms.is_none()
                }
                SendState::LocallyComplete => {
                    submission.attempted_at_ms.is_some() && submission.completed_at_ms.is_some()
                }
            } {
                return false;
            }
        }
        true
    }
}

impl<'evidence> RowRef<'evidence> {
    /// Returns the manifest identifier associated with this row.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ble::canyonero::reads::ReadId;
    /// use dashboard_core::discovery::collection::RowRef;
    /// let row = RowRef::new(ReadId::ActiveSession, [None; 3], None, 0, 0, &[]);
    /// assert_eq!(row.id(), ReadId::ActiveSession, "unattempted session row");
    /// ```
    #[must_use = "Identify the manifest entry before interpreting the row."]
    #[inline]
    pub const fn id(&self) -> ReadId { self.id }

    /// Returns the correlated result, or None before a complete response.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ble::canyonero::reads::ReadId;
    /// use dashboard_core::discovery::collection::RowRef;
    /// let row = RowRef::new(ReadId::ActiveSession, [None; 3], None, 0, 0, &[]);
    /// assert_eq!(row.status(), None, "unattempted session row");
    /// ```
    #[must_use = "Inspect the response outcome before using the bytes."]
    #[inline]
    pub const fn status(&self) -> Option<ReadStatus> { self.status }

    /// Returns the NRC78 count. Admitted evidence permits at most three.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ble::canyonero::reads::ReadId;
    /// use dashboard_core::discovery::collection::RowRef;
    /// let row = RowRef::new(ReadId::ActiveSession, [None; 3], None, 0, 0, &[]);
    /// assert_eq!(row.pending(), 0, "unattempted session row");
    /// ```
    #[must_use = "Include pending replies in the transaction evidence."]
    #[inline]
    pub const fn pending(&self) -> u8 { self.pending }

    /// Returns the announced UDS length in bytes, independent of the retained prefix.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ble::canyonero::reads::ReadId;
    /// use dashboard_core::discovery::collection::RowRef;
    /// let row = RowRef::new(ReadId::ActiveSession, [None; 3], None, 0, 0, &[]);
    /// assert_eq!(row.declared_len(), 0, "unattempted session row");
    /// ```
    #[must_use = "Compare the announced response size with the retained prefix."]
    #[inline]
    pub const fn declared_len(&self) -> u8 { self.declared_len }

    /// Returns the original borrowed response prefix, which may be empty or incomplete.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ble::canyonero::reads::ReadId;
    /// use dashboard_core::discovery::collection::RowRef;
    /// let row = RowRef::new(ReadId::ActiveSession, [None; 3], None, 0, 0, &[]);
    /// assert!(row.raw().is_empty(), "unattempted session row");
    /// ```
    #[must_use = "Read the retained response without assuming it is complete."]
    #[inline]
    pub const fn raw(&self) -> &'evidence [u8] { self.raw }

    /// Returns an unvalidated view of `id` and borrowed `raw` bytes without retaining parser storage.
    /// `times` independently records attempt, local submission and reply boot-relative milliseconds;
    /// None differs from every Some value, including zero and `u64::MAX`. `status`, `pending` and
    /// `declared_len` retain the supplied reply result, NRC78 count and announced byte length.
    /// No bounds or chronology are inferred here; [`Self::valid`] performs semantic admission.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ble::canyonero::reads::ReadId;
    /// use dashboard_core::discovery::collection::RowRef;
    /// let row = RowRef::new(ReadId::ActiveSession, [None; 3], None, 0, 0, &[]);
    /// assert_eq!(row.id(), ReadId::ActiveSession, "manifest identity");
    /// assert!(!row.complete(), "no response yet");
    /// ```
    #[must_use = "Use the fresh evidence or row to retain observations."]
    #[inline]
    pub fn new(
        id: ReadId,
        times: [Option<u64>; 3],
        status: Option<ReadStatus>,
        pending: u8,
        declared_len: u8,
        raw: &'evidence [u8],
    ) -> Self {
        Self {
            id,
            time_flags: u8::from(times[0].is_some())
                | (u8::from(times[1].is_some()) << 1)
                | (u8::from(times[2].is_some()) << 2),
            times: times.map(|time| time.unwrap_or(0)),
            status,
            pending,
            declared_len,
            raw,
        }
    }

    /// Returns attempt boot milliseconds, or None when no write began; Some(0) is present.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ble::canyonero::reads::ReadId;
    /// use dashboard_core::discovery::collection::RowRef;
    /// let empty = RowRef::new(ReadId::ActiveSession, [None; 3], None, 0, 0, &[]);
    /// let observed = RowRef::new(
    ///     ReadId::ActiveSession,
    ///     [Some(0), None, None],
    ///     None,
    ///     0,
    ///     0,
    ///     &[],
    /// );
    /// assert_eq!(empty.attempted_at_ms(), None, "not reported");
    /// assert_eq!(
    ///     observed.attempted_at_ms(),
    ///     Some(0),
    ///     "zero is a recorded attempt"
    /// );
    /// ```
    #[must_use = "Distinguish an absent attempt from boot time zero."]
    #[inline]
    pub fn attempted_at_ms(&self) -> Option<u64> { (self.time_flags & 1 != 0).then_some(self.times[0]) }

    /// Returns local submission boot milliseconds, or None when unconfirmed; not CAN acknowledgment.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ble::canyonero::reads::ReadId;
    /// use dashboard_core::discovery::collection::RowRef;
    /// let empty = RowRef::new(ReadId::ActiveSession, [None; 3], None, 0, 0, &[]);
    /// let observed = RowRef::new(
    ///     ReadId::ActiveSession,
    ///     [Some(0), Some(0), None],
    ///     None,
    ///     0,
    ///     0,
    ///     &[],
    /// );
    /// assert_eq!(empty.submitted_at_ms(), None, "not reported");
    /// assert_eq!(observed.submitted_at_ms(), Some(0), "same-tick submission");
    /// ```
    #[must_use = "Distinguish a confirmed submission from an attempt."]
    #[inline]
    pub fn submitted_at_ms(&self) -> Option<u64> { (self.time_flags & 2 != 0).then_some(self.times[1]) }

    /// Returns reply boot milliseconds, or None before a result; raw chunks may still be incomplete.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ble::canyonero::collection::ReadStatus;
    /// use dashboard_core::ble::canyonero::reads::ReadId;
    /// use dashboard_core::discovery::collection::RowRef;
    /// let empty = RowRef::new(ReadId::ActiveSession, [None; 3], None, 0, 0, &[]);
    /// let observed = RowRef::new(
    ///     ReadId::ActiveSession,
    ///     [Some(0), Some(0), Some(0)],
    ///     Some(ReadStatus::Positive),
    ///     0,
    ///     4,
    ///     &[],
    /// );
    /// assert_eq!(empty.completed_at_ms(), None, "not reported");
    /// assert_eq!(
    ///     observed.completed_at_ms(),
    ///     Some(0),
    ///     "result metadata can precede bytes"
    /// );
    /// ```
    #[must_use = "Check for a recorded response timestamp."]
    #[inline]
    pub fn completed_at_ms(&self) -> Option<u64> { (self.time_flags & 4 != 0).then_some(self.times[2]) }

    /// Returns true only when a result exists and all declared response bytes were retained.
    /// This is evidence completeness, not numeric validity or vehicle qualification.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ble::canyonero::collection::ReadStatus;
    /// use dashboard_core::ble::canyonero::reads::ReadId;
    /// use dashboard_core::discovery::collection::RowRef;
    /// let row = RowRef::new(
    ///     ReadId::ActiveSession,
    ///     [Some(1); 3],
    ///     Some(ReadStatus::Positive),
    ///     0,
    ///     4,
    ///     &[0x62, 0xF1],
    /// );
    /// assert!(!row.complete(), "short prefix");
    /// let row = RowRef::new(
    ///     row.id(),
    ///     [Some(1); 3],
    ///     row.status(),
    ///     0,
    ///     4,
    ///     &[0x62, 0xF1, 0x86, 1],
    /// );
    /// assert!(row.complete(), "all four bytes retained");
    /// ```
    #[must_use = "Check whether the full response was retained."]
    #[inline]
    pub const fn complete(&self) -> bool { self.status.is_some() && self.raw.len() == usize::from(self.declared_len) }

    /// Checks row timing and raw-result consistency against `summary`; no bytes are changed.
    /// Returns true for a consistent complete or interrupted row, not vehicle qualification;
    /// false indicates inconsistent bounds, ordering, timestamps or a complete reply/status mismatch.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ble::canyonero::reads::ReadId;
    /// use dashboard_core::discovery::collection::{Evidence, RowRef};
    /// let summary = *Evidence::new(0).summary();
    /// let row = RowRef::new(
    ///     ReadId::ActiveSession,
    ///     [Some(0), None, None],
    ///     None,
    ///     0,
    ///     0,
    ///     &[],
    /// );
    /// assert!(!row.valid(&summary), "read attempt before configuration");
    /// ```
    #[must_use = "Check consistency before admitting saved evidence."]
    #[inline]
    pub fn valid(
        &self,
        summary: &Summary,
    ) -> bool {
        self.valid_at(summary, summary.updated_at_ms)
    }

    /// Validates this row against borrowed `summary` using prospective `updated_at_ms` boot time.
    /// Returns the same consistency result as valid with that update time, without copying or
    /// changing metadata; the caller commits the row and summary timestamp only after true.
    ///
    /// An attempt at 2 ms is valid at 2 ms but premature at 1 ms. See
    /// [`prospective_row_time_does_not_require_a_summary_copy`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/collection.rs).
    fn valid_at(
        &self,
        summary: &Summary,
        updated_at_ms: u64,
    ) -> bool {
        if self.raw.len() > usize::from(self.declared_len)
            || usize::from(self.declared_len) > RAW_MAX
            || self.pending > 3
        {
            return false;
        }
        let Some(attempt) = self.attempted_at_ms() else {
            return self.submitted_at_ms().is_none()
                && self.completed_at_ms().is_none()
                && self.status.is_none()
                && self.raw.is_empty()
                && self.declared_len == 0
                && self.pending == 0;
        };
        if !summary.configured || attempt < summary.started_at_ms || attempt > updated_at_ms {
            return false;
        }
        if self
            .submitted_at_ms()
            .is_some_and(|time| time < attempt || time > updated_at_ms)
        {
            return false;
        }
        if self.status.is_none() {
            return self.completed_at_ms().is_none()
                && self.raw.is_empty()
                && self.declared_len == 0
                && self.pending == 0;
        }
        let Some(completed) = self.completed_at_ms() else {
            return false;
        };
        if self.submitted_at_ms().is_none_or(|time| completed < time)
            || completed > updated_at_ms
            || self.declared_len == 0
        {
            return false;
        }
        if !self.complete() {
            return true;
        }
        match (self.status, self.id.classify(self.raw)) {
            (Some(ReadStatus::Positive), Ok(Reply::Positive { data: _, schema: _ })) => true,
            (Some(ReadStatus::Negative(nrc)), Ok(Reply::Negative(&actual))) => nrc == actual,
            (Some(ReadStatus::SessionNotDefault), Ok(Reply::Positive { data, schema: _ })) => {
                self.id == ReadId::ActiveSession && data != [1]
            }
            (Some(ReadStatus::SessionNotDefault), Ok(Reply::Negative(_))) => self.id == ReadId::ActiveSession,
            _ => false,
        }
    }
}

impl fmt::Debug for Storage {
    /// Only the activation flag is public evidence while storage may be vacant.
    ///
    /// # Errors
    ///
    /// Returns any error writing this summary to `f`.
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("Storage")
            .field("active", &self.active)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for Evidence {
    /// Show accepted row and terminal lengths without dumping captured payload bytes.
    ///
    /// # Errors
    ///
    /// Returns any error writing this summary to `f`.
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("Evidence")
            .field("rows_len", &self.rows.len())
            .field("terminal_len", &self.terminal_len)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
/// Ordered publication and uncertain-send regressions without hardware or filesystem effects.
mod tests {
    extern crate alloc;
    use self::alloc::format;
    use self::alloc::string::String as Message;
    use super::*;
    use crate::ble::session::fixture_checks::{Checked as _, check, check_eq};

    /// The public empty row carries no submission or observation for any manifest entry.
    ///
    /// # Errors
    /// Returns an error for an incorrect ID, fabricated timestamp or nonempty response.
    #[test]
    fn empty_row_has_no_observations_for_any_id() -> Result<(), Message> {
        for id in ReadId::ALL {
            let view = Row::EMPTY.view(id);
            check_eq!(view.id, id);
            check_eq!(view.attempted_at_ms(), None);
            check_eq!(view.submitted_at_ms(), None);
            check_eq!(view.completed_at_ms(), None);
            check_eq!(view.status, None);
            check_eq!((view.pending, view.declared_len), (0, 0));
            check!(view.raw.is_empty() && !view.complete());
        }
        Ok(())
    }

    /// Return success when a transport failure requires its frozen trace and only End may follow it.
    ///
    /// # Errors
    /// Reports lost observations, out-of-order acceptance or an untraced transport fault.
    #[test]
    fn trace_freezes_observations_until_end() -> Result<(), Message> {
        let mut evidence = Evidence::new(1);
        let end = Update::End {
            at_ms: 10,
            completed: false,
            fault: Some(Error::Transport),
            cleanup: CleanupOutcome::Clean,
            last_submission: None,
        };
        check!(!evidence.apply(end));
        let trace = Trace::new();
        for invalid in [
            Trace {
                ready_ms: Some(u16::MAX),
                ..trace
            },
            Trace {
                sent_ms: Some(1),
                ..trace
            },
        ] {
            check!(!evidence.apply(Update::Trace(invalid)));
            check!(evidence.summary().trace.is_none());
        }
        check!(evidence.apply(Update::Trace(trace)));
        let before = evidence.summary;
        check!(!evidence.apply(Update::Trace(trace)));
        check!(!evidence.apply(Update::Voltage {
            millivolts: 0,
            at_ms: 4
        }));
        check!(!evidence.apply(Update::TerminalHeader {
            kind: EvidenceKind::Envelope,
            length: 1
        }));
        check_eq!(before, evidence.summary);
        check!(evidence.apply(end));
        check!(!evidence.apply(Update::Trace(trace)));
        check_eq!(evidence.summary().trace, Some(trace));
        check_eq!(evidence.summary().fault, Some(Error::Transport));
        check_eq!(evidence.summary().ended_at_ms, Some(10));
        check!(!evidence.successful());
        Ok(())
    }

    /// Oversized public summary metadata cannot authorize a write beyond resident storage.
    ///
    /// # Errors
    /// Returns an error for an accepted overflow or damage to the first 192 bytes.
    #[test]
    fn oversized_terminal_summary_cannot_overrun_resident_prefix() -> Result<(), Message> {
        let mut evidence = Evidence::new(1);
        check!(evidence.apply(Update::TerminalHeader {
            kind: EvidenceKind::Envelope,
            length: 245
        }));
        for offset in [0, 64, 128] {
            check!(evidence.apply(Update::TerminalChunk {
                offset,
                bytes: Payload::new(&[1; 64])
            }));
        }
        evidence.summary.terminal_len = u16::MAX;
        check!(!evidence.apply(Update::TerminalChunk {
            offset: 192,
            bytes: Payload::new(&[2; 64])
        }));
        check_eq!(evidence.terminal(), &[1; 192]);
        check_eq!(evidence.summary.terminal_len, u16::MAX);

        Ok(())
    }

    /// Rejected terminal updates must not advance time, hide raw prefixes or partially finish evidence.
    ///
    /// # Errors
    /// Returns an error for unexpected finalization, timestamp drift or a changed prefix.
    #[test]
    fn invalid_end_keeps_summary_and_terminal_prefix_atomic() -> Result<(), Message> {
        use crate::ble::canyonero::collection::{Command, SendState};
        let mut evidence = Evidence::new(10);
        check!(evidence.apply(Update::TerminalHeader {
            kind: EvidenceKind::DiagnosticPayload,
            length: 4
        }));
        check!(evidence.apply(Update::TerminalChunk {
            offset: 0,
            bytes: Payload::new(&[0x62, 0xF1])
        }));
        let before = evidence.summary;
        for (completed, cleanup, last_submission) in [
            (false, CleanupOutcome::Pending, None),
            (true, CleanupOutcome::Clean, None),
            (
                false,
                CleanupOutcome::Clean,
                Some(Submission {
                    command: Command::Voltage,
                    state: SendState::LocallyComplete,
                    attempted_at_ms: None,
                    completed_at_ms: Some(11),
                }),
            ),
            (
                false,
                CleanupOutcome::Clean,
                Some(Submission {
                    command: Command::Voltage,
                    state: SendState::InFlightUnknown,
                    attempted_at_ms: Some(12),
                    completed_at_ms: None,
                }),
            ),
        ] {
            check!(!evidence.apply(Update::End {
                at_ms: 11,
                completed,
                fault: None,
                cleanup,
                last_submission
            }));
            check_eq!(evidence.summary, before);
            check_eq!(evidence.terminal(), &[0x62, 0xF1]);
        }
        check!(evidence.apply(Update::End {
            at_ms: 11,
            completed: false,
            fault: Some(Error::Cancelled),
            cleanup: CleanupOutcome::Clean,
            last_submission: None
        }));
        check_eq!(evidence.summary.ended_at_ms, Some(11));
        check_eq!(evidence.summary.updated_at_ms, 11);
        check_eq!(evidence.terminal(), &[0x62, 0xF1]);

        Ok(())
    }

    /// A metadata rejection cannot advance timestamps or disturb a previously accepted partial row.
    ///
    /// # Errors
    /// Returns an error for a missing row or lost metadata after a duplicate publication.
    #[test]
    fn invalid_row_metadata_keeps_the_complete_resident_row() -> Result<(), Message> {
        let mut evidence = Evidence::new(0);
        let id = ReadId::ActiveSession;
        for update in [
            Update::Voltage {
                millivolts: 12000,
                at_ms: 1,
            },
            Update::Opened { handle: 1, at_ms: 2 },
            Update::Configured { at_ms: 3 },
            Update::Attempt { id, at_ms: 4 },
            Update::Submitted { id, at_ms: 5 },
            Update::RowHeader {
                id,
                at_ms: 6,
                status: ReadStatus::Positive,
                length: 4,
                pending: 0,
            },
            Update::Chunk {
                id,
                offset: 0,
                bytes: Payload::new(&[0x62, 0xF1]),
            },
        ] {
            check!(evidence.apply(update));
        }
        let before = *evidence.rows.first().checked()?;
        let summary = evidence.summary;
        for update in [
            Update::Attempt { id, at_ms: 7 },
            Update::Submitted { id, at_ms: 7 },
            Update::RowHeader {
                id,
                at_ms: 7,
                status: ReadStatus::Negative(0x31),
                length: 3,
                pending: 3,
            },
        ] {
            check!(!evidence.apply(update));
            check_eq!(evidence.summary, summary);
            let row = evidence.rows.first().checked()?;
            check_eq!(
                (
                    row.times,
                    row.flags,
                    row.status,
                    row.pending,
                    row.declared_len,
                    row.raw_len
                ),
                (
                    before.times,
                    before.flags,
                    before.status,
                    before.pending,
                    before.declared_len,
                    before.raw_len
                )
            );
            check_eq!(row.raw, before.raw);
        }

        Ok(())
    }

    /// Every legal split preserves exact maximum responses; invalid final classification leaves the prefix intact.
    ///
    /// # Errors
    /// Returns an error for a missing split, unexpected admission or changed prior bytes.
    #[test]
    fn chunk_splits_keep_classifier_results_and_rejected_prefixes() -> Result<(), Message> {
        let mut maximum = [0xAB; RAW_MAX];
        maximum.get_mut(..3).checked()?.copy_from_slice(&[0x62, 0xF1, 0x86]);
        let cases: &[(&[u8], ReadStatus, bool)] = &[
            (&maximum, ReadStatus::Positive, true),
            (&[0x62, 0xF1, 0x86, 1], ReadStatus::Positive, true),
            (&[0x62, 0xF1, 0x86, 2], ReadStatus::SessionNotDefault, true),
            (&[0x7F, 0x22, 0x31], ReadStatus::Negative(0x31), true),
            (&[0x7F, 0x22, 0x31], ReadStatus::SessionNotDefault, true),
            (&[0x62, 0xF1, 0x86, 1], ReadStatus::SessionNotDefault, false),
            (&[0x62, 0xF1, 0x87, 1], ReadStatus::Positive, false),
            (&[0x7F, 0x22, 0x31], ReadStatus::Negative(0x32), false),
            (&[0x7F, 0x22, 0x78], ReadStatus::Negative(0x78), false),
        ];
        let id = ReadId::ActiveSession;
        for &(response, status, accepted) in cases {
            for split in response.len().saturating_sub(64)..response.len().min(65) {
                let mut evidence = Evidence::new(0);
                for update in [
                    Update::Voltage {
                        millivolts: 12000,
                        at_ms: 1,
                    },
                    Update::Opened { handle: 0, at_ms: 2 },
                    Update::Configured { at_ms: 3 },
                    Update::Attempt { id, at_ms: 4 },
                    Update::Submitted { id, at_ms: 5 },
                    Update::RowHeader {
                        id,
                        at_ms: 6,
                        status,
                        length: u8::try_from(response.len()).checked()?,
                        pending: 3,
                    },
                ] {
                    check!(evidence.apply(update));
                }
                let (prefix, suffix) = response.split_at_checked(split).checked()?;
                if split != 0 {
                    check!(evidence.apply(Update::Chunk {
                        id,
                        offset: 0,
                        bytes: Payload::new(prefix)
                    }));
                }
                let summary = evidence.summary;
                let before = *evidence.rows.first().checked()?;
                check_eq!(
                    evidence.apply(Update::Chunk {
                        id,
                        offset: u8::try_from(split).checked()?,
                        bytes: Payload::new(suffix)
                    }),
                    accepted,
                    "{response:?} split {split}"
                );
                if accepted {
                    check_eq!(evidence.row(id).raw, response);
                    check!(evidence.row(id).valid(&evidence.summary));
                } else {
                    check_eq!(evidence.row(id).raw, prefix);
                    check_eq!(evidence.rows.first().checked()?.raw, before.raw);
                    check_eq!(evidence.rows.first().checked()?.raw_len, before.raw_len);
                    check_eq!(evidence.summary, summary);
                }
            }
        }

        Ok(())
    }

    /// Every timestamp has independent presence, including real zero and maximum boot time.
    ///
    /// # Errors
    /// Returns an error for a timestamp mismatch or a row exceeding its size budget.
    #[test]
    fn compact_row_timestamps_preserve_all_presence_patterns_and_extrema() -> Result<(), Message> {
        for mask in 0_u8..8 {
            for value in [0, u64::MAX] {
                let expected = [1, 2, 4].map(|bit| (mask & bit != 0).then_some(value));
                let row = RowRef::new(ReadId::ActiveSession, expected, None, 0, 0, &[]);
                check_eq!(
                    [row.attempted_at_ms(), row.submitted_at_ms(), row.completed_at_ms()],
                    expected
                );
            }
        }
        check!(size_of::<RowRef<'_>>() <= 48);

        Ok(())
    }

    /// Prospective validation must use the incoming time without modifying the retained summary.
    ///
    /// # Errors
    /// Returns an error for an incorrect timing decision or mutation of live metadata.
    #[test]
    fn prospective_row_time_does_not_require_a_summary_copy() -> Result<(), Message> {
        let mut evidence = Evidence::new(0);
        evidence.summary.configured = true;
        let prior = evidence.summary;
        let row = RowRef::new(ReadId::ActiveSession, [Some(2), None, None], None, 0, 0, &[]);
        check!(!row.valid(&evidence.summary));
        check!(!row.valid_at(&evidence.summary, 1));
        check!(row.valid_at(&evidence.summary, 2));
        check_eq!(evidence.summary, prior);

        Ok(())
    }

    /// A final chunk with a foreign DID must not overwrite the accepted raw prefix or any row metadata.
    ///
    /// # Errors
    /// Returns an error for damage to the saved prefix or rejection of its correct continuation.
    #[test]
    fn invalid_completing_chunk_keeps_full_prior_row_and_summary() -> Result<(), Message> {
        let mut evidence = Evidence::new(0);
        let id = ReadId::ActiveSession;
        for update in [
            Update::Voltage {
                millivolts: 12000,
                at_ms: 1,
            },
            Update::Opened { handle: 4, at_ms: 2 },
            Update::Configured { at_ms: 3 },
            Update::Attempt { id, at_ms: 4 },
            Update::Submitted { id, at_ms: 5 },
            Update::RowHeader {
                id,
                at_ms: 6,
                status: ReadStatus::Positive,
                length: 4,
                pending: 2,
            },
            Update::Chunk {
                id,
                offset: 0,
                bytes: Payload::new(&[0x62, 0xF1]),
            },
        ] {
            check!(evidence.apply(update));
        }
        let prior = *evidence.rows.get(id.index()).checked()?;
        let summary = evidence.summary;
        check!(!evidence.apply(Update::Chunk {
            id,
            offset: 2,
            bytes: Payload::new(&[0x87, 1])
        }));
        let after = evidence.rows.get(id.index()).checked()?;
        check_eq!(after.times, prior.times);
        check_eq!(after.flags, prior.flags);
        check_eq!(after.status, prior.status);
        check_eq!(after.pending, prior.pending);
        check_eq!(after.declared_len, prior.declared_len);
        check_eq!(after.raw_len, prior.raw_len);
        check_eq!(after.raw, prior.raw);
        check_eq!(evidence.summary, summary);
        check!(evidence.apply(Update::Chunk {
            id,
            offset: 2,
            bytes: Payload::new(&[0x86, 1])
        }));
        check_eq!(evidence.row(id).raw, &[0x62, 0xF1, 0x86, 1]);

        Ok(())
    }

    /// Inactive backing has no initialized rows; public construction and every activation expose all 28.
    /// A repeated Start preserves existing evidence, and clear removes access before another start.
    ///
    /// # Errors
    /// Returns an error for visible inactive rows, missing entries or a duplicate start.
    #[test]
    fn inactive_backing_initializes_rows_only_on_start() -> Result<(), Message> {
        /// Public constant with all 28 manifest rows at 20 ms.
        const PUBLIC: Evidence = Evidence::new(20);
        let mut storage = Storage::new();
        check!(storage.evidence.rows.is_empty());
        check!(storage.as_ref().is_none() && storage.as_mut().is_none());
        storage.clear();
        check!(storage.evidence.rows.is_empty());
        for at_ms in [0, 10] {
            check!(storage.start(at_ms));
            check_eq!(storage.evidence.rows.len(), ReadId::ALL.len());
            check!(!storage.start(at_ms + 1));
            let evidence = storage.as_ref().checked()?;
            check_eq!(evidence.summary.started_at_ms, at_ms);
            for id in ReadId::ALL {
                let row = evidence.row(id);
                check!(row.raw.is_empty() && row.status.is_none());
                check!(row.valid(&evidence.summary));
            }
            storage.clear();
            check!(storage.evidence.rows.is_empty() && storage.as_ref().is_none());
        }
        check_eq!(PUBLIC.rows.len(), ReadId::ALL.len());
        for id in ReadId::ALL {
            check!(PUBLIC.row(id).valid(&PUBLIC.summary));
        }

        Ok(())
    }

    /// Rejects out-of-order attempts and incomplete prefix reuse without losing accepted bytes.
    ///
    /// # Errors
    /// Returns an error for advancement before a full default-session reply or lost evidence.
    #[test]
    fn row_publication_is_ordered_and_preserves_incomplete_evidence() -> Result<(), Message> {
        let mut evidence = Evidence::new(0);
        check!(evidence.apply(Update::Voltage {
            millivolts: 0,
            at_ms: 1
        }));
        check!(evidence.apply(Update::Opened { handle: 7, at_ms: 2 }));
        check!(evidence.apply(Update::Configured { at_ms: 3 }));
        check!(!evidence.apply(Update::Attempt {
            id: ReadId::OdxIdentifier,
            at_ms: 4
        }));
        let id = ReadId::ActiveSession;
        check!(evidence.apply(Update::Attempt { id, at_ms: 4 }));
        check!(evidence.apply(Update::Submitted { id, at_ms: 5 }));
        check!(evidence.apply(Update::RowHeader {
            id,
            at_ms: 6,
            status: ReadStatus::Positive,
            length: 4,
            pending: 1
        }));
        check!(evidence.apply(Update::Chunk {
            id,
            offset: 0,
            bytes: Payload::new(&[0x62, 0xF1])
        }));
        check!(!evidence.row(id).complete());
        check!(!evidence.apply(Update::Attempt {
            id: ReadId::OdxIdentifier,
            at_ms: 7
        }));
        check!(!evidence.apply(Update::Chunk {
            id,
            offset: 1,
            bytes: Payload::new(&[0x86, 1])
        }));
        check!(evidence.apply(Update::Chunk {
            id,
            offset: 2,
            bytes: Payload::new(&[0x86, 1])
        }));
        check!(evidence.row(id).complete());
        check!(evidence.row(id).valid(&evidence.summary));
        check!(evidence.apply(Update::Attempt {
            id: ReadId::OdxIdentifier,
            at_ms: 7
        }));
        check_eq!(evidence.row(id).raw, &[0x62, 0xF1, 0x86, 1]);

        Ok(())
    }
    /// An interrupted local write remains attempted with no invented completion or raw reply.
    ///
    /// # Errors
    /// Returns an error for a spurious submission or post-cancellation update.
    #[test]
    fn interrupted_submission_and_nondefault_session_never_advance() -> Result<(), Message> {
        let mut evidence = Evidence::new(0);
        check!(evidence.apply(Update::Voltage {
            millivolts: 12000,
            at_ms: 1
        }));
        check!(evidence.apply(Update::Opened { handle: 0, at_ms: 2 }));
        check!(evidence.apply(Update::Configured { at_ms: 3 }));
        let id = ReadId::ActiveSession;
        check!(evidence.apply(Update::Attempt { id, at_ms: 4 }));
        check!(evidence.apply(Update::End {
            at_ms: 5,
            completed: false,
            fault: Some(Error::Cancelled),
            cleanup: CleanupOutcome::Clean,
            last_submission: None
        }));
        check_eq!(evidence.row(id).attempted_at_ms(), Some(4));
        check_eq!(evidence.row(id).submitted_at_ms(), None);
        check!(!evidence.row(id).complete());
        check!(!evidence.apply(Update::Submitted { id, at_ms: 6 }));
        check!(evidence.row(id).valid(&evidence.summary));

        Ok(())
    }
}
