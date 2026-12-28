//! Pure bounded optional relay owner. Never retries an uncertain dispatched batch.
//!
//! # Examples
//!
//! ```rust
//! use dashboard_configurator::diagnostic_relay::Queue;
//! use dashboard_configurator::events::{Category, EventInput, EventSink, EventStore, Severity};
//! use dashboard_configurator::workspace::Workspace;
//! let mut queue = Queue::default();
//! let mut store = EventStore::default();
//! let stored_receipt = EventSink::record(
//!     &mut store,
//!     EventInput {
//!         category: Category::Storage,
//!         severity: Severity::Warn,
//!         code: "storage.failed",
//!         subject: None,
//!         message: "private",
//!         elapsed_ms: 7,
//!         wall_clock_ms: None,
//!     },
//! );
//! assert!(stored_receipt.is_ok(), "record admitted");
//! if let Ok(receipt) = stored_receipt {
//!     let stored_event = store.get(receipt.seq);
//!     assert!(stored_event.is_some(), "warning available");
//!     if let Some(event) = stored_event {
//!         assert!(queue.synchronize(Some(1), true), "connected");
//!         queue.offer(event, 9, Workspace::Views, 0);
//!         let batch = queue.begin();
//!         assert!(batch.is_some(), "warning available");
//!         if let Some((_, body)) = batch {
//!             let json = String::from_utf8_lossy(&body);
//!             assert!(json.contains("storage.failed"), "tag sent");
//!             assert!(!json.contains("private"), "message stays local");
//!         }
//!     }
//! }
//! ```
use alloc::collections::VecDeque;
use core::fmt;

use dashboard_helper_protocol::{BoundedVec, Text, diagnostics as wire, encode};

use crate::{events, workspace};
/// Maximum unsent warning/error events retained separately from the local diagnostic store.
pub const QUEUE_EVENTS: usize = 16;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Sole outstanding relay batch identity; retained until its dispatched future settles.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::diagnostic_relay::{Lease, Queue};
/// use dashboard_configurator::events::{Category, EventInput, EventSink, EventStore, Severity};
/// use dashboard_configurator::workspace::Workspace;
/// let mut queue = Queue::default();
/// let mut store = EventStore::default();
/// let stored_receipt = EventSink::record(
///     &mut store,
///     EventInput {
///         category: Category::Storage,
///         severity: Severity::Warn,
///         code: "storage.failed",
///         subject: None,
///         message: "private",
///         elapsed_ms: 7,
///         wall_clock_ms: None,
///     },
/// );
/// assert!(stored_receipt.is_ok(), "record admitted");
/// if let Ok(receipt) = stored_receipt {
///     let stored_event = store.get(receipt.seq);
///     assert!(stored_event.is_some(), "warning available");
///     if let Some(event) = stored_event {
///         assert!(queue.synchronize(Some(1), true), "connected");
///         queue.offer(event, 9, Workspace::Views, 0);
///         let transfer: Option<(Lease, Vec<u8>)> = queue.begin();
///         assert!(transfer.is_some(), "warning available");
///         if let Some((lease, _)) = transfer {
///             assert_eq!(lease.count(), 1, "single event");
///             assert!(queue.busy(), "outstanding transfer");
///             assert!(queue.begin().is_none(), "no concurrent lease");
///             assert!(queue.settle(lease, None), "uncertain delivery accounted");
///             assert_eq!(queue.dropped(), 1, "never replayed");
///         }
///     }
/// }
/// ```
pub struct Lease {
    /// Checked, nonwrapping dispatch issuance number.
    id: u64,
    /// Helper connection epoch at dispatch.
    epoch: u64,
    /// Number of removed queued events whose outcome must be accounted for.
    count: u8,
    /// Enable/connection generation distinguishing reconnects with reused epochs.
    generation: u64,
}

impl Lease {
    /// Returns the number of queued records removed by this dispatch.
    #[cfg_attr(doc, doc = include_str!("diagnostic_relay/lease.md"))]
    #[must_use = "Read the dispatched batch identity."]
    #[inline]
    pub const fn count(self) -> u8 { self.count }

    /// Returns the connected helper epoch at dispatch.
    #[cfg_attr(doc, doc = include_str!("diagnostic_relay/lease.md"))]
    #[must_use = "Read the dispatched batch identity."]
    #[inline]
    pub const fn epoch(self) -> u64 { self.epoch }

    /// Returns the nonwrapping dispatch number within this queue.
    #[cfg_attr(doc, doc = include_str!("diagnostic_relay/lease.md"))]
    #[must_use = "Read the dispatched batch identity."]
    #[inline]
    pub const fn id(self) -> u64 { self.id }
}

#[derive(Default)]
/// Bounded optional relay with one outstanding dispatch and no uncertain-delivery retries.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::diagnostic_relay::Queue;
/// use dashboard_configurator::events::{Category, EventInput, EventSink, EventStore, Severity};
/// use dashboard_configurator::workspace::Workspace;
/// let mut queue = Queue::default();
/// let mut store = EventStore::default();
/// let stored_receipt = EventSink::record(
///     &mut store,
///     EventInput {
///         category: Category::Storage,
///         severity: Severity::Warn,
///         code: "storage.failed",
///         subject: None,
///         message: "private",
///         elapsed_ms: 7,
///         wall_clock_ms: None,
///     },
/// );
/// assert!(stored_receipt.is_ok(), "record admitted");
/// if let Ok(receipt) = stored_receipt {
///     let stored_event = store.get(receipt.seq);
///     assert!(stored_event.is_some(), "warning available");
///     if let Some(event) = stored_event {
///         assert!(queue.synchronize(Some(1), true), "connected");
///         queue.offer(event, 9, Workspace::Views, 0);
///         assert_eq!(queue.queued(), 1, "warning queued");
///         assert!(queue.synchronize(None, false), "disconnected");
///         assert_eq!(queue.dropped(), 1, "unsent metadata dropped");
///     }
/// }
/// ```
pub struct Queue {
    /// Current helper connection epoch, or `None` while disconnected.
    epoch: Option<u64>,
    /// Effective opt-in, disabled permanently when generation saturates.
    enabled: bool,
    /// Unsent allowlisted metadata only; never private event message/subject text.
    events: VecDeque<wire::Event>,
    /// Shared monotonic admission rate gate, retained across enable/connection changes.
    gate: wire::RateGate,
    /// Current dispatched batch, including after disconnect until settlement.
    inflight: Option<Lease>,
    /// Last issued dispatch ID; exhaustion prevents future batches.
    next: u64,
    /// Saturating connection/enable generation; maximum disables relay admission.
    generation: u64,
    /// Saturating count of queued discards and reported/uncertain dispatched losses.
    dropped: u64,
    /// Saturating count explicitly admitted by validated helper responses.
    admitted: u64,
}

impl fmt::Debug for Queue {
    /// Write bounded state metadata for `Queue` to `f`.
    ///
    /// # Errors
    ///
    /// Return the first formatting error from `f`.
    ///
    /// A leased warning reports an in-flight batch without exposing its message. See
    /// [`event_metadata_omits_private_text`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/state_contracts.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("Queue")
            .field("enabled", &self.enabled)
            .field("events_count", &self.events.len())
            .field("has_inflight", &self.inflight.is_some())
            .finish_non_exhaustive()
    }
}
impl Queue {
    /// Returns the saturating count of helper-confirmed admissions.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::diagnostic_relay::Queue;
    /// let queue = Queue::default();
    /// assert_eq!(queue.admitted(), 0_u64, "no confirmations");
    /// ```
    #[must_use = "Read the captured state."]
    #[inline]
    pub const fn admitted(&self) -> u64 { self.admitted }

    /// Returns the saturating count of dropped or uncertain deliveries.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::diagnostic_relay::Queue;
    /// let queue = Queue::default();
    /// assert_eq!(queue.dropped(), 0_u64, "no losses");
    /// ```
    #[must_use = "Read the captured state."]
    #[inline]
    pub const fn dropped(&self) -> u64 { self.dropped }

    /// Synchronizes helper `epoch` and requested `enabled` opt-in; returns whether either requested state changed.
    /// Changes discard queued events and advance generation, retaining any outstanding lease until settlement.
    /// Generation exhaustion disables admission even when enable was requested.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::diagnostic_relay::Queue;
    /// let mut queue = Queue::default();
    /// assert!(queue.synchronize(Some(2), true), "opt in");
    /// assert!(!queue.synchronize(Some(2), true), "unchanged connection");
    /// ```
    #[inline]
    pub fn synchronize(
        &mut self,
        epoch: Option<u64>,
        enabled: bool,
    ) -> bool {
        let changed = self.epoch != epoch || self.enabled != enabled;
        if changed {
            self.generation = self.generation.saturating_add(1);
            self.dropped = self
                .dropped
                .saturating_add(u64::try_from(self.events.len()).unwrap_or(u64::MAX));
            self.events.clear();
        }
        self.epoch = epoch;
        self.enabled = enabled && self.generation < u64::MAX;
        // Retain an unsettled lease even across disconnect: never accumulate abandoned futures.
        changed
    }

    /// Returns unsent event count, excluding any dispatched batch.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::diagnostic_relay::Queue;
    /// use dashboard_configurator::events::{Category, EventInput, EventSink, EventStore, Severity};
    /// use dashboard_configurator::workspace::Workspace;
    /// let mut queue = Queue::default();
    /// let mut store = EventStore::default();
    /// let stored_receipt = EventSink::record(
    ///     &mut store,
    ///     EventInput {
    ///         category: Category::Storage,
    ///         severity: Severity::Warn,
    ///         code: "storage.failed",
    ///         subject: None,
    ///         message: "private",
    ///         elapsed_ms: 7,
    ///         wall_clock_ms: None,
    ///     },
    /// );
    /// assert!(stored_receipt.is_ok(), "record admitted");
    /// if let Ok(receipt) = stored_receipt {
    ///     let stored_event = store.get(receipt.seq);
    ///     assert!(stored_event.is_some(), "warning available");
    ///     if let Some(event) = stored_event {
    ///         assert!(queue.synchronize(Some(1), true), "connected");
    ///         queue.offer(event, 9, Workspace::Views, 0);
    ///         assert_eq!(queue.queued(), 1, "warning queued");
    ///         assert!(queue.synchronize(None, false), "disconnected");
    ///         assert_eq!(queue.dropped(), 1, "unsent metadata dropped");
    ///     }
    /// }
    /// ```
    #[must_use = "inspect the outbound backlog"]
    #[inline]
    pub const fn queued(&self) -> usize { self.events.len() }

    /// Returns whether a dispatched batch still owns settlement, including across disconnects.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::diagnostic_relay::{Lease, Queue};
    /// use dashboard_configurator::events::{Category, EventInput, EventSink, EventStore, Severity};
    /// use dashboard_configurator::workspace::Workspace;
    /// let mut queue = Queue::default();
    /// let mut store = EventStore::default();
    /// let stored_receipt = EventSink::record(
    ///     &mut store,
    ///     EventInput {
    ///         category: Category::Storage,
    ///         severity: Severity::Warn,
    ///         code: "storage.failed",
    ///         subject: None,
    ///         message: "private",
    ///         elapsed_ms: 7,
    ///         wall_clock_ms: None,
    ///     },
    /// );
    /// assert!(stored_receipt.is_ok(), "record admitted");
    /// if let Ok(receipt) = stored_receipt {
    ///     let stored_event = store.get(receipt.seq);
    ///     assert!(stored_event.is_some(), "warning available");
    ///     if let Some(event) = stored_event {
    ///         assert!(queue.synchronize(Some(1), true), "connected");
    ///         queue.offer(event, 9, Workspace::Views, 0);
    ///         let transfer: Option<(Lease, Vec<u8>)> = queue.begin();
    ///         assert!(transfer.is_some(), "warning available");
    ///         if let Some((lease, _)) = transfer {
    ///             assert_eq!(lease.count(), 1, "single event");
    ///             assert!(queue.busy(), "outstanding transfer");
    ///             assert!(queue.begin().is_none(), "no concurrent lease");
    ///             assert!(queue.settle(lease, None), "uncertain delivery accounted");
    ///             assert_eq!(queue.dropped(), 1, "never replayed");
    ///         }
    ///     }
    /// }
    /// ```
    #[must_use = "avoid overlapping sends"]
    #[inline]
    pub const fn busy(&self) -> bool { self.inflight.is_some() }

    /// Offers local `event` with accepted `revision`, active `workspace` and monotonic `now` milliseconds.
    /// Only enabled/connected Warn/Error allowlisted codes are queued; size/rate/code failures count as drops.
    /// Other severities and disabled/disconnected offers are ignored. Message and subject are never transmitted.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::diagnostic_relay::Queue;
    /// use dashboard_configurator::events::{Category, EventInput, EventSink, EventStore, Severity};
    /// use dashboard_configurator::workspace::Workspace;
    /// let mut queue = Queue::default();
    /// let mut store = EventStore::default();
    /// let stored_receipt = EventSink::record(
    ///     &mut store,
    ///     EventInput {
    ///         category: Category::Storage,
    ///         severity: Severity::Warn,
    ///         code: "storage.failed",
    ///         subject: None,
    ///         message: "private",
    ///         elapsed_ms: 7,
    ///         wall_clock_ms: None,
    ///     },
    /// );
    /// assert!(stored_receipt.is_ok(), "record admitted");
    /// if let Ok(receipt) = stored_receipt {
    ///     let stored_event = store.get(receipt.seq);
    ///     assert!(stored_event.is_some(), "warning available");
    ///     if let Some(event) = stored_event {
    ///         assert!(queue.synchronize(Some(1), true), "connected");
    ///         queue.offer(event, 9, Workspace::Views, 0);
    ///         assert_eq!(queue.queued(), 1, "warning queued");
    ///         assert!(queue.synchronize(None, false), "disconnected");
    ///         assert_eq!(queue.dropped(), 1, "unsent metadata dropped");
    ///     }
    /// }
    /// ```
    #[inline]
    pub fn offer(
        &mut self,
        event: &events::Event,
        revision: u64,
        workspace: workspace::Workspace,
        now: u64,
    ) {
        if !self.enabled || self.epoch.is_none() {
            return;
        }
        let severity = match event.severity {
            events::Severity::Warn => wire::Severity::Warn,
            events::Severity::Error => wire::Severity::Error,
            events::Severity::Trace | events::Severity::Debug | events::Severity::Info => return,
        };
        let Some(code) = wire::Code::parse(event.code.get()) else {
            self.dropped = self.dropped.saturating_add(1);
            return;
        };
        if self.events.len() >= QUEUE_EVENTS || !self.gate.admit(now) {
            self.dropped = self.dropped.saturating_add(1);
            return;
        }
        let category = match event.category {
            events::Category::Editor => wire::Category::Editor,
            events::Category::Validation => wire::Category::Validation,
            events::Category::Storage => wire::Category::Storage,
            events::Category::ImportExport => wire::Category::ImportExport,
            events::Category::Simulation => wire::Category::Simulation,
            events::Category::Rendering => wire::Category::Rendering,
            events::Category::HostTools => wire::Category::HostTools,
            events::Category::Device => wire::Category::Device,
        };
        let wire_workspace = match workspace {
            workspace::Workspace::Views => wire::Workspace::Views,
            workspace::Workspace::Device => wire::Workspace::Device,
            workspace::Workspace::DataWarnings => wire::Workspace::DataWarnings,
            workspace::Workspace::Diagnostics => wire::Workspace::Diagnostics,
            workspace::Workspace::BuildFlash => wire::Workspace::BuildFlash,
            workspace::Workspace::EcuReference => wire::Workspace::EcuReference,
        };
        let (Ok(sequence), Ok(client_elapsed_ms), Ok(accepted_revision)) = (
            Text::new(event.seq.get().to_string()),
            Text::new(event.elapsed_ms.to_string()),
            Text::new(revision.to_string()),
        ) else {
            self.dropped = self.dropped.saturating_add(1);
            return;
        };
        self.events.push_back(wire::Event {
            severity,
            category,
            code,
            workspace: wire_workspace,
            sequence,
            client_elapsed_ms,
            accepted_revision,
        });
    }

    /// Returns a new lease and encoded bounded batch, removing its events from the queue exactly once.
    /// Returns `None` while disabled/disconnected/busy/empty or if issuance/encoding fails; no automatic retry occurs
    /// after dispatch. Caller must eventually settle every returned lease, including cancellation/failure.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::diagnostic_relay::{Lease, Queue};
    /// use dashboard_configurator::events::{Category, EventInput, EventSink, EventStore, Severity};
    /// use dashboard_configurator::workspace::Workspace;
    /// let mut queue = Queue::default();
    /// let mut store = EventStore::default();
    /// let stored_receipt = EventSink::record(
    ///     &mut store,
    ///     EventInput {
    ///         category: Category::Storage,
    ///         severity: Severity::Warn,
    ///         code: "storage.failed",
    ///         subject: None,
    ///         message: "private",
    ///         elapsed_ms: 7,
    ///         wall_clock_ms: None,
    ///     },
    /// );
    /// assert!(stored_receipt.is_ok(), "record admitted");
    /// if let Ok(receipt) = stored_receipt {
    ///     let stored_event = store.get(receipt.seq);
    ///     assert!(stored_event.is_some(), "warning available");
    ///     if let Some(event) = stored_event {
    ///         assert!(queue.synchronize(Some(1), true), "connected");
    ///         queue.offer(event, 9, Workspace::Views, 0);
    ///         let transfer: Option<(Lease, Vec<u8>)> = queue.begin();
    ///         assert!(transfer.is_some(), "warning available");
    ///         if let Some((lease, _)) = transfer {
    ///             assert_eq!(lease.count(), 1, "single event");
    ///             assert!(queue.busy(), "outstanding transfer");
    ///             assert!(queue.begin().is_none(), "no concurrent lease");
    ///             assert!(queue.settle(lease, None), "uncertain delivery accounted");
    ///             assert_eq!(queue.dropped(), 1, "never replayed");
    ///         }
    ///     }
    /// }
    /// ```
    #[inline]
    pub fn begin(&mut self) -> Option<(Lease, Vec<u8>)> {
        if !self.enabled || self.inflight.is_some() || self.events.is_empty() {
            return None;
        }
        let epoch = self.epoch?;
        let next = self.next.checked_add(1)?;
        let count = self.events.len().min(wire::BATCH_EVENTS);
        let batch_count = u8::try_from(count).ok()?;
        let request = wire::Request {
            version: 1,
            events: BoundedVec::new(self.events.iter().take(count).cloned().collect()).ok()?,
        };
        let bytes = encode(&request).ok()?;
        drop(self.events.drain(..count));
        self.next = next;
        let lease = Lease {
            id: next,
            epoch,
            count: batch_count,
            generation: self.generation,
        };
        self.inflight = Some(lease);
        Some((lease, bytes))
    }

    /// Accounts for current `lease` using optional helper `result`; absent/malformed totals count the entire batch
    /// dropped. Returns true only if the settled lease still belongs to the enabled current connection/generation.
    /// Stale leases return false without touching another dispatch; current old-generation leases still update totals.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::diagnostic_relay::{Lease, Queue};
    /// use dashboard_configurator::events::{Category, EventInput, EventSink, EventStore, Severity};
    /// use dashboard_configurator::workspace::Workspace;
    /// let mut queue = Queue::default();
    /// let mut store = EventStore::default();
    /// let stored_receipt = EventSink::record(
    ///     &mut store,
    ///     EventInput {
    ///         category: Category::Storage,
    ///         severity: Severity::Warn,
    ///         code: "storage.failed",
    ///         subject: None,
    ///         message: "private",
    ///         elapsed_ms: 7,
    ///         wall_clock_ms: None,
    ///     },
    /// );
    /// assert!(stored_receipt.is_ok(), "record admitted");
    /// if let Ok(receipt) = stored_receipt {
    ///     let stored_event = store.get(receipt.seq);
    ///     assert!(stored_event.is_some(), "warning available");
    ///     if let Some(event) = stored_event {
    ///         assert!(queue.synchronize(Some(1), true), "connected");
    ///         queue.offer(event, 9, Workspace::Views, 0);
    ///         let transfer: Option<(Lease, Vec<u8>)> = queue.begin();
    ///         assert!(transfer.is_some(), "warning available");
    ///         if let Some((lease, _)) = transfer {
    ///             assert_eq!(lease.count(), 1, "single event");
    ///             assert!(queue.busy(), "outstanding transfer");
    ///             assert!(queue.begin().is_none(), "no concurrent lease");
    ///             assert!(queue.settle(lease, None), "uncertain delivery accounted");
    ///             assert_eq!(queue.dropped(), 1, "never replayed");
    ///         }
    ///     }
    /// }
    /// ```
    #[inline]
    pub fn settle(
        &mut self,
        lease: Lease,
        result: Option<wire::Response>,
    ) -> bool {
        if self.inflight != Some(lease) {
            return false;
        }
        self.inflight = None;
        match result.filter(|reply| {
            reply.version == 1
                && u16::from(reply.admitted).strict_add(u16::from(reply.dropped)) == u16::from(lease.count)
        }) {
            Some(reply) => {
                self.admitted = self.admitted.saturating_add(u64::from(reply.admitted));
                self.dropped = self.dropped.saturating_add(u64::from(reply.dropped));
            }
            None => self.dropped = self.dropped.saturating_add(u64::from(lease.count)),
        }
        self.epoch == Some(lease.epoch) && self.enabled && self.generation == lease.generation
    }
}
