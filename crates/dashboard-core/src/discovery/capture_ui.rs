//! Bounded capture controls. Effects carry non-reused identities; firmware owns bytes and I/O.
//!
//! # Examples
//!
//! ```rust
//! use dashboard_core::discovery::capture_ui::{
//!     Action,
//!     CaptureUi,
//!     Completion,
//!     Context,
//!     Input,
//!     SaveAvailability,
//!     Screen,
//!     Slot,
//! };
//! let mut ui = CaptureUi::new();
//! let context = Context {
//!     save: SaveAvailability::Ready,
//!     revision: 7,
//! };
//! assert_eq!(
//!     ui.input(Input::XHold, 0, context),
//!     Some(Action::Refresh { id: 1 }),
//!     "load the directory"
//! );
//! assert!(
//!     ui.complete(1, Completion::listed([Slot::Empty; 4], [None; 4])),
//!     "matching directory reply"
//! );
//! assert_eq!(ui.screen(), Screen::Slots, "display the refreshed slots");
//! assert_eq!(ui.input(Input::Back, 1, context), None, "no write on exit");
//! assert_eq!(ui.screen(), Screen::Live, "return to discovery");
//! ```
use core::{fmt, iter};

use super::capture_store::{CopyIssue, SLOT_COUNT, SlotInfo};
use super::names::SavedIdentity;
use crate::input_model::BUTTON_HOLD_MS;

/// Raw X hold duration in milliseconds, shared with the hardware input contract.
pub const HOLD_MS: u64 = BUTTON_HOLD_MS;
/// Milliseconds before an outstanding operation times out, including hidden work. I/O continues.
pub const OPERATION_TIMEOUT_MS: u64 = 30_000;
/// Milliseconds before overwrite/reset intent expires without I/O or a new storage fault.
pub const CONFIRM_TIMEOUT_MS: u64 = 10_000;
/// The UI issues nonzero operation IDs. Its private counter starts at zero
/// and checked increment rejects exhaustion. A reply still needs a matching fence.
pub use core::primitive::u32 as RequestId;

/// User-visible admission state of both journal copies for one capture slot.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::discovery::capture_ui::{
///     Action,
///     CaptureUi,
///     Completion,
///     Context,
///     Input,
///     SaveAvailability,
///     Screen,
///     Slot,
/// };
/// let mut ui = CaptureUi::new();
/// let context = Context {
///     save: SaveAvailability::Ready,
///     revision: 7,
/// };
/// assert_eq!(
///     ui.input(Input::XHold, 0, context),
///     Some(Action::Refresh { id: 1 }),
///     "load the directory"
/// );
/// assert!(
///     ui.complete(
///         1,
///         Completion::listed(
///             [Slot::SavedBlocked {
///                 generation: u64::MAX
///             }; 4],
///             [None; 4]
///         )
///     ),
///     "matching directory reply"
/// );
/// assert_eq!(
///     ui.input(Input::XShort, 1, context),
///     None,
///     "no automatic erase"
/// );
/// assert_eq!(
///     ui.screen(),
///     Screen::ConfirmReset,
///     "replacement requires explicit reset"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    /// Directory has not yet been read.
    Unknown,
    /// Both journal copies are erased.
    Empty,
    /// Readable capture that can be replaced after explicit confirmation.
    Saved {
        /// Selected nonzero journal generation.
        generation: u64,
    },
    /// A readable copy exists, but replacement requires destructive reset.
    SavedBlocked {
        /// Readable generation; may be exhausted or accompanied by an unsupported copy.
        generation: u64,
    },
    /// No readable selected copy and at least one nonempty invalid copy.
    Corrupt,
    /// Unsupported schema prevents interpretation and ordinary replacement.
    Unsupported,
    /// Storage/directory state cannot currently be read.
    Unavailable,
}

impl Slot {
    /// Returns whether an admitted directory entry signals a storage or replacement fault.
    /// Unknown is the initial state before a directory has been read.
    ///
    /// ```
    /// use dashboard_core::discovery::capture_ui::Slot;
    /// assert!(!Slot::Empty.storage_fault(), "erased");
    /// assert!(
    ///     Slot::SavedBlocked { generation: 1 }.storage_fault(),
    ///     "reset required"
    /// );
    /// ```
    #[inline]
    #[must_use = "Report damage even if directory navigation was canceled."]
    pub const fn storage_fault(self) -> bool {
        match self {
            Self::Corrupt | Self::Unsupported | Self::Unavailable | Self::SavedBlocked { generation: _ } => true,
            Self::Empty | Self::Unknown | Self::Saved { generation: _ } => false,
        }
    }
}

/// Returns the readable slot class for `generation`; `replacement_blocked` or maximum
/// generation requires reset before replacement. This projection does not validate generation zero.
///
/// The final nonzero generation remains readable and requires explicit reset.
/// See [`final_generation_save_stays_readable_and_requires_reset_without_refresh`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/probe_capture_ui.rs).
const fn readable_slot(
    generation: u64,
    replacement_blocked: bool,
) -> Slot {
    if replacement_blocked || generation == u64::MAX {
        Slot::SavedBlocked { generation }
    } else {
        Slot::Saved { generation }
    }
}

/// Preserve both-copy admission status when projecting a journal directory.
///
/// Do not reduce `SlotInfo` to its selected capture before this decision.
/// Returns UI state from `info`, retaining unsupported-copy protection even with a
/// selected readable capture. With no selected copy, unsupported takes precedence
/// over all-empty, then corrupt. Performs no journal I/O.
///
/// # Examples
///
/// A fully erased backup slot projects to empty.
#[doc = super::capture_store::journal_example!(r#"use dashboard_core::discovery::capture_ui::{Slot, slot_from_journal};
let mut image = capture_store::JournalImage::from(&ERASED);
let reply = poll(capture_store::inspect_slot(&mut image, 2));
let state = reply.map(|result| result.map(|info| slot_from_journal(&info)));
assert_eq!(
    state,
    Poll::Ready(Ok(Slot::Empty)),
    "both journal copies read erased"
);"#)]
#[inline]
#[must_use = "Use both copies to determine readability and replacement policy."]
pub fn slot_from_journal(info: &SlotInfo) -> Slot {
    let unsupported = info
        .copies()
        .iter()
        .any(|state| matches!(state, &Err(CopyIssue::UnsupportedSchema(_))));
    info.selected().map_or_else(
        || {
            if unsupported {
                Slot::Unsupported
            } else if info.copies().iter().all(|state| *state == Err(CopyIssue::Empty)) {
                Slot::Empty
            } else {
                Slot::Corrupt
            }
        },
        |selected| readable_slot(selected.generation, unsupported),
    )
}
/// Producer's current ability to freeze live evidence for saving.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::discovery::capture_ui::{
///     Action,
///     CaptureUi,
///     Completion,
///     Context,
///     Input,
///     SaveAvailability,
///     Screen,
///     Slot,
///     UiError,
/// };
/// let mut ui = CaptureUi::new();
/// let context = Context {
///     save: SaveAvailability::NoPeer,
///     revision: 7,
/// };
/// assert_eq!(
///     ui.input(Input::XHold, 0, context),
///     Some(Action::Refresh { id: 1 }),
///     "refresh still works"
/// );
/// assert!(
///     ui.complete(1, Completion::listed([Slot::Empty; 4], [None; 4])),
///     "empty directory"
/// );
/// assert_eq!(
///     ui.input(Input::XShort, 1, context),
///     None,
///     "no capture available"
/// );
/// assert_eq!(
///     ui.screen(),
///     Screen::Error(UiError::NoPeer),
///     "explain unavailable save"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveAvailability {
    /// Stable selected-peer evidence can be frozen now.
    Ready,
    /// No selected peer can supply capture identity.
    NoPeer,
    /// Live owner is transitioning or otherwise cannot freeze evidence.
    Busy,
}
/// Live-source snapshot used to bind save and confirmation to a discovery generation.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::discovery::capture_ui::{
///     Action,
///     CaptureUi,
///     Completion,
///     Context,
///     Input,
///     SaveAvailability,
///     Slot,
/// };
/// let mut ui = CaptureUi::new();
/// let context = Context {
///     save: SaveAvailability::Ready,
///     revision: 7,
/// };
/// assert_eq!(
///     ui.input(Input::XHold, 0, context),
///     Some(Action::Refresh { id: 1 }),
///     "load the directory"
/// );
/// assert!(
///     ui.complete(1, Completion::listed([Slot::Empty; 4], [None; 4])),
///     "matching directory reply"
/// );
/// let save = ui.input(Input::XShort, 1, context);
/// assert_eq!(
///     save,
///     Some(Action::Save {
///         id: 2,
///         slot: 0,
///         revision: 7,
///         overwrite: false
///     }),
///     "freeze the displayed revision"
/// );
/// ```
#[derive(Clone, Copy, Debug)]
pub struct Context {
    /// Current producer permission to freeze a live capture.
    pub save: SaveAvailability,
    /// Discovery revision that the save must use; rechecked after overwrite confirmation.
    pub revision: u32,
}
/// Capture UI inputs; use either debounced semantic X events or raw replay X edges.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::discovery::capture_ui::{
///     Action,
///     CaptureUi,
///     Context,
///     Input,
///     SaveAvailability,
/// };
/// let mut ui = CaptureUi::new();
/// let context = Context {
///     save: SaveAvailability::Ready,
///     revision: 7,
/// };
/// assert_eq!(
///     ui.input(Input::XShort, 0, context),
///     Some(Action::LiveDetails),
///     "short X requests details"
/// );
/// assert_eq!(
///     ui.input(Input::XHold, 1, context),
///     Some(Action::Refresh { id: 1 }),
///     "long X requests slots"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    /// Hardware should send semantic events after producer-side debounce.
    XShort,
    /// Debounced completed X hold; requests a slot-directory refresh.
    XHold,
    /// Raw model/replay events; do not mix these with semantic events.
    XDown,
    /// Raw X release; emits short action only if no hold was recognized.
    XUp,
    /// Wrap slot/page selection without issuing I/O.
    Turn(
        /// Signed normalized encoder steps.
        i16,
    ),
    /// Load selected readable slot or accept the current overwrite/reset confirmation.
    Click,
    /// Leave the current screen, hiding any pending operation without cancelling it.
    Back,
    /// Return to live state and request outer recovery, retaining pending I/O fencing.
    Recover,
}
/// Mutually exclusive storage operations tracked by the UI fence.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::discovery::capture_ui::{
///     Action,
///     CaptureUi,
///     Context,
///     Input,
///     Operation,
///     SaveAvailability,
///     Screen,
/// };
/// let mut ui = CaptureUi::new();
/// let context = Context {
///     save: SaveAvailability::Ready,
///     revision: 7,
/// };
/// assert_eq!(
///     ui.input(Input::XHold, 0, context),
///     Some(Action::Refresh { id: 1 }),
///     "one refresh"
/// );
/// assert_eq!(
///     ui.screen(),
///     Screen::Busy(Operation::Refresh),
///     "display the pending operation"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    /// Read all four slot directory entries.
    Refresh,
    /// Load selected frozen capture for browsing.
    Load,
    /// Freeze live evidence and journal it to the selected slot.
    Save,
    /// Explicitly erase/reset the selected slot's two-copy journal.
    Reset,
}
/// Bounded admission/operation feedback; each outcome preserves any pending I/O fence.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::discovery::capture_ui::{
///     Action,
///     CaptureUi,
///     Completion,
///     Context,
///     Input,
///     SaveAvailability,
///     Screen,
///     UiError,
/// };
/// let mut ui = CaptureUi::new();
/// let context = Context {
///     save: SaveAvailability::Ready,
///     revision: 7,
/// };
/// assert_eq!(
///     ui.input(Input::XHold, 0, context),
///     Some(Action::Refresh { id: 1 }),
///     "directory request"
/// );
/// assert!(
///     ui.complete(1, Completion::failed(UiError::Storage)),
///     "owner finished"
/// );
/// assert_eq!(
///     ui.screen(),
///     Screen::Error(UiError::Storage),
///     "fault remains visible"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiError {
    /// Save requested without a live peer.
    NoPeer,
    /// Existing I/O or live-source state prevents starting the operation.
    Busy,
    /// Load requested for an empty slot.
    Empty,
    /// Storage owner reported an I/O failure.
    Storage,
    /// Slot contents fail admission.
    Corrupt,
    /// Slot contains an unsupported schema requiring explicit reset.
    Unsupported,
    /// Slot state has not been read or cannot be accessed.
    Unavailable,
    /// Operation deadline expired or its time reversed. I/O remains fenced until completion.
    Timeout,
    /// Overwrite/reset intent expired before any I/O; preserve slots and existing faults, then re-confirm.
    ConfirmationExpired,
    /// Confirmed slot/generation/live-source revision no longer matches.
    Changed,
    /// Raw button or confirmation timing moved backwards; no mutation is authorized.
    Clock,
    /// Request identity counter reached its maximum and cannot safely restart at zero.
    Exhausted,
}
impl UiError {
    /// Returns whether this disposition must latch red. Expected admission refusals
    /// and expiration before I/O are neutral, including during recovery.
    ///
    /// ```
    /// use dashboard_core::discovery::capture_ui::UiError;
    /// assert!(UiError::Timeout.storage_fault(), "owner deadline");
    /// assert!(!UiError::ConfirmationExpired.storage_fault(), "no I/O");
    /// ```
    #[inline]
    #[must_use = "Latch actual failures independently of navigation."]
    pub const fn storage_fault(self) -> bool {
        match self {
            Self::NoPeer | Self::Busy | Self::Empty | Self::ConfirmationExpired => false,
            Self::Storage
            | Self::Corrupt
            | Self::Unsupported
            | Self::Unavailable
            | Self::Timeout
            | Self::Changed
            | Self::Clock
            | Self::Exhausted => true,
        }
    }
}

/// Capture overlay navigation independent of the live probe screen.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::discovery::capture_ui::{
///     Action,
///     CaptureUi,
///     Completion,
///     Context,
///     Input,
///     SaveAvailability,
///     Screen,
///     Slot,
/// };
/// let mut ui = CaptureUi::new();
/// let context = Context {
///     save: SaveAvailability::Ready,
///     revision: 7,
/// };
/// assert_eq!(
///     ui.input(Input::XHold, 0, context),
///     Some(Action::Refresh { id: 1 }),
///     "load the directory"
/// );
/// assert!(
///     ui.complete(
///         1,
///         Completion::listed([Slot::Saved { generation: 2 }; 4], [None; 4])
///     ),
///     "matching directory reply"
/// );
/// assert_eq!(
///     ui.input(Input::XShort, 1, context),
///     None,
///     "await confirmation"
/// );
/// assert_eq!(ui.screen(), Screen::ConfirmOverwrite, "occupied slot");
/// assert_eq!(ui.input(Input::Back, 2, context), None, "cancel");
/// assert_eq!(ui.screen(), Screen::Slots, "directory retained");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    /// Live probe controls are shown.
    Live,
    /// Four-slot catalogue and selection are shown.
    Slots,
    /// Visible feedback for storage work still in flight.
    Busy(
        /// Operation whose progress is shown.
        Operation,
    ),
    /// Loaded frozen capture pages are shown.
    Saved,
    /// Explicit click is required to replace a readable capture.
    ConfirmOverwrite,
    /// Explicit click is required to reset protected/corrupt slot contents.
    ConfirmReset,
    /// Admission/operation feedback; does not itself cancel pending owner work.
    Error(
        /// Bounded feedback presented to the operator; confirmation expiry is not an I/O failure.
        UiError,
    ),
}
/// Effect for the firmware owner; the pure UI never performs storage or BLE operations.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::discovery::capture_ui::{
///     Action,
///     CaptureUi,
///     Context,
///     Input,
///     SaveAvailability,
/// };
/// let mut ui = CaptureUi::new();
/// let context = Context {
///     save: SaveAvailability::Ready,
///     revision: 7,
/// };
/// assert_eq!(
///     ui.input(Input::Recover, 0, context),
///     Some(Action::Recover),
///     "recovery is an explicit effect"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Request the four-slot directory.
    Refresh {
        /// Unique operation identity echoed by completion.
        id: RequestId,
    },
    /// Request a frozen capture from a readable slot.
    Load {
        /// Unique operation identity echoed by completion.
        id: RequestId,
        /// Zero-based slot index in 0..4.
        slot: u8,
    },
    /// Request a live-source freeze and journal write.
    Save {
        /// Unique operation identity echoed by completion.
        id: RequestId,
        /// Zero-based destination slot index in 0..4.
        slot: u8,
        /// Live discovery generation whose evidence must be frozen.
        revision: u32,
        /// Explicit overwrite confirmation was accepted for this operation.
        overwrite: bool,
    },
    /// Request destructive reset after explicit confirmation.
    Reset {
        /// Unique operation identity echoed by completion.
        id: RequestId,
        /// Zero-based slot index in 0..4.
        slot: u8,
    },
    /// Forward short X to the live probe's details action.
    LiveDetails,
    /// Forward protected recovery to the outer probe owner.
    Recover,
}
/// Storage operation result. A save uses one frozen identity and a refresh uses all four.
#[derive(Clone, Copy, Debug)]
enum Outcome {
    /// A refresh publishes slot zero here with three additional entries in the mailbox.
    Listed(
        /// Admission state and frozen identity of the first physical slot.
        (Slot, Option<SavedIdentity>),
    ),
    /// Capture loaded into owner-controlled immutable browse storage.
    Loaded {
        /// Number of rendered pages; zero is rejected without releasing the fence.
        pages: usize,
    },
    /// Journal write and readback completed.
    Saved {
        /// Published generation; zero is rejected, maximum makes replacement reset-only.
        generation: u64,
        /// Identity from the verified bytes, bound to the pending request's slot.
        identity: SavedIdentity,
    },
    /// Requested slot reset completed.
    Reset,
    /// Owner finished with a failure and released its I/O ownership.
    Failed(
        /// Failure to show only if the operation is still visible.
        UiError,
    ),
}

/// One storage-owner mailbox record, checked against both request identity and operation.
///
/// The outcome holds at most one slot. Only a refresh fills the remaining three
/// entries. A save binds its single identity to the pending request's destination.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::capture_ui::{Completion, UiError};
/// assert_eq!(
///     Completion::failed(UiError::Busy).error(),
///     Some(UiError::Busy),
///     "busy disposition retained"
/// );
/// assert_eq!(
///     Completion::reset().error(),
///     None,
///     "a reset carries no error"
/// );
/// ```
#[derive(Clone, Copy, Debug)]
pub struct Completion {
    /// Owner-reported disposition, independent of the UI's pending operation.
    outcome: Outcome,
    /// Physical slots one through three, present only for a directory refresh.
    remaining: Option<[(Slot, Option<SavedIdentity>); 3]>,
}

/// The mailbox must fit four entries without a second allocation for one-slot replies.
const _: () = assert!(
    size_of::<Completion>() <= size_of::<[(Slot, Option<SavedIdentity>); 4]>(),
    "the directory reply must fit four mailbox entries"
);

impl Completion {
    /// Returns a non-listing reply carrying only the operation-specific `outcome`.
    ///
    /// An empty loaded page count cannot release the pending request.
    /// See [`abandoned_results_keep_original_slot_and_reject_wrong_operation_or_empty_page_count`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/probe_capture_ui.rs).
    const fn single(outcome: Outcome) -> Self {
        Self {
            outcome,
            remaining: None,
        }
    }

    /// Returns a directory reply in physical slot order. The receiver discards
    /// `identities` paired with unreadable `slots`.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::capture_ui::{Completion, Slot};
    /// let mut reply = Completion::listed([Slot::Empty; 4], [None; 4]);
    /// assert_eq!(
    ///     reply.listing_mut(3).as_deref(),
    ///     Some(&(Slot::Empty, None)),
    ///     "last directory entry"
    /// );
    /// ```
    #[must_use = "The storage reply must be inspected or delivered to its matching owner."]
    #[inline]
    pub const fn listed(
        slots: [Slot; 4],
        identities: [Option<SavedIdentity>; 4],
    ) -> Self {
        let [first, second, third, fourth] = slots;
        let [first_id, second_id, third_id, fourth_id] = identities;
        Self {
            outcome: Outcome::Listed((first, first_id)),
            remaining: Some([(second, second_id), (third, third_id), (fourth, fourth_id)]),
        }
    }

    /// Borrows the listing entry at zero-based `slot` for in-place population.
    /// Returns `None` outside 0..4 or for any non-listing, protecting single saves.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::capture_ui::{Completion, Slot};
    /// let mut reply = Completion::listed([Slot::Unavailable; 4], [None; 4]);
    /// if let Some(entry) = reply.listing_mut(0) {
    ///     *entry = (Slot::Empty, None);
    /// }
    /// assert_eq!(
    ///     reply.listing_mut(0).as_deref(),
    ///     Some(&(Slot::Empty, None)),
    ///     "first entry updated"
    /// );
    /// assert!(reply.listing_mut(4).is_none(), "slot four is out of bounds");
    /// ```
    #[inline]
    pub fn listing_mut(
        &mut self,
        slot: usize,
    ) -> Option<&mut (Slot, Option<SavedIdentity>)> {
        let Outcome::Listed(ref mut first) = self.outcome else {
            return None;
        };
        match slot.checked_sub(1) {
            None => Some(first),
            Some(index) => self.remaining.as_mut()?.get_mut(index),
        }
    }

    /// Returns the owner failure, or `None` for an operation result still subject to admission.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::capture_ui::{Completion, UiError};
    /// assert_eq!(
    ///     Completion::failed(UiError::Changed).error(),
    ///     Some(UiError::Changed),
    ///     "stale evidence"
    /// );
    /// let success = Completion::reset();
    /// assert_eq!(success.error(), None, "reset has no error");
    /// ```
    #[must_use = "The storage reply must be inspected or delivered to its matching owner."]
    #[inline]
    pub const fn error(&self) -> Option<UiError> {
        if let Outcome::Failed(error) = self.outcome {
            Some(error)
        } else {
            None
        }
    }

    /// Returns whether a matching, admitted `self` reports a storage fault, even after
    /// navigation. A directory can succeed while an individual slot needs recovery.
    ///
    /// ```
    /// use dashboard_core::discovery::capture_ui::{Completion, Slot};
    /// let reply = Completion::listed([Slot::Corrupt; 4], [None; 4]);
    /// assert!(reply.storage_fault(), "blocked directory");
    /// ```
    #[inline]
    #[must_use = "Observe faults only after request and reply admission."]
    pub fn storage_fault(&self) -> bool {
        match self.outcome {
            Outcome::Failed(error) => error.storage_fault(),
            Outcome::Listed((slot, _)) => {
                slot.storage_fault()
                    || self
                        .remaining
                        .as_ref()
                        .is_none_or(|rows| rows.iter().any(|entry| entry.0.storage_fault()))
            }
            Outcome::Saved {
                generation,
                identity: _,
            } => generation == u64::MAX,
            Outcome::Loaded { pages: _ } | Outcome::Reset => false,
        }
    }

    /// Returns a load reply for `pages` browse pages. Zero fails receiver admission.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::capture_ui::Completion;
    /// assert!(
    ///     Completion::loaded(2).listing_mut(0).is_none(),
    ///     "loaded pages are not a directory"
    /// );
    /// ```
    #[must_use = "The storage reply must be inspected or delivered to its matching owner."]
    #[inline]
    pub const fn loaded(pages: usize) -> Self { Self::single(Outcome::Loaded { pages }) }

    /// Returns the claimed page count for a Load reply, including invalid zero,
    /// or None for any other outcome. The UI checks the returned payload separately.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::capture_ui::Completion;
    /// assert_eq!(
    ///     Completion::loaded(2).loaded_pages(),
    ///     Some(2),
    ///     "claimed count"
    /// );
    /// assert_eq!(Completion::reset().loaded_pages(), None, "no bytes to load");
    /// ```
    #[inline]
    #[must_use = "compare claimed pages with validated payload pagination"]
    pub const fn loaded_pages(&self) -> Option<usize> {
        if let Outcome::Loaded { pages } = self.outcome {
            Some(pages)
        } else {
            None
        }
    }

    /// Returns a save reply with `identity` from the verified bytes and journal
    /// `generation`. Zero fails admission and the maximum blocks ordinary replacement.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::capture_ui::Completion;
    /// use dashboard_core::discovery::names::SavedIdentity;
    /// use dashboard_core::discovery::{Payload, Peer};
    /// let peer = Peer {
    ///     address: [1; 6],
    ///     random: true,
    /// };
    /// let identity = SavedIdentity {
    ///     peer,
    ///     name: Payload::new(b"Peer"),
    /// };
    /// assert!(
    ///     Completion::saved(1, identity).listing_mut(0).is_none(),
    ///     "one saved identity"
    /// );
    /// ```
    #[must_use = "The storage reply must be inspected or delivered to its matching owner."]
    #[inline]
    pub const fn saved(
        generation: u64,
        identity: SavedIdentity,
    ) -> Self {
        Self::single(Outcome::Saved { generation, identity })
    }

    /// Returns a successful reset reply for the slot bound to the pending request.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::capture_ui::Completion;
    /// assert!(
    ///     Completion::reset().listing_mut(0).is_none(),
    ///     "reset replies have no listing"
    /// );
    /// ```
    #[must_use = "The storage reply must be inspected or delivered to its matching owner."]
    #[inline]
    pub const fn reset() -> Self { Self::single(Outcome::Reset) }

    /// Returns a failure reply carrying `error` after the owner released I/O.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::capture_ui::{Completion, UiError};
    /// assert_eq!(
    ///     Completion::failed(UiError::Storage).error(),
    ///     Some(UiError::Storage),
    ///     "storage failure retained"
    /// );
    /// ```
    #[must_use = "The storage reply must be inspected or delivered to its matching owner."]
    #[inline]
    pub const fn failed(error: UiError) -> Self { Self::single(Outcome::Failed(error)) }
}
/// Affine UI operation fence retained until a matching valid owner completion.
#[derive(Clone, Copy)]
struct Pending {
    /// Nonreused completion correlation identity.
    id: RequestId,
    /// Expected completion variant.
    operation: Operation,
    /// Selected slot at operation start, independent of later navigation.
    slot: u8,
    /// Boot-relative start time in milliseconds.
    at_ms: u64,
    /// Completion may still navigate the UI; cleared by back/recovery/timeout.
    visible: bool,
    /// Deadline already observed. Recovery acknowledges this edge without rearming it.
    timed_out: bool,
}
/// Frozen overwrite/reset intent, expiring without performing any I/O.
#[derive(Clone, Copy)]
struct Confirmation {
    /// Live-source generation at confirmation creation.
    revision: u32,
    /// Exact selected slot state, including its generation.
    slot: Slot,
    /// Boot-relative creation time in milliseconds.
    at_ms: u64,
}

/// Bounded capture UI state machine with one pending owner operation and four slots.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::discovery::capture_ui::{
///     Action,
///     CaptureUi,
///     Completion,
///     Context,
///     Input,
///     SaveAvailability,
///     Screen,
///     Slot,
/// };
/// let mut ui = CaptureUi::new();
/// let context = Context {
///     save: SaveAvailability::Ready,
///     revision: 7,
/// };
/// let request = ui.input(Input::XHold, 0, context);
/// assert_eq!(request, Some(Action::Refresh { id: 1 }), "first refresh");
/// assert_eq!(ui.input(Input::Back, 1, context), None, "hide the request");
/// assert!(
///     ui.complete(1, Completion::listed([Slot::Empty; 4], [None; 4])),
///     "late reply releases the fence"
/// );
/// assert_eq!(ui.screen(), Screen::Slots, "stay on the selected screen");
/// ```
pub struct CaptureUi {
    /// Current live/slot/browse/confirmation/error presentation.
    screen: Screen,
    /// Last directory or matching mutation result for each slot.
    slots: [Slot; 4],
    /// Frozen display identities, invalidated when corresponding evidence becomes uncertain.
    identities: [Option<SavedIdentity>; 4],
    /// Zero-based selected slot, always below four.
    selected: u8,
    /// Zero-based loaded-capture page, always below `pages`.
    page: usize,
    /// Nonzero loaded-capture page count; one before a capture loads.
    pages: usize,
    /// Last allocated request identity; zero before the first request.
    next_id: RequestId,
    /// Storage-operation fence, including hidden or timed-out work.
    pending: Option<Pending>,
    /// Current explicit overwrite/reset confirmation, if any.
    confirmation: Option<Confirmation>,
    /// Boot-relative raw X press time in milliseconds; absent outside raw press tracking.
    x_down: Option<u64>,
    /// Raw X hold already emitted, suppressing the release tap.
    x_held: bool,
}
impl Default for CaptureUi {
    /// Returns live-screen state with unknown slots and no pending operation.
    ///
    /// A completed save clears the pending field without including the saved identity in debug text.
    /// See [`save_reply_checks_identity_before_retiring_the_owner`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/capture_ui.rs).
    #[inline]
    fn default() -> Self { Self::new() }
}
impl CaptureUi {
    /// Returns live-screen state, four unknown slots, selection/page zero and no pending
    /// operation; the first allocated identity will be one. Performs no I/O.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::discovery::capture_ui::{CaptureUi, Screen};
    /// let ui = CaptureUi::new();
    /// assert_eq!(ui.screen(), Screen::Live, "no I/O on construction");
    /// assert_eq!(ui.pending(), None, "no owner work yet");
    /// ```
    #[must_use = "Use the current capture state when routing input and rendering."]
    #[inline]
    pub const fn new() -> Self {
        Self {
            screen: Screen::Live,
            slots: [Slot::Unknown; 4],
            identities: [None; 4],
            selected: 0,
            page: 0,
            pages: 1,
            next_id: 0,
            pending: None,
            confirmation: None,
            x_down: None,
            x_held: false,
        }
    }

    /// Returns `self`'s current presentation state without changing pending work.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::discovery::capture_ui::{
    ///     Action,
    ///     CaptureUi,
    ///     Context,
    ///     Input,
    ///     SaveAvailability,
    ///     Screen,
    /// };
    /// let mut ui = CaptureUi::new();
    /// let context = Context {
    ///     save: SaveAvailability::Ready,
    ///     revision: 7,
    /// };
    /// assert_eq!(
    ///     ui.input(Input::Recover, 0, context),
    ///     Some(Action::Recover),
    ///     "explicit recovery"
    /// );
    /// assert_eq!(
    ///     ui.screen(),
    ///     Screen::Live,
    ///     "recovery returns to live discovery"
    /// );
    /// ```
    #[must_use = "Use the current capture state when routing input and rendering."]
    #[inline]
    pub const fn screen(&self) -> Screen { self.screen }

    /// Returns `self`'s four slot-admission states by reference.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::discovery::capture_ui::{
    ///     Action,
    ///     CaptureUi,
    ///     Completion,
    ///     Context,
    ///     Input,
    ///     SaveAvailability,
    ///     Slot,
    /// };
    /// let mut ui = CaptureUi::new();
    /// let context = Context {
    ///     save: SaveAvailability::Ready,
    ///     revision: 7,
    /// };
    /// assert_eq!(
    ///     ui.input(Input::XHold, 0, context),
    ///     Some(Action::Refresh { id: 1 }),
    ///     "load the directory"
    /// );
    /// assert!(
    ///     ui.complete(1, Completion::listed([Slot::Empty; 4], [None; 4])),
    ///     "matching directory reply"
    /// );
    /// assert_eq!(
    ///     ui.slots(),
    ///     &[Slot::Empty; 4],
    ///     "all four slots confirmed empty"
    /// );
    /// ```
    #[must_use = "Use the current capture state when routing input and rendering."]
    #[inline]
    pub const fn slots(&self) -> &[Slot; 4] { &self.slots }

    /// Returns `self`'s four optional frozen identities; absence does not imply an empty slot.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::discovery::capture_ui::{
    ///     Action,
    ///     CaptureUi,
    ///     Completion,
    ///     Context,
    ///     Input,
    ///     SaveAvailability,
    ///     Slot,
    /// };
    /// let mut ui = CaptureUi::new();
    /// let context = Context {
    ///     save: SaveAvailability::Ready,
    ///     revision: 7,
    /// };
    /// assert_eq!(
    ///     ui.input(Input::XHold, 0, context),
    ///     Some(Action::Refresh { id: 1 }),
    ///     "load the directory"
    /// );
    /// assert!(
    ///     ui.complete(
    ///         1,
    ///         Completion::listed([Slot::Saved { generation: 1 }; 4], [None; 4])
    ///     ),
    ///     "matching directory reply"
    /// );
    /// assert_eq!(ui.identities(), &[None; 4], "no label supplied");
    /// assert_eq!(
    ///     ui.slots().first(),
    ///     Some(&Slot::Saved { generation: 1 }),
    ///     "the capture still exists"
    /// );
    /// ```
    #[must_use = "Use the current capture state when routing input and rendering."]
    #[inline]
    pub const fn identities(&self) -> &[Option<SavedIdentity>; 4] { &self.identities }

    /// Returns `self`'s selected zero-based slot index in 0..4.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::discovery::capture_ui::{
    ///     Action,
    ///     CaptureUi,
    ///     Completion,
    ///     Context,
    ///     Input,
    ///     SaveAvailability,
    ///     Slot,
    /// };
    /// let mut ui = CaptureUi::new();
    /// let context = Context {
    ///     save: SaveAvailability::Ready,
    ///     revision: 7,
    /// };
    /// assert_eq!(
    ///     ui.input(Input::XHold, 0, context),
    ///     Some(Action::Refresh { id: 1 }),
    ///     "load the directory"
    /// );
    /// assert!(
    ///     ui.complete(1, Completion::listed([Slot::Empty; 4], [None; 4])),
    ///     "matching directory reply"
    /// );
    /// assert_eq!(
    ///     ui.input(Input::Turn(-1), 1, context),
    ///     None,
    ///     "navigation only"
    /// );
    /// assert_eq!(ui.selected(), 3, "wrap to the last slot");
    /// ```
    #[must_use = "Use the current capture state when routing input and rendering."]
    #[inline]
    pub const fn selected(&self) -> u8 { self.selected }

    /// Returns `self`'s zero-based loaded-capture page index.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::discovery::capture_ui::{
    ///     Action,
    ///     CaptureUi,
    ///     Completion,
    ///     Context,
    ///     Input,
    ///     SaveAvailability,
    ///     Slot,
    /// };
    /// let mut ui = CaptureUi::new();
    /// let context = Context {
    ///     save: SaveAvailability::Ready,
    ///     revision: 7,
    /// };
    /// assert_eq!(
    ///     ui.input(Input::XHold, 0, context),
    ///     Some(Action::Refresh { id: 1 }),
    ///     "load the directory"
    /// );
    /// assert!(
    ///     ui.complete(
    ///         1,
    ///         Completion::listed([Slot::Saved { generation: 1 }; 4], [None; 4])
    ///     ),
    ///     "matching directory reply"
    /// );
    /// assert_eq!(
    ///     ui.input(Input::Click, 1, context),
    ///     Some(Action::Load { id: 2, slot: 0 }),
    ///     "load first slot"
    /// );
    /// assert!(ui.complete(2, Completion::loaded(3)), "three pages");
    /// assert_eq!(ui.input(Input::Turn(-1), 2, context), None, "browse only");
    /// assert_eq!(ui.page(), 2, "previous page wraps to last");
    /// ```
    #[must_use = "Use the current capture state when routing input and rendering."]
    #[inline]
    pub const fn page(&self) -> usize { self.page }

    /// Returns `self`'s outstanding operation identity, including hidden/timed-out work,
    /// or `None` once a matching valid completion has released the fence.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::discovery::capture_ui::{
    ///     Action,
    ///     CaptureUi,
    ///     Completion,
    ///     Context,
    ///     Input,
    ///     SaveAvailability,
    ///     UiError,
    /// };
    /// let mut ui = CaptureUi::new();
    /// let context = Context {
    ///     save: SaveAvailability::Ready,
    ///     revision: 7,
    /// };
    /// assert_eq!(ui.pending(), None, "no operation yet");
    /// assert_eq!(
    ///     ui.input(Input::XHold, 0, context),
    ///     Some(Action::Refresh { id: 1 }),
    ///     "begin"
    /// );
    /// assert_eq!(ui.pending(), Some(1), "owner holds request one");
    /// assert!(
    ///     ui.complete(1, Completion::failed(UiError::Storage)),
    ///     "observer receives failure"
    /// );
    /// assert_eq!(ui.pending(), None, "release the fence");
    /// ```
    #[must_use = "Use the current capture state when routing input and rendering."]
    #[inline]
    pub fn pending(&self) -> Option<RequestId> { self.pending.map(|pending| pending.id) }

    /// Shows `error` in `self` and clears confirmation, returning unit; does not release I/O fencing.
    ///
    /// An expired overwrite prompt cannot start storage I/O.
    /// See [`confirmation_expiry_preserves_slots_and_requires_fresh_intent`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/probe_capture_ui.rs).
    const fn fail(
        &mut self,
        error: UiError,
    ) {
        self.confirmation = None;
        self.screen = Screen::Error(error);
    }

    /// Clears `self`'s cached identities affected by `pending`: all for refresh, otherwise
    /// its start-time slot. Returns unit; slot admission states are retained.
    ///
    /// A failed refresh removes all labels while a failed load clears only its original label.
    /// See [`matching_io_failure_clears_only_affected_identity_and_refresh_failure_clears_directory`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/probe_capture_ui.rs).
    fn invalidate_identity(
        &mut self,
        pending: Pending,
    ) {
        if pending.operation != Operation::Refresh
            && let Some(identity) = self.identities.get_mut(usize::from(pending.slot))
        {
            *identity = None;
        } else {
            // A refresh or a lost slot binding makes every label uncertain.
            self.identities = [None; 4];
        }
    }

    /// Starts `operation` for `self`'s selected slot at boot-relative `now_ms` milliseconds,
    /// using `context`'s live revision and `overwrite` authorization for a save.
    /// Returns an owner action after allocating a checked identity and fence; returns
    /// `None` with Busy/Exhausted feedback if work is pending or identities are exhausted.
    /// Caller validates operation-specific availability/confirmation before entering here.
    ///
    /// A live revision change prevents storage dispatch after an overwrite prompt.
    /// See [`save_requires_current_revision_and_explicit_overwrite_then_stale_results_fail`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/probe_capture_ui.rs).
    const fn start(
        &mut self,
        operation: Operation,
        now_ms: u64,
        context: Context,
        overwrite: bool,
    ) -> Option<Action> {
        if self.pending.is_some() {
            self.fail(UiError::Busy);
            return None;
        }
        let Some(id) = self.next_id.checked_add(1) else {
            self.fail(UiError::Exhausted);
            return None;
        };
        self.next_id = id;
        self.pending = Some(Pending {
            id,
            operation,
            slot: self.selected,
            at_ms: now_ms,
            visible: true,
            timed_out: false,
        });
        self.confirmation = None;
        self.screen = Screen::Busy(operation);
        Some(match operation {
            Operation::Refresh => Action::Refresh { id },
            Operation::Load => {
                Action::Load {
                    id,
                    slot: self.selected,
                }
            }
            Operation::Save => {
                Action::Save {
                    id,
                    slot: self.selected,
                    revision: context.revision,
                    overwrite,
                }
            }
            Operation::Reset => {
                Action::Reset {
                    id,
                    slot: self.selected,
                }
            }
        })
    }

    /// Returns true once per operation on a reversed clock or at least 30 seconds
    /// outstanding at boot-relative `now_ms` in milliseconds. Call before admitting a
    /// queued completion so it cannot hide expiry. Invalidate uncertain labels, keep
    /// I/O ownership and leave a newer screen alone after Back or recovery.
    ///
    /// ```
    /// use dashboard_core::discovery::capture_ui::{CaptureUi, Context, Input, SaveAvailability};
    /// let mut ui = CaptureUi::new();
    /// let context = Context {
    ///     save: SaveAvailability::NoPeer,
    ///     revision: 1,
    /// };
    /// assert!(
    ///     ui.input(Input::XHold, 2, context).is_some(),
    ///     "refresh started"
    /// );
    /// assert!(ui.input(Input::Back, 3, context).is_none(), "hide it");
    /// assert!(ui.expire_operation(30_002), "hidden timeout");
    /// assert!(!ui.expire_operation(30_003), "one edge");
    /// assert!(ui.pending().is_some(), "still owned");
    /// ```
    #[inline]
    #[must_use = "Latch this deadline once, independent of the current screen."]
    pub fn expire_operation(
        &mut self,
        now_ms: u64,
    ) -> bool {
        let Some(pending) = self.pending.as_mut() else {
            return false;
        };
        if pending.timed_out
            || now_ms
                .checked_sub(pending.at_ms)
                .is_some_and(|age| age < OPERATION_TIMEOUT_MS)
        {
            return false;
        }
        let visible = pending.visible;
        pending.visible = false;
        pending.timed_out = true;
        let expired = *pending;
        self.invalidate_identity(expired);
        self.x_down = None;
        self.x_held = false;
        if visible {
            self.fail(UiError::Timeout);
        }
        true
    }

    /// Call every input/render tick, including while X remains pressed.
    /// At boot-relative `now_ms` milliseconds, expires visible operation/confirmation
    /// feedback and recognizes a raw X hold in `self`. Returns a refresh action once per
    /// hold, otherwise `None`. Normal confirmation expiry emits no I/O or storage fault;
    /// reversed confirmation/raw-press time reports Clock. Reversed operation time
    /// reports Timeout. Timed-out I/O remains fenced until the owner completes it.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::discovery::capture_ui::{
    ///     Action,
    ///     CaptureUi,
    ///     Context,
    ///     HOLD_MS,
    ///     Input,
    ///     SaveAvailability,
    /// };
    /// let mut ui = CaptureUi::new();
    /// let context = Context {
    ///     save: SaveAvailability::Ready,
    ///     revision: 7,
    /// };
    /// assert_eq!(
    ///     ui.input(Input::XDown, 0, context),
    ///     None,
    ///     "hold not complete"
    /// );
    /// assert_eq!(ui.tick(1), None, "below threshold");
    /// assert_eq!(
    ///     ui.tick(HOLD_MS),
    ///     Some(Action::Refresh { id: 1 }),
    ///     "one effect at threshold"
    /// );
    /// assert_eq!(ui.tick(HOLD_MS), None, "no hold replay");
    /// ```
    #[inline]
    pub fn tick(
        &mut self,
        now_ms: u64,
    ) -> Option<Action> {
        // LED owners consume the edge before input or completion. Standalone UI callers
        // still need the same label invalidation and visible feedback on a timer tick.
        if self.expire_operation(now_ms) {
            return None;
        }
        if let Some(confirm) = self.confirmation {
            match now_ms.checked_sub(confirm.at_ms) {
                None => self.fail(UiError::Clock),
                Some(age) if age >= CONFIRM_TIMEOUT_MS => self.fail(UiError::ConfirmationExpired),
                Some(_) => {}
            }
        }
        let at = self.x_down?;
        let Some(age) = now_ms.checked_sub(at) else {
            self.x_down = None;
            self.fail(UiError::Clock);
            return None;
        };
        if age < HOLD_MS || self.x_held {
            return None;
        }
        self.x_held = true;
        self.start(
            Operation::Refresh,
            now_ms,
            Context {
                save: SaveAvailability::Busy,
                revision: 0,
            },
            false,
        )
    }

    /// Applies `input` to `self` at boot-relative `now_ms` milliseconds with live-source
    /// `context`. Returns an owner effect for accepted refresh/load/save/reset or live
    /// forwarding; otherwise `None`. Back/recovery hide pending work without cancelling it.
    /// Slot/page turns wrap; overwrite confirmation rechecks live revision, readiness
    /// and exact slot state before allocating a new operation.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::discovery::capture_ui::{
    ///     Action,
    ///     CaptureUi,
    ///     Context,
    ///     Input,
    ///     SaveAvailability,
    /// };
    /// let mut ui = CaptureUi::new();
    /// let context = Context {
    ///     save: SaveAvailability::Ready,
    ///     revision: 7,
    /// };
    /// assert_eq!(ui.input(Input::XDown, 0, context), None, "press only");
    /// assert_eq!(
    ///     ui.input(Input::XUp, 1, context),
    ///     Some(Action::LiveDetails),
    ///     "short release"
    /// );
    /// ```
    #[inline]
    pub fn input(
        &mut self,
        input: Input,
        now_ms: u64,
        context: Context,
    ) -> Option<Action> {
        if matches!(input, Input::XShort | Input::XHold) {
            self.x_down = None;
            self.x_held = false;
        }
        if !matches!(input, Input::XHold | Input::Recover | Input::Back)
            && let Some(action) = self.tick(now_ms)
        {
            if input == Input::XUp {
                self.x_down = None;
                self.x_held = false;
            }
            return Some(action);
        }
        match input {
            Input::XShort => return self.short_x(now_ms, context),
            Input::XHold => return self.start(Operation::Refresh, now_ms, context, false),
            Input::Back | Input::Recover => {
                self.x_down = None;
                self.x_held = false;
                self.confirmation = None;
                if let Some(pending) = self.pending.as_mut() {
                    pending.visible = false;
                }
                if input == Input::Recover {
                    self.screen = Screen::Live;
                    return Some(Action::Recover);
                }
                self.screen = if matches!(self.screen, Screen::Slots | Screen::Live) {
                    Screen::Live
                } else {
                    Screen::Slots
                };
            }
            Input::XDown => {
                if self.x_down.is_none() {
                    self.x_down = Some(now_ms);
                    self.x_held = false;
                }
            }
            Input::XUp => {
                let pressed = self.x_down.take().is_some();
                if !pressed || self.x_held {
                    self.x_held = false;
                    return None;
                }
                return self.short_x(now_ms, context);
            }
            Input::Turn(delta) => self.turn(delta),
            Input::Click => {
                match self.screen {
                    Screen::Slots if self.pending.is_none() => {
                        match self.selected_slot() {
                            Slot::Saved { generation: _ } | Slot::SavedBlocked { generation: _ } => {
                                return self.start(Operation::Load, now_ms, context, false);
                            }
                            Slot::Empty => self.fail(UiError::Empty),
                            Slot::Corrupt => self.fail(UiError::Corrupt),
                            Slot::Unsupported => self.fail(UiError::Unsupported),
                            Slot::Unknown | Slot::Unavailable => self.fail(UiError::Unavailable),
                        }
                    }
                    Screen::ConfirmOverwrite | Screen::ConfirmReset => {
                        let Some(confirm) = self.confirmation else {
                            self.fail(UiError::Changed);
                            return None;
                        };
                        if confirm.slot != self.selected_slot()
                            || (self.screen == Screen::ConfirmOverwrite
                                && (confirm.revision != context.revision || context.save != SaveAvailability::Ready))
                        {
                            self.fail(UiError::Changed);
                            return None;
                        }
                        let op = if self.screen == Screen::ConfirmReset {
                            Operation::Reset
                        } else {
                            Operation::Save
                        };
                        return self.start(op, now_ms, context, true);
                    }
                    Screen::Slots | Screen::Live | Screen::Saved | Screen::Busy(_) | Screen::Error(_) => {}
                }
            }
        }
        None
    }

    /// Returns the selected directory state or [`Slot::Unavailable`] for an invalid index.
    ///
    /// A selected saved slot opens a read-only page. See
    /// [`loading_pages_back_confirmation_cancel_and_clock_reversal_are_bounded`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/probe_capture_ui.rs).
    fn selected_slot(&self) -> Slot {
        self.slots
            .get(usize::from(self.selected))
            .copied()
            .unwrap_or(Slot::Unavailable)
    }

    /// Advance `self` by signed `delta` detents only in the directory or saved reader.
    ///
    /// [`loading_pages_back_confirmation_cancel_and_clock_reversal_are_bounded`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/probe_capture_ui.rs)
    /// checks movement across a page boundary. An inconsistent page count cannot authorize I/O.
    fn turn(
        &mut self,
        delta: i16,
    ) {
        match self.screen {
            Screen::Slots => {
                let next = i32::from(self.selected).strict_add(i32::from(delta));
                let Some(slot) = next
                    .checked_rem_euclid(i32::from(SLOT_COUNT))
                    .and_then(|index| u8::try_from(index).ok())
                else {
                    self.fail(UiError::Changed);
                    return;
                };
                self.selected = slot;
            }
            Screen::Saved => {
                let Some(step) = usize::from(delta.unsigned_abs()).checked_rem(self.pages) else {
                    self.fail(UiError::Changed);
                    return;
                };
                // The admitted page is below the positive count. Split the wrap before
                // addition so even a maximum-size page count cannot overflow.
                let remaining = self.pages.strict_sub(self.page);
                self.page = if delta < 0 {
                    if step > self.page {
                        self.pages.strict_sub(step.strict_sub(self.page))
                    } else {
                        self.page.strict_sub(step)
                    }
                } else if step >= remaining {
                    step.strict_sub(remaining)
                } else {
                    self.page.strict_add(step)
                };
            }
            Screen::Live | Screen::Busy(_) | Screen::ConfirmOverwrite | Screen::ConfirmReset | Screen::Error(_) => {}
        }
    }

    /// Handles a short X in `self` at boot-relative `now_ms` milliseconds with live
    /// `context`. Returns live-details or an immediate empty-slot save action; otherwise
    /// returns `None` after navigation, error feedback or opening a bounded confirmation.
    /// Protected/corrupt slots require reset confirmation, independently of live save readiness.
    ///
    /// A damaged slot requests confirmation rather than starting an immediate erase.
    /// See [`damaged_or_unknown_schema_needs_erase_confirmation_and_busy_io_stays_fenced`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/probe_capture_ui.rs).
    fn short_x(
        &mut self,
        now_ms: u64,
        context: Context,
    ) -> Option<Action> {
        match self.screen {
            Screen::Live => return Some(Action::LiveDetails),
            Screen::Saved => self.screen = Screen::Slots,
            Screen::Slots if self.pending.is_none() => {
                match self.selected_slot() {
                    Slot::Corrupt | Slot::Unsupported | Slot::SavedBlocked { generation: _ } => {
                        self.confirmation = Some(Confirmation {
                            revision: context.revision,
                            slot: self.selected_slot(),
                            at_ms: now_ms,
                        });
                        self.screen = Screen::ConfirmReset;
                    }
                    Slot::Unknown | Slot::Unavailable => self.fail(UiError::Unavailable),
                    slot @ (Slot::Empty | Slot::Saved { generation: _ }) => {
                        match context.save {
                            SaveAvailability::NoPeer => {
                                self.fail(UiError::NoPeer);
                                return None;
                            }
                            SaveAvailability::Busy => {
                                self.fail(UiError::Busy);
                                return None;
                            }
                            SaveAvailability::Ready => {}
                        }
                        if slot == Slot::Empty {
                            return self.start(Operation::Save, now_ms, context, false);
                        }
                        self.confirmation = Some(Confirmation {
                            revision: context.revision,
                            slot,
                            at_ms: now_ms,
                        });
                        self.screen = Screen::ConfirmOverwrite;
                    }
                }
            }
            Screen::Slots | Screen::Busy(_) | Screen::ConfirmOverwrite | Screen::ConfirmReset | Screen::Error(_) => {}
        }
        None
    }

    /// Back/recovery/timeout only hide an operation: retain its fence until the
    /// actual owner completes. Never cancel a flash write or overlap new I/O.
    /// Applies owned `completion` for `id` to `self`; returns true only for a matching
    /// pending identity and operation-compatible outcome. See [`Self::complete_ref`].
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::discovery::capture_ui::{
    ///     Action,
    ///     CaptureUi,
    ///     Completion,
    ///     Context,
    ///     Input,
    ///     SaveAvailability,
    ///     UiError,
    /// };
    /// let mut ui = CaptureUi::new();
    /// let context = Context {
    ///     save: SaveAvailability::Ready,
    ///     revision: 7,
    /// };
    /// assert_eq!(
    ///     ui.input(Input::XHold, 0, context),
    ///     Some(Action::Refresh { id: 1 }),
    ///     "begin"
    /// );
    /// assert!(!ui.complete(1, Completion::reset()), "wrong operation");
    /// assert!(
    ///     ui.complete(1, Completion::failed(UiError::Unavailable)),
    ///     "matching owner reply"
    /// );
    /// ```
    #[inline]
    pub fn complete(
        &mut self,
        id: RequestId,
        completion: Completion,
    ) -> bool {
        self.complete_ref(id, &completion)
    }

    /// Apply the mailbox record without another full directory copy on stack.
    /// Borrows `completion` for `id`, returning true after applying a matching outcome
    /// and releasing `self`'s pending fence; hidden completions update data without navigation.
    /// Invalid identity or variant, zero pages, zero readable generation, unprotected
    /// final generation or oversized readable names return false without changing the
    /// directory or releasing the fence. A matched failure invalidates affected identities.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::discovery::capture_ui::{
    ///     Action,
    ///     CaptureUi,
    ///     Completion,
    ///     Context,
    ///     Input,
    ///     SaveAvailability,
    ///     Slot,
    /// };
    /// let mut ui = CaptureUi::new();
    /// let context = Context {
    ///     save: SaveAvailability::Ready,
    ///     revision: 7,
    /// };
    /// assert_eq!(
    ///     ui.input(Input::XHold, 0, context),
    ///     Some(Action::Refresh { id: 1 }),
    ///     "begin"
    /// );
    /// let bad = Completion::listed([Slot::Saved { generation: 0 }; 4], [None; 4]);
    /// assert!(
    ///     !ui.complete_ref(1, &bad),
    ///     "generation zero cannot be published"
    /// );
    /// assert_eq!(
    ///     ui.pending(),
    ///     Some(1),
    ///     "retain the request until a valid reply"
    /// );
    /// ```
    #[inline]
    pub fn complete_ref(
        &mut self,
        id: RequestId,
        completion: &Completion,
    ) -> bool {
        let Some(pending) = self.pending.filter(|request| request.id == id) else {
            return false;
        };
        let screen = match (pending.operation, &completion.outcome) {
            (_, &Outcome::Failed(error)) => {
                self.invalidate_identity(pending);
                Screen::Error(error)
            }
            (Operation::Refresh, &Outcome::Listed(first)) => {
                let Some(remaining) = completion.remaining.as_ref() else {
                    return false;
                };
                let entries = iter::once(&first).chain(remaining);
                // Reject the entire snapshot before copying even the first slot.
                if !entries.clone().all(|entry| valid_listing(entry.0, entry.1.as_ref())) {
                    return false;
                }
                for ((slot, identity), &(admission, frozen)) in
                    self.slots.iter_mut().zip(&mut self.identities).zip(entries)
                {
                    *slot = admission;
                    *identity = if matches!(
                        admission,
                        Slot::Saved { generation: _ } | Slot::SavedBlocked { generation: _ }
                    ) {
                        frozen
                    } else {
                        None
                    };
                }
                Screen::Slots
            }
            (Operation::Load, &Outcome::Loaded { pages }) if pages > 0 => {
                self.pages = pages;
                self.page = 0;
                Screen::Saved
            }
            (Operation::Save, &Outcome::Saved { generation, identity }) if generation > 0 && valid_name(&identity) => {
                let Some((slot, frozen)) = self.entry_mut(pending.slot) else {
                    return false;
                };
                *slot = readable_slot(generation, false);
                *frozen = Some(identity);
                Screen::Slots
            }
            (Operation::Reset, &Outcome::Reset) => {
                let Some((slot, frozen)) = self.entry_mut(pending.slot) else {
                    return false;
                };
                *slot = Slot::Empty;
                *frozen = None;
                Screen::Slots
            }
            _ => return false,
        };
        self.pending = None;
        if pending.visible {
            self.screen = screen;
        }
        true
    }

    /// Return both mutable columns of `self` for the original request's `slot`, or neither.
    ///
    /// Hidden saves still update the original slot as in
    /// [`hidden_final_generation_completion_updates_original_slot_and_keeps_screen`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/probe_capture_ui.rs).
    fn entry_mut(
        &mut self,
        slot: u8,
    ) -> Option<(&mut Slot, &mut Option<SavedIdentity>)> {
        let index = usize::from(slot);
        self.slots.get_mut(index).zip(self.identities.get_mut(index))
    }
}

/// Returns whether `identity` retains at most its fixed allocation of name bytes.
///
/// [`save_reply_checks_identity_before_retiring_the_owner`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/capture_ui.rs)
/// rejects declared length 255 instead of silently clamping a malformed completion.
const fn valid_name(identity: &SavedIdentity) -> bool { usize::from(identity.name.len) <= identity.name.bytes.len() }

/// Checks the journal projection `slot` and optional frozen `identity` before publication.
///
/// Returns false for zero generations, unprotected maximum generations and invalid readable
/// labels. Unreadable slots discard stale labels. [`malformed_listings_cannot_authorize_storage`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/capture_ui.rs)
/// verifies a bad last entry leaves earlier slots untouched.
fn valid_listing(
    slot: Slot,
    identity: Option<&SavedIdentity>,
) -> bool {
    match slot {
        Slot::Saved { generation } => generation != 0 && generation != u64::MAX && identity.is_none_or(valid_name),
        Slot::SavedBlocked { generation } => generation != 0 && identity.is_none_or(valid_name),
        Slot::Unknown | Slot::Empty | Slot::Corrupt | Slot::Unsupported | Slot::Unavailable => true,
    }
}

impl fmt::Debug for CaptureUi {
    /// Report navigation and pending state without disclosing stored peer labels.
    ///
    /// A completed save clears the pending field without including the saved identity in debug text.
    /// See [`save_reply_checks_identity_before_retiring_the_owner`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/capture_ui.rs).
    ///
    /// # Errors
    ///
    /// Returns any error writing this summary to `f`.
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("CaptureUi")
            .field("selected", &self.selected)
            .field("page", &self.page)
            .field("pages", &self.pages)
            .field("pending_is_some", &self.pending.is_some())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
/// Identity-exhaustion regression for storage effects.
mod tests {
    extern crate alloc;
    use self::alloc::format;
    use self::alloc::string::String;
    use super::*;
    use crate::ble::session::fixture_checks::{Checked as _, check, check_eq};
    use crate::discovery::{Payload, Peer};

    /// Returns a frozen public-address label with a complete 31-byte name.
    fn label() -> SavedIdentity {
        SavedIdentity {
            peer: Peer {
                address: [7; 6],
                random: false,
            },
            name: Payload::new(&[b'A'; 31]),
        }
    }

    /// Reject a malformed directory atomically at every slot, including the last entry.
    ///
    /// # Errors
    ///
    /// Return any accepted invalid reply, partial write, released fence or unauthorized gesture.
    #[test]
    fn malformed_listings_cannot_authorize_storage() -> Result<(), String> {
        let context = Context {
            save: SaveAvailability::Ready,
            revision: 1,
        };
        let identity = label();
        let mut malformed = identity;
        malformed.name.len = 32;
        for (admission, frozen) in [
            (Slot::Saved { generation: 0 }, None),
            (Slot::SavedBlocked { generation: 0 }, Some(identity)),
            (Slot::Saved { generation: u64::MAX }, Some(identity)),
            (Slot::Saved { generation: 1 }, Some(malformed)),
            (Slot::SavedBlocked { generation: u64::MAX }, Some(malformed)),
        ] {
            for index in 0_usize..4 {
                let mut ui = CaptureUi::new();
                check_eq!(ui.input(Input::XHold, 0, context), Some(Action::Refresh { id: 1 }));
                let original = Slot::Saved { generation: 4 };
                check!(ui.complete(1, Completion::listed([original; 4], [Some(identity); 4])));
                check_eq!(ui.input(Input::Turn(i16::try_from(index).checked()?), 1, context), None);
                check_eq!(ui.input(Input::XHold, 2, context), Some(Action::Refresh { id: 2 }));
                let mut reply = Completion::listed([Slot::Empty; 4], [None; 4]);
                *reply.listing_mut(index).checked()? = (admission, frozen);
                check!(!ui.complete_ref(2, &reply), "slot {index}, state {admission:?}");
                check_eq!(ui.slots(), &[original; 4]);
                check_eq!(ui.identities(), &[Some(identity); 4]);
                check_eq!(ui.pending(), Some(2));
                check_eq!(ui.screen(), Screen::Busy(Operation::Refresh));
                check_eq!(ui.input(Input::Back, 3, context), None);
                check_eq!(ui.input(Input::XShort, 4, context), None);
                check_eq!(ui.input(Input::Click, 5, context), None);
                check_eq!(ui.screen(), Screen::Slots);
                check_eq!(ui.pending(), Some(2));
                check!(ui.complete(2, Completion::failed(UiError::Storage)));
                check_eq!(ui.pending(), None);
                check_eq!(ui.identities(), &[None; 4]);
            }
        }
        Ok(())
    }

    /// Reject an invalid saved label before publishing its generation.
    ///
    /// # Errors
    ///
    /// Return any stale authorization or partial slot change after a malformed completion.
    #[test]
    fn save_reply_checks_identity_before_retiring_the_owner() -> Result<(), String> {
        let context = Context {
            save: SaveAvailability::Ready,
            revision: 1,
        };
        let mut ui = CaptureUi::default();
        check_eq!(ui.input(Input::XHold, 0, context), Some(Action::Refresh { id: 1 }));
        check!(ui.complete(1, Completion::listed([Slot::Empty; 4], [None; 4])));
        check_eq!(
            ui.input(Input::XShort, 1, context),
            Some(Action::Save {
                id: 2,
                slot: 0,
                revision: 1,
                overwrite: false
            })
        );
        let mut invalid = label();
        invalid.name.len = u8::MAX;
        check!(!ui.complete(2, Completion::saved(1, invalid)));
        check_eq!(ui.pending(), Some(2));
        check_eq!(ui.slots(), &[Slot::Empty; 4]);
        check_eq!(ui.identities(), &[None; 4]);
        check!(ui.complete(2, Completion::saved(1, label())));
        check_eq!(ui.pending(), None);
        let summary = format!("{ui:?}");
        check!(summary.contains("pending_is_some: false"));
        check!(!summary.contains("SavedIdentity"));
        check!(!summary.contains("AAAA"));
        check_eq!(ui.identities().first(), Some(&Some(label())));
        Ok(())
    }
    /// Returns unit after verifying maximum request identity produces Exhausted feedback
    /// without an effect or pending fence; panics if an identity can wrap/recur.
    ///
    /// # Errors
    ///
    /// Return incorrect navigation, request reuse or failure to surface exhaustion.
    #[test]
    fn request_identity_exhaustion_never_reuses_an_effect() -> Result<(), String> {
        let mut ui = CaptureUi::new();
        ui.next_id = u32::MAX;
        let context = Context {
            save: SaveAvailability::Ready,
            revision: 1,
        };
        check_eq!(ui.input(Input::XDown, 0, context), None);
        check_eq!(ui.screen(), Screen::Live);
        check_eq!(ui.pending(), None);
        check_eq!(ui.tick(HOLD_MS), None);
        check_eq!(ui.screen(), Screen::Error(UiError::Exhausted));
        check_eq!(ui.pending(), None);
        Ok(())
    }
}
