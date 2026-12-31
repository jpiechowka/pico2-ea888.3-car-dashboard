//! Passive, fixed-size transport observations. Never replay a command from a trace.
//!
//! ```
//! use dashboard_core::ble::canyonero::trace::Trace;
//! let trace = Trace::new();
//! assert_eq!(
//!     Trace::from_bytes(trace.bytes()),
//!     Some(trace),
//!     "lossless defaults"
//! );
//! ```

/// Last operation reached, independent of cleanup and the command outcome.
///
/// ```
/// use dashboard_core::ble::canyonero::trace::{Step, Trace};
/// assert_eq!(Trace::new().step, Step::Admission, "no command yet");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Waiting for capacity or prelude completion.
    Admission,
    /// Publishing retained results before accepting more traffic.
    Publish,
    /// Checking for stale or unsolicited inbound packets.
    Queue,
    /// Backing an inbound credit and waiting for transmit credit.
    Credit,
    /// Waiting for a local packet before any grant or application send.
    Backoff,
    /// Handing an affine request to the transport.
    Submit,
    /// Waiting for a complete application SDU, including possible credit work.
    Receive,
    /// Processing a delivered SDU.
    Decode,
    /// Matching CLOSE received. Physical link cleanup is separate.
    Closed,
}

/// Measured application milestones, including OPEN offsets in whole milliseconds
/// from the original OPEN permit. Missing observations never masquerade as zero.
///
/// ```
/// use dashboard_core::ble::canyonero::trace::Trace;
/// let mut trace = Trace::new();
/// trace.ready_ms = Some(0);
/// assert_eq!(
///     Trace::from_bytes(trace.bytes()),
///     Some(trace),
///     "immediate grant"
/// );
/// assert!(Trace::from_bytes([255; 16]).is_none(), "unknown stage");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Trace {
    /// Last protocol operation before release of the channel owner.
    pub step: Step,
    /// Total local pre-grant resource retries, saturating at 255.
    pub retries: u8,
    /// OPEN preparation completed, including a backed credit and peer availability.
    pub ready_ms: Option<u16>,
    /// OPEN SDU accepted locally. Physical reception is unknown.
    pub sent_ms: Option<u16>,
    /// First complete inbound SDU delivered while awaiting OPEN, before parsing.
    pub first_ms: Option<u16>,
    /// Valid B0 with one handle byte accepted.
    pub opened_ms: Option<u16>,
    /// OPEN stopped without a handle. Excludes link cleanup latency.
    pub stopped_ms: Option<u16>,
    /// Number of complete inbound SDUs delivered during OPEN, including malformed ones.
    pub packets: u8,
    /// Number of commands with a checked response window, saturating at 255.
    pub prepared: u8,
    /// Elapsed milliseconds at the end of the last command, before cleanup.
    pub last_ms: Option<u16>,
}

/// Returns elapsed milliseconds from `value`, or `missing` for ordering an absent sample.
const fn observed(
    value: Option<u16>,
    missing: u16,
) -> u16 {
    match value {
        Some(ms) => ms,
        None => missing,
    }
}

/// Return little-endian bytes for elapsed milliseconds `value`. The reserved 65535 denotes absence.
const fn encode(value: Option<u16>) -> [u8; 2] { observed(value, u16::MAX).to_le_bytes() }

/// Decode little-endian elapsed `bytes`, returning no sample for the reserved sentinel.
const fn decode(bytes: [u8; 2]) -> Option<u16> {
    let ms = u16::from_le_bytes(bytes);
    if ms == u16::MAX { None } else { Some(ms) }
}

impl Default for Trace {
    /// Returns the empty pre-admission observation.
    #[inline]
    fn default() -> Self { Self::new() }
}

impl Trace {
    /// Returns empty evidence before command admission.
    ///
    /// ```
    /// use dashboard_core::ble::canyonero::trace::Trace;
    /// assert_eq!(Trace::new().first_ms, None, "nothing received");
    /// ```
    #[inline]
    #[must_use = "Keep the validated transport observation"]
    pub const fn new() -> Self {
        Self {
            step: Step::Admission,
            retries: 0,
            ready_ms: None,
            sent_ms: None,
            first_ms: None,
            opened_ms: None,
            stopped_ms: None,
            packets: 0,
            prepared: 0,
            last_ms: None,
        }
    }

    /// Returns the v7 observation bytes. Stage codes never depend on Rust discriminants.
    ///
    /// ```
    /// use dashboard_core::ble::canyonero::trace::Trace;
    /// assert_eq!(Trace::new().bytes().len(), 16, "bounded metadata");
    /// ```
    #[inline]
    #[must_use = "Keep the validated transport observation"]
    pub const fn bytes(&self) -> [u8; 16] {
        let step = match self.step {
            Step::Admission => 0,
            Step::Publish => 1,
            Step::Queue => 2,
            Step::Credit => 3,
            Step::Backoff => 4,
            Step::Submit => 5,
            Step::Receive => 6,
            Step::Decode => 7,
            Step::Closed => 8,
        };
        let [ready_low, ready_high] = encode(self.ready_ms);
        let [sent_low, sent_high] = encode(self.sent_ms);
        let [first_low, first_high] = encode(self.first_ms);
        let [opened_low, opened_high] = encode(self.opened_ms);
        let [stopped_low, stopped_high] = encode(self.stopped_ms);
        let [last_low, last_high] = encode(self.last_ms);
        [
            step,
            self.retries,
            self.packets,
            self.prepared,
            ready_low,
            ready_high,
            sent_low,
            sent_high,
            first_low,
            first_high,
            opened_low,
            opened_high,
            stopped_low,
            stopped_high,
            last_low,
            last_high,
        ]
    }

    /// Returns v7 evidence for `bytes`, rejecting unknown steps, impossible order and conflicting exits.
    ///
    /// ```
    /// use dashboard_core::ble::canyonero::trace::Trace;
    /// assert_eq!(Trace::from_bytes([255; 16]), None, "unsupported code");
    /// ```
    #[inline]
    #[must_use = "Keep the validated transport observation"]
    pub const fn from_bytes(bytes: [u8; 16]) -> Option<Self> {
        let [
            tag,
            retries,
            packets,
            prepared,
            ready_low,
            ready_high,
            sent_low,
            sent_high,
            first_low,
            first_high,
            opened_low,
            opened_high,
            stopped_low,
            stopped_high,
            last_low,
            last_high,
        ] = bytes;
        let step = match tag {
            0 => Step::Admission,
            1 => Step::Publish,
            2 => Step::Queue,
            3 => Step::Credit,
            4 => Step::Backoff,
            5 => Step::Submit,
            6 => Step::Receive,
            7 => Step::Decode,
            8 => Step::Closed,
            _ => return None,
        };
        let ready_ms = decode([ready_low, ready_high]);
        let sent_ms = decode([sent_low, sent_high]);
        let first_ms = decode([first_low, first_high]);
        let opened_ms = decode([opened_low, opened_high]);
        let stopped_ms = decode([stopped_low, stopped_high]);
        let trace = Self {
            step,
            retries,
            packets,
            prepared,
            ready_ms,
            sent_ms,
            first_ms,
            opened_ms,
            stopped_ms,
            last_ms: decode([last_low, last_high]),
        };
        if trace.valid() { Some(trace) } else { None }
    }

    /// Return true for ordered milestones up to the last observed stage. `None` ends a contiguous
    /// prefix. Even a failed OPEN can record a stop with no completed milestones.
    /// The reserved sentinel must never replace a genuine millisecond reading.
    #[inline]
    pub(crate) const fn valid(&self) -> bool {
        if matches!(self.last_ms, Some(u16::MAX))
            || matches!(self.stopped_ms, Some(u16::MAX))
            || (self.opened_ms.is_some() && self.stopped_ms.is_some())
            || (self.packets == 0) != self.first_ms.is_none()
        {
            return false;
        }
        let limit = observed(self.stopped_ms, u16::MAX - 1);
        let mut previous = 0;
        let mut ended = false;
        let milestones = [self.ready_ms, self.sent_ms, self.first_ms, self.opened_ms];
        let mut remaining = milestones.as_slice();
        while let Some((&current, rest)) = remaining.split_first() {
            if let Some(ms) = current {
                if ended || ms < previous || ms > limit {
                    return false;
                }
                previous = ms;
            } else {
                ended = true;
            }
            remaining = rest;
        }
        true
    }
}
