//! Bounded, local Studio diagnostics. Helper job logs have their own store.
//!
//! # Examples
//!
//! ```rust
//! use dashboard_configurator::events::{
//!     Category,
//!     EventInput,
//!     EventSink,
//!     EventStore,
//!     RecordKind,
//!     Severity,
//! };
//! let mut store = EventStore::default();
//! let stored_receipt = EventSink::record(
//!     &mut store,
//!     EventInput {
//!         category: Category::Storage,
//!         severity: Severity::Warn,
//!         code: "storage.failed",
//!         subject: Some("Draft"),
//!         message: "full",
//!         elapsed_ms: 7,
//!         wall_clock_ms: None,
//!     },
//! );
//! assert!(stored_receipt.is_ok(), "record admitted");
//! if let Ok(receipt) = stored_receipt {
//!     let stored_next = EventSink::record(
//!         &mut store,
//!         EventInput {
//!             category: Category::Storage,
//!             severity: Severity::Warn,
//!             code: "storage.failed",
//!             subject: Some("Draft"),
//!             message: "full",
//!             elapsed_ms: 7,
//!             wall_clock_ms: None,
//!         },
//!     );
//!     assert!(stored_next.is_ok(), "record admitted");
//!     if let Ok(next) = stored_next {
//!         assert_eq!(next.kind, RecordKind::Repeated, "duplicate warning");
//!         assert_eq!(next.seq, receipt.seq, "same identity");
//!     }
//! }
//! ```
use alloc::collections::VecDeque;
use core::fmt;
use std::io::{self, Write};

use serde::Serialize;

/// Maximum retained event records; eviction removes the oldest record.
const EVENT_CAPACITY: usize = 512;
/// Maximum recent warning/error keys considered for exact coalescing.
const COALESCER_CAPACITY: usize = 64;
/// Maximum serialized snapshot bytes, including JSONL newlines.
const JSONL_CAPACITY: usize = 2 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
/// Stable subsystem tags serialized in diagnostics and mapped explicitly by the optional relay.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::events::Category;
/// assert_eq!(
///     Category::ImportExport.label(),
///     "Import / export",
///     "display name"
/// );
/// ```
pub enum Category {
    /// Editor commands, revisions and draft lifecycle.
    Editor,
    /// Shared schema/acceptance failures and recovery.
    Validation,
    /// Browser persistence and quota/permission outcomes.
    Storage,
    /// File, project and conversion input/output lifecycle.
    ImportExport,
    /// Synthetic playback and simulator controls.
    Simulation,
    /// Preview rendering, canvas and scheduling.
    Rendering,
    /// Helper connection, prerequisites and build tools.
    HostTools,
    /// Selected-device inspection and explicit operation diagnostics.
    Device,
}

impl Category {
    /// Human UI text; Serialize retains the stable diagnostic tags above.
    /// Returns the category's display label.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::events::Category;
    /// assert_eq!(
    ///     Category::ImportExport.label(),
    ///     "Import / export",
    ///     "display name"
    /// );
    /// ```
    #[must_use = "use the display label"]
    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Editor => "Editor",
            Self::Validation => "Validation",
            Self::Storage => "Storage",
            Self::ImportExport => "Import / export",
            Self::Simulation => "Simulation",
            Self::Rendering => "Rendering",
            Self::HostTools => "Host tools",
            Self::Device => "Device",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
/// Ordered local diagnostic severity, from trace detail through error.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::events::Severity;
/// assert!(
///     Severity::Warn > Severity::Info,
///     "warnings pass an info threshold"
/// );
/// ```
pub enum Severity {
    /// Finest optional debugging detail; console emission requires opt-in and rate admission.
    Trace,
    /// Debugging detail; console emission requires opt-in and rate admission.
    Debug,
    /// Retained informational state; not emitted by the console policy.
    Info,
    /// Attention condition; exact bounded repetitions may be coalesced.
    Warn,
    /// Failed operation; exact bounded repetitions may be coalesced.
    Error,
}

/// Application-owned tag. Construction rejects user text and oversized keys.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::events::{EventCode, EventError};
/// assert_eq!(
///     EventCode::new("Bad tag"),
///     Err(EventError::InvalidCode),
///     "reject spaces and capitals"
/// );
/// assert!(EventCode::new("editor.saved").is_ok(), "canonical tag");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct EventCode(
    /// Application-owned ASCII code of 1–32 lowercase/digit/underscore/hyphen/dot bytes.
    &'static str,
);

impl EventCode {
    /// Returns a checked static `code`, or invalid-code error for empty/oversized/disallowed characters.
    ///
    /// # Errors
    ///
    /// Rejects empty, oversized and noncanonical event names.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::events::{EventCode, EventError};
    /// assert_eq!(
    ///     EventCode::new("Bad tag"),
    ///     Err(EventError::InvalidCode),
    ///     "reject spaces and capitals"
    /// );
    /// assert!(EventCode::new("editor.saved").is_ok(), "canonical tag");
    /// ```
    #[inline]
    pub fn new(code: &'static str) -> Result<Self, EventError> {
        if code.is_empty()
            || code.len() > 32
            || !code
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-' | b'.'))
        {
            return Err(EventError::InvalidCode);
        }
        Ok(Self(code))
    }

    /// Returns the exact admitted static code.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::events::EventCode;
    /// assert!(
    ///     EventCode::new("editor.saved").is_ok_and(|code| EventCode::get(code) == "editor.saved"),
    ///     "exact key"
    /// );
    /// ```
    #[must_use = "inspect the recorded identity or value"]
    #[inline]
    pub const fn get(self) -> &'static str { self.0 }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(transparent)]
/// Monotonic store-local event identity; coalescing retains the original sequence.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::events::{
///     Category,
///     EventInput,
///     EventSeq,
///     EventSink,
///     EventStore,
///     Severity,
/// };
/// let mut store = EventStore::default();
/// let stored_receipt = EventSink::record(
///     &mut store,
///     EventInput {
///         category: Category::Storage,
///         severity: Severity::Warn,
///         code: "storage.failed",
///         subject: Some("Draft"),
///         message: "full",
///         elapsed_ms: 7,
///         wall_clock_ms: None,
///     },
/// );
/// assert!(stored_receipt.is_ok(), "record admitted");
/// if let Ok(receipt) = stored_receipt {
///     assert_eq!(EventSeq::get(receipt.seq), 1, "first admitted identity");
/// }
/// ```
pub struct EventSeq(
    /// Issued sequence number; zero is used only before private insertion assigns identity.
    u64,
);
impl EventSeq {
    /// Returns the store-local numeric sequence; values never wrap or restart on clear.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::events::{
    ///     Category,
    ///     EventInput,
    ///     EventSeq,
    ///     EventSink,
    ///     EventStore,
    ///     Severity,
    /// };
    /// let mut store = EventStore::default();
    /// let stored_receipt = EventSink::record(
    ///     &mut store,
    ///     EventInput {
    ///         category: Category::Storage,
    ///         severity: Severity::Warn,
    ///         code: "storage.failed",
    ///         subject: Some("Draft"),
    ///         message: "full",
    ///         elapsed_ms: 7,
    ///         wall_clock_ms: None,
    ///     },
    /// );
    /// assert!(stored_receipt.is_ok(), "record admitted");
    /// if let Ok(receipt) = stored_receipt {
    ///     assert_eq!(EventSeq::get(receipt.seq), 1, "first admitted identity");
    /// }
    /// ```
    #[must_use = "inspect the recorded identity or value"]
    #[inline]
    pub const fn get(self) -> u64 { self.0 }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
/// Saturating diagnostic count with explicit loss-of-exactness evidence.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::events::DiagnosticCount;
/// let mut count = DiagnosticCount {
///     value: u64::MAX,
///     saturated: false,
/// };
/// count.increment();
/// assert!(count.saturated, "overflow is explicit");
/// assert_eq!(count.value, u64::MAX, "no wrap");
/// ```
pub struct DiagnosticCount {
    /// Exact count until overflow, then retained `u64::MAX`.
    pub value: u64,
    /// Set only after the actual count can no longer be represented exactly.
    pub saturated: bool,
}
impl DiagnosticCount {
    /// Adds one, marking saturation only when an increment exceeds the representable maximum.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::events::DiagnosticCount;
    /// let mut count = DiagnosticCount {
    ///     value: u64::MAX,
    ///     saturated: false,
    /// };
    /// count.increment();
    /// assert!(count.saturated, "overflow is explicit");
    /// assert_eq!(count.value, u64::MAX, "no wrap");
    /// ```
    #[inline]
    pub const fn increment(&mut self) {
        if let Some(value) = self.value.checked_add(1) {
            self.value = value;
        } else {
            self.saturated = true;
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
/// Lifetime accounting retained when visible records are cleared.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::events::{
///     Category,
///     EventCounters,
///     EventInput,
///     EventSink,
///     EventStore,
///     Severity,
/// };
/// let mut store = EventStore::default();
/// let stored_receipt = EventSink::record(
///     &mut store,
///     EventInput {
///         category: Category::Storage,
///         severity: Severity::Warn,
///         code: "storage.failed",
///         subject: Some("Draft"),
///         message: "full",
///         elapsed_ms: 7,
///         wall_clock_ms: None,
///     },
/// );
/// assert!(stored_receipt.is_ok(), "record admitted");
/// if let Ok(receipt) = stored_receipt {
///     assert!(matches!(store.counters(), EventCounters{inserted,dropped:_,repeated:_,console_suppressed:_} if inserted.value==receipt.seq.get()),"first insertion");
/// }
/// ```
pub struct EventCounters {
    /// Records allocated, including internal suppression summaries.
    pub inserted: DiagnosticCount,
    /// Old records evicted by retention capacity.
    pub dropped: DiagnosticCount,
    /// Repeats merged into retained events, including suppression summary repetitions.
    pub repeated: DiagnosticCount,
    /// Debug/Trace console emissions denied by the rolling rate gate.
    pub console_suppressed: DiagnosticCount,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
/// Whether another event identity can be allocated.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::events::{EventStatus, EventStore};
/// let store = EventStore::default();
/// assert_eq!(
///     store.status(),
///     EventStatus::Accepting,
///     "fresh identity space"
/// );
/// ```
pub enum EventStatus {
    /// At least one remaining sequence value is available.
    Accepting,
    /// Final sequence was issued; all further recording, including repeats, is rejected.
    Exhausted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Recording admission failure; rejected input changes no clocks, counters or console slots.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::events::{EventCode, EventError};
/// assert_eq!(
///     EventCode::new("Bad tag"),
///     Err(EventError::InvalidCode),
///     "reject spaces and capitals"
/// );
/// assert!(EventCode::new("editor.saved").is_ok(), "canonical tag");
/// ```
pub enum EventError {
    /// Static code violates its bounded ASCII syntax.
    InvalidCode,
    /// All sequence identities have been issued.
    SequenceExhausted,
}

/// Borrowed local diagnostic input; caller excludes credentials/private payloads before recording.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::events::{Category, EventInput, EventSink, EventStore, Severity};
/// let mut store = EventStore::default();
/// let stored_receipt = EventSink::record(
///     &mut store,
///     EventInput {
///         category: Category::Storage,
///         severity: Severity::Warn,
///         code: "storage.failed",
///         subject: Some("Draft"),
///         message: "full",
///         elapsed_ms: 7,
///         wall_clock_ms: None,
///     },
/// );
/// assert!(stored_receipt.is_ok(), "record admitted");
/// if let Ok(receipt) = stored_receipt {
///     assert_eq!(receipt.seq.get(), 1, "first record");
/// }
/// ```
pub struct EventInput<'input> {
    /// Subsystem responsible for the event.
    pub category: Category,
    /// Retention/coalescing/console severity.
    pub severity: Severity,
    /// Static application tag validated by [`EventCode::new`].
    pub code: &'static str,
    /// Optional local correlation text, retained up to 128 UTF-8 bytes.
    pub subject: Option<&'input str>,
    /// Local diagnostic text, retained up to 512 UTF-8 bytes.
    pub message: &'input str,
    /// Monotonic elapsed milliseconds; backwards input is clamped to the store high-water mark.
    pub elapsed_ms: u64,
    /// Unix milliseconds, serialized by Rust; never used for admission/order.
    pub wall_clock_ms: Option<i64>,
}

impl fmt::Debug for EventInput<'_> {
    /// Write event classification and time without message or subject to `f`.
    ///
    /// # Errors
    ///
    /// Return the first formatting error from `f`.
    ///
    /// A warning reports its elapsed time without its subject or message. See
    /// [`event_metadata_omits_private_text`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/state_contracts.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("EventInput")
            .field("category", &self.category)
            .field("severity", &self.severity)
            .field("elapsed_ms", &self.elapsed_ms)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, Serialize)]
/// Owned bounded event record, possibly representing repeated exact Warn/Error inputs.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::events::{
///     Category,
///     Event,
///     EventInput,
///     EventSink,
///     EventStore,
///     Severity,
/// };
/// let mut store = EventStore::default();
/// let stored_receipt = EventSink::record(
///     &mut store,
///     EventInput {
///         category: Category::Storage,
///         severity: Severity::Warn,
///         code: "storage.failed",
///         subject: Some("Draft"),
///         message: "full",
///         elapsed_ms: 7,
///         wall_clock_ms: None,
///     },
/// );
/// assert!(stored_receipt.is_ok(), "record admitted");
/// if let Ok(receipt) = stored_receipt {
///     assert!(
///         store
///             .get(receipt.seq)
///             .is_some_and(|event: &Event| event.message == "full"),
///         "message retained"
///     );
/// }
/// ```
pub struct Event {
    /// First-insertion identity, unchanged by repetition.
    pub seq: EventSeq,
    /// Originating subsystem.
    pub category: Category,
    /// Original severity used by filters and console policy.
    pub severity: Severity,
    /// Validated application-owned tag.
    pub code: EventCode,
    /// Optional UTF-8-safe bounded local correlation text.
    pub subject: Option<String>,
    /// Original subject exceeded the 128-byte retention cap; prevents coalescing.
    pub subject_truncated: bool,
    /// UTF-8-safe local message prefix, at most 512 bytes.
    pub message: String,
    /// Original message exceeded its cap; prevents coalescing.
    pub message_truncated: bool,
    /// First insertion's clamped monotonic elapsed milliseconds.
    pub elapsed_ms: u64,
    /// Latest repetition's clamped monotonic elapsed milliseconds.
    pub last_elapsed_ms: u64,
    /// Optional first insertion Unix milliseconds; never an ordering authority.
    pub wall_clock_ms: Option<i64>,
    /// Optional latest repetition Unix milliseconds, including unavailable `None`.
    pub last_wall_clock_ms: Option<i64>,
    /// Number of merged inputs, with explicit overflow evidence.
    pub count: DiagnosticCount,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Whether recording allocated a new event identity or merged an exact repeat.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::events::{
///     Category,
///     EventInput,
///     EventSink,
///     EventStore,
///     RecordKind,
///     Severity,
/// };
/// let mut store = EventStore::default();
/// let stored_receipt = EventSink::record(
///     &mut store,
///     EventInput {
///         category: Category::Storage,
///         severity: Severity::Warn,
///         code: "storage.failed",
///         subject: Some("Draft"),
///         message: "full",
///         elapsed_ms: 7,
///         wall_clock_ms: None,
///     },
/// );
/// assert!(stored_receipt.is_ok(), "record admitted");
/// if let Ok(receipt) = stored_receipt {
///     assert_eq!(receipt.kind, RecordKind::Inserted, "first occurrence");
/// }
/// ```
pub enum RecordKind {
    /// A new record was retained, possibly evicting the oldest.
    Inserted,
    /// Existing retained warning/error count was incremented.
    Repeated,
}

/// The sole console policy decision. Adapters emit only Emit outcomes.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::events::{
///     Category,
///     ConsoleDisposition,
///     EventInput,
///     EventSink,
///     EventStore,
///     Severity,
/// };
/// let mut store = EventStore::default();
/// let stored_receipt = EventSink::record(
///     &mut store,
///     EventInput {
///         category: Category::Storage,
///         severity: Severity::Warn,
///         code: "storage.failed",
///         subject: Some("Draft"),
///         message: "full",
///         elapsed_ms: 7,
///         wall_clock_ms: None,
///     },
/// );
/// assert!(stored_receipt.is_ok(), "record admitted");
/// if let Ok(receipt) = stored_receipt {
///     assert_eq!(receipt.console, ConsoleDisposition::Emit, "warn once");
/// }
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConsoleDisposition {
    /// Adapter should emit this event to the browser console.
    Emit,
    /// Retain locally without console output.
    RetainedOnly,
    /// Repeated warning/error was merged without another console message.
    Coalesced,
    /// Opted-in Debug/Trace exceeded ten emissions per rolling second.
    RateLimited,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Recording result separating retained identity from the sole console-emission decision.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::events::{
///     Category,
///     EventInput,
///     EventSink,
///     EventStore,
///     RecordOutcome,
///     Severity,
/// };
/// let mut store = EventStore::default();
/// let stored_receipt = EventSink::record(
///     &mut store,
///     EventInput {
///         category: Category::Storage,
///         severity: Severity::Warn,
///         code: "storage.failed",
///         subject: Some("Draft"),
///         message: "full",
///         elapsed_ms: 7,
///         wall_clock_ms: None,
///     },
/// );
/// assert!(stored_receipt.is_ok(), "record admitted");
/// assert!(matches!(stored_receipt,Ok(RecordOutcome{seq,kind:_,console:_}) if seq.get()==1),"first receipt");
/// ```
pub struct RecordOutcome {
    /// Inserted or repeated event identity.
    pub seq: EventSeq,
    /// Allocation versus coalescing result.
    pub kind: RecordKind,
    /// Adapter action; emit only [`ConsoleDisposition::Emit`].
    pub console: ConsoleDisposition,
}

/// Boundary accepting local diagnostics without requiring a browser console.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::events::{
///     Category,
///     EventError,
///     EventInput,
///     EventSink,
///     EventStore,
///     Severity,
/// };
/// let mut store = EventStore::default();
/// let stored_receipt = EventSink::record(
///     &mut store,
///     EventInput {
///         category: Category::Storage,
///         severity: Severity::Warn,
///         code: "storage.failed",
///         subject: Some("Draft"),
///         message: "full",
///         elapsed_ms: 7,
///         wall_clock_ms: None,
///     },
/// );
/// assert!(stored_receipt.is_ok(), "record admitted");
/// if let Ok(receipt) = stored_receipt {
///     let rejected = EventSink::record(
///         &mut store,
///         EventInput {
///             category: Category::Storage,
///             severity: Severity::Warn,
///             code: "",
///             subject: Some("Draft"),
///             message: "full",
///             elapsed_ms: 7,
///             wall_clock_ms: None,
///         },
///     );
///     assert_eq!(receipt.seq.get(), 1, "accepted warning");
///     assert_eq!(rejected, Err(EventError::InvalidCode), "empty code");
/// }
/// ```
pub trait EventSink {
    /// Records borrowed `input`; returns retained identity/kind/console decision or admission failure.
    ///
    /// # Errors
    ///
    /// An invalid code or exhausted sequence prevents admission.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::events::{
    ///     Category,
    ///     EventError,
    ///     EventInput,
    ///     EventSink,
    ///     EventStore,
    ///     Severity,
    /// };
    /// let mut store = EventStore::default();
    /// let stored_receipt = EventSink::record(
    ///     &mut store,
    ///     EventInput {
    ///         category: Category::Storage,
    ///         severity: Severity::Warn,
    ///         code: "storage.failed",
    ///         subject: Some("Draft"),
    ///         message: "full",
    ///         elapsed_ms: 7,
    ///         wall_clock_ms: None,
    ///     },
    /// );
    /// assert!(stored_receipt.is_ok(), "record admitted");
    /// let rejected = EventSink::record(
    ///     &mut store,
    ///     EventInput {
    ///         category: Category::Storage,
    ///         severity: Severity::Warn,
    ///         code: "",
    ///         subject: Some("Draft"),
    ///         message: "full",
    ///         elapsed_ms: 7,
    ///         wall_clock_ms: None,
    ///     },
    /// );
    /// assert_eq!(rejected, Err(EventError::InvalidCode), "empty code");
    /// ```
    fn record(
        &mut self,
        input: EventInput<'_>,
    ) -> Result<RecordOutcome, EventError>;
}

/// Returns the longest valid UTF-8 prefix of `text` within `capacity` bytes and whether any suffix was omitted.
///
/// A short Debug message fits intact during a burst, so the rate summary can still be found by code.
/// See [`rate_window_keeps_suppressed_records`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/events.rs).
const fn bounded(
    text: &str,
    capacity: usize,
) -> (&str, bool) {
    let end = text.floor_char_boundary(capacity);
    (text.split_at(end).0, end < text.len())
}

/// Bounded case-insensitive text/category/severity query over an immutable snapshot.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::events::{
///     Category,
///     EventFilter,
///     EventInput,
///     EventSink,
///     EventStore,
///     Severity,
/// };
/// let mut store = EventStore::default();
/// let stored_receipt = EventSink::record(
///     &mut store,
///     EventInput {
///         category: Category::Storage,
///         severity: Severity::Warn,
///         code: "storage.failed",
///         subject: Some("Draft"),
///         message: "full",
///         elapsed_ms: 7,
///         wall_clock_ms: None,
///     },
/// );
/// assert!(stored_receipt.is_ok(), "record admitted");
/// if let Ok(receipt) = stored_receipt {
///     let filter = EventFilter::new("draft");
///     let snapshot = store.snapshot(&filter);
///     assert_eq!(snapshot.newest(), Some(receipt.seq), "retained globally");
///     assert_eq!(snapshot.records().len(), 1, "visible records");
/// }
/// ```
pub struct EventFilter {
    /// Exact subsystem restriction; `None` permits every category.
    category: Option<Category>,
    /// Inclusive severity floor.
    minimum: Severity,
    /// Unicode lowercase query derived from an at-most-128-byte input prefix.
    query: String,
    /// Input query lost a suffix before lowercase conversion.
    query_truncated: bool,
    /// Maximum oldest-first matching records, at most retention capacity.
    limit: usize,
}

impl fmt::Debug for EventFilter {
    /// Write filter limits without the query text to `f`.
    ///
    /// # Errors
    ///
    /// Return the first formatting error from `f`.
    ///
    /// An empty filter finds the warning and a text filter reports only its query size. See
    /// [`event_metadata_omits_private_text`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/state_contracts.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("EventFilter")
            .field("category", &self.category)
            .field("minimum", &self.minimum)
            .field("query_bytes", &self.query.len())
            .field("limit", &self.limit)
            .finish_non_exhaustive()
    }
}

impl Default for EventFilter {
    /// Returns an unrestricted filter over all retained records.
    ///
    /// An empty filter finds the warning and a text filter reports only its query size. See
    /// [`event_metadata_omits_private_text`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/state_contracts.rs).
    #[inline]
    fn default() -> Self { Self::new("") }
}
impl EventFilter {
    /// Returns a filter searching `query` in message/code/subject, truncating to 128 UTF-8 bytes before lowercasing.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::events::{
    ///     Category,
    ///     EventFilter,
    ///     EventInput,
    ///     EventSink,
    ///     EventStore,
    ///     Severity,
    /// };
    /// let mut store = EventStore::default();
    /// let stored_receipt = EventSink::record(
    ///     &mut store,
    ///     EventInput {
    ///         category: Category::Storage,
    ///         severity: Severity::Warn,
    ///         code: "storage.failed",
    ///         subject: Some("Draft"),
    ///         message: "full",
    ///         elapsed_ms: 7,
    ///         wall_clock_ms: None,
    ///     },
    /// );
    /// assert!(stored_receipt.is_ok(), "record admitted");
    /// if let Ok(receipt) = stored_receipt {
    ///     let filter = EventFilter::new("FULL");
    ///     let snapshot = store.snapshot(&filter);
    ///     assert_eq!(snapshot.newest(), Some(receipt.seq), "retained globally");
    ///     assert_eq!(snapshot.records().len(), 1, "visible records");
    /// }
    /// ```
    #[must_use = "apply the resulting filter"]
    #[inline]
    pub fn new(query: &str) -> Self {
        let (retained, query_truncated) = bounded(query, 128);
        Self {
            category: None,
            minimum: Severity::Trace,
            query: retained.to_lowercase(),
            query_truncated,
            limit: EVENT_CAPACITY,
        }
    }

    /// Returns this filter with inclusive severity floor `minimum`.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::events::{
    ///     Category,
    ///     EventFilter,
    ///     EventInput,
    ///     EventSink,
    ///     EventStore,
    ///     Severity,
    /// };
    /// let mut store = EventStore::default();
    /// let stored_receipt = EventSink::record(
    ///     &mut store,
    ///     EventInput {
    ///         category: Category::Storage,
    ///         severity: Severity::Warn,
    ///         code: "storage.failed",
    ///         subject: Some("Draft"),
    ///         message: "full",
    ///         elapsed_ms: 7,
    ///         wall_clock_ms: None,
    ///     },
    /// );
    /// assert!(stored_receipt.is_ok(), "record admitted");
    /// if let Ok(receipt) = stored_receipt {
    ///     let filter = EventFilter::default().minimum(Severity::Error);
    ///     let snapshot = store.snapshot(&filter);
    ///     assert_eq!(snapshot.newest(), Some(receipt.seq), "retained globally");
    ///     assert_eq!(snapshot.records().len(), 0, "visible records");
    /// }
    /// ```
    #[must_use = "use the filtered severity range"]
    #[inline]
    pub const fn minimum(
        mut self,
        minimum: Severity,
    ) -> Self {
        self.minimum = minimum;
        self
    }

    /// Returns this filter restricted to `category`.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::events::{
    ///     Category,
    ///     EventFilter,
    ///     EventInput,
    ///     EventSink,
    ///     EventStore,
    ///     Severity,
    /// };
    /// let mut store = EventStore::default();
    /// let stored_receipt = EventSink::record(
    ///     &mut store,
    ///     EventInput {
    ///         category: Category::Storage,
    ///         severity: Severity::Warn,
    ///         code: "storage.failed",
    ///         subject: Some("Draft"),
    ///         message: "full",
    ///         elapsed_ms: 7,
    ///         wall_clock_ms: None,
    ///     },
    /// );
    /// assert!(stored_receipt.is_ok(), "record admitted");
    /// if let Ok(receipt) = stored_receipt {
    ///     let filter = EventFilter::default().category(Category::Device);
    ///     let snapshot = store.snapshot(&filter);
    ///     assert_eq!(snapshot.newest(), Some(receipt.seq), "retained globally");
    ///     assert_eq!(snapshot.records().len(), 0, "visible records");
    /// }
    /// ```
    #[must_use = "use the selected category"]
    #[inline]
    pub const fn category(
        mut self,
        category: Category,
    ) -> Self {
        self.category = Some(category);
        self
    }

    /// Returns this filter with oldest-first record `limit`, clamped to 512; zero returns no records.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::events::{
    ///     Category,
    ///     EventFilter,
    ///     EventInput,
    ///     EventSink,
    ///     EventStore,
    ///     Severity,
    /// };
    /// let mut store = EventStore::default();
    /// let stored_receipt = EventSink::record(
    ///     &mut store,
    ///     EventInput {
    ///         category: Category::Storage,
    ///         severity: Severity::Warn,
    ///         code: "storage.failed",
    ///         subject: Some("Draft"),
    ///         message: "full",
    ///         elapsed_ms: 7,
    ///         wall_clock_ms: None,
    ///     },
    /// );
    /// assert!(stored_receipt.is_ok(), "record admitted");
    /// if let Ok(receipt) = stored_receipt {
    ///     let filter = EventFilter::default().limit(0);
    ///     let snapshot = store.snapshot(&filter);
    ///     assert_eq!(snapshot.newest(), Some(receipt.seq), "retained globally");
    ///     assert_eq!(snapshot.records().len(), 0, "visible records");
    /// }
    /// ```
    #[must_use = "use the bounded result count"]
    #[inline]
    pub fn limit(
        mut self,
        limit: usize,
    ) -> Self {
        self.limit = limit.min(EVENT_CAPACITY);
        self
    }

    /// Returns whether the original query exceeded its UTF-8 input byte cap.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::events::EventFilter;
    /// let filter = EventFilter::new(&"a".repeat(129));
    /// assert!(filter.query_truncated(), "only 128 query bytes");
    /// ```
    #[must_use = "report shortened search text"]
    #[inline]
    pub const fn query_truncated(&self) -> bool { self.query_truncated }

    /// Returns whether `event` satisfies severity, category and case-insensitive text predicates.
    ///
    /// An uppercase query selects only the rate summary during a debug burst.
    /// See [`rate_window_keeps_suppressed_records`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/events.rs).
    fn matches(
        &self,
        event: &Event,
    ) -> bool {
        event.severity >= self.minimum
            && self.category.is_none_or(|category| category == event.category)
            && (self.query.is_empty()
                || event.message.to_lowercase().contains(&self.query)
                || event.code.get().contains(&self.query)
                || event
                    .subject
                    .as_ref()
                    .is_some_and(|subject| subject.to_lowercase().contains(&self.query)))
    }
}

/// Immutable data for filtering/export. It carries no recording authority.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::events::{
///     Category,
///     EventFilter,
///     EventInput,
///     EventSink,
///     EventSnapshot,
///     EventStore,
///     Severity,
/// };
/// let mut store = EventStore::default();
/// let stored_receipt = EventSink::record(
///     &mut store,
///     EventInput {
///         category: Category::Storage,
///         severity: Severity::Warn,
///         code: "storage.failed",
///         subject: Some("Draft"),
///         message: "full",
///         elapsed_ms: 7,
///         wall_clock_ms: None,
///     },
/// );
/// assert!(stored_receipt.is_ok(), "record admitted");
/// if let Ok(receipt) = stored_receipt {
///     let snapshot = store.snapshot(&EventFilter::default());
///     assert_eq!(
///         EventSnapshot::records(&snapshot)
///             .first()
///             .map(|event| event.seq),
///         Some(receipt.seq),
///         "snapshot order"
///     );
/// }
/// ```
pub struct EventSnapshot {
    /// Cloned matching records in insertion order, limited by the filter.
    records: Vec<Event>,
    /// Store issuance availability at snapshot time.
    status: EventStatus,
    /// Lifetime counters at snapshot time, independent of filter.
    counters: EventCounters,
    /// Oldest/newest of the whole retained store, independent of the filter.
    oldest: Option<EventSeq>,
    /// Newest identity of the whole retained store, or `None` when empty.
    newest: Option<EventSeq>,
    /// Total records in the whole retained store.
    retained: usize,
    /// Records satisfying the filter before its result limit.
    matching: usize,
    /// Matching records excluded only by the filter result limit.
    omitted: usize,
}

impl fmt::Debug for EventSnapshot {
    /// Write bounded state metadata for `EventSnapshot` to `f`.
    ///
    /// # Errors
    ///
    /// Return the first formatting error from `f`.
    ///
    /// The snapshot shows one retained message without printing its text. See
    /// [`event_metadata_omits_private_text`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/state_contracts.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("EventSnapshot")
            .field("records_count", &self.records.len())
            .field("omitted", &self.omitted)
            .finish_non_exhaustive()
    }
}

impl EventSnapshot {
    /// Returns the sequence issuance status when the snapshot was captured.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::events::{EventFilter, EventSnapshot, EventStatus, EventStore};
    /// let snapshot = EventStore::default().snapshot(&EventFilter::default());
    /// assert_eq!(
    ///     EventSnapshot::status(&snapshot),
    ///     EventStatus::Accepting,
    ///     "new store accepts events"
    /// );
    /// ```
    #[must_use = "Read the captured state."]
    #[inline]
    pub const fn status(&self) -> EventStatus { self.status }

    /// Returns lifetime counts including records outside the filter.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::events::{EventFilter, EventSnapshot, EventStore};
    /// let snapshot = EventStore::default().snapshot(&EventFilter::default());
    /// assert_eq!(
    ///     EventSnapshot::counters(&snapshot).inserted.value,
    ///     0_u64,
    ///     "no insertions"
    /// );
    /// ```
    #[must_use = "Read the captured state."]
    #[inline]
    pub const fn counters(&self) -> EventCounters { self.counters }

    /// Returns the first retained sequence across all filters, or None for an empty store.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::events::{EventFilter, EventSnapshot, EventStore};
    /// let snapshot = EventStore::default().snapshot(&EventFilter::default());
    /// assert!(
    ///     EventSnapshot::oldest(&snapshot).is_none(),
    ///     "no retained events"
    /// );
    /// ```
    #[must_use = "Read the captured state."]
    #[inline]
    pub const fn oldest(&self) -> Option<EventSeq> { self.oldest }

    /// Returns the last retained sequence across all filters, or None for an empty store.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::events::{EventFilter, EventSnapshot, EventStore};
    /// let snapshot = EventStore::default().snapshot(&EventFilter::default());
    /// assert!(EventSnapshot::newest(&snapshot).is_none(), "no anchor");
    /// ```
    #[must_use = "Read the captured state."]
    #[inline]
    pub const fn newest(&self) -> Option<EventSeq> { self.newest }

    /// Returns the number of records in the store before filtering.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::events::{EventFilter, EventSnapshot, EventStore};
    /// let snapshot = EventStore::default().snapshot(&EventFilter::default());
    /// assert_eq!(EventSnapshot::retained(&snapshot), 0, "empty store");
    /// ```
    #[must_use = "Read the captured state."]
    #[inline]
    pub const fn retained(&self) -> usize { self.retained }

    /// Returns the number of matches before applying the result limit.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::events::{EventFilter, EventSnapshot, EventStore};
    /// let snapshot = EventStore::default().snapshot(&EventFilter::default());
    /// assert_eq!(EventSnapshot::matching(&snapshot), 0, "no matches");
    /// ```
    #[must_use = "Read the captured state."]
    #[inline]
    pub const fn matching(&self) -> usize { self.matching }

    /// Returns the number of matching records excluded by the result limit.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::events::{EventFilter, EventSnapshot, EventStore};
    /// let snapshot = EventStore::default().snapshot(&EventFilter::default());
    /// assert_eq!(EventSnapshot::omitted(&snapshot), 0, "no hidden matches");
    /// ```
    #[must_use = "Read the captured state."]
    #[inline]
    pub const fn omitted(&self) -> usize { self.omitted }

    /// Returns the snapshot's oldest-first matching retained records.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::events::{
    ///     Category,
    ///     EventFilter,
    ///     EventInput,
    ///     EventSink,
    ///     EventSnapshot,
    ///     EventStore,
    ///     Severity,
    /// };
    /// let mut store = EventStore::default();
    /// let stored_receipt = EventSink::record(
    ///     &mut store,
    ///     EventInput {
    ///         category: Category::Storage,
    ///         severity: Severity::Warn,
    ///         code: "storage.failed",
    ///         subject: Some("Draft"),
    ///         message: "full",
    ///         elapsed_ms: 7,
    ///         wall_clock_ms: None,
    ///     },
    /// );
    /// assert!(stored_receipt.is_ok(), "record admitted");
    /// if let Ok(receipt) = stored_receipt {
    ///     let snapshot = store.snapshot(&EventFilter::default());
    ///     assert_eq!(
    ///         EventSnapshot::records(&snapshot)
    ///             .first()
    ///             .map(|event| event.seq),
    ///         Some(receipt.seq),
    ///         "snapshot order"
    ///     );
    /// }
    /// ```
    #[must_use = "inspect the retained events"]
    #[inline]
    pub fn records(&self) -> &[Event] { &self.records }

    /// Returns newline-terminated JSON for snapshot records, bounded to 2 MiB; empty snapshots return empty bytes.
    /// Size/serialization failure returns no partial export, leaving the snapshot unchanged.
    ///
    /// # Errors
    ///
    /// Excess data or serialization failure returns an error without a partial file.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::events::{
    ///     Category,
    ///     EventFilter,
    ///     EventInput,
    ///     EventSink,
    ///     EventSnapshot,
    ///     EventStore,
    ///     JsonlError,
    ///     Severity,
    /// };
    /// let mut store = EventStore::default();
    /// let filter = EventFilter::default();
    /// assert_eq!(
    ///     store.snapshot(&filter).jsonl(),
    ///     Ok(Vec::new()),
    ///     "no records, no newline"
    /// );
    /// let message = "\0".repeat(512);
    /// let subject = "\0".repeat(128);
    /// for sequence in 1..=512 {
    ///     let stored_receipt = EventSink::record(
    ///         &mut store,
    ///         EventInput {
    ///             category: Category::ImportExport,
    ///             severity: Severity::Info,
    ///             code: "export.import_export.diagnostics",
    ///             subject: Some(&subject),
    ///             message: &message,
    ///             elapsed_ms: u64::MAX,
    ///             wall_clock_ms: Some(i64::MAX),
    ///         },
    ///     );
    ///     assert!(stored_receipt.is_ok(), "record admitted");
    ///     if let Ok(receipt) = stored_receipt {
    ///         assert_eq!(receipt.seq.get(), sequence, "each record retained");
    ///     }
    /// }
    /// let snapshot = store.snapshot(&filter);
    /// assert!(
    ///     matches!(EventSnapshot::jsonl(&snapshot), Err(JsonlError::TooLarge)),
    ///     "escaped controls exceed 2 MiB"
    /// );
    /// ```
    #[inline]
    pub fn jsonl(&self) -> Result<Vec<u8>, JsonlError> {
        let mut writer = JsonlWriter::new();
        for event in &self.records {
            if serde_json::to_writer(&mut writer, event).is_err() || writer.write_all(b"\n").is_err() {
                return Err(if writer.too_large {
                    JsonlError::TooLarge
                } else {
                    JsonlError::Serialization
                });
            }
        }
        Ok(writer.bytes)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Bounded local event export failure.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::events::{
///     Category,
///     EventFilter,
///     EventInput,
///     EventSink,
///     EventSnapshot,
///     EventStore,
///     JsonlError,
///     Severity,
/// };
/// let mut store = EventStore::default();
/// let filter = EventFilter::default();
/// assert_eq!(
///     store.snapshot(&filter).jsonl(),
///     Ok(Vec::new()),
///     "no records, no newline"
/// );
/// let message = "\0".repeat(512);
/// let subject = "\0".repeat(128);
/// for sequence in 1..=512 {
///     let stored_receipt = EventSink::record(
///         &mut store,
///         EventInput {
///             category: Category::ImportExport,
///             severity: Severity::Info,
///             code: "export.import_export.diagnostics",
///             subject: Some(&subject),
///             message: &message,
///             elapsed_ms: u64::MAX,
///             wall_clock_ms: Some(i64::MAX),
///         },
///     );
///     assert!(stored_receipt.is_ok(), "record admitted");
///     if let Ok(receipt) = stored_receipt {
///         assert_eq!(receipt.seq.get(), sequence, "each record retained");
///     }
/// }
/// let snapshot = store.snapshot(&filter);
/// assert!(
///     matches!(EventSnapshot::jsonl(&snapshot), Err(JsonlError::TooLarge)),
///     "escaped controls exceed 2 MiB"
/// );
/// ```
pub enum JsonlError {
    /// Encoded records and newlines exceed 2 MiB.
    TooLarge,
    /// JSON serialization or another writer failure occurred.
    Serialization,
}

/// In-memory writer enforcing the export cap before every append.
struct JsonlWriter {
    /// Successfully appended prefix, never longer than [`JSONL_CAPACITY`].
    bytes: Vec<u8>,
    /// Sticky evidence that an attempted append exceeded the byte cap.
    too_large: bool,
}
impl JsonlWriter {
    /// Returns an empty writer with capacity reserved for the entire bounded export.
    ///
    /// A fresh writer accepts exactly two MiB before rejecting a newline.
    /// See [`jsonl_writer_checks_exact_two_mib_boundary_before_appending`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/events.rs).
    fn new() -> Self {
        Self {
            bytes: Vec::with_capacity(JSONL_CAPACITY),
            too_large: false,
        }
    }
}
impl Write for JsonlWriter {
    /// Appends all `buf` bytes and returns their count, or marks overflow and errors without appending any of this
    /// chunk.
    ///
    /// Flushing preserves the full two MiB prefix even after an excess newline was refused. See
    /// [`jsonl_writer_checks_exact_two_mib_boundary_before_appending`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/events.rs).
    fn write(
        &mut self,
        buf: &[u8],
    ) -> io::Result<usize> {
        if buf.len() > JSONL_CAPACITY.saturating_sub(self.bytes.len()) {
            self.too_large = true;
            return Err(io::Error::other("event JSONL limit exceeded"));
        }
        self.bytes.extend_from_slice(buf);
        Ok(buf.len())
    }

    /// Returns success; all writes already reside in memory and require no flush operation.
    ///
    /// Flushing preserves the full two MiB prefix even after an excess newline was refused. See
    /// [`jsonl_writer_checks_exact_two_mib_boundary_before_appending`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/events.rs).
    fn flush(&mut self) -> io::Result<()> { Ok(()) }
}

/// One store also owns the coalescing and rolling console policy.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::events::{Category, EventInput, EventSink, EventStore, Severity};
/// let mut store = EventStore::default();
/// let stored_receipt = EventSink::record(
///     &mut store,
///     EventInput {
///         category: Category::Storage,
///         severity: Severity::Warn,
///         code: "storage.failed",
///         subject: Some("Draft"),
///         message: "full",
///         elapsed_ms: 7,
///         wall_clock_ms: None,
///     },
/// );
/// assert!(stored_receipt.is_ok(), "record admitted");
/// if let Ok(receipt) = stored_receipt {
///     assert!(store.contains(receipt.seq), "record retained");
/// }
/// ```
pub struct EventStore {
    /// At most 512 owned records in insertion order.
    records: VecDeque<Event>,
    /// At most 64 coalescible retained sequence identities, evicted independently of records.
    keys: VecDeque<EventSeq>,
    /// Next allocatable sequence, or `None` after the final identity is issued.
    next_seq: Option<u64>,
    /// Lifetime accounting retained across visible clears.
    counters: EventCounters,
    /// Maximum observed elapsed milliseconds, clamping backwards timestamps.
    high_water_ms: u64,
    /// Explicit opt-in for rate-limited Debug/Trace console messages.
    debug_console: bool,
    /// Last admitted Debug/Trace console timestamps; at most ten per rolling second.
    emitted: VecDeque<u64>,
    /// Retained suppression summary identity, or `None` when absent/evicted/cleared.
    rate_summary: Option<EventSeq>,
}

impl fmt::Debug for EventStore {
    /// Write bounded state metadata for `EventStore` to `f`.
    ///
    /// # Errors
    ///
    /// Return the first formatting error from `f`.
    ///
    /// A fresh store assigns a retrievable sequence to the first warning. See
    /// [`event_metadata_omits_private_text`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/state_contracts.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("EventStore")
            .field("records_count", &self.records.len())
            .field("next_seq", &self.next_seq)
            .field("counters", &self.counters)
            .finish_non_exhaustive()
    }
}

impl Default for EventStore {
    /// Returns an empty store issuing from sequence one, with debug console opt-in disabled.
    ///
    /// A fresh store assigns a retrievable sequence to the first warning. See
    /// [`event_metadata_omits_private_text`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/state_contracts.rs).
    #[inline]
    fn default() -> Self {
        Self {
            records: VecDeque::with_capacity(EVENT_CAPACITY),
            keys: VecDeque::with_capacity(COALESCER_CAPACITY),
            next_seq: Some(1),
            counters: EventCounters::default(),
            high_water_ms: 0,
            debug_console: false,
            emitted: VecDeque::with_capacity(10),
            rate_summary: None,
        }
    }
}

impl EventStore {
    /// Returns whether sequence issuance remains available; exhaustion also blocks coalescing.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::events::{EventStatus, EventStore};
    /// let store = EventStore::default();
    /// assert_eq!(
    ///     store.status(),
    ///     EventStatus::Accepting,
    ///     "fresh identity space"
    /// );
    /// ```
    #[must_use = "check whether new events can be admitted"]
    #[inline]
    pub const fn status(&self) -> EventStatus {
        if self.next_seq.is_some() {
            EventStatus::Accepting
        } else {
            EventStatus::Exhausted
        }
    }

    /// Returns lifetime insertion/eviction/repeat/console-suppression accounting.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::events::{Category, EventInput, EventSink, EventStore, Severity};
    /// let mut store = EventStore::default();
    /// let stored_receipt = EventSink::record(
    ///     &mut store,
    ///     EventInput {
    ///         category: Category::Storage,
    ///         severity: Severity::Warn,
    ///         code: "storage.failed",
    ///         subject: Some("Draft"),
    ///         message: "full",
    ///         elapsed_ms: 7,
    ///         wall_clock_ms: None,
    ///     },
    /// );
    /// assert!(stored_receipt.is_ok(), "record admitted");
    /// if let Ok(receipt) = stored_receipt {
    ///     assert_eq!(
    ///         store.counters().inserted.value,
    ///         receipt.seq.get(),
    ///         "one insertion"
    ///     );
    /// }
    /// ```
    #[must_use = "report lifetime event accounting"]
    #[inline]
    pub const fn counters(&self) -> EventCounters { self.counters }

    /// Sets Debug/Trace console opt-in to `enabled`; retained records and rolling admission history remain unchanged.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::events::{
    ///     Category,
    ///     ConsoleDisposition,
    ///     EventInput,
    ///     EventSink,
    ///     EventStore,
    ///     Severity,
    /// };
    /// let mut store = EventStore::default();
    /// store.set_debug_console(true);
    /// let stored_receipt = EventSink::record(
    ///     &mut store,
    ///     EventInput {
    ///         category: Category::Storage,
    ///         severity: Severity::Debug,
    ///         code: "storage.failed",
    ///         subject: Some("Draft"),
    ///         message: "full",
    ///         elapsed_ms: 7,
    ///         wall_clock_ms: None,
    ///     },
    /// );
    /// assert!(stored_receipt.is_ok(), "record admitted");
    /// if let Ok(receipt) = stored_receipt {
    ///     assert_eq!(receipt.console, ConsoleDisposition::Emit, "debug opted in");
    /// }
    /// ```
    #[inline]
    pub const fn set_debug_console(
        &mut self,
        enabled: bool,
    ) {
        self.debug_console = enabled;
    }

    /// Returns retained event `seq`, or `None` after eviction/clear or for an unknown identity.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::events::{Category, EventInput, EventSink, EventStore, Severity};
    /// let mut store = EventStore::default();
    /// let stored_receipt = EventSink::record(
    ///     &mut store,
    ///     EventInput {
    ///         category: Category::Storage,
    ///         severity: Severity::Warn,
    ///         code: "storage.failed",
    ///         subject: Some("Draft"),
    ///         message: "full",
    ///         elapsed_ms: 7,
    ///         wall_clock_ms: None,
    ///     },
    /// );
    /// assert!(stored_receipt.is_ok(), "record admitted");
    /// if let Ok(receipt) = stored_receipt {
    ///     assert!(store.get(receipt.seq).is_some(), "current");
    ///     store.clear();
    ///     assert!(store.get(receipt.seq).is_none(), "expired");
    /// }
    /// ```
    #[must_use = "inspect the recorded identity or value"]
    #[inline]
    pub fn get(
        &self,
        seq: EventSeq,
    ) -> Option<&Event> {
        self.records.iter().find(|entry| entry.seq == seq)
    }

    /// Returns whether event `seq` remains retained.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::events::{Category, EventInput, EventSink, EventStore, Severity};
    /// let mut store = EventStore::default();
    /// let stored_receipt = EventSink::record(
    ///     &mut store,
    ///     EventInput {
    ///         category: Category::Storage,
    ///         severity: Severity::Warn,
    ///         code: "storage.failed",
    ///         subject: Some("Draft"),
    ///         message: "full",
    ///         elapsed_ms: 7,
    ///         wall_clock_ms: None,
    ///     },
    /// );
    /// assert!(stored_receipt.is_ok(), "record admitted");
    /// if let Ok(receipt) = stored_receipt {
    ///     assert!(store.contains(receipt.seq), "current");
    ///     store.clear();
    ///     assert!(!store.contains(receipt.seq), "expired");
    /// }
    /// ```
    #[must_use = "check whether the identity is retained"]
    #[inline]
    pub fn contains(
        &self,
        seq: EventSeq,
    ) -> bool {
        self.get(seq).is_some()
    }

    /// Clears records/coalescing keys/summary; preserves identity exhaustion, lifetime counters, clocks and rate
    /// history.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::events::{Category, EventInput, EventSink, EventStore, Severity};
    /// let mut store = EventStore::default();
    /// let stored_receipt = EventSink::record(
    ///     &mut store,
    ///     EventInput {
    ///         category: Category::Storage,
    ///         severity: Severity::Warn,
    ///         code: "storage.failed",
    ///         subject: Some("Draft"),
    ///         message: "full",
    ///         elapsed_ms: 7,
    ///         wall_clock_ms: None,
    ///     },
    /// );
    /// assert!(stored_receipt.is_ok(), "record admitted");
    /// if let Ok(receipt) = stored_receipt {
    ///     assert!(store.contains(receipt.seq), "current");
    ///     store.clear();
    ///     assert!(!store.contains(receipt.seq), "expired");
    /// }
    /// ```
    #[inline]
    pub fn clear(&mut self) {
        self.records.clear();
        self.keys.clear();
        self.rate_summary = None;
    }

    /// Returns cloned oldest-first records admitted by `filter`, with whole-store and prelimit matching counts.
    /// Snapshot construction does not alter recording, coalescing or console policy.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::events::{
    ///     Category,
    ///     EventFilter,
    ///     EventInput,
    ///     EventSink,
    ///     EventStore,
    ///     Severity,
    /// };
    /// let mut store = EventStore::default();
    /// let stored_receipt = EventSink::record(
    ///     &mut store,
    ///     EventInput {
    ///         category: Category::Storage,
    ///         severity: Severity::Warn,
    ///         code: "storage.failed",
    ///         subject: Some("Draft"),
    ///         message: "full",
    ///         elapsed_ms: 7,
    ///         wall_clock_ms: None,
    ///     },
    /// );
    /// assert!(stored_receipt.is_ok(), "record admitted");
    /// if let Ok(receipt) = stored_receipt {
    ///     let filter = EventFilter::default();
    ///     let snapshot = store.snapshot(&filter);
    ///     assert_eq!(snapshot.newest(), Some(receipt.seq), "retained globally");
    ///     assert_eq!(snapshot.records().len(), 1, "visible records");
    /// }
    /// ```
    #[must_use = "consume the filtered snapshot"]
    #[inline]
    pub fn snapshot(
        &self,
        filter: &EventFilter,
    ) -> EventSnapshot {
        let matching = self.records.iter().filter(|entry| filter.matches(entry)).count();
        let records = self
            .records
            .iter()
            .filter(|entry| filter.matches(entry))
            .take(filter.limit)
            .cloned()
            .collect();
        EventSnapshot {
            records,
            status: self.status(),
            counters: self.counters,
            oldest: self.records.front().map(|entry| entry.seq),
            newest: self.records.back().map(|entry| entry.seq),
            retained: self.records.len(),
            matching,
            omitted: matching.saturating_sub(filter.limit),
        }
    }

    /// Allocates identity for `event`, ignoring its placeholder sequence, and returns the issued sequence.
    /// Evicts oldest record/key/summary at capacity; exhaustion returns an error before mutation.
    ///
    /// # Errors
    ///
    /// An exhausted sequence cannot accept a new record.
    ///
    /// The final sequence is admitted exactly once, including across clear.
    /// See [`event_final_sequence_stops_all_admission_and_survives_clear`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/events.rs).
    fn insert(
        &mut self,
        mut event: Event,
    ) -> Result<EventSeq, EventError> {
        let seq = self.next_seq.ok_or(EventError::SequenceExhausted)?;
        self.next_seq = seq.checked_add(1);
        event.seq = EventSeq(seq);
        if self.records.len() == EVENT_CAPACITY {
            if let Some(oldest) = self.records.pop_front() {
                self.keys.retain(|key| *key != oldest.seq);
                if self.rate_summary == Some(oldest.seq) {
                    self.rate_summary = None;
                }
            }
            self.counters.dropped.increment();
        }
        self.records.push_back(event);
        self.counters.inserted.increment();
        Ok(EventSeq(seq))
    }

    /// Increments retained `seq` and updates its last monotonic time plus optional Unix `wall_clock_ms`.
    /// Missing identities do nothing; exactness flags propagate independently for event and lifetime counts.
    ///
    /// An exact duplicate saturates a full count and retains its sequence.
    /// See [`event_counts_flag_actual_overflow_instead_of_claiming_exactness`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/events.rs).
    fn repeat(
        &mut self,
        seq: EventSeq,
        wall_clock_ms: Option<i64>,
    ) {
        if let Some(event) = self.records.iter_mut().find(|entry| entry.seq == seq) {
            event.count.increment();
            event.last_elapsed_ms = self.high_water_ms;
            event.last_wall_clock_ms = wall_clock_ms;
            self.counters.repeated.increment();
        }
    }

    /// Inserts/repeats the local console-suppression summary using optional Unix `wall_clock_ms`.
    /// Allocation failure at sequence exhaustion is ignored; summary never re-enters console policy.
    ///
    /// Two blocked emissions update a single retained summary.
    /// See [`rate_window_keeps_suppressed_records`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/events.rs).
    fn suppression_summary(
        &mut self,
        wall_clock_ms: Option<i64>,
    ) {
        if let Some(seq) = self.rate_summary {
            self.repeat(seq, wall_clock_ms);
            return;
        }
        // Direct bounded insertion: Info summary never re-enters console policy.
        let summary = Event {
            seq: EventSeq(0),
            category: Category::Rendering,
            severity: Severity::Info,
            code: EventCode("console.rate_limit"),
            subject: None,
            subject_truncated: false,
            message: "Debug/Trace console rate limit reached".into(),
            message_truncated: false,
            elapsed_ms: self.high_water_ms,
            last_elapsed_ms: self.high_water_ms,
            wall_clock_ms,
            last_wall_clock_ms: wall_clock_ms,
            count: DiagnosticCount {
                value: 1,
                saturated: false,
            },
        };
        self.rate_summary = self.insert(summary).ok();
    }
}

impl EventSink for EventStore {
    /// Validates `input`, clamps monotonic time, retains bounded text, and returns identity/console policy outcome.
    /// Exact untruncated Warn/Error repeats among the last 64 keys coalesce; other records allocate identity.
    /// Debug/Trace console output requires opt-in and at most ten emissions per rolling 1000 ms.
    /// Invalid codes/exhausted identity return errors before mutation; no browser I/O occurs here.
    ///
    /// A fresh store assigns a retrievable sequence to the first warning. See
    /// [`event_metadata_omits_private_text`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/state_contracts.rs).
    #[inline]
    fn record(
        &mut self,
        input: EventInput<'_>,
    ) -> Result<RecordOutcome, EventError> {
        // Validate before changing clocks, counters, identity or console slots.
        let code = EventCode::new(input.code)?;
        if self.next_seq.is_none() {
            return Err(EventError::SequenceExhausted);
        }
        self.high_water_ms = self.high_water_ms.max(input.elapsed_ms);
        let (message, message_truncated) = bounded(input.message, 512);
        let (subject, subject_truncated) = input.subject.map_or((None, false), |original| {
            let (value, truncated) = bounded(original, 128);
            (Some(value), truncated)
        });
        let coalescible =
            matches!(input.severity, Severity::Warn | Severity::Error) && !message_truncated && !subject_truncated;
        if coalescible
            && let Some(seq) = self.keys.iter().find_map(|seq| {
                self.get(*seq)
                    .filter(|entry| {
                        entry.category == input.category
                            && entry.severity == input.severity
                            && entry.code == code
                            && entry.subject.as_deref() == subject
                            && entry.message == message
                    })
                    .map(|entry| entry.seq)
            })
        {
            self.repeat(seq, input.wall_clock_ms);
            return Ok(RecordOutcome {
                seq,
                kind: RecordKind::Repeated,
                console: ConsoleDisposition::Coalesced,
            });
        }
        let event = Event {
            seq: EventSeq(0),
            category: input.category,
            severity: input.severity,
            code,
            subject: subject.map(str::to_owned),
            subject_truncated,
            message: message.into(),
            message_truncated,
            elapsed_ms: self.high_water_ms,
            last_elapsed_ms: self.high_water_ms,
            wall_clock_ms: input.wall_clock_ms,
            last_wall_clock_ms: input.wall_clock_ms,
            count: DiagnosticCount {
                value: 1,
                saturated: false,
            },
        };
        let seq = self.insert(event)?;
        if coalescible {
            if self.keys.len() == COALESCER_CAPACITY {
                drop(self.keys.drain(..1));
            }
            self.keys.push_back(seq);
        }
        let console = match input.severity {
            Severity::Warn | Severity::Error => ConsoleDisposition::Emit,
            Severity::Debug | Severity::Trace if self.debug_console => {
                // The high-water mark never precedes an emission, even after clock reversal.
                while self
                    .emitted
                    .front()
                    .is_some_and(|time| self.high_water_ms.strict_sub(*time) >= 1000)
                {
                    drop(self.emitted.drain(..1));
                }
                if self.emitted.len() < 10 {
                    self.emitted.push_back(self.high_water_ms);
                    ConsoleDisposition::Emit
                } else {
                    self.counters.console_suppressed.increment();
                    self.suppression_summary(input.wall_clock_ms);
                    ConsoleDisposition::RateLimited
                }
            }
            Severity::Trace | Severity::Debug | Severity::Info => ConsoleDisposition::RetainedOnly,
        };
        Ok(RecordOutcome {
            seq,
            kind: RecordKind::Inserted,
            console,
        })
    }
}

#[cfg(test)]
mod tests {
    //! Exhaustion, saturated count evidence and exact JSONL byte boundary regressions.

    use super::*;
    use crate::fixture_checks::{Checked as _, check, check_eq};

    /// Returns one stable coalescible editor error at monotonic millisecond one.
    ///
    /// The editor failure receives the last sequence and no subsequent admission.
    /// See [`event_final_sequence_stops_all_admission_and_survives_clear`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/events.rs).
    fn error() -> EventInput<'static> {
        EventInput {
            category: Category::Editor,
            severity: Severity::Error,
            code: "editor.error",
            subject: None,
            message: "failure",
            elapsed_ms: 1,
            wall_clock_ms: None,
        }
    }

    #[test]
    /// Issuing the final sequence disables even repeats and clearing cannot restore issuance authority.
    /// Returns unit after checking all cases.
    ///
    /// # Errors
    /// Returns the failed fixture operation or comparison.
    fn event_final_sequence_stops_all_admission_and_survives_clear() -> Result<(), String> {
        let mut store = EventStore {
            next_seq: Some(u64::MAX),
            ..EventStore::default()
        };
        let last = store.record(error()).checked()?.seq;
        check_eq!(last.get(), u64::MAX);
        check_eq!(store.status(), EventStatus::Exhausted);
        check_eq!(store.record(error()), Err(EventError::SequenceExhausted));
        check_eq!(store.counters().repeated.value, 0);
        store.clear();
        check_eq!(store.record(error()), Err(EventError::SequenceExhausted));
        Ok(())
    }

    #[test]
    /// Reaching the maximum remains exact; only a subsequent increment marks count saturation.
    /// Returns unit after checking all cases.
    ///
    /// # Errors
    /// Returns the failed fixture operation or comparison.
    fn event_counts_flag_actual_overflow_instead_of_claiming_exactness() -> Result<(), String> {
        let mut count = DiagnosticCount {
            value: u64::MAX.strict_sub(1),
            saturated: false,
        };
        count.increment();
        check_eq!(count.value, u64::MAX);
        check!(!count.saturated);
        count.increment();
        check_eq!(count.value, u64::MAX);
        check!(count.saturated);
        let mut store = EventStore::default();
        let seq = store.record(error()).checked()?.seq;
        store.records.front_mut().checked()?.count = count;
        store.counters.repeated = count;
        check_eq!(store.record(error()).checked()?.seq, seq);
        check!(store.get(seq).checked()?.count.saturated);
        check!(store.counters().repeated.saturated);
        Ok(())
    }

    #[test]
    /// An exact 2 MiB write succeeds and a subsequent newline fails without extending the retained prefix.
    /// Returns unit after checking all cases.
    ///
    /// # Errors
    /// Returns the failed fixture operation or comparison.
    fn jsonl_writer_checks_exact_two_mib_boundary_before_appending() -> Result<(), String> {
        let mut writer = JsonlWriter::new();
        writer.write_all(&vec![b'x'; 2 * 1024 * 1024]).checked()?;
        writer.flush().checked()?;
        check_eq!(writer.bytes.len(), 2 * 1024 * 1024);
        check!(writer.write_all(b"\n").is_err());
        writer.flush().checked()?;
        check_eq!(writer.bytes.len(), 2 * 1024 * 1024);
        check!(writer.bytes.iter().all(|byte| *byte == b'x'));
        check!(writer.too_large);
        Ok(())
    }

    /// Returns unit when the 11th and 12th messages are suppressed until the full second elapses.
    ///
    /// # Errors
    /// Returns the failed fixture operation or comparison.
    #[test]
    fn rate_window_keeps_suppressed_records() -> Result<(), String> {
        let mut store = EventStore::default();
        store.set_debug_console(true);
        for elapsed_ms in [1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 1000, 1001] {
            let receipt = store
                .record(EventInput {
                    severity: Severity::Debug,
                    elapsed_ms,
                    ..error()
                })
                .checked()?;
            let expected = if elapsed_ms == 0 || elapsed_ms == 1000 {
                ConsoleDisposition::RateLimited
            } else {
                ConsoleDisposition::Emit
            };
            check_eq!(receipt.console, expected);
        }
        let filter = EventFilter::new("CONSOLE.RATE_LIMIT");
        let summary = store.snapshot(&filter);
        check_eq!(summary.records().len(), 1);
        check_eq!(summary.records().first().checked()?.count.value, 2);
        check_eq!(store.counters().console_suppressed.value, 2);
        check_eq!(summary.retained, 14);

        Ok(())
    }
}
