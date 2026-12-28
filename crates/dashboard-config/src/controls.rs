//! Compact physical control bindings and their independent validation.
//!
//! # Examples
//!
//! ```
//! use dashboard_config::{ControlMap, validate_controls};
//! assert_eq!(
//!     validate_controls(&ControlMap::default()),
//!     Ok(()),
//!     "all onboard routes"
//! );
//! ```
use core::fmt::{self, Debug, Formatter};

use serde::{Deserialize, Serialize};

/// Stable three-screen control-map order; dashboard view selection is a separate state.
///
/// # Examples
///
/// ```
/// use dashboard_config::controls::ControlPage;
/// assert_eq!(ControlPage::default(), ControlPage::Dashboard, "boot page");
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ControlPage {
    #[default]
    /// Configured widget views and warning presentation.
    Dashboard,
    /// Diagnostic measurements and brightness controls.
    Debug,
    /// Bounded runtime event history.
    Logs,
}
impl ControlPage {
    /// Complete order used by binding arrays and cyclic navigation.
    pub const ALL: [Self; 3] = [Self::Dashboard, Self::Debug, Self::Logs];

    /// Return the fixed screen name used by controls/editor diagnostics.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::controls::ControlPage;
    /// assert_eq!(ControlPage::Debug.label(), "Debug", "diagnostic page");
    /// ```
    #[inline]
    #[must_use = "use the display name for this screen"]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Dashboard => "Dashboard",
            Self::Debug => "Debug",
            Self::Logs => "Logs",
        }
    }

    /// Return the index in the three-element screen-binding array.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::controls::ControlPage;
    /// assert_eq!(ControlPage::Logs.index(), 2, "third binding set");
    /// ```
    #[inline]
    #[must_use = "index the screen bindings with this position"]
    pub const fn index(self) -> usize {
        match self {
            Self::Dashboard => 0,
            Self::Debug => 1,
            Self::Logs => 2,
        }
    }

    /// Return the next screen, wrapping Logs to Dashboard.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::controls::ControlPage;
    /// assert_eq!(
    ///     ControlPage::Logs.next(),
    ///     ControlPage::Dashboard,
    ///     "forward wrap"
    /// );
    /// ```
    #[inline]
    #[must_use = "apply the returned destination to advance"]
    pub const fn next(self) -> Self {
        match self {
            Self::Dashboard => Self::Debug,
            Self::Debug => Self::Logs,
            Self::Logs => Self::Dashboard,
        }
    }

    /// Return the previous screen, wrapping Dashboard to Logs.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::controls::ControlPage;
    /// assert_eq!(
    ///     ControlPage::Dashboard.previous(),
    ///     ControlPage::Logs,
    ///     "reverse wrap"
    /// );
    /// ```
    #[inline]
    #[must_use = "apply the returned destination to go back"]
    pub const fn previous(self) -> Self {
        match self {
            Self::Dashboard => Self::Logs,
            Self::Debug => Self::Dashboard,
            Self::Logs => Self::Debug,
        }
    }

    /// Return the next screen; retained compatibility name for the three-screen cycle.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::controls::ControlPage;
    /// assert_eq!(
    ///     ControlPage::Dashboard.toggle(),
    ///     ControlPage::Debug,
    ///     "first transition"
    /// );
    /// ```
    #[inline]
    #[must_use = "the screen cycle returns a destination without switching pages"]
    pub const fn toggle(self) -> Self { self.next() }
}

/// Physical PIM715 button identity, preserved across screen mounting changes.
///
/// # Examples
///
/// ```
/// use dashboard_config::controls::ButtonId;
/// assert_eq!(
///     ButtonId::ALL.map(ButtonId::label),
///     ["A", "B", "X", "Y"],
///     "board order"
/// );
/// ```
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ButtonId {
    /// Board A button; index zero.
    #[serde(rename = "A")]
    AGp12,
    /// Board B button; index one.
    #[serde(rename = "B")]
    BGp13,
    /// Board X button; index two.
    #[serde(rename = "X")]
    XGp14,
    /// Board Y button; its two-second recovery hold is not remappable.
    #[serde(rename = "Y")]
    YGp15,
}
impl ButtonId {
    /// Stable physical-button array order.
    pub const ALL: [Self; 4] = [Self::AGp12, Self::BGp13, Self::XGp14, Self::YGp15];

    /// Return the printed physical button label.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::controls::ButtonId;
    /// assert_eq!(ButtonId::YGp15.label(), "Y", "protected button marking");
    /// ```
    #[inline]
    #[must_use = "display the original board marking"]
    pub const fn label(self) -> &'static str {
        match self {
            Self::AGp12 => "A",
            Self::BGp13 => "B",
            Self::XGp14 => "X",
            Self::YGp15 => "Y",
        }
    }

    /// Return the zero-based index in four-element button-binding arrays.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::controls::ButtonId;
    /// assert_eq!(ButtonId::XGp14.index(), 2, "third onboard button");
    /// ```
    #[inline]
    #[must_use = "index the onboard button bindings with this position"]
    pub const fn index(self) -> usize {
        match self {
            Self::AGp12 => 0,
            Self::BGp13 => 1,
            Self::XGp14 => 2,
            Self::YGp15 => 3,
        }
    }
}

impl Debug for ButtonId {
    /// Writes the stable board label to `f`, preserving historical diagnostics.
    ///
    /// # Errors
    /// Returns an error when the formatting sink refuses the label.
    ///
    /// The board label, fuel spelling and unpublished progress summaries are checked in
    /// [`diagnostic_identifiers_and_decoder_progress_remain_visible`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/src/lib.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut Formatter<'_>,
    ) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// Closed semantic input actions; screen compatibility is validated independently of gesture timing.
///
/// # Examples
///
/// ```
/// use dashboard_config::controls::{ControlAction, ControlPage};
/// assert_eq!(
///     ControlAction::Dashboard.destination(ControlPage::Debug),
///     Some(ControlPage::Dashboard),
///     "explicit return"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ControlAction {
    /// No remappable action; reserved Y recovery still operates.
    None,
    /// Move forward through Dashboard, Debug and Logs.
    NextScreen,
    /// Move backward through the screen cycle.
    PreviousScreen,
    /// Select Dashboard while retaining its selected view.
    Dashboard,
    /// Select Debug.
    Debug,
    /// Select Logs.
    Logs,
    /// Select the next configured Dashboard view with wrapping.
    NextView,
    /// Select the previous configured Dashboard view with wrapping.
    PreviousView,
    /// Toggle the physical-following boost bar/PSI mode; fixed unit choices stay fixed.
    ToggleBoostUnits,
    /// Cycle Dashboard FPS header presentation.
    CycleFps,
    /// Request statistics/history reset through runtime acknowledgment handling.
    ResetStatistics,
    /// Cycle Dashboard Full, Dim and Off, respecting completed shutdown feedback/clear frames.
    CycleBrightness,
    /// Toggle Debug backlight state.
    ToggleBacklight,
    /// Increase Debug brightness by the runtime step.
    BrightnessUp,
    /// Decrease Debug brightness by the runtime step.
    BrightnessDown,
    /// Move toward older Logs entries.
    ScrollOlder,
    /// Move toward newer Logs entries.
    ScrollNewer,
    /// Resume live Logs following.
    LogsLive,
    /// Acknowledge/snooze eligible warnings according to their configured runtime policy.
    AcknowledgeWarnings,
}
impl ControlAction {
    /// Stable explicit catalogue; never derive serialization from a menu index.
    pub const ALL: [Self; 19] = [
        Self::None,
        Self::NextScreen,
        Self::PreviousScreen,
        Self::Dashboard,
        Self::Debug,
        Self::Logs,
        Self::NextView,
        Self::PreviousView,
        Self::ToggleBoostUnits,
        Self::CycleFps,
        Self::ResetStatistics,
        Self::CycleBrightness,
        Self::ToggleBacklight,
        Self::BrightnessUp,
        Self::BrightnessDown,
        Self::ScrollOlder,
        Self::ScrollNewer,
        Self::LogsLive,
        Self::AcknowledgeWarnings,
    ];

    /// Return the fixed action-picker label.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::controls::ControlAction;
    /// assert_eq!(
    ///     ControlAction::NextView.label(),
    ///     "Next view",
    ///     "editor wording"
    /// );
    /// ```
    #[inline]
    #[must_use = "use the action label in the binding editor"]
    pub const fn label(self) -> &'static str {
        match self {
            Self::None => "No action",
            Self::NextScreen => "Next screen",
            Self::PreviousScreen => "Previous screen",
            Self::Dashboard => "Go to Dashboard",
            Self::Debug => "Go to Debug",
            Self::Logs => "Go to Logs",
            Self::NextView => "Next view",
            Self::PreviousView => "Previous view",
            Self::ToggleBoostUnits => "Toggle bar / PSI",
            Self::CycleFps => "Cycle FPS display",
            Self::ResetStatistics => "Reset statistics",
            Self::CycleBrightness => "Cycle brightness",
            Self::ToggleBacklight => "Toggle backlight",
            Self::BrightnessUp => "Brightness up",
            Self::BrightnessDown => "Brightness down",
            Self::ScrollOlder => "Older logs",
            Self::ScrollNewer => "Newer logs",
            Self::LogsLive => "Return to live logs",
            Self::AcknowledgeWarnings => "Acknowledge warnings",
        }
    }

    /// Return whether this action is compatible with `page`; does not check reachability.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::controls::{ControlAction, ControlPage};
    /// assert!(
    ///     ControlAction::ScrollOlder.allowed_on(ControlPage::Logs),
    ///     "history navigation"
    /// );
    /// assert!(
    ///     !ControlAction::ScrollOlder.allowed_on(ControlPage::Dashboard),
    ///     "not a dashboard command"
    /// );
    /// ```
    #[inline]
    #[must_use = "reject actions incompatible with the screen"]
    pub const fn allowed_on(
        self,
        page: ControlPage,
    ) -> bool {
        match self {
            Self::None | Self::NextScreen | Self::PreviousScreen | Self::Dashboard | Self::Debug | Self::Logs => true,
            Self::NextView
            | Self::PreviousView
            | Self::ToggleBoostUnits
            | Self::CycleFps
            | Self::AcknowledgeWarnings
            | Self::ResetStatistics
            | Self::CycleBrightness => matches!(page, ControlPage::Dashboard),
            Self::ToggleBacklight | Self::BrightnessUp | Self::BrightnessDown => matches!(page, ControlPage::Debug),
            Self::ScrollOlder | Self::ScrollNewer | Self::LogsLive => matches!(page, ControlPage::Logs),
        }
    }

    /// Return the screen reached from `page` by a navigation action, else `None`.
    /// Pure mapping only; execution and recovery brightness policy are separate.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::controls::{ControlAction, ControlPage};
    /// assert_eq!(
    ///     ControlAction::NextScreen.destination(ControlPage::Debug),
    ///     Some(ControlPage::Logs),
    ///     "screen switch"
    /// );
    /// assert_eq!(
    ///     ControlAction::NextView.destination(ControlPage::Dashboard),
    ///     None,
    ///     "view changes stay on screen"
    /// );
    /// ```
    #[inline]
    #[must_use = "apply the destination only for a screen transition"]
    pub const fn destination(
        self,
        page: ControlPage,
    ) -> Option<ControlPage> {
        match self {
            Self::NextScreen => Some(page.next()),
            Self::PreviousScreen => Some(page.previous()),
            Self::Dashboard => Some(ControlPage::Dashboard),
            Self::Debug => Some(ControlPage::Debug),
            Self::Logs => Some(ControlPage::Logs),
            Self::None
            | Self::NextView
            | Self::PreviousView
            | Self::ToggleBoostUnits
            | Self::CycleFps
            | Self::ResetStatistics
            | Self::CycleBrightness
            | Self::ToggleBacklight
            | Self::BrightnessUp
            | Self::BrightnessDown
            | Self::ScrollOlder
            | Self::ScrollNewer
            | Self::LogsLive
            | Self::AcknowledgeWarnings => None,
        }
    }
}

/// Meaning of encoder rotation; direction/detent filtering is handled by runtime input adapters.
///
/// # Examples
///
/// ```
/// use dashboard_config::controls::{ControlPage, RotationAction};
/// assert!(
///     !RotationAction::Brightness.allowed_on(ControlPage::Logs),
///     "brightness is a debug control"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RotationAction {
    /// Ignore encoder rotation on this screen.
    None,
    /// Select Dashboard views.
    Views,
    /// Adjust Debug brightness.
    Brightness,
    /// Scroll Logs.
    Logs,
}
impl RotationAction {
    /// Complete stable rotation-action picker order.
    pub const ALL: [Self; 4] = [Self::None, Self::Views, Self::Brightness, Self::Logs];

    /// Return the fixed human-readable rotation-action label.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::controls::RotationAction;
    /// assert_eq!(
    ///     RotationAction::Views.label(),
    ///     "Select views",
    ///     "editor description"
    /// );
    /// ```
    #[inline]
    #[must_use = "use this label for the rotation choice"]
    pub const fn label(self) -> &'static str {
        match self {
            Self::None => "No action",
            Self::Views => "Select views",
            Self::Brightness => "Adjust brightness",
            Self::Logs => "Scroll logs",
        }
    }

    /// Return whether this rotation action is compatible with `page`.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::controls::{ControlPage, RotationAction};
    /// assert!(
    ///     RotationAction::Views.allowed_on(ControlPage::Dashboard),
    ///     "select a view"
    /// );
    /// assert!(
    ///     !RotationAction::Views.allowed_on(ControlPage::Debug),
    ///     "no views on Debug"
    /// );
    /// ```
    #[inline]
    #[must_use = "reject rotation modes incompatible with the screen"]
    pub const fn allowed_on(
        self,
        page: ControlPage,
    ) -> bool {
        match self {
            Self::None => true,
            Self::Views => matches!(page, ControlPage::Dashboard),
            Self::Brightness => matches!(page, ControlPage::Debug),
            Self::Logs => matches!(page, ControlPage::Logs),
        }
    }
}

/// Tap/hold actions for one physical button; runtime suppresses tap after a fired hold.
///
/// # Examples
///
/// ```
/// use dashboard_config::controls::{ButtonBinding, ControlAction, ControlMap};
/// let [dashboard, _, _] = ControlMap::default().screens;
/// let [_, _, _, recovery]: [ButtonBinding; 4] = dashboard.buttons;
/// assert_eq!(
///     recovery.hold,
///     ControlAction::None,
///     "Y hold remains reserved"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ButtonBinding {
    /// Short-press action.
    pub tap: ControlAction,
    /// Remappable hold action; Y must remain `None` for reserved recovery.
    pub hold: ControlAction,
}
/// Binding set for one screen, independent of panel mounting.
///
/// # Examples
///
/// ```
/// use dashboard_config::controls::{ControlMap, RotationAction, ScreenBindings};
/// let [dashboard, _, _]: [ScreenBindings; 3] = ControlMap::default().screens;
/// assert_eq!(
///     dashboard.encoder_rotation,
///     RotationAction::Views,
///     "dashboard encoder mapping"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScreenBindings {
    /// A/B/X/Y physical button order.
    pub buttons: [ButtonBinding; 4],
    /// Encoder detent meaning.
    pub encoder_rotation: RotationAction,
    /// Encoder click action; cannot be required for onboard-only navigation.
    pub encoder_click: ControlAction,
}
/// Complete input map; admission ensures every screen and view navigation remain reachable onboard.
///
/// # Examples
///
/// ```
/// use dashboard_config::controls::ControlMap;
/// assert_eq!(
///     ControlMap::default().hold_ms,
///     800,
///     "default remappable hold duration"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlMap {
    /// Remappable hold threshold in milliseconds, 400..=1,500; Y recovery stays two seconds.
    pub hold_ms: u16,
    /// Dashboard/Debug/Logs binding order.
    pub screens: [ScreenBindings; 3],
}
impl Default for ControlMap {
    /// Return 800 ms holds and the complete default onboard/encoder map with reserved Y recovery.
    ///
    /// The default 800 ms hold and every gesture are checked in
    /// [`defaults_match_reviewed_onboard_and_encoder_table`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/controls.rs).
    #[inline]
    fn default() -> Self {
        use ControlAction::{
            BrightnessDown,
            BrightnessUp,
            CycleBrightness,
            CycleFps,
            LogsLive,
            NextScreen,
            NextView,
            None,
            PreviousView,
            ResetStatistics,
            ScrollNewer,
            ScrollOlder,
            ToggleBacklight,
            ToggleBoostUnits,
        };
        /// Return a physical binding from `tap` and `hold` without compatibility validation.
        const fn binding(
            tap: ControlAction,
            hold: ControlAction,
        ) -> ButtonBinding {
            ButtonBinding { tap, hold }
        }
        Self {
            hold_ms: 800,
            screens: [
                ScreenBindings {
                    buttons: [
                        binding(ToggleBoostUnits, PreviousView),
                        binding(ResetStatistics, NextView),
                        binding(CycleFps, CycleBrightness),
                        binding(NextScreen, None),
                    ],
                    encoder_rotation: RotationAction::Views,
                    encoder_click: CycleBrightness,
                },
                ScreenBindings {
                    buttons: [
                        binding(None, BrightnessDown),
                        binding(None, BrightnessUp),
                        binding(None, ToggleBacklight),
                        binding(NextScreen, None),
                    ],
                    encoder_rotation: RotationAction::Brightness,
                    encoder_click: ToggleBacklight,
                },
                ScreenBindings {
                    buttons: [
                        binding(None, ScrollOlder),
                        binding(None, ScrollNewer),
                        binding(None, LogsLive),
                        binding(NextScreen, None),
                    ],
                    encoder_rotation: RotationAction::Logs,
                    encoder_click: None,
                },
            ],
        }
    }
}

/// Specific control-map admission failure with enough coordinates for editor repair.
///
/// # Examples
///
/// ```
/// use dashboard_config::controls::{ControlError, ControlMap, validate_controls};
/// let map = ControlMap {
///     hold_ms: 399,
///     ..ControlMap::default()
/// };
/// assert_eq!(
///     validate_controls(&map),
///     Err(ControlError::HoldDuration),
///     "below 400 milliseconds"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlError {
    /// Hold threshold lies outside 400..=1,500 ms.
    HoldDuration,
    /// Attempt to remap the reserved Y hold.
    ReservedRecovery {
        /// Screen carrying the prohibited mapping.
        page: ControlPage,
    },
    /// Physical button action is incompatible with its screen.
    IncompatibleButton {
        /// Screen containing the binding.
        page: ControlPage,
        /// Physical board button.
        button: ButtonId,
        /// `true` selects hold; `false` selects tap.
        hold: bool,
    },
    /// Encoder click action is incompatible with its screen.
    IncompatibleEncoderClick {
        /// Screen containing the click binding.
        page: ControlPage,
    },
    /// Encoder rotation action is incompatible with its screen.
    IncompatibleEncoderRotation {
        /// Screen containing the rotation binding.
        page: ControlPage,
    },
    /// No onboard-button path reaches a screen from Dashboard.
    UnreachableScreen {
        /// Unreachable destination; encoder routes do not satisfy onboard reachability.
        page: ControlPage,
    },
    /// Dashboard has no onboard tap/hold selecting next or previous view.
    MissingViewNavigation,
}

pub use self::validation::*;

/// Shared controls admission for first-error callers and the full diagnostic visitor.
mod validation {
    use core::ops::ControlFlow;

    use super::{ButtonId, ControlAction, ControlError, ControlMap, ControlPage};

    /// Return success for valid `map`, else the first timing/binding/reachability failure.
    /// No state changes or input events occur; ordering matches the internal multi-error visitor.
    ///
    /// # Errors
    /// Returns the first timing, binding or navigation error in traversal order.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::controls::{ControlError, ControlMap, validate_controls};
    /// let mut map = ControlMap::default();
    /// assert_eq!(
    ///     validate_controls(&map),
    ///     Ok(()),
    ///     "all default routes reachable"
    /// );
    /// map.hold_ms = 1501;
    /// assert_eq!(
    ///     validate_controls(&map),
    ///     Err(ControlError::HoldDuration),
    ///     "above 1500 ms"
    /// );
    /// ```
    #[inline]
    pub fn validate_controls(map: &ControlMap) -> Result<(), ControlError> {
        match map.visit_controls(ControlFlow::Break) {
            ControlFlow::Break(error) => Err(error),
            ControlFlow::Continue(()) => Ok(()),
        }
    }

    impl ControlMap {
        /// Traverse this map, reporting independent errors through `emit` until it requests break.
        ///
        /// Returns `Continue(())` after all checks. Reachability uses onboard buttons plus
        /// immutable recovery edges, deliberately excluding the optional encoder. Three bounded
        /// graph passes cover all screens; view navigation must be assigned on Dashboard itself.
        ///
        /// A missing onboard view route is rejected in
        /// [`onboard_routes_and_wrapped_view_fallback_are_required`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/controls.rs).
        pub(crate) fn visit_controls<Stop, Emit>(
            &self,
            mut emit: Emit,
        ) -> ControlFlow<Stop>
        where
            Emit: FnMut(ControlError) -> ControlFlow<Stop>,
        {
            if !(400..=1500).contains(&self.hold_ms) {
                emit(ControlError::HoldDuration)?;
            }
            for (page, screen) in ControlPage::ALL.into_iter().zip(&self.screens) {
                let [_, _, _, recovery] = screen.buttons;
                if recovery.hold != ControlAction::None {
                    emit(ControlError::ReservedRecovery { page })?;
                }
                for (button, binding) in ButtonId::ALL.into_iter().zip(screen.buttons) {
                    for (action, hold) in [(binding.tap, false), (binding.hold, true)] {
                        if !action.allowed_on(page) {
                            emit(ControlError::IncompatibleButton { page, button, hold })?;
                        }
                    }
                }
                if !screen.encoder_click.allowed_on(page) {
                    emit(ControlError::IncompatibleEncoderClick { page })?;
                }
                if !screen.encoder_rotation.allowed_on(page) {
                    emit(ControlError::IncompatibleEncoderRotation { page })?;
                }
            }
            // Every page has an immutable Y recovery edge back to Dashboard.
            let mut edges = [1_u8 << ControlPage::Dashboard.index(); 3];
            for ((page, screen), edge) in ControlPage::ALL.into_iter().zip(&self.screens).zip(&mut edges) {
                for binding in screen.buttons {
                    for action in [binding.tap, binding.hold] {
                        if let Some(destination) = action.destination(page) {
                            *edge |= 1 << destination.index();
                        }
                    }
                }
            }
            let mut reachable = 1_u8 << ControlPage::Dashboard.index();
            for _ in ControlPage::ALL {
                for (page, edge) in ControlPage::ALL.into_iter().zip(edges) {
                    if reachable & (1 << page.index()) != 0 {
                        reachable |= edge;
                    }
                }
            }
            for page in ControlPage::ALL {
                if reachable & (1 << page.index()) == 0 {
                    emit(ControlError::UnreachableScreen { page })?;
                }
            }
            let [dashboard, _, _] = self.screens;
            if !dashboard.buttons.iter().any(|binding| {
                [binding.tap, binding.hold]
                    .iter()
                    .any(|action| matches!(action, ControlAction::NextView | ControlAction::PreviousView))
            }) {
                emit(ControlError::MissingViewNavigation)?;
            }
            ControlFlow::Continue(())
        }
    }
}
