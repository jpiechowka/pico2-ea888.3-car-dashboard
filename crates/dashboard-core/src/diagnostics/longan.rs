//! Non-self-framing RX12 records and explicitly qualified stream epochs.
//!
//! RX12 records are not self-framing. Only a qualified configuration transition
//! can establish the initial phase; loss/errors invalidate the entire epoch.
//! [Manufacturer wire protocol](https://docs.longan-labs.cc/1030001/#working-mode).
use core::fmt;

/// Stream-phase/epoch admission failure; no heuristic resynchronization occurs.
///
/// # Examples
///
/// ```
/// use dashboard_core::diagnostics::longan::{BridgeError, Rx12};
/// let mut rx = Rx12::new();
/// assert_eq!(
///     rx.push(0),
///     Err(BridgeError::Unsynchronized),
///     "boundary required"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BridgeError {
    /// No fully qualified mode-transition boundary has been established.
    Unsynchronized,
    /// Boundary confirmation attempted while a stream is already synchronized.
    AlreadySynchronized,
    /// Big-endian record identifier exceeds standard 11-bit CAN; stream invalidated.
    Identifier,
    /// Epoch counter exhausted; the parser remains permanently closed.
    EpochExhausted,
}

/// Unqualified metadata: DLC, frame kind and integrity are absent on this wire.
/// Deliberately has no `From`/`Into<CanFrame>` conversion.
///
/// # Examples
///
/// ```
/// use dashboard_core::diagnostics::longan::{RawRecord, Rx12};
/// let mut rx = Rx12::new();
/// assert_eq!(
///     rx.confirm_boundary(),
///     Ok(1),
///     "after qualified mode transition"
/// );
/// for byte in [0, 0, 7, 0xE8, 1, 2, 3, 4, 5, 6, 7] {
///     assert_eq!(rx.push(byte), Ok(None), "partial record");
/// }
/// let record = rx.push(8);
/// assert!(matches!(record, Ok(Some(_))), "complete record");
/// if let Ok(Some(entry)) = record {
///     let raw: RawRecord = entry;
///     assert_eq!(RawRecord::id(&raw), 0x7E8, "big-endian identifier");
///     assert_eq!(raw.epoch(), 1, "stream identity");
/// }
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RawRecord {
    /// Standard-range ID parsed from the wire's 32-bit field; flags still unknown.
    id: u16,
    /// Eight received bytes; absent DLC means tail bytes may not be CAN payload.
    data: [u8; 8],
    /// Parser epoch at record assembly, for rejecting observations after known loss.
    epoch: u64,
}
impl RawRecord {
    /// Returns parsed standard-range identifier without claiming frame-kind metadata.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::longan::{RawRecord, Rx12};
    /// let mut rx = Rx12::new();
    /// assert_eq!(
    ///     rx.confirm_boundary(),
    ///     Ok(1),
    ///     "after qualified mode transition"
    /// );
    /// for byte in [0, 0, 7, 0xE8, 1, 2, 3, 4, 5, 6, 7] {
    ///     assert_eq!(rx.push(byte), Ok(None), "partial record");
    /// }
    /// let record = rx.push(8);
    /// assert!(matches!(record, Ok(Some(_))), "complete record");
    /// if let Ok(Some(entry)) = record {
    ///     assert_eq!(
    ///         RawRecord::id(&entry),
    ///         0x7E8,
    ///         "big-endian standard identifier"
    ///     );
    /// }
    /// ```
    #[must_use = "Inspect the standard identifier before routing."]
    #[inline]
    pub const fn id(&self) -> u16 { self.id }

    /// Returns all eight raw bytes; true DLC and any short-frame tail remain unknown.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::longan::{RawRecord, Rx12};
    /// let mut rx = Rx12::new();
    /// assert_eq!(
    ///     rx.confirm_boundary(),
    ///     Ok(1),
    ///     "after qualified mode transition"
    /// );
    /// for byte in [0, 0, 7, 0xE8, 1, 2, 3, 4, 5, 6, 7] {
    ///     assert_eq!(rx.push(byte), Ok(None), "partial record");
    /// }
    /// let record = rx.push(8);
    /// assert!(matches!(record, Ok(Some(_))), "complete record");
    /// if let Ok(Some(entry)) = record {
    ///     assert_eq!(
    ///         RawRecord::data(&entry),
    ///         &[1, 2, 3, 4, 5, 6, 7, 8],
    ///         "raw bytes in receive order"
    ///     );
    /// }
    /// ```
    #[must_use = "Inspect the eight raw bytes without inferring the DLC."]
    #[inline]
    pub const fn data(&self) -> &[u8; 8] { &self.data }

    /// Returns the qualified parser epoch in which the complete record was assembled.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::longan::{RawRecord, Rx12};
    /// let mut rx = Rx12::new();
    /// assert_eq!(
    ///     rx.confirm_boundary(),
    ///     Ok(1),
    ///     "after qualified mode transition"
    /// );
    /// for byte in [0, 0, 7, 0xE8, 1, 2, 3, 4, 5, 6, 7] {
    ///     assert_eq!(rx.push(byte), Ok(None), "partial record");
    /// }
    /// let record = rx.push(8);
    /// assert!(matches!(record, Ok(Some(_))), "complete record");
    /// if let Ok(Some(entry)) = record {
    ///     assert_eq!(RawRecord::epoch(&entry), 1, "original stream epoch");
    /// }
    /// ```
    #[must_use = "Bind observations to the matching stream epoch."]
    #[inline]
    pub const fn epoch(&self) -> u64 { self.epoch }
}

/// Do not fork a partially received UART frame or its continuity epoch.
impl !Copy for Rx12 {}

/// Incremental fixed-record assembler gated by externally qualified mode transitions.
///
/// # Examples
///
/// ```
/// use dashboard_core::diagnostics::longan::{BridgeError, Rx12};
/// let mut rx = Rx12::new();
/// assert_eq!(rx.confirm_boundary(), Ok(1), "first confirmed boundary");
/// rx.fault();
/// assert_eq!(
///     rx.push(0),
///     Err(BridgeError::Unsynchronized),
///     "no guessed alignment"
/// );
/// ```
pub struct Rx12 {
    /// Partially filled ID/data record; bytes beyond len are not current evidence.
    bytes: [u8; 12],
    /// Current record prefix length, zero through eleven between pushes.
    len: usize,
    /// Whether the caller established a qualified stream boundary since last fault.
    synchronized: bool,
    /// Checked generation advanced by confirmations and faults, initially zero.
    epoch: u64,
    /// Sticky flag preventing recovery once epoch addition would overflow.
    exhausted: bool,
}
impl Default for Rx12 {
    /// Returns an unsynchronized empty parser at epoch zero.
    #[inline]
    fn default() -> Self { Self::new() }
}
impl Rx12 {
    /// Returns an unsynchronized parser; no record is admitted before confirmation.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::longan::Rx12;
    /// let rx = Rx12::new();
    /// assert!(!rx.at_boundary(), "new parser is unsynchronized");
    /// ```
    #[must_use = "Keep the parser to track stream boundaries."]
    #[inline]
    pub const fn new() -> Self {
        Self {
            bytes: [0; 12],
            len: 0,
            synchronized: false,
            epoch: 0,
            exhausted: false,
        }
    }

    /// Returns current epoch, including invalidated epochs with no qualified stream.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::longan::Rx12;
    /// let mut rx = Rx12::new();
    /// assert_eq!(rx.confirm_boundary(), Ok(1), "first stream");
    /// rx.fault();
    /// assert_eq!(rx.epoch(), 2, "previous evidence invalidated");
    /// ```
    #[must_use = "Bind observations to the matching stream epoch."]
    #[inline]
    pub const fn epoch(&self) -> u64 { self.epoch }

    /// Whether all bytes already consumed belong to complete qualified records.
    /// This says nothing about bytes still queued in the port or adapter.
    /// Returns true only when synchronized and no partial record is retained.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::longan::Rx12;
    /// let mut rx = Rx12::new();
    /// assert_eq!(rx.confirm_boundary(), Ok(1), "stream start");
    /// assert!(rx.at_boundary(), "aligned");
    /// assert_eq!(rx.push(0), Ok(None), "partial");
    /// assert!(!rx.at_boundary(), "record in progress");
    /// ```
    #[must_use = "Check alignment before issuing a request."]
    #[inline]
    pub const fn at_boundary(&self) -> bool { self.synchronized && self.len == 0 }

    /// Caller must have consumed the complete, qualified ENTER DATA MODE
    /// transition. Silence, plausible identifiers and fixed byte counts are not
    /// evidence of this boundary. Retain following bytes from the same RX chunk.
    /// Returns a new non-reused epoch and opens assembly, or already-synchronized/
    /// exhaustion error. It cannot verify the caller's external evidence.
    ///
    /// # Errors
    /// Rejects repeated confirmation or exhausted epoch space. Neither starts another stream.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::longan::{BridgeError, Rx12};
    /// let mut rx = Rx12::new();
    /// assert_eq!(rx.confirm_boundary(), Ok(1), "qualified transition");
    /// assert_eq!(
    ///     rx.confirm_boundary(),
    ///     Err(BridgeError::AlreadySynchronized),
    ///     "duplicate"
    /// );
    /// ```
    #[inline]
    pub const fn confirm_boundary(&mut self) -> Result<u64, BridgeError> {
        if self.exhausted {
            return Err(BridgeError::EpochExhausted);
        }
        if self.synchronized {
            return Err(BridgeError::AlreadySynchronized);
        }
        self.exhausted = !self.advance_epoch();
        if self.exhausted {
            return Err(BridgeError::EpochExhausted);
        }
        self.len = 0;
        self.synchronized = true;
        Ok(self.epoch)
    }

    /// Returns true after incrementing the epoch, false on exhaustion without wrapping.
    ///
    /// A fresh mode transition establishes epoch 1. See
    /// [`finite_replay_accepts_only_available_prefixes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/diagnostics/offline.rs).
    const fn advance_epoch(&mut self) -> bool {
        let Some(next) = self.epoch.checked_add(1) else {
            return false;
        };
        self.epoch = next;
        true
    }

    /// Discards a partial record, closes assembly and advances epoch; overflow
    /// permanently closes the parser. Known byte loss must call this immediately.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::longan::{BridgeError, Rx12};
    /// let mut rx = Rx12::new();
    /// assert_eq!(rx.confirm_boundary(), Ok(1), "stream start");
    /// rx.fault();
    /// assert_eq!(
    ///     rx.push(1),
    ///     Err(BridgeError::Unsynchronized),
    ///     "loss ends stream"
    /// );
    /// ```
    #[inline]
    pub const fn fault(&mut self) {
        self.synchronized = false;
        self.len = 0;
        self.exhausted = !self.advance_epoch();
    }

    /// Consumes one wire `byte`; returns `None` for a partial record, `Some` after
    /// twelve bytes, or phase/epoch/identifier error. Invalid IDs close the stream;
    /// plausible IDs cannot detect undetected loss/insertion or establish integrity.
    ///
    /// # Errors
    /// Rejects exhausted or unsynchronized streams and invalid standard identifiers.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::longan::{BridgeError, Rx12};
    /// let mut rx = Rx12::new();
    /// assert_eq!(rx.push(0), Err(BridgeError::Unsynchronized), "no boundary");
    /// assert_eq!(rx.confirm_boundary(), Ok(1), "qualified transition");
    /// assert_eq!(rx.push(0), Ok(None), "partial identifier");
    /// ```
    #[inline]
    pub fn push(
        &mut self,
        byte: u8,
    ) -> Result<Option<RawRecord>, BridgeError> {
        if self.exhausted {
            return Err(BridgeError::EpochExhausted);
        }
        if !self.synchronized {
            return Err(BridgeError::Unsynchronized);
        }
        let Some(slot) = self.bytes.get_mut(self.len) else {
            self.fault();
            return Err(BridgeError::Unsynchronized);
        };
        *slot = byte;
        self.len = self.len.strict_add(1);
        if self.len != self.bytes.len() {
            return Ok(None);
        }
        self.len = 0;
        let [
            high,
            upper,
            lower,
            low,
            first,
            second,
            third,
            fourth,
            fifth,
            sixth,
            seventh,
            eighth,
        ] = self.bytes;
        let id = u16::from_be_bytes([lower, low]);
        if high != 0 || upper != 0 || id > 0x7FF {
            self.fault();
            return Err(BridgeError::Identifier);
        }
        Ok(Some(RawRecord {
            id,
            data: [first, second, third, fourth, fifth, sixth, seventh, eighth],
            epoch: self.epoch,
        }))
    }
}

impl fmt::Debug for Rx12 {
    /// Report frame alignment and epoch without logging CAN bytes.
    ///
    /// # Errors
    ///
    /// Returns any error writing this summary to `f`.
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("Rx12")
            .field("len", &self.len)
            .field("synchronized", &self.synchronized)
            .field("epoch", &self.epoch)
            .field("exhausted", &self.exhausted)
            .finish_non_exhaustive()
    }
}
