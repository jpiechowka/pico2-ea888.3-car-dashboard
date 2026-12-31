//! Bounded normal-addressed classical CAN response reassembly.
//!
//! Normal-addressed classical CAN ISO-TP receive path. One responder and epoch
//! per bounded transaction. Unsupported CAN FD/extended-length forms fail closed.
//! Framing terminology follows the [Linux ISO-TP documentation](https://docs.kernel.org/networking/iso15765-2.html).
use core::fmt::{self, Debug, Formatter};
use core::mem;
use core::ops::ControlFlow::{self, Break, Continue};

use heapless::Vec;

use super::CanFrame;

/// Maximum reassembled application bytes; larger first frames produce overflow FC.
pub const MAX_PAYLOAD: usize = 256;
/// Consecutive-frame/FC-completion allowance in milliseconds, capped by the total deadline.
pub const INTER_FRAME_MS: u64 = 1_000;
/// Consecutive frames permitted after each completed CTS transmission.
const BLOCK_SIZE: u8 = 4;
/// Padded CTS: four-frame blocks and five-millisecond minimum separation.
const CTS: [u8; 8] = [0x30, BLOCK_SIZE, 5, 0, 0, 0, 0, 0];
/// Padded overflow FC for a first frame exceeding local storage.
const OVERFLOW: [u8; 8] = [0x32, 0, 0, 0, 0, 0, 0, 0];

/// Transaction admission or reassembly failure; receive failures abort buffered state.
///
/// # Examples
///
/// ```
/// use dashboard_core::diagnostics::isotp::{IsoError, IsoTpRx};
/// let mut rx = IsoTpRx::new();
/// assert_eq!(
///     rx.begin(1, 1, 2, 1),
///     Err(IsoError::Clock),
///     "deadline precedes start"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IsoError {
    /// A transaction is already active; begin leaves it unchanged.
    Busy,
    /// Responder identifier exceeds the eleven-bit CAN range.
    Identifier,
    /// Deadline precedes start, or an active clock moved backwards.
    Clock,
    /// Time passed the total or current inter-frame deadline.
    Timeout,
    /// Missing PCI, unsupported length form, or insufficient declared CAN data.
    Length,
    /// PCI type is unsupported or invalid in the current phase.
    FrameType,
    /// Consecutive-frame four-bit sequence does not match the expected value.
    Sequence,
    /// A consecutive frame arrived before FC completion, or completion was unexpected.
    FlowControl,
    /// Reserved inactive-transaction error; current entry points ignore inactive frames.
    Inactive,
}

/// Non-payload work from [`IsoTpRx::on_frame`]. Handle FC even when the receiver has aborted.
/// Only [`ControlFlow::Break`] publishes a complete owned payload.
///
/// # Examples
///
/// ```
/// use core::ops::ControlFlow::Continue;
///
/// use dashboard_core::diagnostics::CanFrame;
/// use dashboard_core::diagnostics::isotp::{IsoTpRx, RxEvent};
/// let mut rx = IsoTpRx::new();
/// let frame = CanFrame::new(0x7E8, &[1, 42]);
/// assert_eq!(
///     frame.map(|input| rx.on_frame(&input, 1, 0)),
///     Ok(Ok(Continue(RxEvent::Ignored))),
///     "idle receiver"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RxEvent {
    /// Receiver idle, different responder, or different epoch; no payload accepted.
    Ignored,
    /// Accepted consecutive data; more frames are required within the current block.
    Pending,
    /// Receiver pauses until the caller confirms local transport completion of this CTS.
    FlowControl(
        /// Eight CAN data bytes, including PCI and padding.
        [u8; 8],
    ),
    /// Receiver is aborted; caller may transmit this overflow indication.
    Overflow(
        /// Eight CAN data bytes for overflow FC.
        [u8; 8],
    ),
}

/// Receive outcome borrowing completed bytes from the receiver instead of moving its 256-byte buffer.
/// A live completion borrow prevents resetting/reusing that receiver; other events carry no payload.
///
/// # Examples
///
/// ```
/// use dashboard_core::diagnostics::CanFrame;
/// use dashboard_core::diagnostics::isotp::{IsoTpRx, RxEventRef};
/// let mut rx = IsoTpRx::new();
/// let received = CanFrame::new(1, &[1, 42, 0xAA]).map(|frame| rx.on_frame_ref(&frame, 1, 1));
/// assert_eq!(
///     received,
///     Ok(Ok(RxEventRef::Ignored)),
///     "idle state exposes no bytes"
/// );
/// ```
#[derive(Debug, PartialEq, Eq)]
pub enum RxEventRef<'receiver> {
    /// Receiver idle, different responder or different epoch; no completed bytes are exposed.
    Ignored,
    /// Accepted data requires more frames within the current block.
    Pending,
    /// Receiver awaits caller-confirmed local CTS completion before accepting consecutive frames.
    FlowControl(
        /// Eight CAN data bytes, including PCI and padding.
        [u8; 8],
    ),
    /// Receiver aborted the oversized response; the caller decides whether to transmit overflow FC.
    Overflow(
        /// Eight CAN data bytes for overflow FC.
        [u8; 8],
    ),
    /// Receiver is idle; completed bytes remain borrowed until the caller releases this event.
    Complete(
        /// One through 256 reassembled application bytes, excluding PCI and padding.
        &'receiver [u8],
    ),
}

/// Small parser result shared by owned and borrowed entry points; never contains a payload copy.
enum Progress {
    /// No admitted response data.
    Ignored,
    /// More response data is needed.
    Pending,
    /// The fixed CTS is required before more consecutive data.
    FlowControl,
    /// The oversized first frame aborted reassembly.
    Overflow,
    /// The receiver is idle with one complete payload retained internally.
    Complete,
}
/// Single-response reassembly phase; FC completion explicitly gates each block.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// No transaction; incoming frames are ignored.
    Idle,
    /// Waiting for a single or first frame.
    First,
    /// CTS requested but not yet confirmed transmitted.
    AwaitFlowControl,
    /// Receiving an authorized block of consecutive frames.
    Consecutive,
}

/// One bounded classical-CAN response, with caller-supplied responder/epoch and monotonic time.
/// No I/O occurs here. Abandoning the receiver does not cancel outstanding adapter traffic.
///
/// # Examples
///
/// ```
/// use dashboard_core::diagnostics::isotp::{IsoError, IsoTpRx};
/// let mut rx = IsoTpRx::new();
/// assert_eq!(
///     rx.begin(0x7E8, 1, 0, 100),
///     Ok(()),
///     "admit selected responder"
/// );
/// assert_eq!(
///     rx.poll_timeout(101),
///     Err(IsoError::Timeout),
///     "deadline exceeded"
/// );
/// assert!(!rx.active(), "timeout releases the receiver");
/// ```
pub struct IsoTpRx {
    /// Current reassembly and FC authorization state.
    phase: Phase,
    /// Expected eleven-bit responder identifier.
    id: u16,
    /// Opaque caller generation; compared exactly, with no reserved value.
    epoch: u64,
    /// Last accepted timeout-check timestamp in milliseconds.
    last_ms: u64,
    /// Inclusive absolute transaction deadline in milliseconds.
    deadline_ms: u64,
    /// Inclusive deadline for initial response, FC completion or next consecutive frame.
    frame_deadline_ms: u64,
    /// First-frame application length, at most `MAX_PAYLOAD` after admission.
    total: usize,
    /// Expected consecutive-frame sequence, wrapping modulo sixteen from one.
    next_sequence: u8,
    /// Frames still permitted by the last completed CTS, zero while awaiting CTS.
    block_remaining: u8,
    /// Accepted prefix, discarded on abort/begin; completion is borrowed or moved by the chosen API.
    payload: Vec<u8, MAX_PAYLOAD>,
}
impl Default for IsoTpRx {
    /// Returns an idle receiver with empty storage, as `new`.
    #[inline]
    fn default() -> Self { Self::new() }
}
impl IsoTpRx {
    /// Returns an idle receiver; no responder or clock is admitted until `begin`.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::isotp::IsoTpRx;
    /// assert!(!IsoTpRx::new().active(), "new receiver starts idle");
    /// ```
    #[must_use = "retain the receiver to track a transaction"]
    #[inline]
    pub const fn new() -> Self {
        Self {
            phase: Phase::Idle,
            id: 0,
            epoch: 0,
            last_ms: 0,
            deadline_ms: 0,
            frame_deadline_ms: 0,
            total: 0,
            next_sequence: 1,
            block_remaining: 0,
            payload: Vec::new(),
        }
    }

    /// Returns whether a transaction is waiting for response data or FC completion.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::isotp::IsoTpRx;
    /// let mut rx = IsoTpRx::new();
    /// assert_eq!(
    ///     rx.begin(0x7E8, 1, 0, 0),
    ///     Ok(()),
    ///     "zero-length response window"
    /// );
    /// assert!(rx.active(), "the start instant remains legal");
    /// ```
    #[must_use = "an active receiver cannot admit another transaction"]
    #[inline]
    pub const fn active(&self) -> bool { !matches!(self.phase, Phase::Idle) }

    /// Returns the first boot-relative millisecond at which [`Self::poll_timeout`]
    /// expires the current initial response, flow control or consecutive frame.
    /// The frame limit already includes the transaction cap. An idle receiver
    /// or an inclusive limit of `u64::MAX` has no representable expiry.
    pub(crate) const fn expires_at_ms(&self) -> Option<u64> {
        if self.active() {
            self.frame_deadline_ms.checked_add(1)
        } else {
            None
        }
    }

    /// Discards buffered payload and enters idle; does not transmit cancellation traffic.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::isotp::IsoTpRx;
    /// let mut rx = IsoTpRx::new();
    /// assert_eq!(rx.begin(1, 1, 0, 100), Ok(()), "begin a request");
    /// rx.abort();
    /// assert!(!rx.active(), "aborting returns to idle");
    /// ```
    #[inline]
    pub fn abort(&mut self) {
        self.phase = Phase::Idle;
        self.payload.clear();
    }

    /// Admits eleven-bit `id` and opaque `epoch` at monotonic `now_ms`, with inclusive
    /// absolute `deadline_ms` (milliseconds). Returns success after resetting reassembly,
    /// or Busy/Identifier/Clock without changing state. Equal start/deadline is allowed.
    ///
    /// # Errors
    ///
    /// An active receiver, an extended identifier or a deadline before the start rejects admission.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::isotp::{IsoError, IsoTpRx};
    /// let mut rx = IsoTpRx::new();
    /// assert_eq!(
    ///     rx.begin(0x800, 1, 0, 5),
    ///     Err(IsoError::Identifier),
    ///     "extended address"
    /// );
    /// assert_eq!(rx.begin(0x7FF, 1, 0, 5), Ok(()), "largest standard address");
    /// assert_eq!(
    ///     rx.begin(1, 2, 1, 2),
    ///     Err(IsoError::Busy),
    ///     "one transaction at a time"
    /// );
    /// ```
    #[inline]
    pub fn begin(
        &mut self,
        id: u16,
        epoch: u64,
        now_ms: u64,
        deadline_ms: u64,
    ) -> Result<(), IsoError> {
        if self.active() {
            return Err(IsoError::Busy);
        }
        if id > 0x7FF {
            return Err(IsoError::Identifier);
        }
        if deadline_ms < now_ms {
            return Err(IsoError::Clock);
        }
        self.id = id;
        self.epoch = epoch;
        self.last_ms = now_ms;
        self.deadline_ms = deadline_ms;
        self.frame_deadline_ms = deadline_ms;
        self.payload.clear();
        self.total = 0;
        self.next_sequence = 1;
        self.block_remaining = 0;
        self.phase = Phase::First;
        Ok(())
    }

    /// Checks active deadlines against monotonic `now_ms` in milliseconds. Returns success
    /// while time is within both inclusive limits (or idle); backwards/late time aborts
    /// and returns Clock/Timeout. Successful active checks update the clock even for foreign frames.
    ///
    /// # Errors
    ///
    /// A backwards clock or exceeded deadline aborts reassembly.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::isotp::{IsoError, IsoTpRx};
    /// let mut rx = IsoTpRx::new();
    /// assert_eq!(rx.begin(1, 1, 0, 10), Ok(()), "start transaction");
    /// assert_eq!(rx.poll_timeout(10), Ok(()), "inclusive deadline");
    /// assert_eq!(
    ///     rx.poll_timeout(9),
    ///     Err(IsoError::Clock),
    ///     "clock went backwards"
    /// );
    /// ```
    #[inline]
    pub fn poll_timeout(
        &mut self,
        now_ms: u64,
    ) -> Result<(), IsoError> {
        if !self.active() {
            return Ok(());
        }
        let failure = if now_ms < self.last_ms {
            Some(IsoError::Clock)
        } else if now_ms > self.deadline_ms || now_ms > self.frame_deadline_ms {
            Some(IsoError::Timeout)
        } else {
            None
        };
        if let Some(error) = failure {
            self.abort();
            return Err(error);
        }
        self.last_ms = now_ms;
        Ok(())
    }

    /// Called only after the caller's transport confirms complete local FC submission,
    /// not merely application queueing. UART callers must wait until bytes leave TX;
    /// other transports must use their corresponding local completion boundary.
    /// Local completion alone does not prove CAN transmission or peer processing.
    /// `now_ms` is monotonic completion time in milliseconds. Returns success after
    /// opening a four-frame block and renewing its deadline, capped by the total deadline;
    /// timeout, reversal or an unexpected phase aborts and returns the corresponding error.
    ///
    /// # Errors
    ///
    /// An invalid phase, time reversal or missed deadline aborts reassembly.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::isotp::{IsoError, IsoTpRx};
    /// let mut rx = IsoTpRx::new();
    /// assert_eq!(rx.begin(1, 1, 0, 10), Ok(()), "start transaction");
    /// assert_eq!(
    ///     rx.flow_control_sent(1),
    ///     Err(IsoError::FlowControl),
    ///     "no CTS outstanding"
    /// );
    /// assert!(
    ///     !rx.active(),
    ///     "invalid acknowledgment aborts the transaction"
    /// );
    /// ```
    #[inline]
    pub fn flow_control_sent(
        &mut self,
        now_ms: u64,
    ) -> Result<(), IsoError> {
        self.poll_timeout(now_ms)?;
        if self.phase != Phase::AwaitFlowControl {
            self.abort();
            return Err(IsoError::FlowControl);
        }
        self.phase = Phase::Consecutive;
        self.block_remaining = BLOCK_SIZE;
        self.frame_deadline_ms = now_ms.saturating_add(INTER_FRAME_MS).min(self.deadline_ms);
        Ok(())
    }

    /// Processes known-DLC `frame` from caller generation `epoch` at monotonic `now_ms`
    /// in milliseconds. Returns an event or aborting parse/deadline error. Foreign/idle
    /// frames are ignored only after timeout checking; they never extend a deadline.
    /// Accepted PCI lengths determine payload bytes; extra CAN padding is ignored.
    /// `Continue` reports work without a payload, including overflow after abort.
    /// `Break` transfers all 1 to 256 application bytes, independent of receiver reuse.
    ///
    /// # Errors
    ///
    /// Time regression, expired deadlines, malformed PCI or invalid sequence and
    /// flow-control transitions abort the transaction and discard buffered bytes.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::{CanFrame, isotp::{IsoError, IsoTpRx}};
    /// let mut rx = IsoTpRx::new();
    /// let frame = CanFrame::new(0x7E8, &[1, 42, 0xAA]);
    /// assert_eq!(rx.begin(0x7E8, 1, 0, 1), Ok(()), "admit first request");
    /// let completed = frame.map(|input| rx.on_frame(&input, 1, 1));
    /// assert_eq!(rx.begin(0x7E8, 2, 2, 3), Ok(()), "reuse storage");
    /// assert_eq!(frame.map(|input| rx.on_frame(&input, 2, 4)), Ok(Err(IsoError::Timeout)), "late frame");
    /// assert!(matches!(completed, Ok(Ok(core::ops::ControlFlow::Break(bytes))) if bytes.as_slice() == [42]),
    ///         "first payload survives reuse without padding");
    /// ```
    #[inline]
    pub fn on_frame(
        &mut self,
        frame: &CanFrame,
        epoch: u64,
        now_ms: u64,
    ) -> Result<ControlFlow<Vec<u8, MAX_PAYLOAD>, RxEvent>, IsoError> {
        Ok(match self.advance(frame, epoch, now_ms)? {
            Progress::Ignored => Continue(RxEvent::Ignored),
            Progress::Pending => Continue(RxEvent::Pending),
            Progress::FlowControl => Continue(RxEvent::FlowControl(CTS)),
            Progress::Overflow => Continue(RxEvent::Overflow(OVERFLOW)),
            Progress::Complete => Break(mem::take(&mut self.payload)),
        })
    }

    /// Processes `frame` for exact caller `epoch` at monotonic `now_ms` milliseconds using the
    /// same parser and inclusive deadlines as [`Self::on_frame`]. Returns a small event
    /// borrowing complete bytes. Ignored frames never expose a prior completion.
    /// Begin and abort clear retained bytes before subsequent use.
    ///
    /// # Errors
    ///
    /// Clock, timeout, malformed framing, sequence and flow-control failures
    /// abort reassembly. Check time first, even for a different responder or epoch.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::CanFrame;
    /// use dashboard_core::diagnostics::isotp::{IsoError, IsoTpRx, RxEventRef};
    ///
    /// let mut receiver = IsoTpRx::new();
    /// let frame = CanFrame::new(0x7E8, &[1, 42]);
    /// assert_eq!(receiver.begin(0x7E8, 1, 0, 100), Ok(()), "admit epoch 1");
    /// assert_eq!(
    ///     frame.map(|input| receiver.on_frame_ref(&input, 1, 100)),
    ///     Ok(Ok(RxEventRef::Complete(&[42]))),
    ///     "the deadline is inclusive and the PCI is removed"
    /// );
    /// assert_eq!(receiver.begin(0x7E8, 2, 101, 200), Ok(()), "admit epoch 2");
    /// assert_eq!(
    ///     frame.map(|input| receiver.on_frame_ref(&input, 2, 201)),
    ///     Ok(Err(IsoError::Timeout)),
    ///     "a late frame cannot complete a transaction"
    /// );
    /// ```
    ///
    /// The receiver cannot be mutated while a returned completion is still used:
    ///
    /// ```compile_fail,E0499
    /// use dashboard_core::diagnostics::{CanFrame, isotp::{IsoTpRx, RxEventRef}};
    /// let mut receiver = IsoTpRx::new();
    /// receiver.begin(0x7E8, 1, 0, 100).unwrap();
    /// let frame = CanFrame::new(0x7E8, &[1, 42]).unwrap();
    /// let RxEventRef::Complete(bytes) = receiver.on_frame_ref(&frame, 1, 0).unwrap() else { panic!() };
    /// receiver.abort();
    /// assert_eq!(bytes, &[42]);
    /// ```
    #[inline]
    pub fn on_frame_ref(
        &mut self,
        frame: &CanFrame,
        epoch: u64,
        now_ms: u64,
    ) -> Result<RxEventRef<'_>, IsoError> {
        Ok(match self.advance(frame, epoch, now_ms)? {
            Progress::Ignored => RxEventRef::Ignored,
            Progress::Pending => RxEventRef::Pending,
            Progress::FlowControl => RxEventRef::FlowControl(CTS),
            Progress::Overflow => RxEventRef::Overflow(OVERFLOW),
            Progress::Complete => RxEventRef::Complete(&self.payload),
        })
    }

    /// Admits `frame` against `epoch`/monotonic `now_ms`, returning shared parser progress.
    /// Timeout checks precede foreign/idle rejection; parse failures abort retained payload.
    ///
    /// A completed transfer cannot accept a late frame. See
    /// [`borrowed_and_owned_paths_match_all_payload_lengths`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/diagnostics/isotp.rs).
    ///
    /// # Errors
    ///
    /// Expired deadlines or malformed matching frames abort this transaction.
    fn advance(
        &mut self,
        frame: &CanFrame,
        epoch: u64,
        now_ms: u64,
    ) -> Result<Progress, IsoError> {
        self.poll_timeout(now_ms)?;
        if !self.active() || frame.id() != self.id || epoch != self.epoch {
            return Ok(Progress::Ignored);
        }
        let result = self.receive(frame.data(), now_ms);
        if result.is_err() {
            self.abort();
        }
        result
    }

    /// Decodes admitted CAN `bytes` at checked `now_ms` in milliseconds. Returns the next
    /// reassembly/FC/completion event or a structural error for the caller to abort.
    /// Oversize first frames abort here and return an overflow event, not an error.
    ///
    /// Sequence wrap preserves payload order in both ownership modes. See
    /// [`borrowed_and_owned_paths_match_all_payload_lengths`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/diagnostics/isotp.rs).
    ///
    /// # Errors
    ///
    /// Returns an ISO-TP framing, sequence, flow-control or capacity error on invalid data.
    fn receive(
        &mut self,
        bytes: &[u8],
        now_ms: u64,
    ) -> Result<Progress, IsoError> {
        let Some((&pci, data)) = bytes.split_first() else {
            return Err(IsoError::Length);
        };
        match pci >> 4 {
            0 => {
                if self.phase != Phase::First {
                    return Err(IsoError::FrameType);
                }
                let len = usize::from(pci & 15);
                if !(1..=7).contains(&len) {
                    return Err(IsoError::Length);
                }
                self.payload
                    .extend_from_slice(data.get(..len).ok_or(IsoError::Length)?)
                    .map_err(|_capacity| IsoError::Length)?;
                Ok(self.complete())
            }
            1 => {
                if self.phase != Phase::First {
                    return Err(IsoError::FrameType);
                }
                let Some((&low, prefix)) = data.split_first() else {
                    return Err(IsoError::Length);
                };
                if prefix.len() != 6 {
                    return Err(IsoError::Length);
                }
                self.total = usize::from(u16::from_be_bytes([pci & 15, low]));
                if self.total <= 7 {
                    return Err(IsoError::Length);
                }
                if self.total > MAX_PAYLOAD {
                    self.abort();
                    return Ok(Progress::Overflow);
                }
                self.payload
                    .extend_from_slice(prefix)
                    .map_err(|_capacity| IsoError::Length)?;
                self.phase = Phase::AwaitFlowControl;
                self.frame_deadline_ms = now_ms.saturating_add(INTER_FRAME_MS).min(self.deadline_ms);
                Ok(Progress::FlowControl)
            }
            2 => {
                if self.phase == Phase::AwaitFlowControl {
                    return Err(IsoError::FlowControl);
                }
                if self.phase != Phase::Consecutive {
                    return Err(IsoError::FrameType);
                }
                if pci & 15 != self.next_sequence {
                    return Err(IsoError::Sequence);
                }
                let len = self
                    .total
                    .checked_sub(self.payload.len())
                    .ok_or(IsoError::Length)?
                    .min(7);
                self.payload
                    .extend_from_slice(data.get(..len).ok_or(IsoError::Length)?)
                    .map_err(|_capacity| IsoError::Length)?;
                self.next_sequence = self.next_sequence.wrapping_add(1) & 15;
                self.block_remaining = self.block_remaining.checked_sub(1).ok_or(IsoError::FlowControl)?;
                self.frame_deadline_ms = now_ms.saturating_add(INTER_FRAME_MS).min(self.deadline_ms);
                if self.payload.len() == self.total {
                    Ok(self.complete())
                } else if self.block_remaining == 0 {
                    self.phase = Phase::AwaitFlowControl;
                    Ok(Progress::FlowControl)
                } else {
                    Ok(Progress::Pending)
                }
            }
            _ => Err(IsoError::FrameType),
        }
    }

    /// Enters idle and returns Complete with payload retained for the selected public API.
    ///
    /// An admitted transfer ends with exactly its declared payload. See
    /// [`borrowed_and_owned_paths_match_all_payload_lengths`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/diagnostics/isotp.rs).
    const fn complete(&mut self) -> Progress {
        self.phase = Phase::Idle;
        Progress::Complete
    }
}

impl Debug for IsoTpRx {
    /// Report reassembly timing, length and sequence without exposing data bytes.
    ///
    /// # Errors
    ///
    /// Returns any error writing this summary to `f`.
    #[inline]
    fn fmt(
        &self,
        f: &mut Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("IsoTpRx")
            .field("last_ms", &self.last_ms)
            .field("total", &self.total)
            .field("next_sequence", &self.next_sequence)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
/// Borrowed/owned parser parity and retained-buffer lifetime regressions, using synthetic CAN only.
mod tests {
    use super::*;

    /// Returns a synthetic fixed-responder frame for `bytes`.
    ///
    /// An eight-byte first frame is admitted with the configured responder. See
    /// [`borrowed_and_owned_paths_match_all_payload_lengths`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/diagnostics/isotp.rs).
    ///
    /// # Errors
    ///
    /// Rejects test DLCs above eight.
    fn frame(bytes: &[u8]) -> Result<CanFrame, IsoError> {
        CanFrame::new(0x7E8, bytes).map_err(|_frame| IsoError::Length)
    }

    /// Builds the initial frame and returns the remaining bytes from `expected`.
    ///
    /// Segmented input retains all bytes following the first six. See
    /// [`borrowed_and_owned_paths_match_all_payload_lengths`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/diagnostics/isotp.rs).
    ///
    /// # Errors
    ///
    /// Rejects lengths outside the 1 to 256 byte fixture range.
    fn initial_frame(expected: &[u8]) -> Result<([u8; 8], &[u8]), IsoError> {
        let length = expected.len();
        if !(1..=MAX_PAYLOAD).contains(&length) {
            return Err(IsoError::Length);
        }
        let [high, low] = u16::try_from(length).map_err(|_size| IsoError::Length)?.to_be_bytes();
        let mut first = [0; 8];
        let (initial, remaining) = expected
            .split_at_checked(if length <= 7 { length } else { 6 })
            .ok_or(IsoError::Length)?;
        if length <= 7 {
            first[0] = low;
            first
                .get_mut(1..=length)
                .ok_or(IsoError::Length)?
                .copy_from_slice(initial);
        } else {
            first[..2].copy_from_slice(&[0x10 | high, low]);
            first[2..].copy_from_slice(initial);
        }
        Ok((first, remaining))
    }

    /// Sends `bytes` through `borrowed` and `owned` receivers and returns their agreed owned event.
    ///
    /// The same frame sequence produces equal borrowed and owned outcomes. See
    /// [`borrowed_and_owned_paths_match_all_payload_lengths`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/diagnostics/isotp.rs).
    ///
    /// # Errors
    ///
    /// Reports each parser failure separately from disagreement on tags, FC bytes or payload.
    fn pair(
        borrowed: &mut IsoTpRx,
        owned: &mut IsoTpRx,
        bytes: &[u8],
    ) -> Result<ControlFlow<Vec<u8, MAX_PAYLOAD>, RxEvent>, &'static str> {
        let input = frame(bytes).map_err(|_error| "invalid fixture")?;
        let actual = borrowed
            .on_frame_ref(&input, 1, 0)
            .map_err(|_error| "borrowed receiver rejected a legal frame")?;
        let event = owned
            .on_frame(&input, 1, 0)
            .map_err(|_error| "owned receiver rejected a legal frame")?;
        let agrees = match actual {
            RxEventRef::Ignored => event == Continue(RxEvent::Ignored),
            RxEventRef::Pending => event == Continue(RxEvent::Pending),
            RxEventRef::FlowControl(data) => event == Continue(RxEvent::FlowControl(data)),
            RxEventRef::Overflow(data) => event == Continue(RxEvent::Overflow(data)),
            RxEventRef::Complete(data) => matches!(&event, Break(payload) if payload.as_slice() == data),
        };
        if !agrees {
            return Err("borrowed and owned events differ");
        }
        Ok(event)
    }

    /// Returns success when every event and FC block agrees for `length` bytes (1 to 256).
    ///
    /// Padded consecutive frames never publish unused bytes. See
    /// [`borrowed_and_owned_paths_match_all_payload_lengths`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/diagnostics/isotp.rs).
    ///
    /// # Errors
    ///
    /// Rejects malformed fixtures, failed reassembly or unrepresentable payload lengths.
    fn compare_length(length: usize) -> Result<(), &'static str> {
        let expected: Vec<u8, MAX_PAYLOAD> = (0..=u8::MAX).take(length).collect();
        let mut borrowed = IsoTpRx::new();
        let mut owned = IsoTpRx::new();
        borrowed
            .begin(0x7E8, 1, 0, 5000)
            .map_err(|_error| "borrowed receiver admission")?;
        owned
            .begin(0x7E8, 1, 0, 5000)
            .map_err(|_error| "owned receiver admission")?;
        let (first, remaining) = initial_frame(&expected).map_err(|_error| "initial frame")?;
        let mut event = pair(&mut borrowed, &mut owned, &first)?;
        let mut sequence = 1_u8;
        for chunk in remaining.chunks(7) {
            if matches!(event, Continue(RxEvent::FlowControl(_))) {
                borrowed
                    .flow_control_sent(0)
                    .map_err(|_error| "borrowed CTS rejected")?;
                owned.flow_control_sent(0).map_err(|_error| "owned CTS rejected")?;
            }
            let mut next = [0; 8];
            next[0] = 0x20 | sequence;
            next.get_mut(1..=chunk.len())
                .ok_or("CF larger than seven bytes")?
                .copy_from_slice(chunk);
            event = pair(&mut borrowed, &mut owned, &next)?;
            sequence = sequence.wrapping_add(1) & 15;
        }
        if event != Break(expected) {
            return Err("owned payload did not round-trip");
        }
        if borrowed.active() || owned.active() {
            return Err("receiver still active after completion");
        }
        if observe(&mut borrowed, 0x7E8, &[1, 99], 1, 0) != Ok(RxEventRef::Ignored) {
            return Err("late frame accepted or failed");
        }
        Ok(())
    }

    /// Verify both ownership APIs at every admitted length, including sequence wrap.
    ///
    /// # Panics
    ///
    /// A rejected fixture, mismatched event or incorrect completion fails at the offending length.
    #[test]
    fn borrowed_and_owned_paths_match_all_payload_lengths() {
        for length in 1..=MAX_PAYLOAD {
            assert_eq!(compare_length(length), Ok(()), "payload length {length}");
        }
    }

    /// Feeds `bytes` from responder `id` at `epoch` and `now` milliseconds to `rx`.
    ///
    /// A late single frame cannot reopen an idle receiver. See
    /// [`borrowed_and_owned_paths_match_all_payload_lengths`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/diagnostics/isotp.rs).
    ///
    /// # Errors
    ///
    /// Invalid fixtures return length errors. Other errors come from the receiver.
    fn observe<'receiver>(
        rx: &'receiver mut IsoTpRx,
        id: u16,
        bytes: &[u8],
        epoch: u64,
        now: u64,
    ) -> Result<RxEventRef<'receiver>, IsoError> {
        let fixture = CanFrame::new(id, bytes).map_err(|_frame| IsoError::Length)?;
        rx.on_frame_ref(&fixture, epoch, now)
    }

    /// Timer wakes preserve inclusive frame boundaries and never wrap at the clock limit.
    ///
    /// # Panics
    ///
    /// Fails if the advertised wake and actual expiry disagree or if idle state leaks a deadline.
    #[test]
    fn expiry_tracks_frame_progress_without_wrapping() {
        let mut rx = IsoTpRx::new();
        assert_eq!(rx.expires_at_ms(), None);
        assert_eq!(rx.begin(0x7E8, 1, 0, u64::MAX), Ok(()));
        assert_eq!(rx.expires_at_ms(), None);
        assert_eq!(
            observe(&mut rx, 0x7E8, &[0x10, 20, 1, 2, 3, 4, 5, 6], 1, 10),
            Ok(RxEventRef::FlowControl(CTS))
        );
        assert_eq!(rx.expires_at_ms(), Some(1_011));
        assert_eq!(rx.flow_control_sent(1_010), Ok(()));
        assert_eq!(rx.expires_at_ms(), Some(2_011));
        assert_eq!(
            observe(&mut rx, 0x7E8, &[0x21, 7, 8, 9, 10, 11, 12, 13], 1, 2_010),
            Ok(RxEventRef::Pending)
        );
        assert_eq!(rx.expires_at_ms(), Some(3_011));
        assert_eq!(rx.poll_timeout(3_010), Ok(()));
        assert_eq!(rx.poll_timeout(3_011), Err(IsoError::Timeout));
        assert_eq!(rx.expires_at_ms(), None);
    }

    /// Foreign data, overflow and timeout never expose retained completion; restart clears old bytes.
    ///
    /// # Panics
    ///
    /// Any leaked or misclassified payload fails the regression.
    #[test]
    fn borrowed_rejection_abort_and_restart_never_republish_old_completion() {
        let mut rx = IsoTpRx::new();
        assert_eq!(rx.begin(0x7E8, 1, 10, 20), Ok(()), "admit next transaction");
        assert_eq!(observe(&mut rx, 0x7E8, &[1, 9], 2, 11), Ok(RxEventRef::Ignored));
        assert_eq!(observe(&mut rx, 0x7E9, &[1, 9], 1, 12), Ok(RxEventRef::Ignored));
        assert_eq!(
            observe(&mut rx, 0x7E8, &[2, 8, 9], 1, 20),
            Ok(RxEventRef::Complete(&[8, 9]))
        );
        rx.abort();
        assert!(rx.payload.is_empty());
        assert_eq!(observe(&mut rx, 0x7E8, &[1, 7], 1, 21), Ok(RxEventRef::Ignored));
        assert_eq!(rx.begin(0x7E8, 2, 30, 40), Ok(()), "admit next transaction");
        assert_eq!(observe(&mut rx, 0x7E8, &[1, 7], 2, 41), Err(IsoError::Timeout));
        assert!(rx.payload.is_empty());
        assert_eq!(rx.begin(0x7E8, 3, 50, 60), Ok(()), "admit next transaction");
        assert_eq!(
            observe(&mut rx, 0x7E8, &[0x11, 1, 0, 0, 0, 0, 0, 0], 3, 50),
            Ok(RxEventRef::Overflow(OVERFLOW))
        );
        assert!(rx.payload.is_empty());
        assert_eq!(rx.begin(0x7E8, 4, 70, 80), Ok(()), "admit next transaction");
        assert_eq!(observe(&mut rx, 0x7E8, &[1, 6], 4, 70), Ok(RxEventRef::Complete(&[6])));
        assert_eq!(rx.begin(0x7E8, 5, 90, 100), Ok(()), "admit next transaction");
        assert!(rx.payload.is_empty());
        assert_eq!(observe(&mut rx, 0x7E8, &[1, 5], 5, 90), Ok(RxEventRef::Complete(&[5])));
    }
}
