//! Bounded source-configured identity-trial evidence; no transport I/O or vehicle data.
//!
//! # Examples
//!
//! ```
//! use dashboard_core::discovery::identity::{Evidence, Update};
//! let mut evidence = Evidence::new(0);
//! assert!(
//!     !evidence.apply(Update::RequestSubmitted { at_ms: 1 }),
//!     "channel not established"
//! );
//! assert_eq!(
//!     evidence.metadata().request_submitted_at_ms,
//!     None,
//!     "no submitted request"
//! );
//! ```
use super::{Characteristic, InfoValue, Payload, ReadResult, Service};
use crate::ble::canyonero::{CleanupOutcome, Fault, MAX_FRAME_BYTES, Reason, Stage, validate_frame};

/// Public-client compatibility candidate, never a GATT-discovered SPSM.
pub const CANDIDATE_SPSM: u16 = 129;
/// Public implementation pin defining the candidate and INFO primitive.
pub const SOURCE_COMMIT: &str = "78091bb5599c4f5e3002fbd5700b826a625e8b04";
/// The four explicitly scoped vendor UUIDs, in stable capture/display order.
pub const VENDOR_UUIDS: [u16; 4] = [0x0081, 0x0082, 0xFFF2, 0xFFF3];

/// Returns observation order for `stage`; this is not a serialized enum representation.
///
/// A second closing report may retain the first connection timeout. See
/// [`connection_failure_and_first_cause_survive_clean_teardown`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/tests/discovery_identity.rs).
const fn stage_order(stage: Stage) -> u8 {
    match stage {
        Stage::Idle => 0,
        Stage::Connecting => 1,
        Stage::Discovering => 2,
        Stage::TransportParameters => 3,
        Stage::OpeningCoc => 4,
        Stage::SendingInfo => 5,
        Stage::AwaitingInfo => 6,
        Stage::Closing => 7,
        Stage::Finished => 8,
    }
}

/// Directional `CoC` observations. None is unavailable, never a guessed zero/default.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::identity::ChannelParameters;
/// let channel = ChannelParameters {
///     offered_mtu: 128,
///     offered_mps: 64,
///     offered_credits: 1,
///     local_mtu: Some(128),
///     local_mps: Some(64),
///     peer_mtu: None,
///     peer_mps: None,
///     local_cid: Some(0x40),
///     peer_cid: None,
///     local_credits: Some(0),
///     peer_credits: None,
/// };
/// assert!(channel.valid(), "peer observations are optional");
/// assert_eq!(channel.local_credits, Some(0), "zero credits observed");
/// assert_eq!(channel.peer_credits, None, "peer credits unknown");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChannelParameters {
    /// Offered local receive SDU limit in bytes, 23..=245 for this tool.
    pub offered_mtu: u16,
    /// Offered local K-frame payload limit in bytes, at least23.
    pub offered_mps: u16,
    /// Offered initial receive credits; zero is a real offered value.
    pub offered_credits: u16,
    /// Actual local receive SDU limit after channel establishment, in bytes.
    pub local_mtu: Option<u16>,
    /// Actual local receive K-frame payload limit after establishment, in bytes.
    pub local_mps: Option<u16>,
    /// Peer receive SDU limit after establishment, in bytes.
    pub peer_mtu: Option<u16>,
    /// Peer receive K-frame payload limit after establishment, in bytes.
    pub peer_mps: Option<u16>,
    /// Observed local dynamic CID; absent when the stack does not expose it.
    pub local_cid: Option<u16>,
    /// Observed peer dynamic CID; absent when the stack does not expose it.
    pub peer_cid: Option<u16>,
    /// Observed remaining local receive credits at the snapshot, if exposed.
    pub local_credits: Option<u16>,
    /// Observed remaining peer receive credits at the snapshot, if exposed.
    pub peer_credits: Option<u16>,
}

impl ChannelParameters {
    /// Returns whether `self` respects local resource and Bluetooth scalar ranges.
    /// This validates representation, not interoperability or parameter provenance.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::identity::ChannelParameters;
    /// # let mut channel = ChannelParameters {
    /// #     offered_mtu: 128,
    /// #     offered_mps: 64,
    /// #     offered_credits: 1,
    /// #     local_mtu: Some(128),
    /// #     local_mps: Some(64),
    /// #     peer_mtu: None,
    /// #     peer_mps: None,
    /// #     local_cid: Some(0x40),
    /// #     peer_cid: None,
    /// #     local_credits: Some(0),
    /// #     peer_credits: None,
    /// # };
    /// assert!(channel.valid(), "first dynamic CID");
    /// channel.local_cid = Some(0x3F);
    /// assert!(!channel.valid(), "reserved local CID");
    /// ```
    #[must_use = "Check the observations before admitting channel or identity data."]
    #[inline]
    pub fn valid(&self) -> bool {
        (23..=MAX_FRAME_BYTES).contains(&usize::from(self.offered_mtu))
            && (23..=247).contains(&self.offered_mps)
            && self.local_mtu.is_none_or(|value| value == self.offered_mtu)
            && self.local_mps.is_none_or(|value| value == self.offered_mps)
            && self.peer_mtu.is_none_or(|value| value >= 23)
            && self.peer_mps.is_none_or(|value| (23..=0xFFFD).contains(&value))
            && self.local_cid.is_none_or(|value| (0x40..=0x7F).contains(&value))
            && self.peer_cid.is_none_or(|value| (0x40..=0x7F).contains(&value))
    }
}

/// Small cross-core update; full raw evidence never travels as one queued event.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::identity::{Evidence, Update};
/// let mut trial = Evidence::new(10);
/// let early = Update::Sdu { length: 1 };
/// assert!(!trial.apply(early), "no request yet");
/// assert_eq!(trial.metadata().sdu_count, 0, "no recorded receive");
/// ```
#[derive(Clone, Copy, Debug)]
pub enum Update {
    /// Begins the explicit identity attempt before connection, once per inspection.
    Start {
        /// Boot-relative requested start milliseconds.
        at_ms: u64,
    },
    /// Records lifecycle progress and preserves the first supplied fault.
    Stage {
        /// Current session stage; Idle is not an active attempt.
        stage: Stage,
        /// Boot-relative observation milliseconds, nondecreasing for ordinary updates.
        at_ms: u64,
        /// First session fault, including its original stage/time/domain.
        fault: Option<Fault>,
    },
    /// One bounded raw vendor read, validated against current-session declarations.
    Vendor(
        /// Read record for one of the four scoped UUIDs.
        InfoValue,
    ),
    /// Replaces directional parameters with the latest actual observation.
    Channel(
        /// Offered and optionally observed channel parameters.
        ChannelParameters,
    ),
    /// Local controller submission of the complete INFO SDU succeeded once.
    RequestSubmitted {
        /// Boot-relative local completion milliseconds; not a peer-processing acknowledgment.
        at_ms: u64,
    },
    /// Records one received complete SDU before its retained chunks are published.
    Sdu {
        /// Full observed SDU length in bytes, including zero for an empty SDU.
        length: u16,
    },
    /// Appends an exact contiguous raw stream prefix without silently discarding gaps.
    Chunk {
        /// Zero-based offset into the at-most245-byte retained prefix.
        offset: u16,
        /// One through64 exact bytes; truncated chunks are rejected.
        bytes: Payload<64>,
    },
    /// Final independent cleanup outcome, after first failure/progress publication.
    End {
        /// Boot-relative final observation milliseconds.
        at_ms: u64,
        /// Actual cleanup state; Pending is not an end observation.
        cleanup: CleanupOutcome,
    },
}

/// One explicit selected-peer identity attempt; strings are derived from raw bytes.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::identity::{Evidence, Update};
/// let mut trial = Evidence::new(4);
/// assert!(!trial.apply(Update::Start { at_ms: 5 }), "already started");
/// assert_eq!(
///     trial.metadata().started_at_ms,
///     4,
///     "original start preserved"
/// );
/// ```
#[derive(Clone, Copy, Debug)]
pub struct Evidence {
    /// Lifecycle, channel and vendor observations, separate from the retained stream.
    metadata: Metadata,
    /// Exact retained stream prefix; bytes beyond `raw_len` are not evidence.
    raw: [u8; MAX_FRAME_BYTES],
    /// Initialized prefix length in 0..=245 bytes.
    raw_len: u8,
}

/// Identity observations without the private receive stream or its initialized length.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::identity::{Evidence, Metadata};
/// let trial = Evidence::new(4);
/// let metadata: &Metadata = trial.metadata();
/// assert_eq!(metadata.started_at_ms, 4, "boot-relative milliseconds");
/// ```
#[derive(Clone, Copy, Debug)]
pub struct Metadata {
    /// Requested start in boot-relative milliseconds, including failed connection attempts.
    pub started_at_ms: u64,
    /// Latest non-reversing lifecycle timestamp, in boot-relative milliseconds.
    pub updated_at_ms: u64,
    /// Final observation time in boot-relative milliseconds, absent while active.
    pub ended_at_ms: Option<u64>,
    /// Current lifecycle stage; no stage alone establishes success.
    pub stage: Stage,
    /// First session failure, preserved separately from final cleanup outcome.
    pub fault: Option<Fault>,
    /// Actual cleanup observation; submission alone remains Pending.
    pub cleanup: CleanupOutcome,
    /// Distinct vendor evidence in [`VENDOR_UUIDS`] order; not standard `InfoValue` admission.
    pub vendor_values: [Option<InfoValue>; 4],
    /// Offered and actual channel observations; absent before parameter preparation.
    pub channel: Option<ChannelParameters>,
    /// Boot-relative milliseconds of confirmed complete local INFO SDU submission.
    /// None means completion is unconfirmed: an attempt and partial or complete bytes
    /// may already have been sent. Neither state acknowledges peer processing or authorizes retry.
    pub request_submitted_at_ms: Option<u64>,
    /// Total observed SDU bytes, saturated at `u64::MAX`, before any retained-prefix omission.
    pub observed_bytes: u64,
    /// Number of observed SDUs, saturated at `u32::MAX`; empty SDUs also count.
    pub sdu_count: u32,
    /// Largest observed complete SDU in bytes; zero remains valid for an empty SDU.
    pub max_sdu_bytes: u16,
}

impl Evidence {
    /// Returns an empty Connecting attempt started at boot-relative `at_ms`.
    /// Performs no connection and leaves parameters, reads and cleanup unavailable.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ble::canyonero::Stage;
    /// use dashboard_core::discovery::identity::Evidence;
    /// let trial = Evidence::new(3);
    /// assert_eq!(trial.metadata().stage, Stage::Connecting, "initial stage");
    /// assert_eq!(trial.metadata().updated_at_ms, 3, "start time");
    /// ```
    #[must_use = "Retain this evidence for subsequent identity observations."]
    #[inline]
    pub const fn new(at_ms: u64) -> Self {
        Self {
            metadata: Metadata {
                started_at_ms: at_ms,
                updated_at_ms: at_ms,
                ended_at_ms: None,
                stage: Stage::Connecting,
                fault: None,
                cleanup: CleanupOutcome::Pending,
                vendor_values: [None; 4],
                channel: None,
                request_submitted_at_ms: None,
                observed_bytes: 0,
                sdu_count: 0,
                max_sdu_bytes: 0,
            },
            raw: [0; MAX_FRAME_BYTES],
            raw_len: 0,
        }
    }

    /// Return a shared view of identity observations without copying the vendor values.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::identity::Evidence;
    /// assert_eq!(Evidence::new(4).metadata().ended_at_ms, None, "unfinished");
    /// ```
    #[must_use = "Inspect the lifecycle and channel observations."]
    #[inline]
    pub const fn metadata(&self) -> &Metadata { &self.metadata }

    /// Return mutable observations for reconstruction. Updates preserve the raw prefix and require validation.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::identity::Evidence;
    /// let mut trial = Evidence::new(0);
    /// trial.metadata_mut().observed_bytes = 1;
    /// assert!(trial.raw_incomplete(), "observed byte was not retained");
    /// ```
    #[inline]
    pub const fn metadata_mut(&mut self) -> &mut Metadata { &mut self.metadata }

    /// Returns the exact retained received prefix, at most 245 bytes, without interpretation.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::Payload;
    /// use dashboard_core::discovery::identity::{ChannelParameters, Evidence, Update};
    /// # let channel = ChannelParameters {
    /// #     offered_mtu: 128,
    /// #     offered_mps: 64,
    /// #     offered_credits: 1,
    /// #     local_mtu: Some(128),
    /// #     local_mps: Some(64),
    /// #     peer_mtu: None,
    /// #     peer_mps: None,
    /// #     local_cid: Some(0x40),
    /// #     peer_cid: None,
    /// #     local_credits: Some(0),
    /// #     peer_credits: None,
    /// # };
    /// let mut trial = Evidence::new(0);
    /// assert!(trial.apply(Update::Channel(channel)), "local parameters");
    /// assert!(
    ///     trial.apply(Update::RequestSubmitted { at_ms: 1 }),
    ///     "request observation"
    /// );
    /// assert!(
    ///     trial.apply(Update::Sdu { length: 2 }),
    ///     "receive observation"
    /// );
    /// assert!(
    ///     trial.apply(Update::Chunk {
    ///         offset: 0,
    ///         bytes: Payload::new(&[0x1F])
    ///     }),
    ///     "prefix"
    /// );
    /// assert_eq!(trial.raw(), &[0x1F], "one retained byte");
    /// assert!(trial.raw_incomplete(), "one byte missing");
    /// ```
    #[must_use = "Inspect the prefix together with the observed byte count."]
    #[inline]
    pub fn raw(&self) -> &[u8] { self.raw.get(..usize::from(self.raw_len)).unwrap_or_default() }

    /// Replaces the retained prefix of an unpublished capture with `bytes`.
    /// Returns false without mutation if the prefix exceeds the frame or wire length.
    /// The decoder checks observation counts separately before publishing.
    ///
    /// A complete saved INFO frame returns its original bytes. See
    /// [`identity_roundtrip_preserves_raw_parameters_and_missing_fields`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/tests/discovery_identity.rs).
    pub(super) fn restore_prefix(
        &mut self,
        bytes: &[u8],
    ) -> bool {
        let Ok(length) = u8::try_from(bytes.len()) else {
            return false;
        };
        let Some(target) = self.raw.get_mut(..bytes.len()) else {
            return false;
        };
        target.copy_from_slice(bytes);
        self.raw_len = length;
        true
    }

    /// Returns whether observed receive bytes exceed the retained prefix, including
    /// capacity overflow or cancellation while publishing a received SDU's chunks.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::identity::Evidence;
    /// let mut trial = Evidence::new(0);
    /// assert!(!trial.raw_incomplete(), "no bytes observed");
    /// trial.metadata_mut().observed_bytes = 1;
    /// assert!(trial.raw_incomplete(), "counted byte unavailable");
    /// ```
    #[must_use = "Check for missing data before interpreting the INFO response."]
    #[inline]
    pub const fn raw_incomplete(&self) -> bool { self.metadata.observed_bytes > u64::from(self.raw_len) }

    /// Returns true only for one valid INFO frame, successful request submission,
    /// completed normal cleanup and no fault or omitted receive evidence.
    /// Actual live-vs-saved and link/inventory qualification belong to the caller.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ble::canyonero::CleanupOutcome;
    /// use dashboard_core::discovery::identity::{Evidence, Update};
    /// let mut trial = Evidence::new(0);
    /// assert!(
    ///     trial.apply(Update::End {
    ///         at_ms: 2,
    ///         cleanup: CleanupOutcome::Clean
    ///     }),
    ///     "cleanup recorded"
    /// );
    /// assert!(!trial.successful(), "missing INFO and vendor reads");
    /// ```
    #[must_use = "Verify the response and cleanup before indicating success."]
    #[inline]
    pub fn successful(&self) -> bool {
        if self.metadata.stage != Stage::Finished
            || self.metadata.ended_at_ms.is_none()
            || self.metadata.cleanup != CleanupOutcome::Clean
            || self.metadata.fault.is_some()
            || self.metadata.request_submitted_at_ms.is_none()
            || self.raw_incomplete()
            || !self.valid(self.metadata.updated_at_ms)
            || self.metadata.channel.as_ref().is_none_or(|channel| {
                channel.local_mtu.is_none()
                    || channel.local_mps.is_none()
                    || channel.peer_mtu.is_none()
                    || channel.peer_mps.is_none()
            })
            || self.metadata.vendor_values.iter().any(|slot| {
                slot.as_ref().is_none_or(|value| {
                    value.result != ReadResult::Ok || value.failure.is_some() || value.value.truncated
                })
            })
        {
            return false;
        }
        validate_frame(self.raw()).is_ok()
    }

    /// Applies small `update`, returning false before mutation for invalid order,
    /// bounds, duplicate writes or timestamps. Progress observations may skip stages
    /// but never regress; a time-reversal fault retains its original time while the
    /// latest monotonic observation stays unchanged. Vendor relationships are checked
    /// by the owning inspection. First faults remain sticky. No update starts I/O.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ble::canyonero::Stage;
    /// use dashboard_core::discovery::identity::{Evidence, Update};
    /// let mut trial = Evidence::new(1);
    /// let update = Update::Stage {
    ///     stage: Stage::Discovering,
    ///     at_ms: 2,
    ///     fault: None,
    /// };
    /// assert!(trial.apply(update), "inventory started");
    /// assert!(
    ///     !trial.apply(Update::Stage {
    ///         stage: Stage::Connecting,
    ///         at_ms: 3,
    ///         fault: None
    ///     }),
    ///     "cannot go backwards"
    /// );
    /// ```
    #[must_use = "Check whether the update was accepted."]
    #[inline]
    pub fn apply(
        &mut self,
        update: Update,
    ) -> bool {
        self.apply_ref(&update)
    }

    /// Applies borrowed `update` with [`Self::apply`]'s ordering, bounds and first-fault rules.
    /// Accepted bytes are copied into resident evidence; the borrow ends on return.
    /// Invalid updates return false without mutation, and no update initiates I/O.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ble::canyonero::CleanupOutcome;
    /// use dashboard_core::discovery::identity::{Evidence, Update};
    /// let mut trial = Evidence::new(3);
    /// let end = Update::End {
    ///     at_ms: 4,
    ///     cleanup: CleanupOutcome::Failed,
    /// };
    /// assert!(trial.apply_ref(&end), "failed cleanup is evidence");
    /// assert!(!trial.apply_ref(&end), "already ended");
    /// assert_eq!(
    ///     trial.metadata().cleanup,
    ///     CleanupOutcome::Failed,
    ///     "original outcome"
    /// );
    /// ```
    #[must_use = "Check whether the borrowed observation was accepted."]
    #[inline]
    pub fn apply_ref(
        &mut self,
        update: &Update,
    ) -> bool {
        if self.metadata.ended_at_ms.is_some() {
            return false;
        }
        match *update {
            Update::Start { at_ms: _ } => return false,
            Update::Stage { stage, at_ms, fault } => {
                if stage == Stage::Idle
                    || stage == Stage::Finished
                    || stage_order(stage) < stage_order(self.metadata.stage)
                    || (at_ms < self.metadata.updated_at_ms
                        && !fault.is_some_and(|reported| reported.reason == Reason::TimeReversed))
                    || fault.is_some_and(|reported| reported.at_ms > (at_ms).max(self.metadata.updated_at_ms))
                {
                    return false;
                }
                self.metadata.stage = stage;
                self.metadata.updated_at_ms = (at_ms).max(self.metadata.updated_at_ms);
                self.metadata.fault = self.metadata.fault.or(fault);
            }
            Update::Vendor(value) => {
                let Some(index) = VENDOR_UUIDS.iter().position(|&uuid| uuid == value.uuid) else {
                    return false;
                };
                let Some(slot) = self.metadata.vendor_values.get_mut(index) else {
                    return false;
                };
                if slot.is_some()
                    || usize::from(value.value.len) > 64
                    || (value.result == ReadResult::Ok) != value.failure.is_none()
                {
                    return false;
                }
                *slot = Some(value);
            }
            Update::Channel(parameters) => {
                if !parameters.valid() {
                    return false;
                }
                self.metadata.channel = Some(parameters);
            }
            Update::RequestSubmitted { at_ms } => {
                if self.metadata.request_submitted_at_ms.is_some()
                    || at_ms < self.metadata.updated_at_ms
                    || self.metadata.channel.is_none()
                {
                    return false;
                }
                self.metadata.request_submitted_at_ms = Some(at_ms);
                self.metadata.updated_at_ms = at_ms;
            }
            Update::Sdu { length } => {
                if self.metadata.request_submitted_at_ms.is_none() {
                    return false;
                }
                self.metadata.observed_bytes = self.metadata.observed_bytes.saturating_add(u64::from(length));
                self.metadata.sdu_count = self.metadata.sdu_count.saturating_add(1);
                self.metadata.max_sdu_bytes = self.metadata.max_sdu_bytes.max(length);
            }
            Update::Chunk { offset, bytes } => {
                if offset != u16::from(self.raw_len) || bytes.len == 0 || bytes.len > 64 || bytes.truncated {
                    return false;
                }
                let Some(end) = self.raw_len.checked_add(bytes.len) else {
                    return false;
                };
                if u64::from(end) > self.metadata.observed_bytes {
                    return false;
                }
                let Some(range) = self.raw.get_mut(usize::from(self.raw_len)..usize::from(end)) else {
                    return false;
                };
                range.copy_from_slice(bytes.as_slice());
                self.raw_len = end;
            }
            Update::End { at_ms, cleanup } => {
                if at_ms < self.metadata.updated_at_ms || cleanup == CleanupOutcome::Pending {
                    return false;
                }
                self.metadata.updated_at_ms = at_ms;
                self.metadata.ended_at_ms = Some(at_ms);
                self.metadata.cleanup = cleanup;
                self.metadata.stage = Stage::Finished;
            }
        }
        true
    }

    /// Returns whether internal bookkeeping is valid at boot-relative capture time `at_ms`.
    /// Failed/partial attempts remain valid evidence; no success is fabricated.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::identity::Evidence;
    /// let trial = Evidence::new(4);
    /// assert!(trial.valid(4), "unfinished evidence is allowed");
    /// assert!(!trial.valid(3), "record starts after capture");
    /// ```
    #[must_use = "Check the observations before admitting channel or identity data."]
    #[inline]
    pub fn valid(
        &self,
        at_ms: u64,
    ) -> bool {
        self.metadata.started_at_ms <= self.metadata.updated_at_ms
            && self.metadata.updated_at_ms <= at_ms
            && self.metadata.stage != Stage::Idle
            && self
                .metadata
                .ended_at_ms
                .is_none_or(|end| end == self.metadata.updated_at_ms)
            && (self.metadata.stage == Stage::Finished) == self.metadata.ended_at_ms.is_some()
            && (self.metadata.cleanup != CleanupOutcome::Pending) == self.metadata.ended_at_ms.is_some()
            && self.metadata.fault.is_none_or(|reported| {
                reported.at_ms <= self.metadata.updated_at_ms
                    && reported.stage != Stage::Idle
                    && reported.stage != Stage::Finished
            })
            && self.metadata.channel.as_ref().is_none_or(ChannelParameters::valid)
            && self.metadata.request_submitted_at_ms.is_none_or(|time| {
                self.metadata.channel.is_some()
                    && time >= self.metadata.started_at_ms
                    && time <= self.metadata.updated_at_ms
            })
            && usize::from(self.raw_len) <= MAX_FRAME_BYTES
            && u64::from(self.raw_len) <= self.metadata.observed_bytes
            && u64::from(self.metadata.max_sdu_bytes) <= self.metadata.observed_bytes
            && (self.metadata.sdu_count != 0
                || (self.metadata.observed_bytes == 0 && self.raw_len == 0 && self.metadata.max_sdu_bytes == 0))
            && (self.metadata.sdu_count == 0 || self.metadata.request_submitted_at_ms.is_some())
            && self
                .metadata
                .vendor_values
                .iter()
                .zip(VENDOR_UUIDS)
                .all(|(slot, uuid)| {
                    slot.as_ref().is_none_or(|value| {
                        value.uuid == uuid
                            && usize::from(value.value.len) <= 64
                            && (value.result == ReadResult::Ok) == value.failure.is_none()
                    })
                })
    }
}

/// Returns whether vendor `value` references a unique scoped readable declaration
/// in exactly one freshly inventoried FFF1 service in `services`/`characteristics`.
///
/// This checks provenance only and never interprets the returned vendor bytes.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::identity::vendor_relationship;
/// use dashboard_core::discovery::{
///     Characteristic,
///     InfoValue,
///     Payload,
///     ReadResult,
///     Service,
///     Uuid,
/// };
/// let ids = Uuid::from_wire(&[0xF1, 0xFF]).zip(Uuid::from_wire(&[0x81, 0]));
/// assert!(ids.is_some(), "two short UUIDs");
/// if let Some((service, vendor)) = ids {
///     let services = [Service {
///         start: 1,
///         end: 8,
///         uuid: service,
///     }];
///     let mut entry = Characteristic {
///         service_start: 1,
///         declaration: 2,
///         handle: 3,
///         properties: 2,
///         uuid: vendor,
///     };
///     let read = InfoValue {
///         service_start: 1,
///         handle: 3,
///         uuid: 0x81,
///         value: Payload::new(b"id"),
///         result: ReadResult::Ok,
///         failure: None,
///         elapsed_ms: 2,
///     };
///     assert!(
///         vendor_relationship(&read, &services, &[entry]),
///         "unique readable handle"
///     );
///     entry.properties = 0;
///     assert!(
///         !vendor_relationship(&read, &services, &[entry]),
///         "missing read property"
///     );
/// }
/// ```
#[must_use = "Verify the handle and service before accepting vendor bytes."]
#[inline]
pub fn vendor_relationship(
    value: &InfoValue,
    services: &[Service],
    characteristics: &[Characteristic],
) -> bool {
    VENDOR_UUIDS.contains(&value.uuid)
        && services
            .iter()
            .filter(|service| service.uuid.short() == Some(0xFFF1))
            .count()
            == 1
        && services
            .iter()
            .any(|service| service.start == value.service_start && service.uuid.short() == Some(0xFFF1))
        && characteristics
            .iter()
            .filter(|characteristic| {
                characteristic.service_start == value.service_start && characteristic.uuid.short() == Some(value.uuid)
            })
            .count()
            == 1
        && characteristics.iter().any(|characteristic| {
            characteristic.service_start == value.service_start
                && characteristic.handle == value.handle
                && characteristic.uuid.short() == Some(value.uuid)
                && characteristic.properties & 2 != 0
        })
}
