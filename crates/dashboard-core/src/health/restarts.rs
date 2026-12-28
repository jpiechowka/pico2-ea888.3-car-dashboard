//! Bounded reset evidence shared by firmware, saved captures and host tools.
//!
//! # Examples
//!
//! ```rust
//! use dashboard_core::health::reset::{BootEvidence, ResetRecord};
//! let words = ResetRecord::booting().encode();
//! let boot = BootEvidence::capture(1, Some(0), words);
//! assert!(boot.watchdog_fault(), "ambiguous timer reset");
//! assert_eq!(
//!     boot.previous,
//!     Some(ResetRecord::booting()),
//!     "retain valid boot evidence"
//! );
//! ```
use super::Fault;
use crate::settings::crc32;

/// First supervisor recovery observation, retained without asserting the reset's underlying cause.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::health::Fault;
/// use dashboard_core::health::reset::RecoveryCause;
/// assert_eq!(
///     RecoveryCause::from(Fault::Input),
///     RecoveryCause::Input,
///     "owner retained"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecoveryCause {
    /// Monotonic observation time regressed.
    Clock,
    /// Supervisor itself missed its bounded observation interval.
    Supervisor,
    /// Acquisition owner stopped making useful progress.
    Acquisition,
    /// Rendering owner stopped making useful progress.
    Rendering,
    /// Input owner stopped making useful progress.
    Input,
    /// Display progress or maintenance display-quiescence contract failed.
    Display,
    /// Flash-maintenance lifetime/identity/resumption contract failed.
    Maintenance,
    /// Radio owner reported an unrecoverable error.
    RadioFatal,
    /// Completed radio-boundary count stopped advancing.
    RadioStalled,
    /// Radio startup failed before normal supervision.
    RadioStartup,
    /// Display owner reported an unrecoverable transport/ownership error.
    DisplayFatal,
    /// Explicit recovery required reboot rather than ordinary in-place control recovery.
    RecoveryRequested,
}
impl RecoveryCause {
    /// Stable codes used by retained scratch and capture formats.
    /// Returns `self`'s one-based code in 1..=12, independent of Rust discriminant layout.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::health::reset::RecoveryCause;
    /// assert_eq!(
    ///     RecoveryCause::DisplayFatal.code(),
    ///     11,
    ///     "display driver failure"
    /// );
    /// ```
    #[must_use = "retain the stable scratch code"]
    #[inline]
    pub const fn code(self) -> u8 {
        match self {
            Self::Clock => 1,
            Self::Supervisor => 2,
            Self::Acquisition => 3,
            Self::Rendering => 4,
            Self::Input => 5,
            Self::Display => 6,
            Self::Maintenance => 7,
            Self::RadioFatal => 8,
            Self::RadioStalled => 9,
            Self::RadioStartup => 10,
            Self::DisplayFatal => 11,
            Self::RecoveryRequested => 12,
        }
    }

    /// Returns recovery observation decoded from stable `code` 1..=12, or `None` for
    /// zero/reserved codes. Unknown evidence is never mapped to a healthy/default cause.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::health::reset::RecoveryCause;
    /// assert_eq!(
    ///     RecoveryCause::from_code(12),
    ///     Some(RecoveryCause::RecoveryRequested),
    ///     "explicit recovery"
    /// );
    /// assert_eq!(RecoveryCause::from_code(13), None, "unassigned code");
    /// ```
    #[must_use = "reject unknown codes"]
    #[inline]
    pub const fn from_code(code: u8) -> Option<Self> {
        Some(match code {
            1 => Self::Clock,
            2 => Self::Supervisor,
            3 => Self::Acquisition,
            4 => Self::Rendering,
            5 => Self::Input,
            6 => Self::Display,
            7 => Self::Maintenance,
            8 => Self::RadioFatal,
            9 => Self::RadioStalled,
            10 => Self::RadioStartup,
            11 => Self::DisplayFatal,
            12 => Self::RecoveryRequested,
            _ => return None,
        })
    }

    /// Returns `self`'s compact observation label; it is not an electrical root-cause diagnosis.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::health::reset::RecoveryCause;
    /// assert_eq!(
    ///     RecoveryCause::RadioStalled.label(),
    ///     "radio stalled",
    ///     "radio progress fault"
    /// );
    /// ```
    #[must_use = "report the observation"]
    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Clock => "clock",
            Self::Supervisor => "supervisor",
            Self::Acquisition => "acquisition",
            Self::Rendering => "rendering",
            Self::Input => "input",
            Self::Display => "display",
            Self::Maintenance => "maintenance",
            Self::RadioFatal => "radio fatal",
            Self::RadioStalled => "radio stalled",
            Self::RadioStartup => "radio startup",
            Self::DisplayFatal => "display fatal",
            Self::RecoveryRequested => "recovery requested",
        }
    }
}
impl From<Fault> for RecoveryCause {
    /// Returns the matching retained recovery observation for supervisor `fault`.
    ///
    /// A display fault preserves its owner in a retained failure.
    /// See [`retained_failure_rejects_torn_words`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/health/restarts.rs).
    #[inline]
    fn from(fault: Fault) -> Self {
        match fault {
            Fault::Clock => Self::Clock,
            Fault::Supervisor => Self::Supervisor,
            Fault::Acquisition => Self::Acquisition,
            Fault::Rendering => Self::Rendering,
            Fault::Input => Self::Input,
            Fault::Display => Self::Display,
            Fault::Maintenance => Self::Maintenance,
        }
    }
}

/// Last retained boot stage or first explicitly recorded failure observation.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::health::reset::{RecoveryCause, ResetStage};
/// assert_eq!(
///     ResetStage::Failure(RecoveryCause::Clock).code(),
///     17,
///     "first failure code"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResetStage {
    /// Startup began but no supervised feed was recorded yet.
    Booting,
    /// Most recent permitted watchdog feed observed useful supervised progress.
    Supervised,
    /// First failure observation; subsequent updates cannot overwrite it.
    Failure(
        /// Recovery condition observed before withholding feeds.
        RecoveryCause,
    ),
}
impl ResetStage {
    /// Returns `self`'s stable stage code: Booting 1, Supervised 2, or failure 17..=28.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::health::reset::ResetStage;
    /// assert_eq!(ResetStage::Supervised.code(), 2, "feed marker");
    /// ```
    #[must_use = "retain the stable scratch code"]
    #[inline]
    pub const fn code(self) -> u8 {
        match self {
            Self::Booting => 1,
            Self::Supervised => 2,
            Self::Failure(cause) => 16_u8.strict_add(cause.code()),
        }
    }

    /// Returns a stage from stable `code` 1, 2 or 17..=28; other codes return `None`.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::health::reset::{RecoveryCause, ResetStage};
    /// assert_eq!(ResetStage::from_code(16), None, "reserved");
    /// assert_eq!(
    ///     ResetStage::from_code(17),
    ///     Some(ResetStage::Failure(RecoveryCause::Clock)),
    ///     "first cause"
    /// );
    /// ```
    #[must_use = "reject unknown codes"]
    #[inline]
    pub const fn from_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::Booting),
            2 => Some(Self::Supervised),
            17..=28 => {
                match RecoveryCause::from_code(code.strict_sub(16)) {
                    Some(cause) => Some(Self::Failure(cause)),
                    None => None,
                }
            }
            _ => None,
        }
    }

    /// Returns `self`'s boot/feed label or underlying first recovery-observation label.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::health::reset::{RecoveryCause, ResetStage};
    /// assert_eq!(
    ///     ResetStage::Failure(RecoveryCause::Input).label(),
    ///     "input",
    ///     "failed owner"
    /// );
    /// ```
    #[must_use = "report the observation"]
    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Booting => "booting",
            Self::Supervised => "supervised",
            Self::Failure(cause) => cause.label(),
        }
    }
}
/// Last observed stage, not the reset's underlying electrical/software cause.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::health::reset::{ResetRecord, ResetStage};
/// let mut record = ResetRecord::booting();
/// record.supervised(12);
/// assert_eq!(record.stage, ResetStage::Supervised, "first permitted feed");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResetRecord {
    /// Last observed boot/feed state or first failure, never a proven reset cause.
    pub stage: ResetStage,
    /// Boot-relative time at the observation; saturates at `u32::MAX` milliseconds.
    pub elapsed_ms: u32,
}
/// Retained scratch commit discriminator, written last after invalidation and payload.
const MAGIC: u32 = 0x5744_5231;
/// Retained record version encoded in the payload word's high byte.
const VERSION: u32 = 1;
impl ResetRecord {
    /// Returns the initial Booting observation at zero boot-relative milliseconds.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::health::reset::{ResetRecord, ResetStage};
    /// let record = ResetRecord::booting();
    /// assert_eq!(record.stage, ResetStage::Booting, "no observation yet");
    /// assert_eq!(record.elapsed_ms, 0, "boot origin");
    /// ```
    #[must_use = "record a new boot before supervision"]
    #[inline]
    pub const fn booting() -> Self {
        Self {
            stage: ResetStage::Booting,
            elapsed_ms: 0,
        }
    }

    /// Updates `self` to Supervised at boot-relative `elapsed_ms`, saturating time to
    /// u32 milliseconds; returns unit and preserves any already recorded first failure.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::health::reset::ResetRecord;
    /// let mut record = ResetRecord::booting();
    /// record.supervised(u64::MAX);
    /// assert_eq!(record.elapsed_ms, u32::MAX, "time saturates");
    /// ```
    #[inline]
    pub fn supervised(
        &mut self,
        elapsed_ms: u64,
    ) {
        self.update(ResetStage::Supervised, elapsed_ms);
    }

    /// Records first `cause` in `self` at boot-relative `elapsed_ms`, saturating to u32
    /// milliseconds; returns unit. An existing failure and its timestamp remain unchanged.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::health::reset::{RecoveryCause, ResetRecord, ResetStage};
    /// let mut record = ResetRecord::booting();
    /// record.fail(RecoveryCause::Display, 10);
    /// record.fail(RecoveryCause::Input, 20);
    /// assert_eq!(
    ///     record.stage,
    ///     ResetStage::Failure(RecoveryCause::Display),
    ///     "first owner"
    /// );
    /// assert_eq!(record.elapsed_ms, 10, "first time");
    /// ```
    #[inline]
    pub fn fail(
        &mut self,
        cause: RecoveryCause,
        elapsed_ms: u64,
    ) {
        self.update(ResetStage::Failure(cause), elapsed_ms);
    }

    /// Replaces `self` with `stage` and saturated boot-relative `elapsed_ms` unless a
    /// failure is already latched; returns unit. Does not validate monotonic progression.
    ///
    /// A later feed cannot clear a display failure recorded at 10 ms.
    /// See [`retained_failure_rejects_torn_words`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/health/restarts.rs).
    fn update(
        &mut self,
        stage: ResetStage,
        elapsed_ms: u64,
    ) {
        if !matches!(self.stage, ResetStage::Failure(_)) {
            self.stage = stage;
            self.elapsed_ms = u32::try_from(elapsed_ms).unwrap_or(u32::MAX);
        }
    }

    /// Returns `self` as magic, version/stage, milliseconds and CRC words for scratch 0..3.
    /// Word layout is explicit; CRC covers little-endian bytes and is not authentication.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::health::reset::ResetRecord;
    /// assert_eq!(
    ///     ResetRecord::booting().encode(),
    ///     [0x5744_5231, 0x0100_0001, 0, 0xA423_7AAA],
    ///     "v1 boot words"
    /// );
    /// ```
    #[must_use = "preserve all four scratch words"]
    #[inline]
    pub fn encode(self) -> [u32; 4] {
        let payload = (VERSION << 24_u32) | u32::from(self.stage.code());
        [MAGIC, payload, self.elapsed_ms, checksum(payload, self.elapsed_ms)]
    }

    /// Returns retained evidence from `words` only if magic/version/reserved bits,
    /// checksum and stage code agree; otherwise `None`. Does not establish which image
    /// wrote the record, its boot duration beyond saturation, or that power retained scratch.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::health::reset::ResetRecord;
    /// let words = ResetRecord::booting().encode();
    /// assert_eq!(
    ///     ResetRecord::decode(words),
    ///     Some(ResetRecord::booting()),
    ///     "committed"
    /// );
    /// assert_eq!(ResetRecord::decode([0; 4]), None, "uncommitted");
    /// ```
    #[must_use = "reject incomplete or corrupt records"]
    #[inline]
    pub fn decode(words: [u32; 4]) -> Option<Self> {
        if words[0] != MAGIC
            || words[1] >> 24_u32 != VERSION
            || words[1] & 0x00FF_FF00 != 0
            || words[3] != checksum(words[1], words[2])
        {
            return None;
        }
        Some(Self {
            stage: ResetStage::from_code(words[1].to_le_bytes()[0])?,
            elapsed_ms: words[2],
        })
    }

    /// Invalidate first, then publish the commit marker last. Hardware writers
    /// must apply these volatile register writes in order, with a barrier before commit.
    /// Returns five `(scratch_index, value)` writes for `self`, restricted to indices 0..3.
    /// This pure function performs no I/O; the sole owner must also exclude ROM reboot
    /// use of scratch 2/3 while applying the sequence.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::health::reset::ResetRecord;
    /// let writes = ResetRecord::booting().scratch_writes();
    /// assert_eq!(writes.first(), Some(&(0, 0)), "invalidate first");
    /// assert_eq!(writes.last(), Some(&(0, 0x5744_5231)), "commit last");
    /// ```
    #[must_use = "preserve the invalidation and commit order"]
    #[inline]
    pub fn scratch_writes(self) -> [(usize, u32); 5] {
        let words = self.encode();
        [(0, 0), (1, words[1]), (2, words[2]), (3, words[3]), (0, words[0])]
    }
}
/// Returns CRC-32 of magic, encoded version/stage `payload`, and saturated `elapsed_ms`,
/// each as little-endian u32. This validates record coherence rather than authenticity.
///
/// Changing any one bit of a committed record invalidates it.
/// See [`retained_failure_rejects_torn_words`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/health/restarts.rs).
fn checksum(
    payload: u32,
    elapsed_ms: u32,
) -> u32 {
    let mut bytes = [0; 12];
    bytes[..4].copy_from_slice(&MAGIC.to_le_bytes());
    bytes[4..8].copy_from_slice(&payload.to_le_bytes());
    bytes[8..].copy_from_slice(&elapsed_ms.to_le_bytes());
    crc32(&bytes)
}

/// Immutable pre-start watchdog/ROM evidence, interpreted conservatively for diagnostics.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::health::reset::BootEvidence;
/// let boot = BootEvidence::capture(1, None, [0; 4]);
/// assert!(boot.watchdog_fault(), "missing ROM type");
/// assert_eq!(boot.previous, None, "no valid record");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BootEvidence {
    /// Unmodified `WATCHDOG_REASON`, including any unexpected reserved bits.
    pub raw_reason: u32,
    /// Raw ROM byte including its chained flag; None means unavailable/invalid reply.
    pub boot_type: Option<u8>,
    /// Only admitted for a watchdog fault with a valid retained record.
    pub previous: Option<ResetRecord>,
}
impl BootEvidence {
    /// Returns raw `raw_reason`/`boot_type` plus decoded `scratch` only when the conservative
    /// watchdog classifier signals a fault. Unknown/torn scratch becomes absent; original
    /// hardware reason and ROM byte remain unchanged. Performs no register access or reboot.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::health::reset::{BootEvidence, ResetRecord};
    /// let boot = BootEvidence::capture(1, Some(2), ResetRecord::booting().encode());
    /// assert_eq!(boot.previous, None, "disregard stale words on known reboot");
    /// ```
    #[must_use = "retain boot evidence before scratch reuse"]
    #[inline]
    pub fn capture(
        raw_reason: u32,
        boot_type: Option<u8>,
        scratch: [u32; 4],
    ) -> Self {
        let mut evidence = Self {
            raw_reason,
            boot_type,
            previous: None,
        };
        if evidence.watchdog_fault() {
            evidence.previous = ResetRecord::decode(scratch);
        }
        evidence
    }

    /// Unknown ROM metadata never suppresses a hardware watchdog indication.
    /// SDK normalizes the chained flag; only its documented nonnormal types
    /// count as intentional here. Reserved hardware reason bits stay visible.
    /// A deliberate RP2350 NORMAL ROM reboot also uses the watchdog timer and
    /// overwrites retained scratch. Its metadata cannot prove a healthy reboot;
    /// keep it visible without interpreting TIMER as proof of a firmware stall.
    /// Returns whether `self` requires watchdog-fault visibility: any reserved reason bits
    /// do; zero reason does not; known ROM types 2/3/4/13 (optionally chained) suppress
    /// ordinary reason bits. NORMAL/type0 and missing/unknown metadata remain visible.
    /// See [SDK boot types](https://raw.githubusercontent.com/raspberrypi/pico-sdk/master/src/rp2_common/boot_bootrom_headers/include/boot/bootrom_constants.h).
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::health::reset::BootEvidence;
    /// let boot = BootEvidence::capture(1, Some(0), [0; 4]);
    /// assert!(boot.watchdog_fault(), "normal ROM reboot also uses timer");
    /// ```
    #[must_use = "keep ambiguous resets visible"]
    #[inline]
    pub const fn watchdog_fault(self) -> bool {
        if self.raw_reason == 0 {
            return false;
        }
        if self.raw_reason & !3 != 0 {
            return true;
        }
        !matches!(self.boot_type, Some(2 | 3 | 4 | 13 | 0x82 | 0x83 | 0x84 | 0x8D))
    }

    /// Returns `self`'s conservative diagnostic label: OTHER for zero raw reason,
    /// ROM REBOOT for recognized intentional types, otherwise raw timer/forced/both/unknown.
    /// WD TIMEOUT names the hardware bit; it does not prove a missed application feed.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::health::reset::BootEvidence;
    /// let boot = BootEvidence::capture(4, Some(2), [0; 4]);
    /// assert_eq!(boot.label(), "WD UNKNOWN", "reserved bits remain visible");
    /// ```
    #[must_use = "report the observation"]
    #[inline]
    pub const fn label(self) -> &'static str {
        if self.raw_reason == 0 {
            return "OTHER";
        }
        if !self.watchdog_fault() {
            return "ROM REBOOT";
        }
        match self.raw_reason {
            1 => "WD TIMEOUT",
            2 => "WD FORCED",
            3 => "WD BOTH",
            _ => "WD UNKNOWN",
        }
    }
}
/// Validate the ROM `SYS_INFO_BOOT_INFO` result before extracting the raw byte.
///
/// Returns bits 8..15 of `words[1]` only when ROM `status` reports exactly five output
/// words and `words[0]` equals requested supported flag 0x40; otherwise `None`.
/// `words` is the complete five-word ROM output buffer.
/// Preserves the chained flag and unknown boot-type values for conservative classification.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::health::reset::boot_type_from_sys_info;
/// let words = [0x40, 0x8200, 0, 0, 0];
/// assert_eq!(
///     boot_type_from_sys_info(5, words),
///     Some(0x82),
///     "chained flag preserved"
/// );
/// assert_eq!(boot_type_from_sys_info(4, words), None, "short reply");
/// ```
#[must_use = "retain the distinction between absent and normal boot metadata"]
#[inline]
pub const fn boot_type_from_sys_info(
    status: i32,
    words: [u32; 5],
) -> Option<u8> {
    if status == 5 && words[0] == 0x40 {
        Some(words[1].to_le_bytes()[1])
    } else {
        None
    }
}

#[cfg(test)]
/// Offline corruption tests, independent of register or reboot access.
mod tests {
    use super::{Fault, RecoveryCause, ResetRecord, ResetStage};
    /// Rejects corruption in every retained word and preserves the first failed owner.
    ///
    /// # Panics
    ///
    /// Panics if a later feed replaces failure evidence or a single changed bit is accepted.
    #[test]
    fn retained_failure_rejects_torn_words() {
        let mut record = ResetRecord::booting();
        record.fail(RecoveryCause::from(Fault::Display), 10);
        record.supervised(11);
        assert_eq!(record.stage, ResetStage::Failure(RecoveryCause::Display));
        assert_eq!(record.elapsed_ms, 10);
        let words = record.encode();
        assert_eq!(ResetRecord::decode(words), Some(record));
        for index in 0..words.len() {
            for bit in 0..u32::BITS {
                let mut torn = words;
                let word = torn.get_mut(index);
                assert!(word.is_some());
                if let Some(value) = word {
                    *value ^= 1_u32.strict_shl(bit);
                }
                assert_eq!(ResetRecord::decode(torn), None, "word {index} bit {bit}");
            }
        }
    }
}
