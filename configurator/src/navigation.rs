//! Browser preferences and pure manual workspace navigation, never firmware state.
//!
//! # Examples
//!
//! ```rust
//! use dashboard_configurator::editor::Editor;
//! use dashboard_configurator::workspace::{
//!     Command,
//!     CommandEffect,
//!     Workspace,
//!     WorkspaceState,
//!     dispatch,
//! };
//! let initial = Editor::try_default();
//! assert!(initial.is_ok(), "default editor admitted");
//! if let Ok(mut editor) = initial {
//!     assert_eq!(editor.revision().get(), 0, "fresh editor");
//!     let mut state = WorkspaceState::default();
//!     let stamp = editor.stamp();
//!     assert_eq!(
//!         dispatch(
//!             &mut editor,
//!             &mut state,
//!             Command::Navigate(Workspace::Device),
//!             stamp
//!         ),
//!         Ok(CommandEffect::Navigate(Workspace::Device)),
//!         "navigate"
//!     );
//!     assert_eq!(state.active(), Workspace::Device, "visible panel");
//!     assert_eq!(editor.stamp(), stamp, "navigation does not edit");
//! }
//! ```
use alloc::collections::BTreeSet;
use core::ops::RangeInclusive;

use serde::{Deserialize, Serialize};

pub use crate::appearance_presets::AppearanceScope;
use crate::appearance_presets::{AppearanceOffer, AppearanceRequest, AppearanceSnapshot};
use crate::config::{MAX_VIEWS, MAX_WIDGETS, Placement, Widget};
use crate::field_registry::{FieldTarget, Registry};
use crate::hit_testing::first_free_placement;
use crate::json_input::JsonDraftHandle;
use crate::transactions::{ActionBlock, Edit, Editor, EditorError, EditorStamp, InspectionOwner, InspectionTarget};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Dashboard-only export selection; complete project/startup artwork uses separate project actions.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::workspace::{Command, ExportFormat};
/// assert_eq!(
///     Command::Export(ExportFormat::Eav).label(),
///     "Export for Pico (.eav)",
///     "binary export label"
/// );
/// ```
pub enum ExportFormat {
    /// Editable configuration JSON.
    Json,
    /// Validated binary EAV configuration for firmware.
    Eav,
}
/// A closed action allowlist. Object authority is minted only by Editor.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::editor::Editor;
/// use dashboard_configurator::workspace::Command;
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(editor) = initial {
///     assert_eq!(editor.revision().get(), 0, "fresh editor");
///     assert_eq!(
///         Command::Undo.availability(&editor, editor.stamp()),
///         Some("No accepted edit to undo"),
///         "empty history"
///     );
/// }
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    /// Activate a browser workspace without editing firmware state.
    Navigate(
        /// Workspace to activate and focus.
        Workspace,
    ),
    /// Reveal one current registry-owned field.
    Find(
        /// Revision/owner-bound field inspection target.
        FieldTarget,
    ),
    /// Clone selected widget into available same-view geometry.
    DuplicateWidget(
        /// Captured selected object authority; None is an unavailable inventory row.
        Option<InspectionTarget>,
    ),
    /// Clone selected view and its widgets within shared limits.
    DuplicateView(
        /// Captured selected object authority; None is an unavailable inventory row.
        Option<InspectionTarget>,
    ),
    /// Capture portable appearance from a current clean selected widget.
    CopyAppearance,
    /// Open confirmation for a guarded appearance offer, without applying it yet.
    ApplyAppearance(
        /// Destination set captured by the appearance offer.
        AppearanceScope,
    ),
    /// Restore the previous accepted history entry when history admission permits.
    Undo,
    /// Reapply the next accepted history entry when history admission permits.
    Redo,
    /// Open the editor-owned JSON transaction in Diagnostics.
    OpenJson,
    /// Request an admitted dashboard-only export from the browser adapter.
    Export(
        /// Requested configuration encoding.
        ExportFormat,
    ),
    /// Request the simulator's reserved two-second Y recovery gesture.
    RecoverSimulator,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Reducer dispatch result; browser adapters perform deferred focus, download and simulator effects.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::editor::Editor;
/// use dashboard_configurator::workspace::{
///     Command,
///     CommandEffect,
///     ExportFormat,
///     WorkspaceState,
///     dispatch,
/// };
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(mut editor) = initial {
///     assert_eq!(editor.revision().get(), 0, "fresh editor");
///     let mut state = WorkspaceState::default();
///     let stamp = editor.stamp();
///     let command = Command::Export(ExportFormat::Json);
///     assert_eq!(
///         dispatch(&mut editor, &mut state, command, stamp),
///         Ok(CommandEffect::Export(ExportFormat::Json)),
///         "delegate the download"
///     );
/// }
/// ```
pub enum CommandEffect {
    /// JSON transaction opened and Files group activated.
    OpenJson(
        /// Editor-owned current JSON handle for adapter focus/parsing.
        JsonDraftHandle,
    ),
    /// Portable appearance captured, ready for local clipboard storage.
    CopiedAppearance(
        /// Value snapshot excluding source identity and unrelated settings.
        AppearanceSnapshot,
    ),
    /// Appearance target/source admitted for confirmation, without changing config.
    PreviewAppearance(
        /// Guarded request to retain until explicit apply.
        AppearanceRequest,
    ),
    /// Workspace activation already applied to workspace state.
    Navigate(
        /// Activated workspace for browser focus/persistence.
        Workspace,
    ),
    /// Target workspace/group opened, leaving browser field focus pending.
    Inspect(
        /// Still-guarded field target to resolve at focus time.
        FieldTarget,
    ),
    /// Editor transaction/history action completed; refresh rendered state.
    Changed,
    /// Export admitted; adapter must still snapshot/write the current project safely.
    Export(
        /// Dashboard-only output encoding.
        ExportFormat,
    ),
    /// Adapter should issue the reserved simulator recovery gesture.
    RecoverSimulator,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Command admission or editor transaction rejection, retaining their different state effects.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::editor::Editor;
/// use dashboard_configurator::workspace::{Command, CommandError, WorkspaceState, dispatch};
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(mut editor) = initial {
///     assert_eq!(editor.revision().get(), 0, "fresh editor");
///     let mut state = WorkspaceState::default();
///     let stamp = editor.stamp();
///     assert_eq!(
///         dispatch(&mut editor, &mut state, Command::Undo, stamp),
///         Err(CommandError::Unavailable("No accepted edit to undo")),
///         "empty history"
///     );
/// }
/// ```
pub enum CommandError {
    /// No command mutation admitted.
    Unavailable(
        /// Stable user-facing admission reason.
        &'static str,
    ),
    /// Editor rejected dispatch; an invalid edit may remain inspectable according to editor transaction rules.
    Editor(
        /// Underlying typed reducer failure.
        EditorError,
    ),
}
impl CommandError {
    /// Returns a display reason, preserving an unavailable message or formatting the typed editor rejection.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::workspace::CommandError;
    /// assert_eq!(
    ///     CommandError::Unavailable("Select a view").message(),
    ///     "Select a view",
    ///     "preserve the reason"
    /// );
    /// ```
    #[must_use = "report command rejection"]
    #[inline]
    pub fn message(self) -> String {
        match self {
            Self::Unavailable(reason) => reason.into(),
            Self::Editor(error) => format!("Command rejected: {error:?}"),
        }
    }
}
impl Command {
    /// Returns a duplication command capturing `editor`'s selected preview widget, or a disabled None-target row if
    /// unresolved.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::Editor;
    /// use dashboard_configurator::workspace::Command;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     assert_eq!(
    ///         Command::selected_widget(&editor),
    ///         Command::DuplicateWidget(None),
    ///         "no widget selected"
    ///     );
    /// }
    /// ```
    #[must_use = "keep the captured widget target"]
    #[inline]
    pub fn selected_widget(editor: &Editor) -> Self {
        Self::DuplicateWidget(editor.selection().widget.and_then(|id| {
            let index = editor.preview().config().widgets.iter().position(|w| w.id == id)?;
            editor.object_inspection_target(InspectionOwner::Widget { index }).ok()
        }))
    }

    /// Returns a duplication command capturing `editor`'s selected preview view, or a disabled None-target row if
    /// unresolved.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::Editor;
    /// use dashboard_configurator::workspace::Command;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     assert!(
    ///         matches!(
    ///             Command::selected_view(&editor),
    ///             Command::DuplicateView(Some(_))
    ///         ),
    ///         "boot view target"
    ///     );
    /// }
    /// ```
    #[must_use = "keep the captured view target"]
    #[inline]
    pub fn selected_view(editor: &Editor) -> Self {
        Self::DuplicateView(
            editor
                .preview()
                .config()
                .views
                .iter()
                .position(|view| view.id == editor.selection().view)
                .and_then(|index| editor.object_inspection_target(InspectionOwner::View { index }).ok()),
        )
    }

    /// Returns the fixed command palette inventory plus selected-object authorities minted from `editor` now.
    /// Availability is checked separately at display/dispatch time; this does not issue Find results.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::Editor;
    /// use dashboard_configurator::workspace::{Command, Workspace};
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     assert_eq!(
    ///         Command::inventory(&editor).first(),
    ///         Some(&Command::Navigate(Workspace::Views)),
    ///         "views first"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn inventory(editor: &Editor) -> Vec<Self> {
        let mut commands = Workspace::ALL.into_iter().map(Self::Navigate).collect::<Vec<_>>();
        commands.extend([
            Self::selected_widget(editor),
            Self::selected_view(editor),
            Self::CopyAppearance,
            Self::ApplyAppearance(AppearanceScope::Selected),
            Self::ApplyAppearance(AppearanceScope::ThisView),
            Self::ApplyAppearance(AppearanceScope::AllWidgets),
            Self::Undo,
            Self::Redo,
            Self::OpenJson,
            Self::Export(ExportFormat::Json),
            Self::Export(ExportFormat::Eav),
            Self::RecoverSimulator,
        ]);
        commands
    }

    /// Returns the fixed palette label for this command; no object value or admission reason is included.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::workspace::Command;
    /// assert_eq!(Command::OpenJson.label(), "Open JSON", "palette action");
    /// ```
    #[must_use = "report the current state"]
    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Navigate(w) => w.label(),
            Self::Find(_) => "Find setting",
            Self::DuplicateWidget(_) => "Duplicate selected widget",
            Self::DuplicateView(_) => "Duplicate selected view",
            Self::CopyAppearance => "Copy Appearance",
            Self::ApplyAppearance(AppearanceScope::Selected) => "Apply Appearance to selected",
            Self::ApplyAppearance(AppearanceScope::ThisView) => "Apply Appearance to this view",
            Self::ApplyAppearance(AppearanceScope::AllWidgets) => "Apply Appearance to all widgets",
            Self::Undo => "Undo",
            Self::Redo => "Redo",
            Self::OpenJson => "Open JSON",
            Self::Export(ExportFormat::Json) => "Export editable JSON",
            Self::Export(ExportFormat::Eav) => "Export for Pico (.eav)",
            Self::RecoverSimulator => "Recover simulator (Y hold, 2 s)",
        }
    }

    /// Returns an unavailable reason for `editor` against `captured_stamp`, or None when currently admitted.
    /// No appearance offer is supplied, so copy/apply actions remain unavailable; dispatch uses this same synchronous
    /// policy.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::Editor;
    /// use dashboard_configurator::workspace::Command;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     assert_eq!(
    ///         Command::Undo.availability(&editor, editor.stamp()),
    ///         Some("No accepted edit to undo"),
    ///         "empty history"
    ///     );
    ///     assert_eq!(
    ///         Command::OpenJson.availability(&editor, editor.stamp()),
    ///         None,
    ///         "can inspect JSON"
    ///     );
    /// }
    /// ```
    #[must_use = "explain blocked commands before dispatch"]
    #[inline]
    pub fn availability(
        self,
        editor: &Editor,
        captured_stamp: EditorStamp,
    ) -> Option<&'static str> {
        self.availability_with_appearance(editor, captured_stamp, None)
    }

    /// Returns None when `editor` admits this command at `captured_stamp` using optional captured `appearance`, else a
    /// reason. Even navigation/recovery reject stale stamps; Undo/Redo use history readiness, other mutating/export
    /// actions use snapshot readiness. Selection targets and geometry are rechecked; no state is changed or
    /// appearance confirmation applied.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::editor::Editor;
    /// use dashboard_configurator::workspace::Command;
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let stamp = editor.stamp();
    ///     assert_eq!(
    ///         Command::CopyAppearance.availability_with_appearance(&editor, stamp, None),
    ///         Some("Select a current clean widget to copy"),
    ///         "missing source"
    ///     );
    ///     assert_eq!(
    ///         Command::RecoverSimulator.availability_with_appearance(&editor, stamp, None),
    ///         None,
    ///         "recovery available"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn availability_with_appearance(
        self,
        editor: &Editor,
        captured_stamp: EditorStamp,
        appearance: Option<AppearanceOffer>,
    ) -> Option<&'static str> {
        if captured_stamp != editor.stamp() {
            return Some("Field changed; refresh commands and results");
        }
        match self {
            Self::Navigate(_) | Self::RecoverSimulator | Self::OpenJson => return None,
            Self::Find(target) => {
                return Registry::resolve(editor, target)
                    .err()
                    .map(|_| "Field changed; refresh commands and results");
            }
            Self::DuplicateWidget(_)
            | Self::DuplicateView(_)
            | Self::CopyAppearance
            | Self::ApplyAppearance(_)
            | Self::Undo
            | Self::Redo
            | Self::Export(_) => {}
        }
        let readiness = if matches!(self, Self::Undo | Self::Redo) {
            editor.history_readiness()
        } else {
            editor.action_readiness()
        };
        if let Some(block) = readiness.block {
            return Some(match block {
                ActionBlock::InvalidDraft => "Repair or discard invalid edits first",
                ActionBlock::JsonPending => "Apply or Discard pending JSON first",
                ActionBlock::StartupPending => "Apply or discard startup timing first",
                ActionBlock::PointerActive => "Finish or cancel the active pointer gesture",
                ActionBlock::ImportPending => "Wait for or cancel the current import",
                ActionBlock::IdentityExhausted => "Editor identity exhausted; no new action can be accepted",
            });
        }
        let blocked = |request| {
            editor
                .check_appearance_request(request)
                .err()
                .map(|_| "Appearance target changed; refresh this action")
        };
        match self {
            Self::CopyAppearance => {
                appearance
                    .and_then(AppearanceOffer::copy_request)
                    .map_or(Some("Select a current clean widget to copy"), blocked)
            }
            Self::ApplyAppearance(scope) => {
                appearance.map_or(Some("Choose a usable appearance source in Views"), |offer| {
                    offer
                        .request(scope)
                        .map_or(Some("Appearance source or destination is unavailable"), blocked)
                })
            }
            Self::Undo if editor.history_len().0 == 0 => Some("No accepted edit to undo"),
            Self::Redo if editor.history_len().1 == 0 => Some("No accepted edit to redo"),
            Self::DuplicateWidget(target) => {
                let Some(widget) = target.and_then(|inspection| selected_widget(editor, inspection)) else {
                    return Some("Select a current unambiguous widget");
                };
                if editor.preview().config().widgets.len() >= MAX_WIDGETS {
                    Some("The 64-widget limit is reached")
                } else if free_placement(editor, widget).is_none() {
                    Some("No free space for this widget size in its view")
                } else {
                    None
                }
            }
            Self::DuplicateView(target) => {
                let Some(id) = target.and_then(|inspection| selected_view(editor, inspection)) else {
                    return Some("Select a current unambiguous view");
                };
                let config = editor.preview().config();
                if config.views.len() >= MAX_VIEWS {
                    Some("The 8-view limit is reached")
                } else if config
                    .widgets
                    .len()
                    .saturating_add(config.widgets.iter().filter(|widget| widget.view == id).count())
                    > MAX_WIDGETS
                {
                    Some("Duplicating this view exceeds the 64-widget limit")
                } else {
                    None
                }
            }
            Self::Undo
            | Self::Redo
            | Self::Navigate(_)
            | Self::OpenJson
            | Self::Export(_)
            | Self::Find(_)
            | Self::RecoverSimulator => None,
        }
    }
}
/// Returns `editor`'s selected preview widget only if `target` resolves unambiguously to that widget/view; otherwise
/// None.
///
/// The first selected widget binds a duplicate action to the original owner.
/// See [`workspace_commands_check_current_selection`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/navigation.rs).
fn selected_widget(
    editor: &Editor,
    target: InspectionTarget,
) -> Option<&Widget> {
    let resolved = editor.inspect(target).ok()?;
    if !resolved.id_lookup_unambiguous {
        return None;
    }
    let widget = editor.preview().config().widgets.get(resolved.widget_index?)?;
    (editor.selection().widget == Some(widget.id) && editor.selection().view == widget.view).then_some(widget)
}
/// Returns the selected view ID only if `target` resolves unambiguously in `editor` to that current view; otherwise
/// None.
///
/// The default view can be duplicated while the editor is clean.
/// See [`workspace_commands_check_current_selection`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/navigation.rs).
fn selected_view(
    editor: &Editor,
    target: InspectionTarget,
) -> Option<u8> {
    let resolved = editor.inspect(target).ok()?;
    if !resolved.id_lookup_unambiguous {
        return None;
    }
    let id = editor.preview().config().views.get(resolved.view_index?)?.id;
    (editor.selection().view == id).then_some(id)
}
/// Returns the first free placement of `widget`'s span in its view within `editor`'s accepted preview, or None when
/// full/invalid.
///
/// Availability checks free space for the selected widget size.
/// See [`workspace_commands_check_current_selection`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/navigation.rs).
fn free_placement(
    editor: &Editor,
    widget: &Widget,
) -> Option<Placement> {
    first_free_placement(editor.preview().config(), widget.view, widget.placement.span, None)
}
/// Dispatches `command` against `editor`/`workspace` using original `captured_stamp` and no appearance offer.
///
/// Returns its immediate/deferred effect, or admission/editor rejection; same state effects as
/// `dispatch_with_appearance`.
///
/// # Errors
///
/// Returns a command blocker or editor error. Rejected edits can retain repair state.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::editor::Editor;
/// use dashboard_configurator::workspace::{
///     Command,
///     CommandEffect,
///     CommandError,
///     WorkspaceState,
///     dispatch,
/// };
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(mut editor) = initial {
///     assert_eq!(editor.revision().get(), 0, "fresh editor");
///     let mut state = WorkspaceState::default();
///     let stamp = editor.stamp();
///     assert_eq!(
///         dispatch(&mut editor, &mut state, Command::RecoverSimulator, stamp),
///         Ok(CommandEffect::RecoverSimulator),
///         "deferred recovery"
///     );
///     assert_eq!(
///         dispatch(&mut editor, &mut state, Command::Redo, stamp),
///         Err(CommandError::Unavailable("No accepted edit to redo")),
///         "nothing to redo"
///     );
/// }
/// ```
#[inline]
pub fn dispatch(
    editor: &mut Editor,
    workspace: &mut WorkspaceState,
    command: Command,
    captured_stamp: EditorStamp,
) -> Result<CommandEffect, CommandError> {
    dispatch_with_appearance(editor, workspace, command, captured_stamp, None)
}

/// Dispatches `command` against `editor` and browser `workspace`, rechecking `captured_stamp` and optional `appearance`
/// offer.
///
/// Returns the effect or unavailable/editor error. Duplication/history/JSON may mutate editor; navigation/Find
/// only workspace. Appearance apply returns confirmation authority, export/recovery return adapter work, and no files
/// are written here. Admission errors do not mutate; editor errors follow reducer rules, including retained invalid
/// drafts.
///
/// # Errors
///
/// Stale captures and unavailable commands are rejected before dispatch. Editor errors retain their normal draft
/// effects.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::editor::Editor;
/// use dashboard_configurator::workspace::{
///     Command,
///     CommandEffect,
///     CommandError,
///     WorkspaceState,
///     dispatch_with_appearance,
/// };
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(mut editor) = initial {
///     assert_eq!(editor.revision().get(), 0, "fresh editor");
///     let mut state = WorkspaceState::default();
///     let stamp = editor.stamp();
///     assert_eq!(
///         dispatch_with_appearance(
///             &mut editor,
///             &mut state,
///             Command::RecoverSimulator,
///             stamp,
///             None
///         ),
///         Ok(CommandEffect::RecoverSimulator),
///         "deferred recovery"
///     );
///     assert_eq!(
///         dispatch_with_appearance(&mut editor, &mut state, Command::Redo, stamp, None),
///         Err(CommandError::Unavailable("No accepted edit to redo")),
///         "nothing to redo"
///     );
/// }
/// ```
#[inline]
pub fn dispatch_with_appearance(
    editor: &mut Editor,
    workspace: &mut WorkspaceState,
    command: Command,
    captured_stamp: EditorStamp,
    appearance: Option<AppearanceOffer>,
) -> Result<CommandEffect, CommandError> {
    if let Some(reason) = command.availability_with_appearance(editor, captured_stamp, appearance) {
        return Err(CommandError::Unavailable(reason));
    }
    let changed = |result: Result<_, EditorError>| result.map(|_| CommandEffect::Changed).map_err(CommandError::Editor);
    match command {
        Command::CopyAppearance => {
            let request = appearance
                .and_then(AppearanceOffer::copy_request)
                .ok_or(CommandError::Unavailable("Select a current clean widget to copy"))?;
            editor
                .check_appearance_request(request)
                .map(|_| CommandEffect::CopiedAppearance(request.snapshot()))
                .map_err(CommandError::Editor)
        }
        Command::ApplyAppearance(scope) => {
            let request = appearance
                .and_then(|offer| offer.request(scope))
                .ok_or(CommandError::Unavailable("Choose an appearance source"))?;
            editor
                .check_appearance_request(request)
                .map(|_| CommandEffect::PreviewAppearance(request))
                .map_err(CommandError::Editor)
        }
        Command::Navigate(w) => {
            workspace.activate(w);
            Ok(CommandEffect::Navigate(w))
        }
        Command::Find(target) => {
            let field = Registry::resolve(editor, target)
                .map_err(|_cause| CommandError::Unavailable("Field changed; refresh commands and results"))?;
            workspace.open(field.workspace, field.group);
            Ok(CommandEffect::Inspect(target))
        }
        Command::DuplicateWidget(Some(target)) => {
            let widget = selected_widget(editor, target)
                .ok_or(CommandError::Unavailable("Field changed; refresh commands and results"))?;
            let placement = free_placement(editor, widget).ok_or(CommandError::Unavailable(
                "No free space for this widget size in its view",
            ))?;
            let edit = Edit::DuplicateWidget {
                id: widget.id,
                view: widget.view,
                placement,
            };
            changed(editor.apply(edit))
        }
        Command::DuplicateView(Some(target)) => {
            let id = selected_view(editor, target)
                .ok_or(CommandError::Unavailable("Field changed; refresh commands and results"))?;
            changed(editor.apply(Edit::DuplicateView {
                id,
                name: "Copy".into(),
            }))
        }
        Command::Undo => changed(editor.undo()),
        Command::OpenJson => {
            let handle = editor.open_json().map_err(CommandError::Editor)?;
            workspace.open(Workspace::Diagnostics, GroupId::Files);
            Ok(CommandEffect::OpenJson(handle))
        }
        Command::Redo => changed(editor.redo()),
        Command::Export(format) => Ok(CommandEffect::Export(format)),
        Command::RecoverSimulator => Ok(CommandEffect::RecoverSimulator),
        Command::DuplicateWidget(None) | Command::DuplicateView(None) => {
            Err(CommandError::Unavailable("Command integration is unavailable"))
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Global shortcut intent after browser adapter supplies effective focus/IME state.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::workspace::{
///     ShortcutAction,
///     ShortcutContext,
///     ShortcutModifiers,
///     shortcut_action,
/// };
/// assert_eq!(
///     shortcut_action(
///         "k",
///         ShortcutModifiers {
///             primary: true,
///             shift: false,
///             alt: false
///         },
///         ShortcutContext {
///             repeat: false,
///             composing: false,
///             editable: true
///         }
///     ),
///     Some(ShortcutAction::Palette),
///     "open command palette"
/// );
/// ```
pub enum ShortcutAction {
    /// Open command palette, including from editable controls.
    Palette,
    /// Undo accepted editor history outside text-editing controls.
    Undo,
    /// Redo accepted editor history outside text-editing controls.
    Redo,
}
/// Active platform modifiers captured from the same key event.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::workspace::{
///     ShortcutAction,
///     ShortcutContext,
///     ShortcutModifiers,
///     shortcut_action,
/// };
/// let mods = ShortcutModifiers {
///     primary: true,
///     shift: true,
///     alt: false,
/// };
/// assert_eq!(
///     shortcut_action("Z", mods, ShortcutContext::default()),
///     Some(ShortcutAction::Redo),
///     "shifted redo"
/// );
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ShortcutModifiers {
    /// Control or Command is down.
    pub primary: bool,
    /// Shift selects redo instead of undo.
    pub shift: bool,
    /// Alt prevents a global shortcut.
    pub alt: bool,
}

/// Key delivery and focus state supplied by the browser.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::workspace::{ShortcutContext, ShortcutModifiers, shortcut_action};
/// let mods = ShortcutModifiers {
///     primary: true,
///     shift: false,
///     alt: false,
/// };
/// let editing = ShortcutContext {
///     editable: true,
///     repeat: false,
///     composing: false,
/// };
/// assert_eq!(shortcut_action("z", mods, editing), None, "text owns undo");
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ShortcutContext {
    /// The browser generated a repeat for a held key.
    pub repeat: bool,
    /// The input method is composing text.
    pub composing: bool,
    /// The target or an effective ancestor accepts text editing.
    pub editable: bool,
}

/// Returns shortcut intent for `key` with active `modifiers` and delivery `context`, or None when not admitted.
///
/// Rejects repeat and composing events. Editable ancestry blocks Z history shortcuts but permits primary-K
/// palette. The adapter supplies actual IME state and performs preventDefault only for an admitted intent.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::workspace::{
///     ShortcutAction,
///     ShortcutContext,
///     ShortcutModifiers,
///     shortcut_action,
/// };
/// assert_eq!(
///     shortcut_action(
///         "z",
///         ShortcutModifiers {
///             primary: true,
///             shift: true,
///             alt: false
///         },
///         ShortcutContext {
///             repeat: false,
///             composing: false,
///             editable: false
///         }
///     ),
///     Some(ShortcutAction::Redo),
///     "editor redo"
/// );
/// assert_eq!(
///     shortcut_action(
///         "z",
///         ShortcutModifiers {
///             primary: true,
///             shift: true,
///             alt: false
///         },
///         ShortcutContext {
///             repeat: false,
///             composing: false,
///             editable: true
///         }
///     ),
///     None,
///     "preserve text redo"
/// );
/// ```
#[must_use = "route only permitted shortcuts"]
#[inline]
pub fn shortcut_action(
    key: &str,
    modifiers: ShortcutModifiers,
    context: ShortcutContext,
) -> Option<ShortcutAction> {
    let ShortcutModifiers { primary, shift, alt } = modifiers;
    let ShortcutContext {
        repeat,
        composing,
        editable,
    } = context;
    if !primary || alt || repeat || composing {
        return None;
    }
    match key.to_ascii_lowercase().as_str() {
        "k" if !shift => Some(ShortcutAction::Palette),
        "z" if !editable => {
            Some(if shift {
                ShortcutAction::Redo
            } else {
                ShortcutAction::Undo
            })
        }
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Monotonic deferred-focus identity local to one `FocusRequests` owner.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::workspace::{FocusRequest, FocusRequests};
/// let mut requests = FocusRequests::default();
/// let current: Option<FocusRequest> = requests.issue();
/// assert!(
///     current.is_some_and(|token| requests.is_current(token)),
///     "current request"
/// );
/// ```
pub struct FocusRequest(
    /// Nonzero issued counter; never wraps.
    u64,
);
#[derive(Debug)]
/// Single outstanding deferred-focus request with permanent exhaustion refusal.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::workspace::FocusRequests;
/// let mut requests = FocusRequests::default();
/// let token = requests.issue();
/// requests.cancel();
/// assert!(
///     token.is_some_and(|current| !requests.is_current(current)),
///     "cancel retires focus"
/// );
/// ```
pub struct FocusRequests {
    /// Remaining nonzero request identifiers.
    remaining: RangeInclusive<u64>,
    /// Sole admitted focus callback token, or None after cancellation/exhaustion.
    active: Option<FocusRequest>,
}
impl Default for FocusRequests {
    /// Return a fresh queue with every nonzero identifier available.
    ///
    /// Issuing a second focus request retires the first.
    /// See [`focus_replacement_retires_stale_tokens`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/navigation.rs).
    #[inline]
    fn default() -> Self {
        Self {
            remaining: 1..=u64::MAX,
            active: None,
        }
    }
}
impl FocusRequests {
    /// Retires the prior request and returns a fresh token, or None at counter exhaustion; never reuses authority.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::workspace::FocusRequests;
    /// let mut requests = FocusRequests::default();
    /// let token = requests.issue();
    /// assert_ne!(token, None, "fresh identity");
    /// assert_ne!(requests.issue(), token, "never reuse");
    /// ```
    #[inline]
    pub fn issue(&mut self) -> Option<FocusRequest> {
        self.cancel();
        let token = FocusRequest(self.remaining.next()?);
        self.active = Some(token);
        Some(token)
    }

    /// Retires any active request without resetting the counter.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::workspace::FocusRequests;
    /// let mut requests = FocusRequests::default();
    /// let token = requests.issue();
    /// assert!(token.is_some_and(|key| requests.is_current(key)), "issued");
    /// requests.cancel();
    /// assert!(
    ///     token.is_some_and(|key| !requests.is_current(key)),
    ///     "retired"
    /// );
    /// ```
    #[inline]
    pub const fn cancel(&mut self) { self.active = None; }

    /// Returns whether `token` is this owner's sole active request; does not consume it.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::workspace::FocusRequests;
    /// let mut requests = FocusRequests::default();
    /// let token = requests.issue();
    /// assert!(token.is_some_and(|key| requests.is_current(key)), "issued");
    /// requests.cancel();
    /// assert!(
    ///     token.is_some_and(|key| !requests.is_current(key)),
    ///     "retired"
    /// );
    /// ```
    #[must_use = "reject retired focus requests"]
    #[inline]
    pub fn is_current(
        &self,
        token: FocusRequest,
    ) -> bool {
        self.active == Some(token)
    }
}
/// Maximum UTF-8 JSON bytes accepted/emitted for browser workspace preferences.
pub const MAX_PREFERENCES_BYTES: usize = 4096;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
/// Browser workspace identity, unrelated to selected firmware screen or dashboard view.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::workspace::Workspace;
/// assert_eq!(Workspace::default(), Workspace::Views, "initial workspace");
/// ```
pub enum Workspace {
    #[default]
    /// Dashboard views, widgets and appearance editing; default workspace.
    Views,
    /// Device orientation, buttons, startup, RGB and connection configuration.
    Device,
    /// Data sources, history, fuel assumptions and warning rules.
    DataWarnings,
    /// JSON/files, simulation evidence and event diagnostics.
    Diagnostics,
    /// Explicit helper checks/build/inspection/flash controls.
    BuildFlash,
    /// Read-only ECU research/reference evidence.
    EcuReference,
}
impl Workspace {
    /// Stable visible tab order used by keyboard navigation.
    pub const ALL: [Self; 6] = [
        Self::Views,
        Self::Device,
        Self::DataWarnings,
        Self::Diagnostics,
        Self::BuildFlash,
        Self::EcuReference,
    ];

    /// Returns this workspace's index in ALL, always within 0..6.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::workspace::Workspace;
    /// assert_eq!(Workspace::Device.index(), 1, "second tab");
    /// ```
    #[must_use = "use the stable navigation order"]
    #[inline]
    pub const fn index(self) -> usize {
        match self {
            Self::Views => 0,
            Self::Device => 1,
            Self::DataWarnings => 2,
            Self::Diagnostics => 3,
            Self::BuildFlash => 4,
            Self::EcuReference => 5,
        }
    }

    /// Returns the visible tab label.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::workspace::Workspace;
    /// assert_eq!(
    ///     Workspace::BuildFlash.label(),
    ///     "Build & Flash",
    ///     "action panel"
    /// );
    /// ```
    #[must_use = "report the current state"]
    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Views => "Views",
            Self::Device => "Device",
            Self::DataWarnings => "Data & warnings",
            Self::Diagnostics => "Diagnostics",
            Self::BuildFlash => "Build & Flash",
            Self::EcuReference => "ECU Reference",
        }
    }

    /// Returns the stable DOM identifier suffix; distinct from serialized enum spelling.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::workspace::Workspace;
    /// assert_eq!(
    ///     Workspace::DataWarnings.id(),
    ///     "data-warnings",
    ///     "stable identifier"
    /// );
    /// ```
    #[must_use = "address the matching control"]
    #[inline]
    pub const fn id(self) -> &'static str {
        match self {
            Self::Views => "views",
            Self::Device => "device",
            Self::DataWarnings => "data-warnings",
            Self::Diagnostics => "diagnostics",
            Self::BuildFlash => "build-flash",
            Self::EcuReference => "ecu-reference",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
/// Persisted collapsible inspector group identity, shared by registry navigation and DOM anchors.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::workspace::{GroupId, WorkspaceState};
/// assert!(
///     WorkspaceState::default().expanded(GroupId::Layout),
///     "show layout"
/// );
/// ```
pub enum GroupId {
    /// BLE connection configuration and prototype limits.
    Ble,
    /// Widget size, placement and view membership.
    Layout,
    /// Numeric readout settings and units.
    Readout,
    /// Gauge shape, range and appearance.
    Gauge,
    /// Per-widget history and extrema display.
    HistoryStatistics,
    /// Per-widget warning thresholds/behavior.
    Warnings,
    /// Colour/font and portable appearance presets.
    Appearance,
    /// Button and encoder assignments.
    Bindings,
    /// RGB status policy.
    Indicator,
    /// Shared channel history duration.
    Channels,
    /// Qualified channel-source configuration.
    Sources,
    /// Fuel assumption and equivalent AFR reference.
    Fuel,
    /// Combined warning rules and ordering.
    CombinedWarnings,
    /// Timing/control simulation settings.
    Simulation,
    /// JSON import/export and project files.
    Files,
    /// Resource/performance observations with provenance.
    Measurements,
}
impl GroupId {
    /// Returns the stable DOM group-anchor suffix used by field navigation.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::workspace::GroupId;
    /// assert_eq!(
    ///     GroupId::HistoryStatistics.id(),
    ///     "history-statistics",
    ///     "disclosure identifier"
    /// );
    /// ```
    #[must_use = "address the matching control"]
    #[inline]
    pub const fn id(self) -> &'static str {
        match self {
            Self::Layout => "layout",
            Self::Readout => "readout",
            Self::Gauge => "gauge",
            Self::HistoryStatistics => "history-statistics",
            Self::Warnings => "warnings",
            Self::Appearance => "appearance",
            Self::Ble => "ble",
            Self::Bindings => "bindings",
            Self::Indicator => "indicator",
            Self::Channels => "channels",
            Self::Sources => "sources",
            Self::Fuel => "fuel",
            Self::CombinedWarnings => "combined-warnings",
            Self::Simulation => "simulation",
            Self::Files => "files",
            Self::Measurements => "measurements",
        }
    }

    /// Returns the visible collapsible-group heading.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::workspace::GroupId;
    /// assert_eq!(GroupId::Layout.label(), "Layout", "geometry controls");
    /// ```
    #[must_use = "report the current state"]
    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Layout => "Layout",
            Self::Readout => "Readout",
            Self::Gauge => "Gauge",
            Self::HistoryStatistics => "History & statistics",
            Self::Warnings => "Warnings",
            Self::Appearance => "Appearance",
            Self::Ble => "Bluetooth connection",
            Self::Bindings => "Buttons & encoder",
            Self::Indicator => "RGB indicator",
            Self::Channels => "Channel history",
            Self::Sources => "Channel sources",
            Self::Fuel => "Fuel & AFR",
            Self::CombinedWarnings => "Combined warnings",
            Self::Simulation => "Timing simulation",
            Self::Files => "Configuration files",
            Self::Measurements => "Measurements",
        }
    }
}
#[derive(Clone, Copy, Debug)]
/// Manual tab-focus movement; changing focus does not activate the workspace.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::workspace::{TabKey, Workspace, WorkspaceState};
/// let mut state = WorkspaceState::default();
/// let mut focus = |key| {
///     state.focus(key);
///     state.focused()
/// };
/// assert_eq!(
///     focus(TabKey::Previous),
///     Workspace::EcuReference,
///     "wrap to final tab"
/// );
/// ```
pub enum TabKey {
    /// Move left, wrapping from first to last.
    Previous,
    /// Move right, wrapping from last to first.
    Next,
    /// Focus the first tab.
    First,
    /// Focus the last tab.
    Last,
}
#[derive(Clone, Debug, PartialEq, Eq)]
/// Browser-only active tab, roving focus and persistent expanded groups.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::workspace::{TabKey, Workspace, WorkspaceState};
/// let mut state = WorkspaceState::default();
/// state.focus(TabKey::Next);
/// assert_eq!(
///     state.active(),
///     Workspace::Views,
///     "focus leaves panel visible"
/// );
/// ```
pub struct WorkspaceState {
    /// Workspace whose panel is visible.
    active: Workspace,
    /// Roving tab stop, possibly different from visible panel during arrow navigation.
    focused: Workspace,
    /// Expanded groups across all workspaces, stored without duplicates.
    expanded: BTreeSet<GroupId>,
}
impl Default for WorkspaceState {
    /// Returns Views active/focused with Layout, Readout, Bindings, BLE, Channels and Files expanded.
    ///
    /// Arrow navigation from Views does not change the active panel.
    /// See [`workspace_commands_check_current_selection`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/navigation.rs).
    #[inline]
    fn default() -> Self {
        Self {
            active: Workspace::Views,
            focused: Workspace::Views,
            expanded: [
                GroupId::Layout,
                GroupId::Readout,
                GroupId::Bindings,
                GroupId::Ble,
                GroupId::Channels,
                GroupId::Files,
            ]
            .into_iter()
            .collect(),
        }
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// Strict versioned browser JSON preferences; contains no editor/project values.
struct Preferences {
    /// Only schema version one is accepted.
    version: u16,
    /// Workspace restored as both active and focused.
    active: Workspace,
    /// Serialized expanded groups; duplicate entries are rejected on restore.
    expanded: Vec<GroupId>,
}
impl WorkspaceState {
    /// Returns the visible workspace.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::workspace::{Workspace, WorkspaceState};
    /// assert_eq!(
    ///     WorkspaceState::default().active(),
    ///     Workspace::Views,
    ///     "restore default"
    /// );
    /// ```
    #[must_use = "render the active workspace"]
    #[inline]
    pub const fn active(&self) -> Workspace { self.active }

    /// Returns the roving tab-focus workspace, which need not be active.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::workspace::{TabKey, Workspace, WorkspaceState};
    /// let mut state = WorkspaceState::default();
    /// state.focus(TabKey::Next);
    /// assert_eq!(state.focused(), Workspace::Device, "next tab");
    /// ```
    #[must_use = "distinguish keyboard focus from activation"]
    #[inline]
    pub const fn focused(&self) -> Workspace { self.focused }

    /// Returns whether `group` is currently expanded, regardless of active workspace.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::workspace::{GroupId, WorkspaceState};
    /// assert!(
    ///     WorkspaceState::default().expanded(GroupId::Files),
    ///     "files initially open"
    /// );
    /// ```
    #[must_use = "respect the disclosure state"]
    #[inline]
    pub fn expanded(
        &self,
        group: GroupId,
    ) -> bool {
        self.expanded.contains(&group)
    }

    /// Moves roving focus according to `key`, wrapping adjacent navigation without changing the active panel.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::workspace::{TabKey, Workspace, WorkspaceState};
    /// let mut state = WorkspaceState::default();
    /// state.focus(TabKey::Last);
    /// state.focus(TabKey::Next);
    /// assert_eq!(state.focused(), Workspace::Views, "wrap forward");
    /// ```
    #[inline]
    pub fn focus(
        &mut self,
        key: TabKey,
    ) {
        let [first, _, _, _, _, last] = Workspace::ALL;
        let index = self.focused.index();
        self.focused = match key {
            TabKey::First => first,
            TabKey::Last => last,
            TabKey::Previous => {
                index
                    .checked_sub(1)
                    .and_then(|prior| Workspace::ALL.get(prior))
                    .copied()
                    .unwrap_or(last)
            }
            TabKey::Next => Workspace::ALL.get(index.strict_add(1)).copied().unwrap_or(first),
        };
    }

    /// Activates the currently focused tab without changing expanded groups.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::workspace::{TabKey, Workspace, WorkspaceState};
    /// let mut state = WorkspaceState::default();
    /// state.focus(TabKey::Next);
    /// state.activate_focused();
    /// assert_eq!(state.active(), Workspace::Device, "show focused panel");
    /// ```
    #[inline]
    pub const fn activate_focused(&mut self) { self.active = self.focused; }

    /// Sets `workspace` active and focused, retaining expanded-group state.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::workspace::{Workspace, WorkspaceState};
    /// let mut state = WorkspaceState::default();
    /// state.activate(Workspace::Diagnostics);
    /// assert_eq!(state.focused(), Workspace::Diagnostics, "align tab focus");
    /// ```
    #[inline]
    pub const fn activate(
        &mut self,
        workspace: Workspace,
    ) {
        self.active = workspace;
        self.focused = workspace;
    }

    /// Activates/focuses `workspace` and expands `group`; no group/workspace compatibility inference is performed.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::workspace::{GroupId, Workspace, WorkspaceState};
    /// let mut state = WorkspaceState::default();
    /// state.open(Workspace::Views, GroupId::Gauge);
    /// assert!(state.expanded(GroupId::Gauge), "reveal gauge controls");
    /// ```
    #[inline]
    pub fn open(
        &mut self,
        workspace: Workspace,
        group: GroupId,
    ) {
        self.activate(workspace);
        self.expanded.extend([group]);
    }

    /// Sets `group` membership to `expanded` without changing active workspace or focus.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::workspace::{GroupId, WorkspaceState};
    /// let mut state = WorkspaceState::default();
    /// state.set_expanded(GroupId::Layout, false);
    /// assert!(!state.expanded(GroupId::Layout), "collapse layout");
    /// ```
    #[inline]
    pub fn set_expanded(
        &mut self,
        group: GroupId,
        expanded: bool,
    ) {
        if expanded {
            self.expanded.extend([group]);
        } else {
            self.expanded.retain(|candidate| *candidate != group);
        }
    }

    /// Returns version-one JSON for active workspace and sorted expanded groups, or encoding/4-KiB-bound error.
    /// Does not persist it and omits transient focused-tab state.
    ///
    /// # Errors
    ///
    /// Reports serialization failure or encoded preferences exceeding the storage limit.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::workspace::{WorkspaceState,Workspace};
    /// let mut state=WorkspaceState::default();
    /// state.activate(Workspace::Device);
    /// let encoded=state.preferences();
    /// assert_ne!(encoded,Err("Workspace preferences exceed 4 KiB"),"bounded settings");
    /// assert!(matches!(encoded,Ok(text) if WorkspaceState::from_preferences(Some(&text)).0==state),"recover panel and groups");
    /// ```
    #[inline]
    pub fn preferences(&self) -> Result<String, &'static str> {
        let text = serde_json::to_string(&Preferences {
            version: 1,
            active: self.active,
            expanded: self.expanded.iter().copied().collect(),
        })
        .map_err(|_cause| "Workspace preferences could not be encoded")?;
        if text.len() > MAX_PREFERENCES_BYTES {
            return Err("Workspace preferences exceed 4 KiB");
        }
        Ok(text)
    }

    /// Returns restored preferences from optional `text`, plus a warning on invalid/oversize/version/duplicate input.
    /// None returns defaults without warning; invalid input returns defaults with warning and never partially restores.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::workspace::{Workspace, WorkspaceState};
    /// let (state, warning) = WorkspaceState::from_preferences(Some("{}"));
    /// assert_eq!(state.active(), Workspace::Views, "fallback");
    /// assert!(warning.is_some(), "report rejection");
    /// ```
    #[must_use = "report rejected persisted preferences"]
    #[inline]
    pub fn from_preferences(text: Option<&str>) -> (Self, Option<&'static str>) {
        let Some(saved) = text else {
            return (Self::default(), None);
        };
        let fail = || (Self::default(), Some("Workspace preferences are invalid; using Views"));
        if saved.len() > MAX_PREFERENCES_BYTES {
            return fail();
        }
        let Ok(pref) = serde_json::from_str::<Preferences>(saved) else {
            return fail();
        };
        let expanded = pref.expanded.iter().copied().collect::<BTreeSet<_>>();
        if pref.version != 1 || expanded.len() != pref.expanded.len() {
            return fail();
        }
        (
            Self {
                active: pref.active,
                focused: pref.active,
                expanded,
            },
            None,
        )
    }
}

#[cfg(test)]
/// Deferred focus identity exhaustion must retire the previous callback without wrapping.
mod focus_tests {
    use super::*;
    #[test]
    /// Issuing at MAX returns None and invalidates the prior MAX token.
    ///
    /// # Panics
    ///
    /// Panics if exhaustion reuses a focus token or leaves the previous request active.
    fn exhausted_request_retires_previous_without_wrapping() {
        let old = FocusRequest(u64::MAX - 1);
        let mut state = FocusRequests {
            remaining: u64::MAX..=u64::MAX,
            active: Some(old),
        };
        let last = FocusRequest(u64::MAX);
        assert_eq!(state.issue(), Some(last));
        assert!(state.is_current(last));
        assert_eq!(state.issue(), None);
        assert!(!state.is_current(last));
        assert!(!state.is_current(old));
    }
    /// Returns unit after validating selection-bound duplication command availability.
    ///
    /// # Errors
    ///
    /// Reports a changed default panel, mismatched target or incorrect placement check.
    #[test]
    fn workspace_commands_check_current_selection() -> Result<(), String> {
        use crate::fixture_checks::{Checked as _, check, check_eq};
        use crate::transactions::Selection;
        let mut editor = Editor::try_default().checked()?;
        let mut workspace = WorkspaceState::default();
        check_eq!(workspace.active(), Workspace::Views);
        workspace.focus(TabKey::Previous);
        check_eq!(workspace.focused(), Workspace::EcuReference);
        check_eq!(workspace.active(), Workspace::Views);
        let view = Command::selected_view(&editor);
        check_eq!(view.availability(&editor, editor.stamp()), None);
        check_eq!(
            editor.select(Selection {
                view: 1,
                widget: Some(1)
            }),
            Ok(editor.revision())
        );
        let command = Command::selected_widget(&editor);
        check!(matches!(command, Command::DuplicateWidget(Some(_))));
        let available = command.availability(&editor, editor.stamp());
        check!(matches!(
            available,
            None | Some("No free space for this widget size in its view")
        ));
        Ok(())
    }
    /// Returns unit after issuing a newer focus request.
    ///
    /// # Errors
    ///
    /// Reports a missing token, a reused identity or stale focus authority.
    #[test]
    fn focus_replacement_retires_stale_tokens() -> Result<(), String> {
        use crate::fixture_checks::{Checked as _, check};
        let mut requests = FocusRequests::default();
        let first = requests.issue().checked()?;
        let second = requests.issue().checked()?;
        check!(first != second);
        check!(!requests.is_current(first));
        check!(requests.is_current(second));
        Ok(())
    }
}
