//! Bounded application log history. RTT losses are a separate transport concern.
//!
//! Use a raw mutex suitable for the caller's cores and interrupts. Examples use
//! a local store in one execution context. Firmware keeps its store in static
//! memory with a critical-section mutex. Record order is independent of timestamps.
//!
//! # Examples
//!
//! ```rust
//! use dashboard_core::logging::{Level, LogStore};
//! use embassy_sync::blocking_mutex::raw::NoopRawMutex;
//! let store = LogStore::<NoopRawMutex>::new();
//! store.push(Level::Fault, 20, format_args!("link down"));
//! store.push(Level::Info, 21, format_args!("retry"));
//! let last_fault = store.fault();
//! assert_eq!(
//!     last_fault.map(|entry| entry.timestamp_ms),
//!     Some(20),
//!     "retain the explicit fault"
//! );
//! let newest = store.window(None).and_then(|window| window.newest);
//! assert_eq!(newest, Some(2), "both append attempts succeeded");
//! ```
use core::cell::RefCell;
use core::sync::atomic::{AtomicU32, Ordering};
use core::{fmt, mem};

use embassy_sync::blocking_mutex::Mutex as BlockingMutex;
use embassy_sync::blocking_mutex::raw::RawMutex;
use embassy_sync::mutex::Mutex;
use heapless::{String, Vec};

use crate::acquisition::DashboardSnapshot;
use crate::samples::{Quality, SensorId};
use crate::warning_state::WarningFeedback;

/// Maximum retained chronological records; the next accepted record evicts the oldest.
pub const LOG_ENTRIES: usize = 128;
/// Maximum UTF-8 message bytes, excluding timestamp/severity stored separately.
pub const LOG_MSG_LEN: usize = 40;
/// Maximum copied history rows in one display snapshot, excluding the protected fault row.
pub const VISIBLE_LINES: usize = 12;

/// A tiny observer of the already-owned snapshot, never another acquisition owner.
/// Baseline capture is quiet. Effective freshness includes elapsed-time staleness.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::acquisition::DashboardSnapshot;
/// use dashboard_core::logging::{LogStore, QualityTransitions};
/// use embassy_sync::blocking_mutex::raw::NoopRawMutex;
/// let store = LogStore::<NoopRawMutex>::new();
/// let mut observer = QualityTransitions::new();
/// let baseline = {
///     observer.log(&store, &DashboardSnapshot::EMPTY, 0);
///     store.window(None).map(|window| window.entries.len())
/// };
/// assert_eq!(baseline, Some(0), "quiet first observation");
/// ```
#[derive(Debug)]
pub struct QualityTransitions {
    /// Last observed effective quality in `SensorId` order, including elapsed-time expiry.
    previous: [Quality; 8],
    /// Whether the quiet initial baseline has been captured.
    initialized: bool,
}
impl Default for QualityTransitions {
    /// Returns a quiet, uninitialized quality observer.
    ///
    /// The initial unknown snapshot is quiet.
    /// See [`busy_transition_preserves_fault_and_debug_privacy`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/logging.rs).
    #[inline]
    fn default() -> Self { Self::new() }
}
impl QualityTransitions {
    /// Returns an observer whose first snapshot establishes a baseline without logs.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::acquisition::DashboardSnapshot;
    /// use dashboard_core::logging::{LogStore, QualityTransitions};
    /// use embassy_sync::blocking_mutex::raw::NoopRawMutex;
    /// let store = LogStore::<NoopRawMutex>::new();
    /// let mut observer = QualityTransitions::new();
    /// let unchanged = {
    ///     observer.log(&store, &DashboardSnapshot::EMPTY, 0);
    ///     observer.log(&store, &DashboardSnapshot::EMPTY, 10);
    ///     store.window(None).map(|window| window.entries.len())
    /// };
    /// assert_eq!(unchanged, Some(0), "unknown remains unknown");
    /// ```
    #[must_use = "retain the baseline between observations"]
    #[inline]
    pub const fn new() -> Self {
        Self {
            previous: [Quality::Unknown; 8],
            initialized: false,
        }
    }

    /// Compares `snapshot` effective qualities at `now_ms` milliseconds with the
    /// previous observation and attempts Info entries in `store` for changes.
    /// Advances the baseline even when logging loses a record; never replaces
    /// explicit fault storage. Caller supplies its already accepted coherent source.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::acquisition::DashboardSnapshot;
    /// use dashboard_core::logging::{LogStore, QualityTransitions};
    /// use dashboard_core::samples::Quality;
    /// use embassy_sync::blocking_mutex::raw::NoopRawMutex;
    /// let store = LogStore::<NoopRawMutex>::new();
    /// let mut observer = QualityTransitions::new();
    /// let mut snapshot = DashboardSnapshot::EMPTY;
    /// observer.log(&store, &snapshot, 0);
    /// snapshot.metadata_mut()[0].quality = Quality::TransportError;
    /// let newest = {
    ///     observer.log(&store, &snapshot, 4);
    ///     store.window(None).and_then(|window| window.newest)
    /// };
    /// assert_eq!(newest, Some(1), "one lost link");
    /// assert_eq!(store.fault(), None, "derived events are informational");
    /// ```
    #[inline]
    pub fn log<M>(
        &mut self,
        store: &LogStore<M>,
        snapshot: &DashboardSnapshot,
        now_ms: u64,
    ) where
        M: RawMutex,
    {
        for (id, slot) in SensorId::ALL.into_iter().zip(&mut self.previous) {
            let quality = snapshot.quality(id, now_ms);
            let previous = mem::replace(slot, quality);
            if self.initialized && previous != quality {
                // Only Info: a derivative quality transition cannot replace
                // the latest explicit transport/watchdog/transfer fault.
                store.push(
                    Level::Info,
                    now_ms,
                    format_args!("{}: {} -> {}", id.label(), previous.label(), quality.label()),
                );
            }
        }
        self.initialized = true;
    }
}

/// Caller invokes once when its existing request owner consumes a result.
///
/// Returns `true` only when `feedback` is Rejected and an Info append was attempted
/// in `store` at `now_ms` milliseconds; contention/exhaustion may still drop history.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::logging::{LogStore, log_warning_rejection};
/// use dashboard_core::warning_state::WarningFeedback;
/// use embassy_sync::blocking_mutex::raw::NoopRawMutex;
/// let store = LogStore::<NoopRawMutex>::new();
/// assert!(
///     !log_warning_rejection(&store, WarningFeedback::Pending, 10),
///     "still awaiting a result"
/// );
/// assert!(
///     log_warning_rejection(&store, WarningFeedback::Rejected, 12),
///     "report the refusal"
/// );
/// ```
#[inline]
pub fn log_warning_rejection<M>(
    store: &LogStore<M>,
    feedback: WarningFeedback,
    now_ms: u64,
) -> bool
where
    M: RawMutex,
{
    if feedback != WarningFeedback::Rejected {
        return false;
    }
    store.push(Level::Info, now_ms, format_args!("Warning ack rejected"));
    true
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
/// Bounded UTF-8 prefix with sticky formatting/truncation failure evidence.
///
/// # Examples
///
/// ```rust
/// use core::fmt::Write as _;
///
/// use dashboard_core::logging::Message;
/// let mut message = Message::new();
/// assert_eq!(message.write_str("start"), Ok(()), "fits");
/// assert_eq!(message.as_str(), "start", "no decoration");
/// ```
pub struct Message {
    /// Valid UTF-8 prefix of at most 40 bytes; no ellipsis is appended.
    text: String<LOG_MSG_LEN>,
    /// A write exceeded capacity or entry formatting otherwise failed.
    truncated: bool,
}
impl Message {
    /// Returns empty text with no truncation evidence.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::logging::Message;
    /// let message = Message::new();
    /// assert_eq!(message.as_str(), "", "empty prefix");
    /// ```
    #[must_use = "retain the message for writing"]
    #[inline]
    pub const fn new() -> Self {
        Self {
            text: String::new(),
            truncated: false,
        }
    }

    /// Returns the retained UTF-8 prefix, including any control characters before display sanitization.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use core::fmt::Write as _;
    ///
    /// use dashboard_core::logging::Message;
    /// let mut message = Message::new();
    /// assert_eq!(message.write_str("line\nnext"), Ok(()), "fits");
    /// assert_eq!(message.as_str(), "line\nnext", "rendering sanitizes later");
    /// ```
    #[must_use = "read the retained UTF-8 prefix"]
    #[inline]
    pub fn as_str(&self) -> &str { &self.text }

    /// Returns whether any formatting/write attempt failed or exceeded capacity.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use core::fmt::Write as _;
    ///
    /// use dashboard_core::logging::Message;
    /// let mut message = Message::new();
    /// assert!(
    ///     message
    ///         .write_str("01234567890123456789012345678901234567890")
    ///         .is_err(),
    ///     "past 40 bytes"
    /// );
    /// assert!(message.truncated(), "retain the failure");
    /// assert_eq!(message.as_str().len(), 40, "bounded prefix");
    /// ```
    #[must_use = "inspect whether formatting lost data"]
    #[inline]
    pub const fn truncated(&self) -> bool { self.truncated }
}
impl fmt::Write for Message {
    /// Appends the largest UTF-8-aligned prefix of `s` that fits.
    ///
    /// # Errors
    ///
    /// Returns a formatting error after truncation. Once truncated, the
    /// prefix is final and every subsequent write fails without mutation.
    ///
    /// A four-byte glyph cannot occupy three remaining bytes.
    /// See [`truncation_is_sticky_at_utf8_boundaries`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/logging.rs).
    #[inline]
    fn write_str(
        &mut self,
        s: &str,
    ) -> fmt::Result {
        if self.truncated {
            return Err(fmt::Error);
        }
        let available = LOG_MSG_LEN.strict_sub(self.text.len());
        let end = s.floor_char_boundary(available);
        // Keep the logger fallible even if the boundary invariant changes.
        // A panicking split also drags string-range formatting into the image.
        let Some((prefix, rest)) = s.split_at_checked(end) else {
            self.truncated = true;
            return Err(fmt::Error);
        };
        self.truncated = self.text.push_str(prefix).is_err() || !rest.is_empty();
        if self.truncated { Err(fmt::Error) } else { Ok(()) }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
/// Whether an event may replace the separately protected latest explicit fault.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::logging::Level;
/// assert_ne!(
///     Level::Info,
///     Level::Fault,
///     "only faults replace the protected entry"
/// );
/// ```
pub enum Level {
    #[default]
    /// Informational history only, including derived quality/acknowledgment events.
    Info,
    /// Explicit failure retained independently of history eviction/contention.
    Fault,
}
impl Level {
    /// Returns the single-character display prefix `I` or `F`.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::logging::Level;
    /// assert_eq!(Level::Fault.prefix(), 'F', "fault row");
    /// assert_eq!(Level::Info.prefix(), 'I', "history row");
    /// ```
    #[must_use = "use the display severity code"]
    #[inline]
    pub const fn prefix(self) -> char {
        match self {
            Self::Info => 'I',
            Self::Fault => 'F',
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
/// Formatted log event before a history sequence is assigned.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::logging::{Entry, Level};
/// let entry = Entry::new(Level::Fault, 100_001, format_args!("scan stopped"));
/// assert_eq!(entry.timestamp_ms, 100_001, "store the full clock");
/// ```
pub struct Entry {
    /// Severity controlling the protected fault copy.
    pub level: Level,
    /// Caller-supplied boot-relative milliseconds; not validated for ordering.
    pub timestamp_ms: u64,
    /// Bounded UTF-8 text and explicit truncation evidence.
    pub message: Message,
}
impl Entry {
    /// Empty informational placeholder used only for unused ring slots.
    pub const EMPTY: Self = Self {
        level: Level::Info,
        timestamp_ms: 0,
        message: Message::new(),
    };

    /// Returns an entry with `level`, caller clock `timestamp_ms` in milliseconds
    /// and formatted `args`. Keeps a valid prefix on formatting failure and marks
    /// truncation. User-provided formatting runs here before storage locks.
    ///
    /// # Panics
    ///
    /// Panics if a caller-provided formatter panics.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::logging::{Entry, Level};
    /// let entry = Entry::new(Level::Fault, 100_001, format_args!("scan stopped"));
    /// assert_eq!(entry.message.as_str(), "scan stopped", "text only");
    /// ```
    #[must_use = "insert or inspect the formatted event"]
    #[inline]
    pub fn new(
        level: Level,
        timestamp_ms: u64,
        args: fmt::Arguments<'_>,
    ) -> Self {
        let mut message = Message::new();
        if fmt::write(&mut message, args).is_err() {
            message.truncated = true;
        }
        Self {
            level,
            timestamp_ms,
            message,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Accepted history event paired with a never-reused chronological sequence.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::logging::{Entry, LogBuffer, Record};
/// let mut ring = LogBuffer::new();
/// assert!(ring.push(Entry::EMPTY), "first record");
/// let record: Option<Record> = ring.window(None).entries.pop();
/// assert_eq!(
///     record.map(|row| row.sequence),
///     Some(1),
///     "one-based sequence"
/// );
/// ```
pub struct Record {
    /// One-based append identity, independent of potentially unordered event timestamps.
    pub sequence: u64,
    /// Original bounded event, including severity and full millisecond timestamp.
    pub entry: Entry,
}

/// Owned history snapshot; no storage lock survives its construction.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::logging::{Entry, LogBuffer, Window};
/// let mut ring = LogBuffer::new();
/// assert!(ring.push(Entry::EMPTY), "initial append");
/// let window = ring.window(None);
/// assert!(ring.push(Entry::EMPTY), "subsequent append");
/// assert!(
///     matches!(
///         window,
///         Window {
///             entries,
///             newest: Some(1),
///             overwritten: 0,
///         } if entries.len() == 1
///     ),
///     "the copy remains unchanged"
/// );
/// ```
pub struct Window {
    /// At most 12 records in oldest-to-newest order within the selected window.
    pub entries: Vec<Record, VISIBLE_LINES>,
    /// Latest retained sequence anywhere in the ring, or `None` when empty.
    pub newest: Option<u64>,
    /// Total accepted records evicted from the ring, excluding rejected append attempts.
    pub overwritten: u64,
}

/// Fixed 128-record ring with sequence anchors stable until their records are evicted.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::logging::{Entry, LogBuffer};
/// let mut ring = LogBuffer::new();
/// assert!(ring.push(Entry::EMPTY), "accept the first event");
/// assert_eq!(ring.window(None).newest, Some(1), "issue one identity");
/// ```
pub struct LogBuffer {
    /// Physical ring slots; only the `count` entries preceding `head` are live.
    entries: [Record; LOG_ENTRIES],
    /// Next overwrite position modulo capacity.
    head: usize,
    /// Retained record count in `0..=128`.
    count: usize,
    /// Last assigned sequence, zero while empty; exhaustion permanently stops admission.
    sequence: u64,
}
impl Default for LogBuffer {
    /// Returns an empty ring with no issued sequences.
    ///
    /// The first accepted event receives sequence one.
    /// See [`busy_transition_preserves_fault_and_debug_privacy`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/logging.rs).
    #[inline]
    fn default() -> Self { Self::new() }
}
impl LogBuffer {
    /// Returns empty fixed storage whose first accepted record has sequence one.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::logging::LogBuffer;
    /// let ring = LogBuffer::new();
    /// assert_eq!(ring.window(None).newest, None, "no sequence assigned");
    /// ```
    #[must_use = "retain the ring to keep its sequence history"]
    #[inline]
    pub const fn new() -> Self {
        Self {
            entries: [const {
                Record {
                    sequence: 0,
                    entry: Entry::EMPTY,
                }
            }; LOG_ENTRIES],
            head: 0,
            count: 0,
            sequence: 0,
        }
    }

    /// Exhaustion is terminal: never alias an earlier sequence or anchor.
    /// Appends `entry`, evicting the oldest when full. Returns `false` without
    /// mutation at sequence exhaustion, or `true` after assignment and insertion.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::logging::{Entry, LogBuffer};
    /// let mut ring = LogBuffer::new();
    /// assert!(ring.push(Entry::EMPTY), "first event");
    /// assert!(
    ///     ring.push(Entry::EMPTY),
    ///     "same timestamp is still a new event"
    /// );
    /// assert_eq!(ring.window(None).newest, Some(2), "sequence orders rows");
    /// ```
    #[inline]
    pub fn push(
        &mut self,
        entry: Entry,
    ) -> bool {
        let Some(next) = self.sequence.checked_add(1) else {
            return false;
        };
        let Some(slot) = self.entries.get_mut(self.head) else {
            return false;
        };
        *slot = Record { sequence: next, entry };
        self.sequence = next;
        self.head = self.head.strict_add(1).strict_rem(LOG_ENTRIES);
        self.count = self.count.strict_add(1).min(LOG_ENTRIES);
        true
    }

    /// Returns inclusive oldest/newest retained sequence bounds, or `None` when empty.
    ///
    /// At sequence exhaustion a full buffer retains exactly 128 events.
    /// See [`terminal_ring_preserves_complete_windows`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/logging.rs).
    fn bounds(&self) -> Option<(u64, u64)> {
        let previous = u64::try_from(self.count.checked_sub(1)?).ok()?;
        Some((self.sequence.checked_sub(previous)?, self.sequence))
    }

    /// Returns the ending sequence for `anchor` (`None` follows newest), clamped
    /// to retain a full available window; empty history returns `None`.
    ///
    /// An expired anchor clamps to the oldest complete twelve-row window.
    /// See [`terminal_ring_preserves_complete_windows`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/logging.rs).
    fn end(
        &self,
        anchor: Option<u64>,
    ) -> Option<u64> {
        let (oldest, newest) = self.bounds()?;
        let prior_rows = u64::try_from(self.count.min(VISIBLE_LINES).checked_sub(1)?).ok()?;
        let earliest = oldest.checked_add(prior_rows)?;
        Some(anchor.unwrap_or(newest).clamp(earliest, newest))
    }

    /// Negative rotation moves into history. A missing anchor follows the newest entry.
    ///
    /// Returns the adjusted `anchor` after signed row `delta`, saturating/clamping
    /// to retained history. Returns `None` at newest or on an empty ring; does not mutate storage.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::logging::{Entry, LogBuffer};
    /// let mut ring = LogBuffer::new();
    /// for _ in 0..13_u8 {
    ///     assert!(ring.push(Entry::EMPTY), "append");
    /// }
    /// let anchor = ring.scroll(None, -1);
    /// assert_eq!(anchor, Some(12), "previous full window");
    /// assert_eq!(ring.scroll(anchor, i32::MAX), None, "resume live display");
    /// ```
    #[must_use = "store the returned anchor to preserve scroll position"]
    #[inline]
    pub fn scroll(
        &self,
        anchor: Option<u64>,
        delta: i32,
    ) -> Option<u64> {
        let current = self.end(anchor)?;
        let desired = current.saturating_add_signed(i64::from(delta));
        let end = self.end(Some(desired))?;
        (end != self.sequence).then_some(end)
    }

    /// Returns an owned chronological window ending at `anchor`; `None` follows
    /// newest, expired/out-of-range anchors clamp, and an empty ring yields no entries.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::logging::{Entry, LogBuffer};
    /// let mut ring = LogBuffer::new();
    /// for _ in 0..129_u16 {
    ///     assert!(ring.push(Entry::EMPTY), "append");
    /// }
    /// let window = ring.window(Some(1));
    /// assert_eq!(window.overwritten, 1, "evict the first record");
    /// assert_eq!(
    ///     window.entries.first().map(|record| record.sequence),
    ///     Some(2),
    ///     "clamp expired anchor"
    /// );
    /// ```
    #[must_use = "consume the captured rows"]
    #[inline]
    pub fn window(
        &self,
        anchor: Option<u64>,
    ) -> Window {
        let retained = self.bounds();
        let mut window = Window {
            entries: Vec::new(),
            newest: retained.map(|(_, newest)| newest),
            overwritten: retained.map_or(0, |(oldest, _)| oldest.saturating_sub(1)),
        };
        let Some(end) = self.end(anchor) else {
            return window;
        };
        let visible = self.count.min(VISIBLE_LINES);
        // The clamped end skips at most count - visible newer records.
        // Step backwards from the next free slot, then copy at most twelve
        // entries in chronological order across a possible ring wrap.
        let Ok(newer) = usize::try_from(self.sequence.strict_sub(end)) else {
            return window;
        };
        let first = self.head.strict_add(LOG_ENTRIES).strict_sub(visible).strict_sub(newer);
        for offset in 0..visible {
            let index = first.strict_add(offset).strict_rem(LOG_ENTRIES);
            let Some(record) = self.entries.get(index) else {
                window.entries.clear();
                break;
            };
            if window.entries.push(record.clone()).is_err() {
                window.entries.clear();
                break;
            }
        }
        window
    }
}

#[derive(Clone, Copy, Debug)]
/// Independently sampled saturating loss counters; not atomic with a history window.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::logging::{Counters, Level, LogStore};
/// use embassy_sync::blocking_mutex::raw::NoopRawMutex;
/// let store = LogStore::<NoopRawMutex>::new();
/// store.push(Level::Fault, 1, format_args!("first"));
/// store.push(Level::Fault, 2, format_args!("second"));
/// let counters: Counters = store.counters();
/// assert_eq!(counters.fault_replacements, 1, "replace a prior fault");
/// ```
pub struct Counters {
    /// Push attempts dropped because the history lock was busy.
    pub contention: u32,
    /// Entries whose formatter failed or exceeded the message byte capacity.
    pub truncated: u32,
    /// Push attempts rejected after sequence exhaustion.
    pub exhausted: u32,
    /// Explicit faults replacing an already occupied protected fault slot.
    pub fault_replacements: u32,
}
/// Saturating-increments `counter` with relaxed atomic ordering; supplies statistics, not synchronization.
///
/// A contended append cannot wrap an already saturated loss counter.
/// See [`fault_survives_a_busy_history_and_counters_saturate`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/logging.rs).
fn count(counter: &AtomicU32) {
    if let Err(current) = counter.try_update(Ordering::Relaxed, Ordering::Relaxed, |value| value.checked_add(1)) {
        // checked_add returns None only at saturation. Do not retry a full counter.
        debug_assert_eq!(current, u32::MAX, "only saturation can stop the update");
    }
}

/// Concurrent bounded history plus an independently protected latest explicit fault.
///
/// `M` must support the caller's IRQ/core context. Formatting occurs outside locks;
/// history uses try-lock only, and fault/history locks are never nested.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::logging::{Level, LogStore};
/// use embassy_sync::blocking_mutex::raw::NoopRawMutex;
/// let store = LogStore::<NoopRawMutex>::new();
/// store.push(Level::Info, 1, format_args!("ready"));
/// assert_eq!(
///     store.fault(),
///     None,
///     "information does not occupy the fault slot"
/// );
/// ```
pub struct LogStore<M: RawMutex> {
    /// Async-mutex storage accessed only with nonawaiting try-lock operations here.
    history: Mutex<M, LogBuffer>,
    // Separate bounded copy; informational history contention/eviction cannot
    // discard the latest explicit fault. Never nest this with the history lock.
    /// Latest explicit fault, copied under a separate short raw-mutex critical section.
    fault: BlockingMutex<M, RefCell<Option<Entry>>>,
    /// Saturating history-contention append loss count.
    contention: AtomicU32,
    /// Saturating message formatting/truncation count.
    truncated: AtomicU32,
    /// Saturating history sequence-exhaustion loss count.
    exhausted: AtomicU32,
    /// Saturating count of overwrites of the independent fault copy.
    fault_replacements: AtomicU32,
}
impl<M: RawMutex> Default for LogStore<M> {
    /// Returns an empty store with no fault or recorded losses.
    ///
    /// Fresh storage starts without a protected fault or a recorded transition.
    /// See [`busy_transition_preserves_fault_and_debug_privacy`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/logging.rs).
    #[inline]
    fn default() -> Self { Self::new() }
}
impl<M: RawMutex> LogStore<M> {
    /// Returns empty bounded history, an empty protected fault slot and zero counters.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::logging::LogStore;
    /// use embassy_sync::blocking_mutex::raw::NoopRawMutex;
    /// let store = LogStore::<NoopRawMutex>::new();
    /// assert_eq!(store.counters().contention, 0, "fresh loss counters");
    /// ```
    #[must_use = "retain the store for the lifetime of the log"]
    #[inline]
    pub const fn new() -> Self {
        Self {
            history: Mutex::new(LogBuffer::new()),
            fault: BlockingMutex::new(RefCell::new(None)),
            contention: AtomicU32::new(0),
            truncated: AtomicU32::new(0),
            exhausted: AtomicU32::new(0),
            fault_replacements: AtomicU32::new(0),
        }
    }

    /// Formats `args` at `timestamp_ms` boot-relative milliseconds and severity
    /// `level`, then attempts history insertion without awaiting its lock.
    /// Fault entries update the independent protected copy even if history is busy
    /// or exhausted. Loss and truncation are counted. Timestamps may arrive
    /// out of order. Neither storage lock remains held during counter updates.
    ///
    /// # Panics
    ///
    /// A caller-provided formatter can panic before either storage lock is taken.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::logging::{Level, LogStore};
    /// use embassy_sync::blocking_mutex::raw::NoopRawMutex;
    /// let store = LogStore::<NoopRawMutex>::new();
    /// let retained = {
    ///     store.push(Level::Fault, 7, format_args!("timeout"));
    ///     store.fault()
    /// };
    /// assert_eq!(
    ///     retained.map(|event| event.timestamp_ms),
    ///     Some(7),
    ///     "protected copy"
    /// );
    /// ```
    #[inline]
    pub fn push(
        &self,
        level: Level,
        timestamp_ms: u64,
        args: fmt::Arguments<'_>,
    ) {
        // Formatting is outside both locks. The formatter stops at its bound.
        let entry = Entry::new(level, timestamp_ms, args);
        if entry.message.truncated() {
            count(&self.truncated);
        }
        if level == Level::Fault {
            let replaced = self
                .fault
                .lock(|slot| slot.borrow_mut().replace(entry.clone()).is_some());
            if replaced {
                count(&self.fault_replacements);
            }
        }
        // Release the history guard before updating a separate loss counter.
        match self.history.try_lock().map(|mut history| history.push(entry)) {
            Ok(true) => {}
            Ok(false) => count(&self.exhausted),
            Err(_) => count(&self.contention),
        }
    }

    /// Returns an owned window for ending sequence `anchor` (`None` follows latest),
    /// or `None` when history is busy. Read contention does not increment append-loss counters.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::logging::{Level, LogStore};
    /// use embassy_sync::blocking_mutex::raw::NoopRawMutex;
    /// let store = LogStore::<NoopRawMutex>::new();
    /// let initial = store.window(None);
    /// assert!(initial.is_some(), "idle storage is readable");
    /// assert_eq!(initial.and_then(|rows| rows.newest), None, "no records yet");
    /// store.push(Level::Info, 0, format_args!("boot"));
    /// assert_eq!(
    ///     store.window(None).and_then(|rows| rows.newest),
    ///     Some(1),
    ///     "first sequence"
    /// );
    /// ```
    #[inline]
    pub fn window(
        &self,
        anchor: Option<u64>,
    ) -> Option<Window> {
        self.history.try_lock().ok().map(|history| history.window(anchor))
    }

    /// Adjusts `anchor` by signed row `delta` under a history try-lock. Returns
    /// `false` without changing it when busy, or `true` after clamping/follow-latest resolution.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::logging::{Level, LogStore};
    /// use embassy_sync::blocking_mutex::raw::NoopRawMutex;
    /// let store = LogStore::<NoopRawMutex>::new();
    /// for at in 0..13_u64 {
    ///     store.push(Level::Info, at, format_args!("tick"));
    /// }
    /// let mut anchor = None;
    /// assert!(store.scroll(&mut anchor, -1), "history available");
    /// assert_eq!(anchor, Some(12), "one event before live");
    /// ```
    #[inline]
    pub fn scroll(
        &self,
        anchor: &mut Option<u64>,
        delta: i32,
    ) -> bool {
        let Ok(history) = self.history.try_lock() else {
            return false;
        };
        *anchor = history.scroll(*anchor, delta);
        true
    }

    /// Returns a short-lock copy of the latest explicit fault, or `None` before one is recorded.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::logging::{Level, LogStore};
    /// use embassy_sync::blocking_mutex::raw::NoopRawMutex;
    /// let store = LogStore::<NoopRawMutex>::new();
    /// assert_eq!(store.fault(), None, "no fault yet");
    /// store.push(Level::Fault, 99, format_args!("offline"));
    /// store.push(Level::Info, 100, format_args!("restored"));
    /// assert_eq!(
    ///     store.fault().map(|event| event.timestamp_ms),
    ///     Some(99),
    ///     "retain last fault"
    /// );
    /// ```
    #[inline]
    pub fn fault(&self) -> Option<Entry> { self.fault.lock(|slot| slot.borrow().clone()) }

    /// Independent saturating counters; not a transaction with a history snapshot.
    /// Returns relaxed atomic observations of the four statistics.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::logging::{Level, LogStore};
    /// use embassy_sync::blocking_mutex::raw::NoopRawMutex;
    /// let store = LogStore::<NoopRawMutex>::new();
    /// store.push(
    ///     Level::Info,
    ///     3,
    ///     format_args!("01234567890123456789012345678901234567890"),
    /// );
    /// assert_eq!(store.counters().truncated, 1, "one oversized entry");
    /// ```
    #[inline]
    pub fn counters(&self) -> Counters {
        Counters {
            contention: self.contention.load(Ordering::Relaxed),
            truncated: self.truncated.load(Ordering::Relaxed),
            exhausted: self.exhausted.load(Ordering::Relaxed),
            fault_replacements: self.fault_replacements.load(Ordering::Relaxed),
        }
    }
}

/// Each source transition is logged by one observer.
impl !Copy for QualityTransitions {}

impl fmt::Debug for Window {
    /// Show window bounds without formatting any message text.
    ///
    /// # Errors
    ///
    /// Returns any error writing this summary to `f`.
    ///
    /// A retained message stays out of diagnostic text.
    /// See [`busy_transition_preserves_fault_and_debug_privacy`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/logging.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("Window")
            .field("entries_len", &self.entries.len())
            .field("newest", &self.newest)
            .field("overwritten", &self.overwritten)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for LogBuffer {
    /// Report retention and append position without copying user log messages.
    ///
    /// # Errors
    ///
    /// Returns any error writing this summary to `f`.
    ///
    /// A retained message stays out of diagnostic text.
    /// See [`busy_transition_preserves_fault_and_debug_privacy`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/logging.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("LogBuffer")
            .field("count", &self.count)
            .field("sequence", &self.sequence)
            .finish_non_exhaustive()
    }
}

impl<M: RawMutex> fmt::Debug for LogStore<M> {
    /// Read only relaxed loss counters, never lock history or format fault messages.
    ///
    /// # Errors
    ///
    /// Returns any error writing this summary to `f`.
    ///
    /// The protected message stays out of diagnostic text.
    /// See [`busy_transition_preserves_fault_and_debug_privacy`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/logging.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("LogStore")
            .field("counters", &self.counters())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
#[cfg(not(target_os = "none"))]
/// Host regressions for separate fault ownership, saturation and terminal sequence exhaustion.
mod tests {
    use core::fmt::Write as _;

    use embassy_sync::blocking_mutex::raw::{CriticalSectionRawMutex, NoopRawMutex};

    use super::*;
    #[test]
    /// Holds history busy while checking retained fault, unchanged scroll and saturating loss counters.
    ///
    /// # Panics
    ///
    /// Panics if history contention destroys a fault, moves the anchor or wraps the loss count.
    fn fault_survives_a_busy_history_and_counters_saturate() {
        let store = LogStore::<CriticalSectionRawMutex>::new();
        let guard = store.history.try_lock();
        assert!(guard.is_ok(), "hold the history lock");
        store.push(Level::Fault, 77, format_args!("fault"));
        assert_eq!(store.fault().map(|entry| entry.timestamp_ms), Some(77));
        assert_eq!(store.counters().contention, 1);
        assert!(store.window(None).is_none());
        let mut anchor = Some(3);
        assert!(!store.scroll(&mut anchor, 1));
        assert_eq!(anchor, Some(3));
        drop(guard);
        store.contention.store(u32::MAX, Ordering::Relaxed);
        let busy = store.history.try_lock();
        assert!(busy.is_ok(), "hold the history lock at saturation");
        store.push(Level::Info, 78, format_args!("info"));
        assert_eq!(store.counters().contention, u32::MAX);
        drop(busy);
        assert!(store.window(None).is_some(), "released storage remains readable");
    }
    #[test]
    /// Confirms exhausted history freezes its last record while protected fault storage still advances.
    ///
    /// # Panics
    ///
    /// Panics if the final record changes or the independent fault and loss count are missing.
    fn sequence_exhaustion_keeps_last_record_and_never_wraps() {
        let store = LogStore::<CriticalSectionRawMutex>::new();
        let seed = store.history.try_lock().map(|mut history| {
            history.sequence = u64::MAX - 1;
        });
        assert!(seed.is_ok(), "seed the terminal sequence");
        store.push(Level::Info, 1, format_args!("last"));
        store.push(Level::Fault, 2, format_args!("still retained"));
        let window = store.window(None);
        let last = window.as_ref().and_then(|history| history.entries.first());
        assert_eq!(last.map(|record| record.sequence), Some(u64::MAX));
        assert_eq!(last.map(|record| record.entry.message.as_str()), Some("last"));
        assert_eq!(store.counters().exhausted, 1);
        assert_eq!(store.fault().map(|entry| entry.timestamp_ms), Some(2));
    }

    /// The oldest full screen and the last record still clamp correctly at sequence exhaustion.
    ///
    /// # Panics
    ///
    /// Panics if wraparound loses a row, revives an expired anchor or reuses a sequence.
    #[test]
    fn terminal_ring_preserves_complete_windows() {
        let mut history = LogBuffer::default();
        assert_eq!(history.bounds(), None);
        history.sequence = u64::MAX - 130;
        for timestamp in 1_u64..=130 {
            assert!(history.push(Entry::new(Level::Info, timestamp, format_args!("retained"))));
        }
        let oldest = u64::MAX - 127;
        let earliest = u64::MAX - 116;
        assert_eq!(history.bounds(), Some((oldest, u64::MAX)));
        assert_eq!(history.end(Some(1)), Some(earliest));
        assert_eq!(history.scroll(None, i32::MIN), Some(earliest));
        assert_eq!(history.scroll(Some(earliest), i32::MAX), None);
        let window = history.window(Some(0));
        assert_eq!(window.entries.len(), VISIBLE_LINES);
        assert_eq!(window.entries.first().map(|record| record.entry.timestamp_ms), Some(3));
        assert_eq!(window.entries.last().map(|record| record.entry.timestamp_ms), Some(14));
        assert_eq!(window.overwritten, u64::MAX - 128);
        assert!(!history.push(Entry::EMPTY));
        assert_eq!(window.entries, history.window(Some(earliest)).entries);
    }

    /// Rejecting part of a multibyte glyph must never admit a later suffix in its place.
    ///
    /// # Panics
    ///
    /// Panics if any split boundary changes a prefix or clears the failure flag.
    #[test]
    fn truncation_is_sticky_at_utf8_boundaries() {
        for character in ['X', '\u{E9}', '\u{4E2D}', '\u{1F980}'] {
            for available in 0..=character.len_utf8() {
                let mut message = Message::default();
                let prefix = LOG_MSG_LEN.strict_sub(available);
                for _ in 0..prefix {
                    assert_eq!(message.write_char('a'), Ok(()));
                }
                let fits = available == character.len_utf8();
                assert_eq!(message.write_char(character).is_ok(), fits);
                assert_eq!(message.truncated(), !fits);
                assert_eq!(message.as_str().ends_with(character), fits);
                assert_eq!(message.as_str().len(), if fits { LOG_MSG_LEN } else { prefix });
                let retained = message.as_str().len();
                assert!(message.write_str("x").is_err());
                assert_eq!(message.as_str().len(), retained);
                assert!(message.truncated());
            }
        }
    }

    /// A failed formatting callback can report a nested event before the outer fault is published.
    ///
    /// # Panics
    ///
    /// Panics if formatting holds a storage lock or its prefix and failure count are lost.
    #[test]
    fn formatter_failure_preserves_prefix_and_nested_entry() {
        /// Formatter with a real nested write and a deliberate diagnostic failure.
        struct Nested<'store>(
            /// Same store receiving both events, so the nested append tests lock ordering.
            &'store LogStore<NoopRawMutex>,
        );
        impl fmt::Display for Nested<'_> {
            /// Writes a prefix to `f` after the nested entry.
            ///
            /// # Errors
            ///
            /// Returns an error after the prefix or at the first sink failure.
            fn fmt(
                &self,
                f: &mut fmt::Formatter<'_>,
            ) -> fmt::Result {
                self.0.push(Level::Info, 2, format_args!("inner"));
                f.write_str("prefix")?;
                Err(fmt::Error)
            }
        }
        let store = LogStore::<NoopRawMutex>::default();
        store.push(Level::Fault, 1, format_args!("{}", Nested(&store)));
        let history = store.window(None);
        assert_eq!(history.as_ref().and_then(|window| window.newest), Some(2));
        let first = history.as_ref().and_then(|window| window.entries.first());
        assert_eq!(first.map(|row| row.entry.message.as_str()), Some("inner"));
        let fault = store.fault();
        assert_eq!(fault.as_ref().map(|entry| entry.message.as_str()), Some("prefix"));
        assert!(fault.is_some_and(|entry| entry.message.truncated()));
        assert_eq!(store.counters().truncated, 1);
        assert_eq!(store.counters().contention, 0);
    }

    /// A transition dropped under contention is consumed once and cannot replace a fault.
    ///
    /// # Panics
    ///
    /// Panics on extra history, incorrect loss counters or exposure of a retained message.
    #[test]
    fn busy_transition_preserves_fault_and_debug_privacy() {
        let store = LogStore::<NoopRawMutex>::default();
        let mut observer = QualityTransitions::default();
        let mut snapshot = DashboardSnapshot::EMPTY;
        observer.log(&store, &snapshot, 0);
        store.push(Level::Fault, 0, format_args!("sensitive"));
        let lock = store.history.try_lock();
        assert!(lock.is_ok());
        snapshot.metadata_mut()[0].quality = Quality::TransportError;
        observer.log(&store, &snapshot, 1);
        let mut report = String::<256>::new();
        assert_eq!(write!(&mut report, "{store:?}"), Ok(()));
        assert!(!report.contains("sensitive"));
        drop(lock);
        observer.log(&store, &snapshot, 2);
        let history = store.window(None);
        assert_eq!(history.as_ref().and_then(|window| window.newest), Some(1));
        assert_eq!(store.counters().contention, 1);
        assert_eq!(store.counters().fault_replacements, 0);
        assert_eq!(
            store.fault().as_ref().map(|entry| entry.message.as_str()),
            Some("sensitive")
        );
        report.clear();
        assert_eq!(write!(&mut report, "{history:?}"), Ok(()));
        assert!(!report.contains("sensitive"));
        let mut ring = LogBuffer::default();
        assert!(ring.push(Entry::new(Level::Fault, 0, format_args!("sensitive"))));
        report.clear();
        assert_eq!(write!(&mut report, "{ring:?}"), Ok(()));
        assert!(!report.contains("sensitive"));
    }
}
