//! Shared visible FPS formatting and legacy two-buffer redraw flags; configured scenes own richer keys.
//!
//! # Examples
//!
//! ```
//! use dashboard_core::render::{FpsMode, format_fps};
//! let label = format_fps(FpsMode::Combined, 59.9, f32::NAN);
//! assert_eq!(label.as_str(), "60/-- AVG", "unavailable average");
//! ```
/// User selection of instantaneous/average software completion-rate text.
///
/// # Examples
///
/// ```
/// use dashboard_core::render::FpsMode;
/// assert_eq!(FpsMode::default(), FpsMode::Off, "hidden by default");
/// assert_eq!(FpsMode::Combined.next(), FpsMode::Off, "selection wraps");
/// ```
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum FpsMode {
    /// Hide FPS text entirely.
    #[default]
    Off,
    /// Show the latest supplied completion-rate value.
    Instant,
    /// Show the supplied rolling/window average only.
    Average,
    /// Show instant/average together with the AVG suffix.
    Combined,
}

impl FpsMode {
    /// Returns the next mode in Off->Instant->Average->Combined->Off order.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::render::FpsMode;
    /// assert_eq!(
    ///     FpsMode::Instant.next(),
    ///     FpsMode::Average,
    ///     "average follows instantaneous rate"
    /// );
    /// ```
    #[inline]
    #[must_use = "use the returned mode to advance the selection"]
    pub const fn next(self) -> Self {
        match self {
            Self::Off => Self::Instant,
            Self::Instant => Self::Average,
            Self::Average => Self::Combined,
            Self::Combined => Self::Off,
        }
    }

    /// Returns whether this mode renders any FPS text.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::render::FpsMode;
    /// assert!(!FpsMode::Off.is_visible(), "hidden label");
    /// assert!(FpsMode::Average.is_visible(), "average visible");
    /// ```
    #[inline]
    #[must_use = "check whether the rate label is enabled"]
    pub const fn is_visible(self) -> bool { !matches!(self, Self::Off) }

    /// Returns true only for the two-number Combined layout.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::render::FpsMode;
    /// assert!(FpsMode::Combined.needs_both_fps(), "pair of rates");
    /// assert!(!FpsMode::Average.needs_both_fps(), "single average");
    /// ```
    #[inline]
    #[must_use = "check whether two measurements are displayed"]
    pub const fn needs_both_fps(self) -> bool { matches!(self, Self::Combined) }

    /// Returns bounded ASCII feedback naming the selected mode.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::render::FpsMode;
    /// assert_eq!(FpsMode::Combined.label(), "FPS: BOTH", "toggle feedback");
    /// ```
    #[inline]
    #[must_use = "use the feedback text"]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "FPS OFF",
            Self::Instant => "FPS: INST",
            Self::Average => "FPS: AVG",
            Self::Combined => "FPS: BOTH",
        }
    }

    /// Returns visible suffix: empty for Off, FPS for Instant, AVG for Average/Combined.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::render::FpsMode;
    /// assert_eq!(FpsMode::Instant.suffix(), " FPS", "instantaneous rate unit");
    /// assert_eq!(FpsMode::Off.suffix(), "", "no qualifier");
    /// ```
    #[inline]
    #[must_use = "use the trailing rate qualifier"]
    pub const fn suffix(self) -> &'static str {
        match self {
            Self::Off => "",
            Self::Instant => " FPS",
            Self::Average | Self::Combined => " AVG",
        }
    }
}

use core::fmt::{self, Write};
use core::ops::Deref;

use heapless::String;

use crate::widgets::cell_text::label;

/// Visible software completion-rate label, at most 16 UTF-8 bytes.
///
/// # Examples
///
/// ```
/// use dashboard_core::render::{FpsMode, FpsText, format_fps};
///
/// let label = format_fps(FpsMode::Average, 0.0, 60.0);
/// assert_ne!(label, FpsText::default(), "average rate is visible");
/// assert_eq!(label.as_str(), "60 AVG", "average suffix");
/// ```
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[repr(transparent)]
pub struct FpsText(
    /// Complete text shared by the cache and painter.
    String<16>,
);

impl Deref for FpsText {
    /// Keep the bounded string available for read-only inspection.
    type Target = String<16>;

    /// Return a shared borrow of the formatted label without copying.
    #[inline]
    fn deref(&self) -> &Self::Target { &self.0 }
}

/// Format software completion rates `instant` and `average` in frames per second
/// for `mode`.
///
/// Round finite rates in `0..=9999` to whole numbers and normalize
/// negative zero. Invalid rates independently show `--`. Off returns empty text.
/// The renderer and cache use identical labels. No physical scanout is implied.
///
/// # Examples
///
/// ```
/// use dashboard_core::render::{FpsMode, format_fps};
///
/// let label = format_fps(FpsMode::Combined, f32::NAN, 59.9);
/// assert_eq!(label.as_str(), "--/60 AVG", "invalid instant only");
/// assert!(
///     format_fps(FpsMode::Off, 60.0, 30.0).is_empty(),
///     "disabled rates draw no text"
/// );
/// ```
#[must_use = "the returned label drives both header drawing and invalidation"]
#[inline]
pub fn format_fps(
    mode: FpsMode,
    instant: f32,
    average: f32,
) -> FpsText {
    let mut text = String::new();
    if write_fps(&mut text, mode, instant, average).is_err() {
        return FpsText(label("--"));
    }
    FpsText(text)
}

/// Append the selected `mode` label for `instant` and `average` frames per second
/// to `output`. The longest supported label is 13 bytes (`9999/9999 AVG`).
///
/// # Errors
///
/// Return the first formatting or capacity error, leaving a potentially incomplete
/// prefix. The caller must replace the entire label on failure.
///
/// Two four-digit readings need 13 bytes. A 12-byte writer returns an error. See
/// [`combined_label_keeps_each_rate_independent`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/redraw.rs).
fn write_fps(
    output: &mut impl Write,
    mode: FpsMode,
    instant: f32,
    average: f32,
) -> fmt::Result {
    match mode {
        FpsMode::Off => return Ok(()),
        FpsMode::Instant => write_rate(output, instant)?,
        FpsMode::Average => write_rate(output, average)?,
        FpsMode::Combined => {
            write_rate(output, instant)?;
            output.write_char('/')?;
            write_rate(output, average)?;
        }
    }
    output.write_str(mode.suffix())
}

/// Append a rounded completion rate in frames per second to `output`, using
/// `--` when `fps` is outside the finite display range.
///
/// # Errors
///
/// Return writer failure, which may leave a partial number in the output.
///
/// Negative zero produces 0 while a nonfinite neighbor remains unavailable. See
/// [`combined_label_keeps_each_rate_independent`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/redraw.rs).
fn write_rate(
    output: &mut impl Write,
    fps: f32,
) -> fmt::Result {
    if (0.0..=9_999.0).contains(&fps) {
        let normalized = if fps == 0.0 { 0.0 } else { fps };
        write!(output, "{normalized:.0}")
    } else {
        output.write_str("--")
    }
}

/// Logical cell count shared by landscape 4x2 and portrait 2x4 layouts.
pub const CELL_COUNT: usize = 8;

/// Legacy fixed-dashboard slots; boost occupies index zero and has no named constant here.
///
/// # Examples
///
/// ```
/// use dashboard_core::render::{CELL_COUNT, cell_idx};
/// assert_eq!(cell_idx::EGT.strict_add(1), CELL_COUNT, "last legacy slot");
/// ```
pub mod cell_idx {
    /// Legacy lambda/AFR slot index.
    pub const LAMBDA: usize = 1;
    /// Legacy module-voltage slot index.
    pub const BATTERY: usize = 2;
    /// Legacy coolant-temperature slot index.
    pub const COOLANT: usize = 3;
    /// Legacy engine-oil-temperature slot index.
    pub const OIL: usize = 4;
    /// Legacy gearbox-temperature slot index; vehicle source remains independently qualified.
    pub const DSG: usize = 5;
    /// Legacy intake-temperature slot index.
    pub const IAT: usize = 6;
    /// Legacy exhaust-temperature slot index; context/qualification remains independent.
    pub const EGT: usize = 7;
}

/// Origin of the pixels for the frame being prepared. A clear always
/// overrides the existing base, including one before the first completion.
#[derive(Clone, Copy)]
enum FrameBase {
    /// No earlier frame and no explicit clear yet.
    Initial,
    /// Normal continuation after `RenderState::end_frame`.
    Retained,
    /// Explicit clear since the last frame boundary.
    Cleared {
        /// True while the first frame is still being prepared.
        first: bool,
    },
}

/// Legacy redraw hints with independent FPS text per physical buffer; not panel-generation proof.
///
/// # Examples
///
/// ```
/// use dashboard_core::render::RenderState;
/// let mut state = RenderState::new();
/// assert!(state.need_dividers(), "new surface");
/// state.mark_dividers_drawn();
/// state.end_frame();
/// assert!(!state.need_dividers(), "reuse the divider pixels");
/// ```
pub struct RenderState {
    /// Divider drawing has been acknowledged since the last invalidation.
    dividers_drawn: bool,
    /// Last prepared FPS text for each of the two physical buffers.
    headers: [Option<FpsText>; 2],
    /// Opaque previous popup kind; changing a visible kind invalidates headers/dividers.
    prev_popup_kind: Option<u8>,
    /// Visible popup was removed or replaced since `end_frame`.
    popup_just_closed: bool,
    /// Only a retained frame can reuse header text or divider acknowledgment.
    base: FrameBase,
}

impl RenderState {
    /// Returns first-frame state with invalid header keys and undrawn dividers.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::render::RenderState;
    /// let state = RenderState::new();
    /// assert!(state.is_first_frame(), "fresh redraw state");
    /// ```
    #[inline]
    #[must_use = "retain this state for both physical buffers"]
    pub const fn new() -> Self {
        Self {
            dividers_drawn: false,
            headers: [None, None],
            prev_popup_kind: None,
            popup_just_closed: false,
            base: FrameBase::Initial,
        }
    }

    /// Returns whether dividers need drawing after first frame, clear or explicit invalidation.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::render::RenderState;
    /// let state = RenderState::new();
    /// assert!(state.need_dividers(), "no divider coverage yet");
    /// ```
    #[inline]
    #[must_use = "paint the dividers when requested"]
    pub const fn need_dividers(&self) -> bool { !self.dividers_drawn || !matches!(self.base, FrameBase::Retained) }

    /// Records divider drawing; first-frame/clear flags still force redraw until `end_frame`.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::render::RenderState;
    /// let mut state = RenderState::new();
    /// state.mark_dividers_drawn();
    /// state.end_frame();
    /// assert!(!state.need_dividers(), "first paint complete");
    /// ```
    #[inline]
    pub const fn mark_dividers_drawn(&mut self) { self.dividers_drawn = true; }

    /// Formats `fps_mode` with `fps_instant`/`fps_average` frames/second for physical
    /// `buffer_id` 0 or 1. Returns whether visible text/flags require repaint and stores
    /// the new key immediately. Invalid buffer returns true without mutation; caller
    /// must honor the returned repaint before treating the stored key as valid pixels.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::render::{FpsMode, RenderState};
    /// let mut state = RenderState::new();
    /// assert!(
    ///     state.check_header_dirty(0, FpsMode::Off, 0.0, 0.0),
    ///     "first header"
    /// );
    /// state.end_frame();
    /// assert!(
    ///     !state.check_header_dirty(0, FpsMode::Off, 60.0, 10.0),
    ///     "hidden rates"
    /// );
    /// assert!(
    ///     state.check_header_dirty(2, FpsMode::Off, 60.0, 10.0),
    ///     "unknown buffer forces repaint"
    /// );
    /// ```
    #[inline]
    pub fn check_header_dirty(
        &mut self,
        buffer_id: usize,
        fps_mode: FpsMode,
        fps_instant: f32,
        fps_average: f32,
    ) -> bool {
        let Some(header) = self.headers.get_mut(buffer_id) else {
            return true;
        };
        let current = format_fps(fps_mode, fps_instant, fps_average);

        let dirty =
            !matches!(self.base, FrameBase::Retained) || self.popup_just_closed || header.as_ref() != Some(&current);

        *header = Some(current);
        dirty
    }

    /// Installs opaque optional `popup_kind`; removing or replacing a previously
    /// visible kind invalidates both header keys/dividers and marks `popup_just_closed`.
    /// First appearance alone does not set that repair flag.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::render::RenderState;
    /// let mut state = RenderState::new();
    /// state.update_popup(Some(1));
    /// assert!(!state.popup_just_closed(), "first appearance");
    /// state.update_popup(Some(2));
    /// assert!(
    ///     state.popup_just_closed(),
    ///     "replacement repairs the old panel"
    /// );
    /// ```
    #[inline]
    pub fn update_popup(
        &mut self,
        popup_kind: Option<u8>,
    ) {
        let changed = popup_kind != self.prev_popup_kind;
        let was_visible = self.prev_popup_kind.is_some();
        self.prev_popup_kind = popup_kind;

        if changed && was_visible {
            self.headers = [None, None];
            self.popup_just_closed = true;
            self.dividers_drawn = false;
        }
    }

    /// Returns whether a visible popup was removed/replaced since `end_frame`.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::render::RenderState;
    /// let mut state = RenderState::new();
    /// state.update_popup(Some(1));
    /// state.update_popup(None);
    /// assert!(state.popup_just_closed(), "underlay needs repair");
    /// ```
    #[inline]
    #[must_use = "repair the previous popup area when needed"]
    pub const fn popup_just_closed(&self) -> bool { self.popup_just_closed }

    /// Returns whether no frame has yet been finalized with `end_frame`.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::render::RenderState;
    /// let mut state = RenderState::new();
    /// assert!(state.is_first_frame(), "initial frame");
    /// state.end_frame();
    /// assert!(!state.is_first_frame(), "finalized frame");
    /// ```
    #[inline]
    #[must_use = "check whether initial painting is still in progress"]
    pub const fn is_first_frame(&self) -> bool {
        matches!(self.base, FrameBase::Initial | FrameBase::Cleared { first: true })
    }

    /// Marks current pixels cleared and dividers invalid; header checks repaint despite matching text.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::render::RenderState;
    /// let mut state = RenderState::new();
    /// state.mark_dividers_drawn();
    /// state.end_frame();
    /// state.mark_display_cleared();
    /// assert!(state.need_dividers(), "divider pixels lost");
    /// ```
    #[inline]
    pub const fn mark_display_cleared(&mut self) {
        self.base = FrameBase::Cleared {
            first: self.is_first_frame(),
        };
        self.dividers_drawn = false;
    }

    /// Clears one-frame first/popup/clear flags, retaining per-buffer text and divider acknowledgment.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::render::RenderState;
    /// let mut state = RenderState::new();
    /// state.end_frame();
    /// assert!(!state.is_first_frame(), "frame finalized");
    /// ```
    #[inline]
    pub const fn end_frame(&mut self) {
        self.base = FrameBase::Retained;
        self.popup_just_closed = false;
    }
}

impl Default for RenderState {
    /// Returns initial invalid redraw state, as new.
    #[inline]
    fn default() -> Self { Self::new() }
}

impl fmt::Debug for RenderState {
    /// Show initial repaint and clear state without walking widget caches.
    ///
    /// # Errors
    ///
    /// Returns any error writing this summary to `f`.
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("RenderState")
            .field("first_frame", &self.is_first_frame())
            .field("display_cleared", &matches!(self.base, FrameBase::Cleared { first: _ }))
            .field("prev_popup_kind", &self.prev_popup_kind)
            .finish_non_exhaustive()
    }
}

/// Header text boundaries and the failure contract for bounded writers.
#[cfg(test)]
mod tests {
    use core::fmt::Error;

    use heapless::String;

    use super::{FpsMode, RenderState, format_fps, write_fps};

    /// Keep a full-width pair intact and reject a writer one byte too small.
    ///
    /// # Panics
    /// Panics if one rate hides the other or a short writer accepts a partial label.
    #[test]
    fn combined_label_keeps_each_rate_independent() {
        let full = format_fps(FpsMode::Combined, 9_999.0, 9_999.0);
        assert_eq!(full.as_str(), "9999/9999 AVG");
        assert_eq!(format_fps(FpsMode::Combined, -0.0, f32::NAN).as_str(), "0/-- AVG");
        let mut short = String::<12>::new();
        assert_eq!(write_fps(&mut short, FpsMode::Combined, 9_999.0, 9_999.0), Err(Error));
    }

    /// A clear during initial drawing still leaves both first-frame and
    /// divider-repair work pending until the frame is complete.
    ///
    /// # Panics
    /// Panics if a repeated clear hides first use or divider acknowledgment is lost.
    #[test]
    fn clear_and_initial_paint_preserve_independent_obligations() {
        let mut state = RenderState::new();
        state.mark_display_cleared();
        state.mark_display_cleared();
        state.mark_dividers_drawn();
        assert!(state.is_first_frame(), "clear does not finish a frame");
        assert!(state.need_dividers(), "first frame still forces dividers");
        assert!(state.check_header_dirty(0, FpsMode::Off, 0.0, 0.0), "first header");
        state.end_frame();
        assert!(!state.need_dividers(), "divider acknowledgment survives");
        state.mark_display_cleared();
        assert!(!state.is_first_frame(), "later clears preserve completed history");
        assert!(state.need_dividers(), "clear forces divider repair");
        assert!(
            state.check_header_dirty(0, FpsMode::Off, 0.0, 0.0),
            "clear forces header repair"
        );
    }
}
