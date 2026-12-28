//! The process adapter sends only `StreamFramer` output here. Controls use `JobStore` directly.
//!
//! # Examples
//!
//! ```rust
//! use dashboard_helper_protocol::{ProbeStage, Source, StageId};
//! use studio_helper::jobs::ingress::process_log_channel;
//! use studio_helper::jobs::logs::LogInput;
//! let item = LogInput {
//!     stage: StageId::Probe(ProbeStage::DeviceDetection),
//!     source: Source::Internal,
//!     text: "ready".into(),
//!     progress: false,
//! };
//! let (sender, receiver) = process_log_channel();
//! assert_eq!(sender.try_send(item.clone()), Ok(true), "retained");
//! assert_eq!(receiver.try_recv(), Ok(Some(item)), "same payload");
//! ```
use alloc::sync::Arc;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError};

use dashboard_helper_protocol::Error;

use super::logs::LogInput;
/// Maximum queued process-output chunks before nonblocking producers count drops.
pub const PROCESS_LOG_CAPACITY: usize = 256;
#[derive(Default, Debug)]
/// Shared drop deltas; independent atomics are not a coherent multi-field snapshot.
struct Counters {
    /// Saturating number of dropped chunks since the receiver's last drain.
    chunks: AtomicU64,
    /// Saturating dropped UTF-8 byte count since the last drain.
    bytes: AtomicU64,
    /// Latched arithmetic saturation since the last drain.
    overflow: AtomicBool,
}
#[derive(Clone, Debug)]
/// Cloneable process-pipe producer; overflow drops output without blocking child pipes.
///
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::{ProbeStage, Source, StageId};
/// use studio_helper::jobs::ingress::{ProcessLogSender, process_log_channel};
/// use studio_helper::jobs::logs::LogInput;
/// let item = LogInput {
///     stage: StageId::Probe(ProbeStage::DeviceDetection),
///     source: Source::Internal,
///     text: "ready".into(),
///     progress: false,
/// };
/// let (sender, receiver) = process_log_channel();
/// assert_eq!(
///     ProcessLogSender::try_send(&sender, item.clone()),
///     Ok(true),
///     "retained"
/// );
/// assert_eq!(receiver.try_recv(), Ok(Some(item)), "same payload");
/// ```
pub struct ProcessLogSender {
    /// Bounded queue shared by all producer clones.
    tx: SyncSender<LogInput>,
    /// Shared drop accounting observed by the owning receiver.
    loss: Arc<Counters>,
}
/// Single job-owner consumer of process output and overflow accounting.
///
/// # Examples
///
/// ```rust
/// use studio_helper::jobs::ingress::{ProcessLogReceiver, process_log_channel};
/// let (sender, receiver) = process_log_channel();
/// assert_eq!(
///     ProcessLogReceiver::try_recv(&receiver),
///     Ok(None),
///     "empty but live"
/// );
/// drop(sender);
/// ```
#[derive(Debug)]
pub struct ProcessLogReceiver {
    /// Output queue drained independently of child pipe readers.
    rx: Receiver<LogInput>,
    /// Shared drop accounting; drain again after joining producers for final totals.
    loss: Arc<Counters>,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
/// Loss deltas removed from the process-output ingress counters.
///
/// # Examples
///
/// ```rust
/// use studio_helper::jobs::ingress::{LogLoss, process_log_channel};
/// let (sender, receiver) = process_log_channel();
/// drop(sender);
/// assert_eq!(
///     receiver.take_loss(),
///     LogLoss::default(),
///     "no drops before disconnect"
/// );
/// ```
pub struct LogLoss {
    /// Number of omitted output chunks, saturating at `u64::MAX`.
    pub chunks: u64,
    /// Number of omitted UTF-8 bytes, saturating at `u64::MAX`.
    pub bytes: u64,
    /// At least one loss counter saturated during the observed interval.
    pub counter_overflow: bool,
}
/// Returns connected bounded producer/consumer endpoints with initially zero loss.
///
/// # Examples
///
/// ```rust
/// use studio_helper::jobs::ingress::process_log_channel;
/// let (sender, receiver) = process_log_channel();
/// assert_eq!(receiver.try_recv(), Ok(None), "empty with producer");
/// drop(sender);
/// ```
#[must_use = "retain the producer and its owning drain"]
#[inline]
pub fn process_log_channel() -> (ProcessLogSender, ProcessLogReceiver) {
    let (tx, rx) = mpsc::sync_channel(PROCESS_LOG_CAPACITY);
    let loss = Arc::new(Counters::default());
    (
        ProcessLogSender {
            tx,
            loss: Arc::clone(&loss),
        },
        ProcessLogReceiver { rx, loss },
    )
}
impl ProcessLogSender {
    /// Queue `input` without waiting. Returns `Ok(true)` when retained,
    /// `Ok(false)` when a full queue dropped and counted it, `Bounds` for text
    /// over 1024 UTF-8 bytes, or `Closed` after receiver disconnection.
    ///
    /// # Errors
    ///
    /// Rejects text over 1024 bytes with `Bounds`, or a disconnected receiver with `Closed`. A full queue is counted
    /// separately.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_helper_protocol::{Error, ProbeStage, Source, StageId};
    /// use studio_helper::jobs::ingress::{ProcessLogSender, process_log_channel};
    /// use studio_helper::jobs::logs::LogInput;
    /// let item = LogInput {
    ///     stage: StageId::Probe(ProbeStage::DeviceDetection),
    ///     source: Source::Internal,
    ///     text: "ready".into(),
    ///     progress: false,
    /// };
    /// let (sender, receiver) = process_log_channel();
    /// drop(receiver);
    /// assert_eq!(
    ///     ProcessLogSender::try_send(&sender, item),
    ///     Err(Error::Closed),
    ///     "reader retired"
    /// );
    /// ```
    #[inline]
    pub fn try_send(
        &self,
        input: LogInput,
    ) -> Result<bool, Error> {
        if input.text.len() > 1024 {
            return Err(Error::Bounds);
        }
        match self.tx.try_send(input) {
            Ok(()) => Ok(true),
            Err(TrySendError::Full(dropped)) => {
                let bytes = u64::try_from(dropped.text.len()).map_err(|_width| Error::Bounds)?;
                add(&self.loss.chunks, 1, &self.loss.overflow);
                add(&self.loss.bytes, bytes, &self.loss.overflow);
                Ok(false)
            }
            Err(TrySendError::Disconnected(_)) => Err(Error::Closed),
        }
    }
}
impl ProcessLogReceiver {
    /// Returns one queued chunk, `Ok(None)` while empty with live producers,
    /// or `Closed` when disconnected and drained; never waits for output.
    ///
    /// # Errors
    ///
    /// Returns `Closed` only after the last producer disconnects and the queue is empty.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_helper_protocol::Error;
    /// use studio_helper::jobs::ingress::{ProcessLogReceiver, process_log_channel};
    /// let (sender, receiver) = process_log_channel();
    /// assert_eq!(ProcessLogReceiver::try_recv(&receiver), Ok(None), "live");
    /// drop(sender);
    /// assert_eq!(
    ///     ProcessLogReceiver::try_recv(&receiver),
    ///     Err(Error::Closed),
    ///     "drained"
    /// );
    /// ```
    #[inline]
    pub fn try_recv(&self) -> Result<Option<LogInput>, Error> {
        match self.rx.try_recv() {
            Ok(input) => Ok(Some(input)),
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => Err(Error::Closed),
        }
    }

    /// Drain these deltas into the owner. While senders run, fields can straddle
    /// adjacent samples; after joining senders a final sample accounts for all drops.
    /// Returns the removed chunk/byte/saturation deltas, resetting each independently.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_helper_protocol::{ProbeStage, Source, StageId};
    /// use studio_helper::jobs::ingress::{
    ///     LogLoss,
    ///     PROCESS_LOG_CAPACITY,
    ///     ProcessLogReceiver,
    ///     process_log_channel,
    /// };
    /// use studio_helper::jobs::logs::LogInput;
    /// let item = LogInput {
    ///     stage: StageId::Probe(ProbeStage::DeviceDetection),
    ///     source: Source::Internal,
    ///     text: "ready".into(),
    ///     progress: false,
    /// };
    /// let (sender, receiver) = process_log_channel();
    /// for _ in 0..PROCESS_LOG_CAPACITY {
    ///     assert_eq!(sender.try_send(item.clone()), Ok(true), "fill queue");
    /// }
    /// assert_eq!(sender.try_send(item), Ok(false), "one omitted record");
    /// assert_eq!(
    ///     ProcessLogReceiver::take_loss(&receiver).bytes,
    ///     5,
    ///     "omitted bytes"
    /// );
    /// assert_eq!(
    ///     ProcessLogReceiver::take_loss(&receiver),
    ///     LogLoss::default(),
    ///     "drained once"
    /// );
    /// ```
    #[must_use = "transfer the drained loss counts to the job summary"]
    #[inline]
    pub fn take_loss(&self) -> LogLoss {
        LogLoss {
            chunks: self.loss.chunks.swap(0, Ordering::AcqRel),
            bytes: self.loss.bytes.swap(0, Ordering::AcqRel),
            counter_overflow: self.loss.overflow.swap(false, Ordering::AcqRel),
        }
    }
}
/// Saturating-add `amount` to `value`, latching `overflow` if arithmetic exceeds
/// `u64::MAX`. Atomic modification permits concurrent producers and receiver drains.
///
/// Reaching the limit exactly is valid. Only an additional drop latches overflow.
/// See [`loss_saturation_distinguishes_exact_maximum`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/jobs/ingress.rs).
fn add(
    value: &AtomicU64,
    amount: u64,
    overflow: &AtomicBool,
) {
    if let Ok(old) = value.try_update(Ordering::AcqRel, Ordering::Acquire, |old| {
        Some(old.saturating_add(amount))
    }) && old.checked_add(amount).is_none()
    {
        overflow.store(true, Ordering::Release);
    }
}

#[cfg(test)]
/// In-memory queue checks with no process or device access.
mod tests {
    use dashboard_helper_protocol::{ProbeStage, Source, StageId};

    use super::{
        AtomicBool,
        AtomicU64,
        Error,
        LogInput,
        LogLoss,
        Ordering,
        PROCESS_LOG_CAPACITY,
        add,
        process_log_channel,
    };

    /// Exercises exact UTF-8 loss deltas, bounded capacity and closure without blocking.
    ///
    /// # Panics
    ///
    /// Panics if queued records are lost on disconnect or an invalid chunk affects the counters.
    #[test]
    fn full_queue_records_bytes_before_disconnect() {
        let (send, receive) = process_log_channel();
        let record = LogInput {
            stage: StageId::Probe(ProbeStage::DeviceDetection),
            source: Source::Internal,
            text: "\u{e9}".into(),
            progress: false,
        };
        assert_eq!(receive.try_recv(), Ok(None));
        for _ in 0..PROCESS_LOG_CAPACITY {
            assert_eq!(send.try_send(record.clone()), Ok(true));
        }
        assert_eq!(
            send.try_send(LogInput {
                text: "x".repeat(1025),
                ..record
            }),
            Err(Error::Bounds)
        );
        assert_eq!(send.try_send(record.clone()), Ok(false));
        drop(send);
        for _ in 0..PROCESS_LOG_CAPACITY {
            assert_eq!(receive.try_recv(), Ok(Some(record.clone())));
        }
        assert_eq!(receive.try_recv(), Err(Error::Closed));
        assert_eq!(
            receive.take_loss(),
            LogLoss {
                chunks: 1,
                bytes: 2,
                counter_overflow: false
            }
        );
        assert_eq!(receive.take_loss(), LogLoss::default());
    }
    /// Checks that reaching the maximum exactly is distinct from losing count.
    ///
    /// # Panics
    ///
    /// Panics on premature overflow, a missing flag or wrapped count.
    #[test]
    fn loss_saturation_distinguishes_exact_maximum() {
        let count = AtomicU64::new(u64::MAX.strict_sub(1));
        let overflow = AtomicBool::new(false);
        add(&count, 1, &overflow);
        assert!(!overflow.load(Ordering::Acquire));
        assert_eq!(count.load(Ordering::Acquire), u64::MAX);
        add(&count, 1, &overflow);
        assert!(overflow.load(Ordering::Acquire));
        assert_eq!(count.load(Ordering::Acquire), u64::MAX);
    }
}
