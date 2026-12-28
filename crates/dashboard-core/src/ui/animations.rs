//! Absolute-time animation: repaint frequency cannot change the trajectory.
//!
//! # Examples
//!
//! ```
//! use dashboard_core::ui::animations;
//! let motion = animations::MotionPolicy::new(true);
//! assert_eq!(motion.smoothing_ms(100), 0, "snap decorative motion");
//! assert!(animations::blink_on(400), "warning still blinks");
//! ```
use embedded_graphics::pixelcolor::Rgb565;
use embedded_graphics::prelude::RgbColor as _;

use crate::colors::BLACK;
use crate::redraw::CELL_COUNT;

/// Fixed decorative color fade duration in monotonic milliseconds.
const COLOR_TRANSITION_DURATION_MS: u32 = 300;

/// Returns warning blink phase for `elapsed_ms`: on for the first 200 ms of each 400 ms cycle.
///
/// # Examples
///
/// ```
/// use dashboard_core::ui::animations::blink_on;
/// assert!(blink_on(199), "last lit millisecond");
/// assert!(!blink_on(200), "first dark millisecond");
/// assert!(blink_on(400), "next cycle");
/// ```
#[inline]
#[must_use = "use this phase for time-based warning feedback"]
pub const fn blink_on(elapsed_ms: u64) -> bool { elapsed_ms.strict_div(200).is_multiple_of(2) }

/// Shared motion preference. Explicit warning blink has an independent clock.
///
/// # Examples
///
/// ```
/// use dashboard_core::ui::animations::MotionPolicy;
/// let reduced = MotionPolicy::new(true);
/// assert!(!reduced.decorative(), "decorative fades disabled");
/// assert_eq!(reduced.smoothing_ms(250), 0, "smoothing disabled");
/// ```
#[derive(Clone, Copy, Debug)]
pub struct MotionPolicy {
    /// True disables decorative transitions and numeric smoothing, not explicit warning blinking.
    reduced: bool,
}
impl MotionPolicy {
    /// Returns policy for the user's `reduced` motion preference.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ui::animations::MotionPolicy;
    /// assert!(
    ///     MotionPolicy::new(false).decorative(),
    ///     "decorative motion enabled"
    /// );
    /// ```
    #[inline]
    #[must_use = "retain the constructed motion state"]
    pub const fn new(reduced: bool) -> Self { Self { reduced } }

    /// Returns whether decorative trajectories may animate instead of snapping.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ui::animations::MotionPolicy;
    /// assert!(!MotionPolicy::new(true).decorative(), "reduced motion");
    /// ```
    #[inline]
    #[must_use = "use the returned decorative motion policy"]
    pub const fn decorative(self) -> bool { !self.reduced }

    /// Returns `configured` smoothing milliseconds when motion is enabled, otherwise zero.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ui::animations::MotionPolicy;
    /// assert_eq!(
    ///     MotionPolicy::new(false).smoothing_ms(300),
    ///     300,
    ///     "configured duration"
    /// );
    /// assert_eq!(
    ///     MotionPolicy::new(true).smoothing_ms(300),
    ///     0,
    ///     "immediate response"
    /// );
    /// ```
    #[inline]
    #[must_use = "apply the effective time constant"]
    pub const fn smoothing_ms(
        self,
        configured: u16,
    ) -> u16 {
        if self.reduced { 0 } else { configured }
    }
}

/// One RGB565 trajectory, interpolated from a fixed origin to avoid per-frame quantization drift.
#[derive(Clone, Copy, Debug)]
struct Transition {
    /// Quantized color at the most recent target change.
    from: Rgb565,
    /// Last evaluated quantized output color.
    current: Rgb565,
    /// Requested destination color.
    target: Rgb565,
    /// Target-change time in monotonic milliseconds.
    started_ms: u64,
}

impl Transition {
    /// Stationary black trajectory at time zero.
    const IDLE: Self = Self {
        from: BLACK,
        current: BLACK,
        target: BLACK,
        started_ms: 0,
    };

    /// Evaluates at `now_ms` from the fixed origin, clamping elapsed to `0..=300` ms.
    /// Updates the quantized output. RGB channels round once with widened
    /// arithmetic. Caller normally rejects time reversal before reaching this helper.
    ///
    /// A mid-fade retarget starts from the old trajectory, preserving independent cell clocks. See
    /// [`retarget_evaluates_original_trajectory_and_cells_keep_separate_start_times`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/host/tests/animation_timing.rs).
    fn advance(
        &mut self,
        now_ms: u64,
    ) {
        if self.current != self.target {
            let age = now_ms.saturating_sub(self.started_ms);
            if age >= u64::from(COLOR_TRANSITION_DURATION_MS) {
                self.current = self.target;
                return;
            }
            let Ok(elapsed) = u32::try_from(age) else {
                return;
            };
            let remaining = COLOR_TRANSITION_DURATION_MS.strict_sub(elapsed);
            let channel = |from: u8, to: u8| {
                // RGB565 components are 0..=63. Even the largest weighted sum
                // including the half-step rounding bias is at most 19,050.
                let sum = u32::from(from)
                    .strict_mul(remaining)
                    .strict_add(u32::from(to).strict_mul(elapsed));
                let rounded = sum
                    .strict_add(COLOR_TRANSITION_DURATION_MS.strict_div(2))
                    .strict_div(COLOR_TRANSITION_DURATION_MS);
                u8::try_from(rounded).unwrap_or(to)
            };
            self.current = Rgb565::new(
                channel(self.from.r(), self.target.r()),
                channel(self.from.g(), self.target.g()),
                channel(self.from.b(), self.target.b()),
            );
        }
    }
}

/// Eight bounded decorative fades driven by elapsed time, never rendered frame count.
///
/// # Examples
///
/// ```
/// use dashboard_core::ui::animations::ColorTransition;
/// use dashboard_core::ui::colors;
/// let mut fade = ColorTransition::new();
/// assert!(fade.set_target(0, colors::GREEN, 100), "new target");
/// assert_eq!(fade.update(400), 1, "first cell changed");
/// assert_eq!(fade.get_current(0), colors::GREEN, "full green");
/// ```
#[derive(Clone, Copy, Debug)]
pub struct ColorTransition {
    /// Independent cell trajectories in visible-slot order.
    cells: [Transition; CELL_COUNT],
    /// Last admitted shared update/target time; None before the first operation.
    last_update_ms: Option<u64>,
}

impl ColorTransition {
    /// Returns eight stationary black cells with no accepted clock observation.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ui::animations::ColorTransition;
    /// use dashboard_core::ui::colors;
    /// let fade = ColorTransition::new();
    /// assert_eq!(
    ///     fade.get_current(7),
    ///     colors::BLACK,
    ///     "last visible slot starts black"
    /// );
    /// ```
    #[inline]
    #[must_use = "retain the constructed motion state"]
    pub const fn new() -> Self {
        Self {
            cells: [Transition::IDLE; CELL_COUNT],
            last_update_ms: None,
        }
    }

    /// Returns true after recording nondecreasing `now_ms` in `last_update_ms`. Reversal
    /// returns false without lowering the retained clock.
    ///
    /// An invalid slot does not consume time but an unchanged target does. See
    /// [`rejected_slot_and_matching_target_have_different_clock_effects`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/ui/animations.rs).
    fn accept_time(
        last_update_ms: &mut Option<u64>,
        now_ms: u64,
    ) -> bool {
        if last_update_ms.is_some_and(|last| now_ms < last) {
            return false;
        }
        *last_update_ms = Some(now_ms);
        true
    }

    /// Retargets visible `cell_idx` to `target` at monotonic `now_ms`. Returns true
    /// only for a changed target with valid slot/time, first evaluating the old path
    /// at this instant. Invalid slot/reversal rejects; unchanged target still admits time.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ui::animations::ColorTransition;
    /// use dashboard_core::ui::colors;
    /// let mut fade = ColorTransition::new();
    /// assert!(!fade.set_target(8, colors::RED, 100), "no ninth slot");
    /// assert!(
    ///     fade.set_target(0, colors::RED, 0),
    ///     "rejection did not advance time"
    /// );
    /// ```
    #[inline]
    pub fn set_target(
        &mut self,
        cell_idx: usize,
        target: Rgb565,
        now_ms: u64,
    ) -> bool {
        let Some(cell) = self.cells.get_mut(cell_idx) else {
            return false;
        };
        if !Self::accept_time(&mut self.last_update_ms, now_ms) || cell.target == target {
            return false;
        }
        // Retarget from the old trajectory at this instant, even if no frame
        // was painted in between. Idle time never counts toward the new fade.
        cell.advance(now_ms);
        cell.from = cell.current;
        cell.target = target;
        cell.started_ms = now_ms;
        true
    }

    /// Returns last evaluated color for `cell_idx`, or BLACK for an out-of-range slot;
    /// does not advance the trajectory.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ui::animations::ColorTransition;
    /// use dashboard_core::ui::colors;
    /// let fade = ColorTransition::new();
    /// assert_eq!(fade.get_current(usize::MAX), colors::BLACK, "out of range");
    /// ```
    #[inline]
    #[must_use = "use the evaluated color"]
    pub fn get_current(
        &self,
        cell_idx: usize,
    ) -> Rgb565 {
        self.cells.get(cell_idx).map_or(BLACK, |cell| cell.current)
    }

    /// Decorative transitions snap under reduced motion. Warning blink is not
    /// routed through this policy, including configured LED adapters.
    /// `now_ms` is monotonic milliseconds and `policy` selects animate/snap. Returns
    /// the eight-bit changed-cell mask; reversed time yields zero without mutation.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ui::animations::{ColorTransition, MotionPolicy};
    /// use dashboard_core::ui::colors;
    /// let mut fade = ColorTransition::new();
    /// assert!(fade.set_target(0, colors::BLUE, 10), "set destination");
    /// assert_eq!(
    ///     fade.update_with_policy(10, MotionPolicy::new(true)),
    ///     1,
    ///     "immediate change"
    /// );
    /// assert_eq!(fade.get_current(0), colors::BLUE, "target reached");
    /// ```
    #[inline]
    pub fn update_with_policy(
        &mut self,
        now_ms: u64,
        policy: MotionPolicy,
    ) -> u8 {
        if policy.decorative() {
            return self.update(now_ms);
        }
        if !Self::accept_time(&mut self.last_update_ms, now_ms) {
            return 0;
        }
        let mut changed = 0;
        for (index, cell) in self.cells.iter_mut().enumerate() {
            if cell.current != cell.target {
                changed |= 1 << index;
            }
            cell.current = cell.target;
            cell.from = cell.target;
            cell.started_ms = now_ms;
        }
        changed
    }

    /// Evaluates all fades at monotonic `now_ms` milliseconds and returns a changed-
    /// cell bitmask. Reversal returns zero unchanged; stalls of 300 ms or more finish trajectories.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::ui::animations::ColorTransition;
    /// use dashboard_core::ui::colors;
    /// let mut fade = ColorTransition::new();
    /// assert!(fade.set_target(1, colors::RED, 50), "second cell");
    /// assert_eq!(fade.update(49), 0, "reversed time rejected");
    /// assert_eq!(fade.update(350), 2, "only bit one changes");
    /// ```
    #[inline]
    pub fn update(
        &mut self,
        now_ms: u64,
    ) -> u8 {
        if !Self::accept_time(&mut self.last_update_ms, now_ms) {
            return 0;
        }
        let mut changed = 0;
        for (index, cell) in self.cells.iter_mut().enumerate() {
            let previous = cell.current;
            cell.advance(now_ms);
            if cell.current != previous {
                changed |= 1 << index;
            }
        }
        changed
    }
}

impl Default for ColorTransition {
    /// Returns stationary black cells, as new.
    #[inline]
    fn default() -> Self { Self::new() }
}

#[cfg(test)]
/// Changes to target admission must not advance time for rejected slots.
mod tests {
    use embedded_graphics::pixelcolor::Rgb565;

    use super::ColorTransition;
    use crate::colors::{BLACK, RED};
    /// Half a red fade rounds 15.5 up to 16. The same target accepts
    /// a timestamp without restarting its trajectory.
    ///
    /// # Panics
    /// Panics if invalid slots consume time, rounding changes or reversal succeeds.
    #[test]
    fn rejected_slot_and_matching_target_have_different_clock_effects() {
        let mut fade = ColorTransition::new();
        assert!(!fade.set_target(8, RED, u64::MAX), "outside visible grid");
        assert!(fade.set_target(7, RED, 0), "first valid target");
        assert!(!fade.set_target(7, RED, 150), "same target");
        assert!(!fade.set_target(7, BLACK, 149), "time reversal");
        assert_eq!(fade.update(150), 0x80, "only slot seven changes");
        assert_eq!(fade.get_current(7), Rgb565::new(16, 0, 0), "half-step rounds upward");
        assert_eq!(fade.update(u64::MAX), 0x80, "long stall completes the fade");
        assert_eq!(fade.get_current(7), RED, "exact endpoint");
    }
}
