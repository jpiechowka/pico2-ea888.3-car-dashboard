//! Frozen legacy input baseline for matched host benchmarks; production uses shared core input code.
use core::sync::atomic::{AtomicI32, AtomicU32, Ordering};

/// Maximum signed motion retained per legacy consume batch.
const MAX_DELTA: i32 = 128;
/// Maximum queued legacy presses before additional presses are counted as dropped.
const MAX_PRESSES: u32 = 8;
/// Stable transition qualification duration in milliseconds.
const DEBOUNCE_MS: u64 = 50;

/// Returns whether `hw_id` is SAMD09 0x55 and big-endian `version` embeds product 4991 in its upper half.
pub(super) const fn valid_encoder_identity(
    hw_id: u8,
    version: [u8; 4],
) -> bool {
    // Documented SAMD09 board/firmware for PID4991 and preassembled PID5880.
    hw_id == 0x55 && u32::from_be_bytes(version) >> 16 == 4991
}

/// Returns negated big-endian signed encoder `bytes` within -128..=128, or None outside that bound.
pub(super) fn decode_encoder_delta(bytes: [u8; 4]) -> Option<i32> {
    let raw = i32::from_be_bytes(bytes);
    // PID5880's supplied encoder has the opposite sign to the loose encoder.
    (-MAX_DELTA..=MAX_DELTA).contains(&raw).then(|| raw.strict_neg())
}

/// Legacy independent atomic motion/press accumulators with saturating loss accounting.
pub(super) struct EncoderEvents {
    /// Coalesced motion clamped to -128..=128.
    delta: AtomicI32,
    /// Queued presses bounded to eight.
    presses: AtomicU32,
    /// Saturating invalid/overflow event count, independent of consumption.
    dropped: AtomicU32,
}
impl Default for EncoderEvents {
    /// Returns empty event accumulators and a zero drop counter.
    fn default() -> Self { Self::new() }
}
impl EncoderEvents {
    /// Returns empty motion/press streams with no prior dropped events.
    pub(super) const fn new() -> Self {
        Self {
            delta: AtomicI32::new(0),
            presses: AtomicU32::new(0),
            dropped: AtomicU32::new(0),
        }
    }

    /// Adds bounded `delta`, clamping accumulated motion; invalid input or saturation counts one dropped event.
    pub(super) fn publish_delta(
        &self,
        delta: i32,
    ) {
        if !(-MAX_DELTA..=MAX_DELTA).contains(&delta) {
            self.drop_event();
            return;
        }
        let old = self.delta.update(Ordering::Relaxed, Ordering::Relaxed, |previous| {
            previous.strict_add(delta).clamp(-MAX_DELTA, MAX_DELTA)
        });
        if !(-MAX_DELTA..=MAX_DELTA).contains(&old.strict_add(delta)) {
            self.drop_event();
        }
    }

    /// Queues one press up to eight; a full queue increments the saturating dropped-event count.
    pub(super) fn publish_press(&self) {
        if self
            .presses
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |previous| {
                (previous < MAX_PRESSES).then_some(previous.strict_add(1))
            })
            .is_err()
        {
            self.drop_event();
        }
    }

    /// Saturating-increments the dropped-event counter without altering queued motion or presses.
    pub(super) fn drop_event(&self) {
        let _previous = self.dropped.update(Ordering::Relaxed, Ordering::Relaxed, |previous| {
            previous.saturating_add(1)
        });
    }

    /// Returns the current saturating count of invalid/overflow events.
    pub(super) fn dropped(&self) -> u32 { self.dropped.load(Ordering::Relaxed) }

    /// Independent event streams, not a sensor snapshot. Each swap consumes once.
    /// Returns signed motion and press count, resetting each accumulator independently to zero.
    pub(super) fn take(&self) -> (i32, u8) {
        (
            self.delta.swap(0, Ordering::Relaxed),
            self.presses.swap(0, Ordering::Relaxed).to_le_bytes()[0],
        )
    }

    /// Returns the discarded motion and presses while preserving lifetime drop accounting.
    pub(super) fn clear(&self) -> (i32, u8) { self.take() }
}

/// Returns percent brightness after clamping `current` to 100 and applying five percentage points per `delta`.
/// Wide arithmetic clamps the result to 0..=100 even for extreme signed deltas.
pub(super) fn brightness_after(
    current: u32,
    delta: i32,
) -> u32 {
    u32::from(
        i64::from(current.min(100))
            .strict_add(i64::from(delta).strict_mul(5))
            .clamp(0, 100)
            .to_le_bytes()[0],
    )
}
/// Returns scroll offset after subtracting `delta` from bounded `current`, clamped to 0..=`maximum`.
/// The effective maximum also clamps to `i32::MAX`. Saturation preserves the final clamped offset.
pub(super) fn scroll_after(
    current: i32,
    delta: i32,
    maximum: usize,
) -> i32 {
    let max = i32::try_from(maximum).unwrap_or(i32::MAX);
    current.clamp(0, max).saturating_sub(delta).clamp(0, max)
}

/// Legacy edge detector qualifying stable transitions without boot-held synthetic presses.
pub(super) struct DebouncedButton {
    /// Last debounced pressed state; None before the initial observation.
    stable: Option<bool>,
    /// Most recently sampled candidate pressed state.
    candidate: bool,
    /// Candidate transition's first observation in monotonic milliseconds.
    since_ms: u64,
    /// Last accepted observation time; earlier samples are ignored.
    last_ms: u64,
}
impl Default for DebouncedButton {
    /// Returns an uninitialized debounce state.
    fn default() -> Self { Self::new() }
}
impl DebouncedButton {
    /// Returns an uninitialized state whose first observation establishes the baseline without an event.
    pub(super) const fn new() -> Self {
        Self {
            stable: None,
            candidate: false,
            since_ms: 0,
            last_ms: 0,
        }
    }

    /// Samples `pressed` at monotonic `now_ms` and returns true only for a newly qualified press.
    /// Requires 50 ms stable candidate time; releases update state silently and backward time is ignored.
    pub(super) fn update(
        &mut self,
        pressed: bool,
        now_ms: u64,
    ) -> bool {
        if now_ms < self.last_ms {
            return false;
        }
        self.last_ms = now_ms;
        if self.stable.is_none() {
            self.stable = Some(pressed);
            self.candidate = pressed;
            self.since_ms = now_ms;
            return false;
        }
        if pressed != self.candidate {
            self.candidate = pressed;
            self.since_ms = now_ms;
            return false;
        }
        if self.stable != Some(pressed) && now_ms.strict_sub(self.since_ms) >= DEBOUNCE_MS {
            self.stable = Some(pressed);
            return pressed;
        }
        false
    }
}

/// Check the frozen encoder polarity, saturation, drop accounting and debounce boundaries
/// before comparing legacy and current mailbox costs.
///
/// # Panics
///
/// Any drift from the legacy ID, sign, range or stable-edge contract invalidates the fixture.
pub(super) fn verify() {
    assert!(valid_encoder_identity(0x55, [0x13, 0x7F, 0, 0]), "SAMD09 encoder ID");
    assert_eq!(decode_encoder_delta(5_i32.to_be_bytes()), Some(-5_i32), "legacy sign");
    assert_eq!(brightness_after(95, 2), 100, "upper clamp");
    assert_eq!(scroll_after(3, -5, 6), 6_i32, "scroll clamp");
    let mut button = DebouncedButton::new();
    assert!(!button.update(false, 0), "idle baseline");
    assert!(!button.update(true, 1), "new edge");
    assert!(!button.update(true, 50), "49 ms is insufficient");
    assert!(button.update(true, 51), "50 ms qualifies");
    let queued = EncoderEvents::new();
    queued.publish_delta(5);
    queued.publish_press();
    queued.drop_event();
    assert_eq!(queued.clear(), (5_i32, 1), "both queues consumed");
    assert_eq!(queued.take(), (0_i32, 0), "queues empty after clear");
    assert_eq!(queued.dropped(), 1, "loss survives clear");
}
