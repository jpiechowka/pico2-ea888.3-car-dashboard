//! Private two-peer transcript admission with bounded records, receipts and one-way retirement.
use core::mem::replace;

use SetupLeaseMessage::{
    AdmitStep,
    Close,
    Closed,
    ContinuationPrepared,
    ContinuationRegistered,
    Hello,
    HelloAck,
    PrepareContinuation,
    RegisterContinuation,
    Rejected,
    ResultReady,
    ResultReceived,
    StepAdmitted,
    StepFinished,
    StepReceived,
};

use self::SetupDirection::{OwnerToPeer, PeerToOwner};
use super::{
    Debug,
    DelegationShape,
    Nonce,
    SetupCloseDisposition,
    SetupContinuationResult,
    SetupExecutor,
    SetupFailure,
    SetupLeaseEnvelope,
    SetupLeaseFrame,
    SetupLeaseMessage,
    SetupLedger,
    SetupPeerIdentity,
    SetupRole,
    SetupStepId,
    encode_private,
};
use crate::{Error, Sha256};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Trusted transport direction supplied by the native adapter, not chosen from message content.
///
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::setup::SetupDirection;
/// let inbound = SetupDirection::PeerToOwner;
/// assert_ne!(
///     inbound,
///     SetupDirection::OwnerToPeer,
///     "the transport distinguishes requests from receipts"
/// );
/// ```
pub enum SetupDirection {
    /// Registered peer sends to its original owner.
    PeerToOwner,
    /// Original owner sends an acknowledgement/rejection to its peer.
    OwnerToPeer,
}
#[derive(Clone, PartialEq, Eq)]
/// Expected next transition; Idle/Executing defer operation deadlines to the native owner.
enum Phase {
    /// Waiting for exact nonce and expected peer identity.
    Hello,
    /// Waiting for matching owner nonce acknowledgement.
    HelloAck,
    /// Association ready for the next admitted control request.
    Idle,
    /// Waiting for owner admission; ledger is not yet Running.
    Admission(
        /// Requested exact tuple.
        SetupStepId,
    ),
    /// One ledger step is Running.
    Executing(
        /// Active exact tuple.
        SetupStepId,
    ),
    /// Finished step holds the ledger receipt barrier.
    Receipt(
        /// Tuple to acknowledge.
        SetupStepId,
    ),
    /// Bootstrap requested continuation preparation.
    Prepare(
        /// Bound continuation image digest.
        Sha256,
    ),
    /// Waiting for the owner's acknowledgment of the exact pending peer.
    Register,
    /// Waiting for owner result receipt.
    Result(
        /// Announced result-byte digest.
        Sha256,
    ),
    /// Waiting for exact close acknowledgement; abnormal causes are already latched.
    Close(
        /// Requested retirement reason.
        SetupCloseDisposition,
    ),
    /// Permanently retired; no sequence or slot reuse is allowed.
    Closed,
}
/// Pure transcript/ledger validator. Caller must separately verify real pipe/process/Job facts.
#[derive(Clone)]
#[cfg_attr(doc,doc=include_str!("example-register.md"))]
pub struct SetupLeasePeer {
    /// Immutable attempt/context/role and secret capability binding.
    envelope: SetupLeaseEnvelope,
    /// Independently observed expected process/image identity.
    expected_peer: SetupPeerIdentity,
    /// Expected next message shape/direction.
    phase: Phase,
    /// Accepted envelope plus frame count, capped at 1024 per association.
    records: u16,
    /// Total accepted encoded envelope/frame bytes including prefixes, capped at 4 MiB.
    bytes: u64,
    /// Next exact nonwrapping frame sequence, starting at 1.
    message_no: u16,
    /// Last accepted transition time in owner-monotonic milliseconds.
    pending_since: u64,
    /// Sole continuation preparation has been acknowledged.
    prepared: bool,
    /// Sole continuation identity has been acknowledged.
    registered: bool,
    /// Result digest receipt has been acknowledged; further step admission is forbidden.
    result_ready: bool,
    /// Prepared continuation executable identity, retained for registration.
    delegated_image: Option<Sha256>,
    /// Distinct prepared continuation capability, retained for its admission envelope.
    delegated_nonce: Option<Nonce>,
    /// Proposed continuation identity during Register, retained on acknowledgment.
    /// Only a live parent with `registered` set may authorize the second peer.
    delegated_peer: Option<SetupPeerIdentity>,
}
impl SetupLeasePeer {
    /// Return a Hello-phase association for validated `envelope`, independent `expected_peer` and `now_ms`.
    /// Require nonzero peer PID and matching image digest; count the envelope against byte/record budgets.
    /// The caller must verify actual pipe ownership, process creation/image identity and OS cleanup ownership.
    ///
    /// # Errors
    ///
    /// Rejects malformed or oversized envelopes, zero PIDs and mismatched peer images.
    #[inline]
    #[cfg_attr(doc,doc=include_str!("example-register.md"))]
    pub fn new(
        envelope: SetupLeaseEnvelope,
        expected_peer: SetupPeerIdentity,
        now_ms: u64,
    ) -> Result<Self, Error> {
        let bytes = u64::try_from(encode_private(&envelope)?.len()).map_err(|_overflow| Error::Bounds)?;
        if expected_peer.pid == 0 || expected_peer.image_sha256 != envelope.expected_peer_image_sha256 {
            return Err(Error::Schema);
        }
        Ok(Self {
            envelope,
            expected_peer,
            phase: Phase::Hello,
            records: 1,
            bytes,
            message_no: 1,
            pending_since: now_ms,
            prepared: false,
            registered: false,
            result_ready: false,
            delegated_image: None,
            delegated_nonce: None,
            delegated_peer: None,
        })
    }

    /// Return accepted `(record count, framed bytes)`, including the initial envelope.
    #[inline]
    #[must_use = "Use these totals when accounting for transcript budgets"]
    #[cfg_attr(doc,doc=include_str!("example-register.md"))]
    pub const fn counts(&self) -> (u16, u64) { (self.records, self.bytes) }

    /// Return whether the association can accept no further messages. While
    /// awaiting a close receipt, it can still accept that receipt or rejection
    /// but cannot authorize another peer.
    #[inline]
    #[must_use = "A retired peer cannot accept another message"]
    #[cfg_attr(doc,doc=include_str!("example-retire.md"))]
    pub fn closed(&self) -> bool { self.phase == Phase::Closed }

    /// Set `next` on this association. Retiring before acknowledgment drops
    /// the pending identity, including on timeout, rejection and owner loss.
    /// A registered identity remains as evidence but closed peers grant no authority.
    ///
    /// Rejected identity, direction or time leaves accepted counts unchanged in
    /// [`transcript_identity_direction_and_time_fail_closed_without_publishing_candidate`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-helper-protocol/tests/setup.rs).
    fn transition(
        &mut self,
        next: Phase,
    ) {
        if next == Phase::Closed && !self.registered {
            self.delegated_peer = None;
        }
        self.phase = next;
    }

    /// Return the fixed ledger executor corresponding to the validated envelope slot.
    ///
    /// Slot zero can start its own step only at admission in
    /// [`private_peer_requires_receipt_before_any_next_command`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-helper-protocol/tests/setup.rs).
    const fn executor(&self) -> SetupExecutor {
        if self.envelope.peer_slot == 0 {
            SetupExecutor::Peer0
        } else {
            SetupExecutor::Peer1
        }
    }

    /// Return success after atomically advancing `frame` in `direction` at owner-relative `now_ms` with `ledger`.
    /// Validate a candidate ledger and all counters before committing peer changes. On failure, retire this association
    /// and latch `InvalidState` in the original ledger, preserving completed/active facts; rejected candidate
    /// transitions/byte counts are discarded.
    ///
    /// # Errors
    ///
    /// Rejects stale, mismatched, replayed or oversized frames. The peer retires and the ledger stops pending work.
    #[inline]
    #[cfg_attr(doc,doc=include_str!("example-retire.md"))]
    pub fn accept(
        &mut self,
        direction: SetupDirection,
        frame: &SetupLeaseFrame,
        now_ms: u64,
        ledger: &mut SetupLedger,
    ) -> Result<(), Error> {
        let mut next_ledger = ledger.clone();
        match self.advance(direction, frame, now_ms, &mut next_ledger) {
            Ok(()) => {
                *ledger = next_ledger;
                Ok(())
            }
            Err(error) => {
                self.transition(Phase::Closed);
                ledger.stop(SetupFailure::InvalidState);
                Err(error)
            }
        }
    }

    /// Retire this peer and stop pending `ledger` work with `OwnerLost`; preserve active/completed evidence.
    #[inline]
    #[cfg_attr(doc,doc=include_str!("example-retire.md"))]
    pub fn owner_lost(
        &mut self,
        ledger: &mut SetupLedger,
    ) {
        self.transition(Phase::Closed);
        ledger.stop(SetupFailure::OwnerLost);
    }

    /// Return success for `result` only when envelope identity/action/context/role and `ledger` outcomes match.
    /// Does not hash transferred bytes, verify OS facts or publish output; native owner performs those steps.
    ///
    /// # Errors
    ///
    /// Rejects mismatched identities, illegal role or step data, or disagreement with the live ledger.
    #[inline]
    #[cfg_attr(doc,doc=include_str!("example-result.md"))]
    pub fn validate_result(
        &self,
        result: &SetupContinuationResult,
        ledger: &SetupLedger,
    ) -> Result<(), Error> {
        if result.attempt_id != self.envelope.attempt_id
            || result.context != self.envelope.context
            || result.action != self.envelope.action
            || result.role != self.envelope.role
            || result.peer_slot != self.envelope.peer_slot
        {
            return Err(Error::Schema);
        }
        ledger.validate_result(result)
    }

    /// Return success after checking/advancing candidate `frame` in `direction` at `now_ms` against `ledger`.
    /// Reject closed peers, replay, context mismatch, backward time, >1024 records or >4 MiB framed bytes.
    /// Pending handshakes expire after 15000 ms (exact boundary accepted); Idle/Executing use caller deadlines.
    /// All fallible accounting precedes state changes. A failed transition retires the peer in `accept`.
    ///
    /// # Errors
    ///
    /// Rejects invalid framing, exhausted budgets, replay, timeout, context or sequence mismatch and illegal ledger
    /// transitions. Discard the candidate ledger and retire the association on failure.
    ///
    /// Rejected identity, direction or time leaves accepted counts unchanged in
    /// [`transcript_identity_direction_and_time_fail_closed_without_publishing_candidate`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-helper-protocol/tests/setup.rs).
    fn advance(
        &mut self,
        direction: SetupDirection,
        frame: &SetupLeaseFrame,
        now_ms: u64,
        ledger: &mut SetupLedger,
    ) -> Result<(), Error> {
        if self.closed() {
            return Err(Error::Closed);
        }
        let size = u64::try_from(encode_private(frame)?.len()).map_err(|_overflow| Error::Bounds)?;
        let records = self
            .records
            .checked_add(1)
            .filter(|count| *count <= 1024)
            .ok_or(Error::Bounds)?;
        let bytes = self
            .bytes
            .checked_add(size)
            .filter(|total| *total <= 4 * 1024 * 1024)
            .ok_or(Error::Bounds)?;
        if frame.attempt_id != self.envelope.attempt_id
            || frame.context_sha256 != self.envelope.context.context_sha256
            || frame.peer_slot != self.envelope.peer_slot
            || frame.message_no != self.message_no
        {
            return Err(Error::Schema);
        }
        if now_ms < self.pending_since {
            return Err(Error::InvalidState);
        }
        if !matches!(self.phase, Phase::Idle | Phase::Executing(_))
            && now_ms
                .checked_sub(self.pending_since)
                .is_none_or(|elapsed| elapsed > 15000)
        {
            return Err(Error::InvalidState);
        }
        let message_no = self.message_no.checked_add(1).ok_or(Error::Bounds)?;
        // Lease identities are immutable. Only the bounded payload is copied for
        // transfer into the next phase. Nothing after this transition can fail.
        let next = self.next_phase(direction, frame.body.clone(), ledger)?;
        self.transition(next);
        self.pending_since = now_ms;
        self.records = records;
        self.bytes = bytes;
        self.message_no = message_no;
        Ok(())
    }

    /// Check the current phase and trusted `direction` against the proposed `body`.
    /// Update the candidate `ledger` and retained delegation before returning the next phase.
    ///
    /// # Errors
    ///
    /// Reject mismatched receipts, unexpected requests or invalid ledger operations.
    /// A rejected transition leaves the phase closed and delegation unchanged. The caller must retire the peer and
    /// discard the candidate ledger.
    ///
    /// Rejected identity, direction or time leaves accepted counts unchanged in
    /// [`transcript_identity_direction_and_time_fail_closed_without_publishing_candidate`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-helper-protocol/tests/setup.rs).
    fn next_phase(
        &mut self,
        direction: SetupDirection,
        body: SetupLeaseMessage,
        ledger: &mut SetupLedger,
    ) -> Result<Phase, Error> {
        let next = match (replace(&mut self.phase, Phase::Closed), direction, body) {
            (Phase::Hello, PeerToOwner, Hello { nonce, peer })
                if nonce == self.envelope.nonce && peer == self.expected_peer =>
            {
                Phase::HelloAck
            }
            (Phase::HelloAck, OwnerToPeer, HelloAck { nonce }) if nonce == self.envelope.nonce => Phase::Idle,
            (Phase::Idle, PeerToOwner, AdmitStep { step }) if !self.result_ready => {
                let mut checked = ledger.clone();
                checked.start_next(self.executor(), step)?;
                Phase::Admission(step)
            }
            (Phase::Admission(want), OwnerToPeer, StepAdmitted { step }) if step == want => {
                ledger.start_next(self.executor(), step)?;
                Phase::Executing(step)
            }
            (Phase::Executing(want), PeerToOwner, StepFinished { outcome }) if outcome.step == want => {
                ledger.finish_active(outcome)?;
                ledger.hold_receipt(want);
                Phase::Receipt(want)
            }
            (Phase::Receipt(want), OwnerToPeer, StepReceived { step }) if step == want => {
                ledger.acknowledge_receipt(step)?;
                Phase::Idle
            }
            (Phase::Idle, PeerToOwner, PrepareContinuation { image_sha256 })
                if self.envelope.role == SetupRole::Bootstrap && !self.prepared =>
            {
                Phase::Prepare(image_sha256)
            }
            (Phase::Prepare(image), OwnerToPeer, ContinuationPrepared { peer_slot: 1, nonce })
                if nonce != self.envelope.nonce =>
            {
                self.prepared = true;
                self.delegated_image = Some(image);
                self.delegated_nonce = Some(nonce);
                Phase::Idle
            }
            (Phase::Idle, PeerToOwner, RegisterContinuation { peer })
                if self.prepared && !self.registered && self.delegated_image.as_ref() == Some(&peer.image_sha256) =>
            {
                // Reserve the identity once. The old Register payload made
                // the Wasm phase reserve space for a 48-byte variant even
                // before registration. A proposal alone grants no authority.
                self.delegated_peer = Some(peer);
                Phase::Register
            }
            (Phase::Register, OwnerToPeer, ContinuationRegistered { peer_slot: 1 })
                if self.delegated_peer.is_some() && !self.registered =>
            {
                self.registered = true;
                Phase::Idle
            }
            (
                Phase::Idle,
                PeerToOwner,
                ResultReady {
                    result_sha256,
                    result_bytes: _,
                },
            ) if !self.result_ready
                && ledger
                    .assigned_outcomes(self.executor())
                    .iter()
                    .all(|outcome| outcome.state.terminal()) =>
            {
                Phase::Result(result_sha256)
            }
            (Phase::Result(want), OwnerToPeer, ResultReceived { result_sha256 }) if result_sha256 == want => {
                self.result_ready = true;
                Phase::Idle
            }
            (Phase::Idle, PeerToOwner, Close { disposition })
                if self.result_ready || disposition != SetupCloseDisposition::Completed =>
            {
                // Retiring a peer must also stop its executable work immediately;
                // the acknowledgement only confirms receipt, not the stop itself.
                match disposition {
                    SetupCloseDisposition::Completed => {}
                    SetupCloseDisposition::Failed => ledger.stop(SetupFailure::CommandFailed),
                    SetupCloseDisposition::Cancelled => ledger.stop(SetupFailure::Cancelled),
                    SetupCloseDisposition::CleanupFatal => ledger.stop(SetupFailure::OwnershipCleanupFatal),
                }
                Phase::Close(disposition)
            }
            (Phase::Close(want), OwnerToPeer, Closed { disposition }) if disposition == want => Phase::Closed,
            (previous, OwnerToPeer, Rejected { failure }) if !matches!(previous, Phase::Idle | Phase::Executing(_)) => {
                ledger.stop(failure);
                Phase::Closed
            }
            _ => return Err(Error::InvalidState),
        };
        Ok(next)
    }
}
/// Exactly two retained slots, never recycled during an attempt.
///
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::setup::{DelegationShape, SetupLeasePeers};
/// let mut peers = SetupLeasePeers::new(DelegationShape::Cold);
/// assert!(
///     peers.peer_mut(0).is_err(),
///     "the first slot is initially absent"
/// );
/// assert!(peers.peer_mut(2).is_err(), "there is no third association");
/// ```
pub struct SetupLeasePeers {
    /// Admitted topology; Cold forbids the second association.
    shape: DelegationShape,
    /// Retained associations, including retired ones; occupied slots are never recycled.
    peers: [Option<SetupLeasePeer>; 2],
}
impl SetupLeasePeers {
    /// Return an empty two-slot association set governed by `shape`.
    #[inline]
    #[must_use = "Keep the owner to retain setup progress"]
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_helper_protocol::setup::{DelegationShape, SetupLeasePeers};
    /// let mut peers = SetupLeasePeers::new(DelegationShape::Native);
    /// assert!(
    ///     peers.peer_mut(1).is_err(),
    ///     "a continuation requires explicit registration"
    /// );
    /// ```
    pub const fn new(shape: DelegationShape) -> Self {
        Self {
            shape,
            peers: [None, None],
        }
    }

    /// Return success after registering `envelope` with independent OS `identity` at `now_ms`.
    /// Reject occupied/out-of-range slots and role/topology mismatches. Peer1 additionally requires a live
    /// registered bootstrap with exact inherited context/owner/action and prepared distinct nonce/image/identity.
    /// Errors leave retained slots unchanged; this method performs no process or pipe operations.
    ///
    /// # Errors
    ///
    /// Rejects occupied or invalid slots, mismatched roles or identities and registrations without a live, acknowledged
    /// parent.
    #[inline]
    #[cfg_attr(doc,doc=include_str!("example-register.md"))]
    pub fn register(
        &mut self,
        envelope: SetupLeaseEnvelope,
        identity: SetupPeerIdentity,
        now_ms: u64,
    ) -> Result<(), Error> {
        let slot = usize::from(envelope.peer_slot);
        if self.peers.get(slot).is_none_or(Option::is_some) {
            return Err(Error::Bounds);
        }
        match (self.shape, slot, envelope.role) {
            (DelegationShape::Cold, 0, SetupRole::Continuation)
            | (DelegationShape::Native, 0, SetupRole::Bootstrap) => {}
            (DelegationShape::Native, 1, SetupRole::Continuation) => {
                let parent = self.peers[0].as_ref().ok_or(Error::InvalidState)?;
                // Close retires delegation immediately. Keep closed() false
                // until the receipt so the original owner can finish closing.
                if !parent.registered
                    || matches!(parent.phase, Phase::Close(_) | Phase::Closed)
                    || parent.envelope.attempt_id != envelope.attempt_id
                    || parent.envelope.action != envelope.action
                    || parent.envelope.context != envelope.context
                    || parent.envelope.owner != envelope.owner
                    || parent.envelope.nonce == envelope.nonce
                    || parent.delegated_nonce.as_ref() != Some(&envelope.nonce)
                    || parent.delegated_peer.as_ref() != Some(&identity)
                    || parent.delegated_image.as_ref() != Some(&envelope.expected_peer_image_sha256)
                {
                    return Err(Error::InvalidState);
                }
            }
            _ => return Err(Error::Schema),
        }
        *self.peers.get_mut(slot).ok_or(Error::Bounds)? = Some(SetupLeasePeer::new(envelope, identity, now_ms)?);
        Ok(())
    }

    /// Return the retained mutable association at `slot`, including a closed one; absent/out-of-range is unavailable.
    ///
    /// # Errors
    ///
    /// Returns `NotFoundOrUnavailable` for an invalid or unoccupied slot.
    #[inline]
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_helper_protocol::setup::{DelegationShape, SetupLeasePeers};
    /// let mut peers = SetupLeasePeers::new(DelegationShape::Cold);
    /// assert!(
    ///     peers.peer_mut(0).is_err(),
    ///     "the first slot is initially absent"
    /// );
    /// assert!(peers.peer_mut(2).is_err(), "there is no third association");
    /// ```
    pub fn peer_mut(
        &mut self,
        slot: u8,
    ) -> Result<&mut SetupLeasePeer, Error> {
        self.peers
            .get_mut(usize::from(slot))
            .and_then(Option::as_mut)
            .ok_or(Error::NotFoundOrUnavailable)
    }
}
