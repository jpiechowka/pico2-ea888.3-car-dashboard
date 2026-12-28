//! Bounded input contracts shared by physical buttons and the optional encoder.
//! [Adafruit's encoder guide](https://learn.adafruit.com/adafruit-i2c-qt-rotary-encoder/arduino)
//! documents product 4991 firmware identity and the assembled PID 5880 direction reversal.
//!
//! The mailbox needs the platform critical-section implementation. Its
//! observations use microseconds. The sampled button state uses milliseconds.
//!
//! # Examples
//!
//! ```rust
//! use dashboard_core::input_model::{EncoderEvents, decode_encoder_delta};
//! let encoder = EncoderEvents::new();
//! let motion = decode_encoder_delta([0xFF; 4]);
//! assert_eq!(motion, Some(1_i32), "reverse the supplied encoder");
//! if let Some(delta) = motion {
//!     encoder.publish_delta_at(delta, 100);
//! }
//! assert_eq!(encoder.take(), (1_i32, 0), "consume one detent");
//! ```
use core::cell::RefCell;
use core::{fmt, mem};

use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;

use crate::input_trace::Observation;

/// Maximum absolute admitted/pending encoder detents per batch.
pub(crate) const MAX_DELTA: i32 = 128;
/// Maximum queued debounced clicks before subsequent presses are counted dropped.
pub(crate) const MAX_PRESSES: u8 = 8;
/// Stable candidate interval in milliseconds for onboard and encoder press and release.
pub(crate) const DEBOUNCE_MS: u64 = 50;
/// Two-second hold from accepted press for `DeferredButton`, or from the first debounced press candidate for Y.
pub const BUTTON_HOLD_MS: u64 = 2000;

/// Returns whether `hw_id` is SAMD09 0x55 and big-endian `version` has product 4991
/// in its upper 16 bits, the seesaw firmware identity used by assembled PID 5880.
///
/// Low version bits are not constrained; identity alone does not prove wiring/operation.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::input_model::valid_encoder_identity;
/// let version = [0x13, 0x7F, 0, 1];
/// assert!(
///     valid_encoder_identity(0x55, version),
///     "product 4991 with revision one"
/// );
/// assert!(
///     !valid_encoder_identity(0x54, version),
///     "unexpected controller"
/// );
/// ```
#[must_use = "check identity before accepting motion"]
#[inline]
pub const fn valid_encoder_identity(
    hw_id: u8,
    version: [u8; 4],
) -> bool {
    // Documented SAMD09 board/firmware for PID4991 and preassembled PID 5880.
    hw_id == 0x55 && u32::from_be_bytes(version) >> 16_u32 == 4991
}

/// Returns sign-corrected detents from signed big-endian `bytes` for the supplied
/// PID 5880 encoder, or None outside -128..=128. Bounds precede negation, including `i32::MIN`.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::input_model::decode_encoder_delta;
/// assert_eq!(
///     decode_encoder_delta([0, 0, 0, 128]),
///     Some(-128_i32),
///     "positive wire limit"
/// );
/// assert_eq!(
///     decode_encoder_delta([0x80, 0, 0, 0]),
///     None,
///     "reject before negation"
/// );
/// ```
#[must_use = "reject malformed deltas before applying direction"]
#[inline]
pub fn decode_encoder_delta(bytes: [u8; 4]) -> Option<i32> {
    let raw = i32::from_be_bytes(bytes);
    // PID 5880's supplied encoder has the opposite sign to the loose encoder.
    if (-MAX_DELTA..=MAX_DELTA).contains(&raw) {
        raw.checked_neg()
    } else {
        None
    }
}

/// Coherent bounded encoder values plus software observations, consumed atomically once.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::input_model::{EncoderBatch, EncoderEvents};
/// let mailbox = EncoderEvents::new();
/// mailbox.publish_delta_at(2, 10);
/// let batch = mailbox.take_observed();
/// assert!(
///     matches!(
///         batch,
///         EncoderBatch {
///             delta: 2_i32,
///             presses: 0,
///             motion: Some(_),
///             button: None
///         }
///     ),
///     "motion only"
/// );
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EncoderBatch {
    /// Net detents clamped to -128..=128; opposing observed events may sum to zero.
    pub delta: i32,
    /// Queued debounced clicks in 0..=8.
    pub presses: u8,
    /// Earliest/latest accepted motion timestamps and event count, including cancellation to zero.
    pub motion: Option<Observation>,
    /// Coalesced click observations; event count equals presses for publisher-created batches.
    pub button: Option<Observation>,
}
/// All publication state protected by one short critical-section lock.
struct EncoderState {
    /// Values and observations pending one consumer take.
    batch: EncoderBatch,
    /// Saturating rejected/clipped publication count, not number of clipped detents.
    dropped: u32,
    /// Saturating observations intentionally cleared without consumer delivery.
    discarded: u32,
    /// Latest admitted producer acceptance time in monotonic microseconds.
    last_us: u64,
}
/// Cross-context bounded mailbox; platform critical-section implementation supplies synchronization.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::input_model::EncoderEvents;
/// let mailbox = EncoderEvents::new();
/// mailbox.publish_press();
/// assert_eq!(mailbox.take(), (0_i32, 1), "deliver the queued click");
/// assert_eq!(mailbox.take(), (0_i32, 0), "drain only once");
/// ```
pub struct EncoderEvents {
    /// Short critical-section/`RefCell` access; no await or hardware I/O occurs while held.
    state: Mutex<CriticalSectionRawMutex, RefCell<EncoderState>>,
}
impl Default for EncoderEvents {
    /// Returns an empty mailbox with zero counters/time, as new.
    ///
    /// A fresh mailbox records opposing detents as two observations.
    /// See [`mailbox_clear_preserves_watermark`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/input_model.rs).
    #[inline]
    fn default() -> Self { Self::new() }
}
impl EncoderEvents {
    /// Returns a const-initializable mailbox with no pending motion/clicks.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::input_model::EncoderEvents;
    /// let mailbox = EncoderEvents::new();
    /// assert_eq!(mailbox.counters(), (0, 0), "no loss at startup");
    /// ```
    #[must_use = "keep one mailbox across producer and consumer updates"]
    #[inline]
    pub const fn new() -> Self {
        Self {
            state: Mutex::new(RefCell::new(EncoderState {
                batch: EncoderBatch {
                    delta: 0,
                    presses: 0,
                    motion: None,
                    button: None,
                },
                dropped: 0,
                discarded: 0,
                last_us: 0,
            })),
        }
    }

    /// Runs bounded, nonblocking `operation` on locked state and returns its result.
    ///
    /// # Panics
    ///
    /// Reentering this mailbox inside the closure violates exclusive borrowing.
    ///
    /// A full motion count leaves the prior pending batch intact.
    /// See [`clipped_and_unrecordable_motion_is_one_loss`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/input_model.rs).
    fn mutate<R>(
        &self,
        operation: impl FnOnce(&mut EncoderState) -> R,
    ) -> R {
        self.state.lock(|state| operation(&mut state.borrow_mut()))
    }

    /// Publishes `delta` detents at timestamp zero for untimed callers; using this
    /// after timed events may reject it as stale. Bounds and drop semantics match [`Self::publish_delta_at`].
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::input_model::EncoderEvents;
    /// let mailbox = EncoderEvents::new();
    /// let movement = {
    ///     mailbox.publish_delta(90);
    ///     mailbox.publish_delta(90);
    ///     mailbox.take()
    /// };
    /// assert_eq!(movement, (128_i32, 0), "clamp the batch");
    /// assert_eq!(mailbox.dropped(), 1, "one clipped publication");
    /// ```
    #[inline]
    pub fn publish_delta(
        &self,
        delta: i32,
    ) {
        self.publish_delta_at(delta, 0);
    }

    /// Adds `delta` detents in -128..=128 at monotonic `now_us` microseconds. Invalid/stale
    /// input is counted dropped; valid sums clamp to the same range and count clipping
    /// once, even if a full observation counter also prevents recording.
    ///
    /// Each admitted nonzero change appends one observation. Zero, fully clipped
    /// motion and count exhaustion advance the producer clock without adding input.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::input_model::EncoderEvents;
    /// let mailbox = EncoderEvents::new();
    /// let batch = {
    ///     mailbox.publish_delta_at(1, 10);
    ///     mailbox.publish_delta_at(-1, 11);
    ///     mailbox.take_observed()
    /// };
    /// assert_eq!(
    ///     batch.motion.map(|span| span.events),
    ///     Some(2),
    ///     "opposing observations survive"
    /// );
    /// assert_eq!(batch.delta, 0_i32, "net motion cancels");
    /// ```
    #[inline]
    pub fn publish_delta_at(
        &self,
        delta: i32,
        now_us: u64,
    ) {
        self.mutate(|state| {
            if !(-MAX_DELTA..=MAX_DELTA).contains(&delta) || now_us < state.last_us {
                state.dropped = state.dropped.saturating_add(1);
                return;
            }
            state.last_us = now_us;
            if delta == 0_i32 {
                return;
            }
            // Both inputs are within +/-128. A clipped result and a full
            // observation count can coincide, but there was only one attempt.
            let sum = state.batch.delta.strict_add(delta);
            let next = sum.clamp(-MAX_DELTA, MAX_DELTA);
            let recorded =
                next != state.batch.delta && Observation::append(&mut state.batch.motion, Observation::instant(now_us));
            if recorded {
                state.batch.delta = next;
            }
            if sum != next || !recorded {
                state.dropped = state.dropped.saturating_add(1);
            }
        });
    }

    /// Publishes one untimed click at zero; may be rejected after a timed publication.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::input_model::EncoderEvents;
    /// let mailbox = EncoderEvents::new();
    /// let clicks = {
    ///     mailbox.publish_press();
    ///     mailbox.take().1
    /// };
    /// assert_eq!(clicks, 1, "untimed click at startup");
    /// ```
    #[inline]
    pub fn publish_press(&self) { self.publish_press_at(Observation::instant(0)); }

    /// Queues one debounced `observation` with exactly one event, ordered times,
    /// nondecreasing acceptance and fewer than eight pending presses.
    ///
    /// Each rejection increments the saturating drop count. Admission updates
    /// the count, timestamps and observations atomically.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::input_model::EncoderEvents;
    /// use dashboard_core::input_trace::Observation;
    /// let mailbox = EncoderEvents::new();
    /// let observation = Observation {
    ///     observed_us: 10,
    ///     accepted_us: 60,
    ///     events: 1,
    /// };
    /// let batch = {
    ///     mailbox.publish_press_at(observation);
    ///     mailbox.take_observed()
    /// };
    /// assert_eq!(
    ///     batch.button,
    ///     Some(observation),
    ///     "preserve the debounce interval"
    /// );
    /// ```
    #[inline]
    pub fn publish_press_at(
        &self,
        observation: Observation,
    ) {
        self.mutate(|state| {
            if observation.events != 1
                || observation.observed_us > observation.accepted_us
                || observation.accepted_us < state.last_us
                || state.batch.presses >= MAX_PRESSES
            {
                state.dropped = state.dropped.saturating_add(1);
                return;
            }
            if Observation::append(&mut state.batch.button, observation) {
                state.batch.presses = state.batch.presses.strict_add(1);
                state.last_us = observation.accepted_us;
            } else {
                state.dropped = state.dropped.saturating_add(1);
            }
        });
    }

    /// Counts one externally rejected hardware/publisher event without adding pending input.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::input_model::EncoderEvents;
    /// let mailbox = EncoderEvents::new();
    /// let losses = {
    ///     mailbox.drop_event();
    ///     mailbox.counters()
    /// };
    /// assert_eq!(losses, (1, 0), "reject one external sample");
    /// ```
    #[inline]
    pub fn drop_event(&self) { self.mutate(|state| state.dropped = state.dropped.saturating_add(1)); }

    /// Returns the saturating lifetime rejected/clipped publication count under the lock.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::input_model::EncoderEvents;
    /// let mailbox = EncoderEvents::new();
    /// mailbox.publish_delta(i32::MIN);
    /// assert_eq!(mailbox.dropped(), 1, "out-of-range motion");
    /// ```
    #[inline]
    pub fn dropped(&self) -> u32 { self.mutate(|state| state.dropped) }

    /// Returns the saturating observation count explicitly removed by clear.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::input_model::EncoderEvents;
    /// let mailbox = EncoderEvents::new();
    /// mailbox.publish_press();
    /// mailbox.clear();
    /// assert_eq!(mailbox.discarded(), 1, "one cleared observation");
    /// ```
    #[inline]
    pub fn discarded(&self) -> u32 { self.mutate(|state| state.discarded) }

    /// Returns one coherent (dropped, discarded) counter snapshot.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::input_model::EncoderEvents;
    /// let mailbox = EncoderEvents::new();
    /// mailbox.publish_delta(129);
    /// mailbox.publish_delta(2);
    /// mailbox.clear();
    /// assert_eq!(mailbox.counters(), (1, 1), "one rejected and one discarded");
    /// ```
    #[inline]
    pub fn counters(&self) -> (u32, u32) { self.mutate(|state| (state.dropped, state.discarded)) }

    /// Returns and atomically empties values/observations; counters and producer time persist.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::input_model::EncoderEvents;
    /// let mailbox = EncoderEvents::new();
    /// mailbox.publish_delta_at(4, 75);
    /// let batch = mailbox.take_observed();
    /// assert_eq!(
    ///     batch.motion.map(|span| span.observed_us),
    ///     Some(75),
    ///     "software timestamp"
    /// );
    /// ```
    #[inline]
    pub fn take_observed(&self) -> EncoderBatch { self.mutate(|state| mem::take(&mut state.batch)) }

    /// Returns and consumes net detents and queued clicks without their timing observations.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::input_model::EncoderEvents;
    /// let mailbox = EncoderEvents::new();
    /// mailbox.publish_delta(-3);
    /// mailbox.publish_press();
    /// assert_eq!(mailbox.take(), (-3_i32, 1), "motion and click together");
    /// ```
    #[inline]
    pub fn take(&self) -> (i32, u8) {
        let batch = self.take_observed();
        (batch.delta, batch.presses)
    }

    /// Discards pending values/observations and counts their events, preserving producer
    /// clock and drop count; opposing motion still contributes its observation count.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::input_model::EncoderEvents;
    /// let mailbox = EncoderEvents::new();
    /// mailbox.publish_press();
    /// let remaining = {
    ///     mailbox.clear();
    ///     mailbox.take()
    /// };
    /// assert_eq!(remaining, (0_i32, 0), "pending click removed");
    /// ```
    #[inline]
    pub fn clear(&self) {
        self.mutate(|state| {
            let batch = mem::take(&mut state.batch);
            state.discarded = state
                .discarded
                .saturating_add(batch.motion.map_or(0, |observation| observation.events))
                .saturating_add(batch.button.map_or(0, |observation| observation.events));
        });
    }
}

/// Returns a slider position in 0..=100 after `delta` signed detents of five points.
///
/// Clamp `current` first, including on downward turns. Any change of 100 or
/// more points reaches an endpoint. Saturating its magnitude before the
/// final clamp also handles the unsigned magnitude of `i32::MIN`.
///
/// One downward step from an out-of-range byte starts at 100 and returns 95.
/// See [`slider_steps_match_widened_reference`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/input_model.rs).
pub(crate) fn slider_after(
    current: u8,
    delta: i32,
) -> u8 {
    let bounded = current.min(100);
    let steps = u8::try_from(delta.unsigned_abs()).unwrap_or(u8::MAX);
    let points = steps.saturating_mul(5);
    if delta < 0 {
        bounded.saturating_sub(points)
    } else {
        bounded.saturating_add(points).min(100)
    }
}

/// Returns slider percent 0..=100 after clamping `current` then adding five
/// percentage points per signed detent in `delta`. Accepts all integer inputs.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::input_model::brightness_after;
/// assert_eq!(brightness_after(50, 1), 55, "one five-point step");
/// assert_eq!(
///     brightness_after(u32::MAX, -1),
///     95,
///     "clamp before changing direction"
/// );
/// ```
#[must_use = "apply the bounded brightness"]
#[inline]
pub fn brightness_after(
    current: u32,
    delta: i32,
) -> u32 {
    u32::from(slider_after(u8::try_from(current).unwrap_or(100), delta))
}

/// Returns log offset after clamping `current`, subtracting signed `delta`, then
/// clamping to the lesser of `maximum` and `i32::MAX`. Positive rotation moves toward live/newer entries.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::input_model::scroll_after;
/// assert_eq!(scroll_after(12, 2, 20), 10_i32, "move toward live entries");
/// assert_eq!(
///     scroll_after(12, i32::MIN, 20),
///     20_i32,
///     "clamp at the oldest offset"
/// );
/// ```
#[must_use = "use the bounded history offset"]
#[inline]
pub fn scroll_after(
    current: i32,
    delta: i32,
    maximum: usize,
) -> i32 {
    let limit = i32::try_from(maximum).unwrap_or(i32::MAX);
    current.clamp(0, limit).saturating_sub(delta).clamp(0, limit)
}

/// Sampled-level debounce with no boot/reconnect press event and no clock-regression effects.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::input_model::DebouncedButton;
/// let mut button = DebouncedButton::new();
/// assert!(!button.update(true, 0), "boot-held button is not a press");
/// assert_eq!(
///     button.stable_pressed(),
///     Some(true),
///     "retain the actual level"
/// );
/// ```
#[derive(Debug)]
pub struct DebouncedButton {
    /// Last accepted pressed level; None before the initial sample.
    stable: Option<bool>,
    /// Most recent raw candidate level.
    candidate: bool,
    /// Monotonic milliseconds when the candidate was first observed.
    since_ms: u64,
    /// Last nonregressing sample time in milliseconds.
    last_ms: u64,
}
impl Default for DebouncedButton {
    /// Returns an unsampled debouncer, as new.
    ///
    /// A fresh debouncer starts without a stable level.
    /// See [`release_origin_decides_deferred_hold`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/input_model.rs).
    #[inline]
    fn default() -> Self { Self::new() }
}
impl DebouncedButton {
    /// Returns an unsampled button; the first sample establishes state without emitting a press.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::input_model::DebouncedButton;
    /// let button = DebouncedButton::new();
    /// assert_eq!(button.stable_pressed(), None, "no samples yet");
    /// ```
    #[must_use = "keep debounce state between samples"]
    #[inline]
    pub const fn new() -> Self {
        Self {
            stable: None,
            candidate: false,
            since_ms: 0,
            last_ms: 0,
        }
    }

    /// Last accepted level, not the raw/candidate level. None before first
    /// update; a held boot/reconnect level still does not emit a press edge.
    /// Arm release gestures only after [`Self::update`] actually reports a press.
    /// Returns the stable pressed level or None before initial sampling.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::input_model::DebouncedButton;
    /// let mut button = DebouncedButton::new();
    /// assert_eq!(button.stable_pressed(), None, "unknown at startup");
    /// assert!(!button.update(false, 0), "sample release");
    /// assert_eq!(button.stable_pressed(), Some(false), "known release");
    /// ```
    #[must_use = "inspect the accepted button level"]
    #[inline]
    pub const fn stable_pressed(&self) -> Option<bool> { self.stable }

    /// Samples raw `pressed` at monotonic `now_ms` milliseconds. Returns the first
    /// candidate observation time only when a new press passes 50 ms debounce; release,
    /// initial held state, bounce and reversed time return None.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::input_model::DebouncedButton;
    /// let mut button = DebouncedButton::new();
    /// assert!(!button.update(false, 0), "initialize released");
    /// assert_eq!(button.update_with_origin(true, 5), None, "new candidate");
    /// assert_eq!(
    ///     button.update_with_origin(true, 55),
    ///     Some(5),
    ///     "report first sighting"
    /// );
    /// ```
    #[inline]
    pub fn update_with_origin(
        &mut self,
        pressed: bool,
        now_ms: u64,
    ) -> Option<u64> {
        self.update(pressed, now_ms).then_some(self.since_ms)
    }

    /// Samples raw `pressed` at monotonic `now_ms` milliseconds. Returns true once
    /// per newly accepted press after 50 ms stable candidate time; release updates state
    /// but returns false. Initial state emits no edge; reversal makes no mutation.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::input_model::DebouncedButton;
    /// let mut button = DebouncedButton::new();
    /// assert!(!button.update(false, 0), "quiet startup");
    /// assert!(!button.update(true, 5), "begin debounce");
    /// assert!(!button.update(true, 54), "only 49 ms");
    /// assert!(button.update(true, 55), "stable for 50 ms");
    /// ```
    #[inline]
    pub fn update(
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

/// Committed action for one debounced gesture. A short action and a hold
/// are mutually exclusive even if the polling task was delayed.
///
/// # Examples
///
/// ```
/// use dashboard_core::input_model::{DeferredButton, Gesture};
/// let mut button = DeferredButton::new();
/// assert_eq!(
///     button.update(false, 0).gesture,
///     Gesture::None,
///     "initial idle"
/// );
/// assert_eq!(button.update(true, 1).gesture, Gesture::None, "candidate");
/// assert!(button.update(true, 51).pressed, "accepted press");
/// assert_eq!(
///     button.update(true, 2051).gesture,
///     Gesture::Hold,
///     "two seconds"
/// );
/// assert_eq!(
///     button.update(true, 2052).gesture,
///     Gesture::None,
///     "only once"
/// );
/// ```
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum Gesture {
    /// No new action, including release after a previously reported hold.
    #[default]
    None,
    /// Debounced release without a qualified hold.
    Short,
    /// Two seconds elapsed since the accepted press, possibly with delayed release.
    Hold,
}

/// Independent physical edges and one action. A delayed poll can qualify hold and release together.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::input_model::{ButtonEdges, DeferredButton};
/// let mut button = DeferredButton::new();
/// assert_eq!(
///     button.update(true, 0),
///     ButtonEdges::default(),
///     "no action for an initial held level"
/// );
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ButtonEdges {
    /// A new debounced press was accepted in this update.
    pub pressed: bool,
    /// An armed press reached debounced release.
    pub released: bool,
    /// Action committed by this sample. Release does not repeat a prior hold.
    pub gesture: Gesture,
}

/// Stable press/release with a deferred short action and a two-second hold.
/// Initial held/reconnected buttons are suppressed until a new accepted press.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::input_model::{DeferredButton, Gesture};
/// let mut button = DeferredButton::new();
/// assert!(!button.update(true, 0).pressed, "suppress boot-held press");
/// assert_eq!(
///     button.update(true, 5000).gesture,
///     Gesture::None,
///     "unarmed hold stays quiet"
/// );
/// ```
#[derive(Debug)]
pub struct DeferredButton {
    /// Shared 50 ms press/release debounce and monotonic sample guard.
    button: DebouncedButton,
    /// Accepted-press timestamp in milliseconds, absent for initial-held/unarmed state.
    pressed_at: Option<u64>,
    /// Hold action already emitted for this armed press, suppressing later short release.
    held: bool,
}
impl Default for DeferredButton {
    /// Returns an unarmed button with no initial level, as new.
    ///
    /// Release after 1999 ms remains a short action.
    /// See [`release_origin_decides_deferred_hold`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/input_model.rs).
    #[inline]
    fn default() -> Self { Self::new() }
}
impl DeferredButton {
    /// Returns an unarmed deferred button; boot-held input cannot emit gestures.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::input_model::DeferredButton;
    /// let mut button = DeferredButton::new();
    /// assert!(
    ///     !button.update(false, 0).released,
    ///     "a new button has no pending press"
    /// );
    /// ```
    #[must_use = "retain the armed gesture across samples"]
    #[inline]
    pub const fn new() -> Self {
        Self {
            button: DebouncedButton::new(),
            pressed_at: None,
            held: false,
        }
    }

    /// Samples raw `pressed` at monotonic `now_ms` milliseconds and returns physical
    /// edges and the committed gesture. Hold starts at accepted press and fires once after
    /// 2000 ms; a delayed qualified release may also emit hold, but uses the observed
    /// release origin so an earlier short release cannot become long after a stall.
    /// Reversed time returns empty edges without state changes.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::input_model::{DeferredButton, Gesture};
    /// let mut button = DeferredButton::new();
    /// assert!(!button.update(false, 0).pressed, "initial release");
    /// assert!(!button.update(true, 5).pressed, "candidate");
    /// assert!(button.update(true, 55).pressed, "accepted press");
    /// assert!(
    ///     !button.update(false, 2054).released,
    ///     "early release observed"
    /// );
    /// let edges = button.update(false, 3000);
    /// assert_eq!(
    ///     edges.gesture,
    ///     Gesture::Short,
    ///     "a delayed poll cannot turn it into a hold"
    /// );
    /// assert_ne!(
    ///     edges.gesture,
    ///     Gesture::Hold,
    ///     "no simultaneous short and hold"
    /// );
    /// ```
    #[inline]
    pub fn update(
        &mut self,
        pressed: bool,
        now_ms: u64,
    ) -> ButtonEdges {
        if now_ms < self.button.last_ms {
            return ButtonEdges::default();
        }
        if self.button.update(pressed, now_ms) {
            self.pressed_at = Some(now_ms);
            self.held = false;
            return ButtonEdges {
                pressed: true,
                ..ButtonEdges::default()
            };
        }
        let Some(start) = self.pressed_at else {
            return ButtonEdges::default();
        };
        let released = self.button.stable_pressed() == Some(false);
        // A known early release must not become a long hold after a poll stall.
        let end = if released { self.button.since_ms } else { now_ms };
        let held = !self.held
            && (pressed || released)
            && end.checked_sub(start).is_some_and(|elapsed| elapsed >= BUTTON_HOLD_MS);
        self.held |= held;
        let gesture = if held {
            Gesture::Hold
        } else if released && !self.held {
            Gesture::Short
        } else {
            Gesture::None
        };
        if released {
            self.pressed_at = None;
        }
        ButtonEdges {
            pressed: false,
            released,
            gesture,
        }
    }
}

impl fmt::Debug for EncoderEvents {
    /// Keep mailbox contents opaque so formatting never enters an IRQ critical section.
    ///
    /// # Errors
    ///
    /// Returns any error writing this summary to `f`.
    ///
    /// The summary discloses neither pending state nor the publisher clock.
    /// See [`mailbox_clear_preserves_watermark`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/input_model.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("EncoderEvents").finish_non_exhaustive()
    }
}

/// Copying an armed transition could publish a second button event.
impl !Copy for DebouncedButton {}

#[cfg(test)]
/// Input limits and ownership transitions without connected peripherals.
mod tests {
    use core::fmt::Write as _;

    use heapless::String;

    use super::*;

    /// One clipped publication that also exhausts the observation count is still one loss.
    ///
    /// # Panics
    ///
    /// Panics if one input increments the drop counter twice or changes a full pending batch.
    #[test]
    fn clipped_and_unrecordable_motion_is_one_loss() {
        let mailbox = EncoderEvents::new();
        let pending = EncoderBatch {
            delta: 127,
            motion: Some(Observation {
                observed_us: 0,
                accepted_us: 10,
                events: u32::MAX,
            }),
            presses: 0,
            button: None,
        };
        mailbox.mutate(|state| {
            state.batch = pending;
            state.last_us = 10;
        });
        mailbox.publish_delta_at(2, 11);
        assert_eq!(mailbox.counters(), (1, 0), "one attempted publication");
        assert_eq!(mailbox.take_observed(), pending, "rejected motion was not applied");
    }

    /// The compact slider must match the wide mathematical rule even for malformed starting values.
    ///
    /// # Panics
    ///
    /// Panics if pre-clamping, five-point steps or either endpoint differs.
    #[test]
    fn slider_steps_match_widened_reference() {
        for current in 0..=u8::MAX {
            for delta in (-260_i32..=260_i32).chain([i32::MIN, i32::MAX]) {
                let scaled = i64::from(delta).strict_mul(5);
                let expected = i64::from(current.min(100)).strict_add(scaled).clamp(0, 100);
                assert_eq!(
                    i64::from(slider_after(current, delta)),
                    expected,
                    "current={current}, delta={delta}"
                );
                assert_eq!(
                    i64::from(brightness_after(u32::from(current), delta)),
                    expected,
                    "public width"
                );
            }
        }
        assert_eq!(brightness_after(u32::MAX, -1), 95, "clamp before subtracting");
        assert_eq!(scroll_after(i32::MAX, i32::MIN, usize::MAX), i32::MAX);
        assert_eq!(scroll_after(-10, -5, 2), 2_i32);
    }

    /// Opposing motion is still evidence and clearing it does not rewind the publisher clock.
    ///
    /// # Panics
    ///
    /// Panics if the mailbox invents clicks or silently loses observations.
    #[test]
    fn mailbox_clear_preserves_watermark() {
        let mailbox = EncoderEvents::default();
        mailbox.publish_delta_at(1, 10);
        mailbox.publish_delta_at(-1, 11);
        let batch = mailbox.take_observed();
        assert_eq!(batch.delta, 0_i32);
        assert_eq!(
            batch.motion,
            Some(Observation {
                observed_us: 10,
                accepted_us: 11,
                events: 2
            })
        );
        mailbox.publish_press_at(Observation::instant(11));
        mailbox.publish_delta_at(2, 12);
        mailbox.clear();
        mailbox.publish_press();
        mailbox.publish_delta_at(0, 14);
        mailbox.publish_delta_at(1, 13);
        assert_eq!(mailbox.take(), (0_i32, 0));
        assert_eq!(mailbox.counters(), (2, 2));
        let mut text = String::<64>::new();
        assert_eq!(write!(&mut text, "{mailbox:?}"), Ok(()));
        assert_eq!(text.as_str(), "EncoderEvents { .. }");
    }

    /// A delayed release preserves whether the last observed press reached two seconds.
    ///
    /// # Panics
    ///
    /// Panics if the threshold moves, reversed time changes state or both short and held are emitted.
    #[test]
    fn release_origin_decides_deferred_hold() {
        for (elapsed, held) in [(1999_u64, false), (2000_u64, true)] {
            let mut button = DeferredButton::default();
            assert_eq!(button.update(false, 0), ButtonEdges::default());
            assert_eq!(button.update(true, 1), ButtonEdges::default());
            assert!(button.update(true, 51).pressed);
            assert_eq!(button.update(false, 51_u64.strict_add(elapsed)), ButtonEdges::default());
            assert_eq!(button.update(true, 40), ButtonEdges::default());
            let release = button.update(false, u64::MAX);
            assert_eq!(
                release,
                ButtonEdges {
                    pressed: false,
                    released: true,
                    gesture: if held { Gesture::Hold } else { Gesture::Short },
                }
            );
            assert_eq!(button.update(false, u64::MAX), ButtonEdges::default());
        }
        let mut button = DebouncedButton::default();
        assert_eq!(button.stable_pressed(), None);
        assert!(!button.update(true, 0));
        assert!(!button.update(true, u64::MAX));
        assert_eq!(button.stable_pressed(), Some(true));
    }
}
