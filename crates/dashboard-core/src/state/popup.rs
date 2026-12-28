//! Timestamped user feedback; backlight shutdown may extend expiry until presentation completes.
//!
//! # Examples
//!
//! ```
//! use dashboard_core::popup::Popup;
//! let feedback = Popup::View(100);
//! assert!(!feedback.is_expired_at(1599), "view still visible");
//! assert!(feedback.is_expired_at(1600), "nominal view deadline");
//! ```
use crate::backlight::Brightness;
use crate::warning_state::WarningFeedback;

/// Standard feedback lifetime in monotonic milliseconds.
pub const POPUP_DURATION_MS: u64 = 3000;
/// Shorter duration for transient feedback popups (brightness adjustment).
/// Milliseconds for non-Off brightness and view feedback.
pub const POPUP_DURATION_SHORT_MS: u64 = 1500;

/// Requested feedback and its creation time; contains no physical presentation acknowledgment.
///
/// # Examples
///
/// ```
/// use dashboard_core::popup::Popup;
/// let feedback = Popup::Reset(10);
/// assert!(!feedback.is_expired_at(3009), "reset lasts three seconds");
/// assert!(feedback.is_expired_at(3010), "deadline reached");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Popup {
    /// Producer-acknowledged statistics reset.
    Reset(
        /// Creation time in monotonic milliseconds.
        u64,
    ),
    /// Warning acknowledgment/snooze command status.
    Warnings(
        /// Creation time in monotonic milliseconds.
        u64,
        /// Producer command/result feedback.
        WarningFeedback,
    ),
    /// FPS display mode changed; current mode resides in control state.
    Fps(
        /// Creation time in monotonic milliseconds.
        u64,
    ),
    /// Physical boost-unit preference changed; current unit resides in control state.
    BoostUnit(
        /// Creation time in monotonic milliseconds.
        u64,
    ),
    /// Named dashboard view changed; current name resolves through configuration.
    View(
        /// Creation time in monotonic milliseconds.
        u64,
    ),
    /// Monotonic milliseconds and page-specific brightness feedback.
    Brightness(
        /// Creation time in monotonic milliseconds.
        u64,
        /// Requested preset or legacy slider value, possibly awaiting shutdown completion.
        Brightness,
    ),
}

impl Popup {
    /// Returns feedback creation time in monotonic milliseconds, not first displayed time.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::popup::Popup;
    /// let feedback = Popup::Fps(45);
    /// assert_eq!(feedback.start_time(), 45, "mode changed at 45 ms");
    /// ```
    #[inline]
    #[must_use = "Use the original feedback creation time"]
    pub const fn start_time(&self) -> u64 {
        match *self {
            Self::Warnings(created, _)
            | Self::Reset(created)
            | Self::Fps(created)
            | Self::BoostUnit(created)
            | Self::View(created)
            | Self::Brightness(created, _) => created,
        }
    }

    /// Return whether `now_ms` is before creation or at or beyond nominal expiry.
    ///
    /// Off feedback lasts 2,000 ms, other brightness and view feedback 1,500 ms,
    /// and other popups 3,000 ms. Pending warning commands or the backlight
    /// completion gate may keep feedback visible beyond this nominal duration.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::backlight::Brightness;
    /// use dashboard_core::popup::Popup;
    /// let off = Popup::Brightness(100, Brightness::Off);
    /// assert!(off.is_expired_at(99), "reversed clock");
    /// assert!(!off.is_expired_at(2099), "shutdown message still current");
    /// assert!(off.is_expired_at(2100), "nominal deadline only");
    /// ```
    #[inline]
    #[must_use = "Check nominal expiry before retaining feedback"]
    pub fn is_expired_at(
        &self,
        now_ms: u64,
    ) -> bool {
        let duration = match *self {
            Self::Brightness(_, Brightness::Off) => 2000,
            Self::Brightness(..) | Self::View(_) => POPUP_DURATION_SHORT_MS,
            Self::Reset(_) | Self::Warnings(..) | Self::Fps(_) | Self::BoostUnit(_) => POPUP_DURATION_MS,
        };
        // Invalid time cannot keep feedback covering a warning indefinitely.
        now_ms.checked_sub(self.start_time()).is_none_or(|age| age >= duration)
    }
}
