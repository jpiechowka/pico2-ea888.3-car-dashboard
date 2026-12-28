//! Revision-bound context actions shared by the browser and native tests.
//!
//! # Examples
//!
//! ```
//! use dashboard_configurator::widget_actions::menu_position;
//! let point = menu_position(
//!     (990.0_f64, 790.0_f64),
//!     (250.0_f64, 300.0_f64),
//!     (1000.0_f64, 800.0_f64),
//! );
//! assert_eq!(
//!     point,
//!     Some((742.0_f64, 492.0_f64)),
//!     "leave eight pixels at each trailing edge"
//! );
//! ```

use dashboard_config::{Geometry, Placement};

use crate::editor::{Edit, Editor, EditorError, FieldToken, Revision, Selection};
use crate::geometry::PanelPoint;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// One-cell movement in resolved logical grid coordinates, independent of mounting flip.
///
/// # Examples
///
/// ```
/// use dashboard_config::{Placement, Span};
/// use dashboard_configurator::widget_actions::Direction;
///
/// let tile = Placement {
///     column: 0,
///     row: 0,
///     span: Span::OneByOne,
/// };
/// assert_eq!(Direction::Left.placement(tile), None, "left edge");
/// ```
pub enum Direction {
    /// Decrease column by one.
    Left,
    /// Increase column by one.
    Right,
    /// Decrease row by one.
    Up,
    /// Increase row by one.
    Down,
}

impl Direction {
    /// Returns `old` moved one landscape-grid cell, or None if the original/result rectangle is outside the grid.
    /// Does not check other widgets; overlap can remain an inspectable invalid draft during layout repair.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{Placement, Span};
    /// use dashboard_configurator::widget_actions::Direction;
    ///
    /// let tile = Placement {
    ///     column: 0,
    ///     row: 0,
    ///     span: Span::OneByOne,
    /// };
    /// assert_eq!(Direction::Up.placement(tile), None, "top edge");
    /// assert_eq!(
    ///     Direction::Right.placement(tile),
    ///     Some(Placement { column: 1, ..tile }),
    ///     "one column"
    /// );
    /// ```
    #[inline]
    #[must_use = "Inspect the landscape placement before applying it."]
    pub fn placement(
        self,
        old: Placement,
    ) -> Option<Placement> {
        self.placement_in(Geometry::Landscape, old)
    }

    /// Returns `old` moved one cell within `geometry`, or None for an invalid original, arithmetic boundary or
    /// out-of-grid result. Preserves span and does not perform overlap validation.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{Geometry, Placement, Span};
    /// use dashboard_configurator::widget_actions::Direction;
    ///
    /// let tile = Placement {
    ///     column: 0,
    ///     row: 0,
    ///     span: Span::OneByOne,
    /// };
    /// let wide = Placement {
    ///     span: Span::TwoByOne,
    ///     ..tile
    /// };
    /// assert_eq!(
    ///     Direction::Right.placement_in(Geometry::Portrait, wide),
    ///     None,
    ///     "portrait has only two columns"
    /// );
    /// assert_eq!(
    ///     Direction::Down.placement_in(Geometry::Portrait, wide),
    ///     Some(Placement { row: 1, ..wide }),
    ///     "preserve span"
    /// );
    /// ```
    #[inline]
    #[must_use = "Inspect the resolved placement before applying it."]
    pub fn placement_in(
        self,
        geometry: Geometry,
        old: Placement,
    ) -> Option<Placement> {
        // Validate the source span even when a step would move it back into bounds.
        old.rect_in(geometry).map(|_| ())?;
        let mut next = old;
        match self {
            Self::Left => next.column = next.column.checked_sub(1)?,
            Self::Right => next.column = next.column.checked_add(1)?,
            Self::Up => next.row = next.row.checked_sub(1)?,
            Self::Down => next.row = next.row.checked_add(1)?,
        }
        next.rect_in(geometry).map(|_| next)
    }
}

#[derive(Clone, Debug)]
/// Revision/selection-bound context snapshot allowing repair actions on retained layout drafts.
///
/// # Examples
///
/// ```
/// use dashboard_configurator::editor::Editor;
/// use dashboard_configurator::widget_actions::WidgetMenu;
///
/// let initial = Editor::try_default();
/// assert!(initial.is_ok(), "default editor admitted");
/// if let Ok(mut editor) = initial {
///     assert_eq!(editor.revision().get(), 0, "fresh editor");
///     let menu=WidgetMenu::open(&mut editor,1,None);
///     assert!(matches!(menu,Ok(open) if open.target()==1),"capture the selected widget");
/// }
/// ```
pub struct WidgetMenu {
    /// Field authority captured after initial target selection, refreshed only by this menu's selection action.
    token: FieldToken,
    /// Widget currently addressed by move/delete actions.
    target: u16,
    /// Selected view captured when the menu opened.
    view: u8,
    /// Target and overlapping widgets in reverse paint order, with captured display labels.
    widgets: Vec<(u16, String)>,
}

impl WidgetMenu {
    /// Selects `target` in `editor` and returns a menu snapshot, including same-view widgets under optional panel-pixel
    /// `point`. None includes only the target.
    ///
    /// Browser callers must first prove current canvas geometry and editable state.
    ///
    /// # Errors
    /// Return lookup or selection errors. A failed view lookup can follow a selection change.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_configurator::editor::{Editor, EditorError};
    /// use dashboard_configurator::widget_actions::WidgetMenu;
    ///
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let missing = WidgetMenu::open(&mut editor, u16::MAX, None);
    ///     assert!(
    ///         matches!(missing, Err(EditorError::MissingWidget(u16::MAX))),
    ///         "reject unknown ID"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn open(
        editor: &mut Editor,
        target: u16,
        point: Option<PanelPoint>,
    ) -> Result<Self, EditorError> {
        let view = editor
            .editing_config()
            .widgets
            .iter()
            .find(|widget| widget.id == target)
            .ok_or(EditorError::MissingWidget(target))?
            .view;
        // Field authority includes the accepted revision and editor owner.
        let token = editor
            .select(Selection {
                view,
                widget: Some(target),
            })
            .map(|_| editor.field_token())?;
        let geometry = editor
            .editing_config()
            .view_orientation(view)
            .ok_or(EditorError::MissingView(view))?
            .geometry();
        let widgets = editor
            .editing_config()
            .widgets
            .iter()
            .rev()
            .filter(|widget| {
                widget.view == view
                    && (widget.id == target
                        || point.is_some_and(|pixel| {
                            widget.placement.rect_in(geometry).is_some_and(|rect| {
                                (f64::from(rect.x)..(f64::from(rect.x) + f64::from(rect.width))).contains(&pixel.x)
                                    && (f64::from(rect.y)..(f64::from(rect.y) + f64::from(rect.height)))
                                        .contains(&pixel.y)
                            })
                        }))
            })
            .map(|widget| (widget.id, widget.label.to_string()))
            .collect();
        Ok(Self {
            token,
            target,
            view,
            widgets,
        })
    }

    /// Returns the captured/current menu widget ID; not independent proof that it remains editable.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_configurator::editor::Editor;
    /// use dashboard_configurator::widget_actions::WidgetMenu;
    ///
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let menu = WidgetMenu::open(&mut editor, 1, None);
    ///     assert_eq!(
    ///         menu.map(|actions| WidgetMenu::target(&actions)),
    ///         Ok(1_u16),
    ///         "selected ID"
    ///     );
    /// }
    /// ```
    #[inline]
    #[must_use = "Use the captured widget ID."]
    pub const fn target(&self) -> u16 { self.target }

    /// Returns captured ID/label pairs in reverse paint order for overlap selection; labels do not refresh
    /// automatically.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_configurator::editor::Editor;
    /// use dashboard_configurator::widget_actions::WidgetMenu;
    ///
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let menu = WidgetMenu::open(&mut editor, 1, None);
    ///     assert_eq!(
    ///         menu.map(|actions| WidgetMenu::widgets(&actions).len()),
    ///         Ok(1_usize),
    ///         "no point supplied"
    ///     );
    /// }
    /// ```
    #[inline]
    #[must_use = "Use the captured menu choices."]
    pub fn widgets(&self) -> &[(u16, String)] { &self.widgets }

    /// Returns whether `editor` still matches this menu's field token and permits layout editing.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_configurator::editor::Editor;
    /// use dashboard_configurator::widget_actions::WidgetMenu;
    ///
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// let separate = Editor::try_default();
    /// assert!(separate.is_ok(), "independent editor admitted");
    /// if let (Ok(mut editor), Ok(replacement)) = (initial, separate) {
    ///     assert_ne!(editor.stamp(), replacement.stamp(), "distinct owners");
    ///     let menu = WidgetMenu::open(&mut editor, 1, None);
    ///     let current = menu.map(|actions| {
    ///         (
    ///             WidgetMenu::is_current(&actions, &editor),
    ///             actions.is_current(&replacement),
    ///         )
    ///     });
    ///     assert_eq!(current, Ok((true, false)), "only the original editor");
    /// }
    /// ```
    #[inline]
    #[must_use = "Check editor authority before displaying available actions."]
    pub fn is_current(
        &self,
        editor: &Editor,
    ) -> bool {
        self.token == editor.field_token() && editor.can_edit_layout()
    }

    /// Returns success for current editable `editor`, otherwise `StaleToken`; performs no mutation.
    ///
    /// A menu cannot move a widget in another editor, as shown in
    /// [`moves_require_a_valid_source_and_current_editor`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/widget_actions.rs).
    ///
    /// # Errors
    /// Return `EditorError::StaleToken` for a replaced editor, changed token or blocked layout.
    fn check(
        &self,
        editor: &Editor,
    ) -> Result<(), EditorError> {
        if self.is_current(editor) {
            Ok(())
        } else {
            Err(EditorError::StaleToken)
        }
    }

    /// Selects captured candidate `id` in `editor`; returns the action revision and refreshes this menu's target/token.
    ///
    /// # Errors
    /// Reject stale menus, unlisted IDs or failed editor selections without refreshing authority.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_configurator::editor::{Editor, EditorError};
    /// use dashboard_configurator::widget_actions::WidgetMenu;
    ///
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let menu = WidgetMenu::open(&mut editor, 1, None);
    ///     let selected =
    ///         menu.and_then(|mut actions| WidgetMenu::select(&mut actions, &mut editor, 2));
    ///     assert_eq!(
    ///         selected,
    ///         Err(EditorError::MissingWidget(2)),
    ///         "uncaptured candidate"
    ///     );
    /// }
    /// ```
    #[inline]
    pub fn select(
        &mut self,
        editor: &mut Editor,
        id: u16,
    ) -> Result<Revision, EditorError> {
        self.check(editor)?;
        if !self.widgets.iter().any(|widget| widget.0 == id) {
            return Err(EditorError::MissingWidget(id));
        }
        let revision = editor.select(Selection {
            view: self.view,
            widget: Some(id),
        })?;
        self.target = id;
        self.token = editor.field_token();
        Ok(revision)
    }

    /// Returns whether the current target in `editor` can move one cell in `direction` within its resolved geometry.
    /// False covers stale authority, missing target/view and grid boundary; overlap with another widget is
    /// intentionally allowed.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_configurator::editor::Editor;
    /// use dashboard_configurator::widget_actions::{Direction, WidgetMenu};
    ///
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// if let Ok(mut editor) = initial {
    ///     assert_eq!(editor.revision().get(), 0, "fresh editor");
    ///     let menu = WidgetMenu::open(&mut editor, 1, None);
    ///     let allowed = menu.map(|actions| WidgetMenu::can_move(&actions, &editor, Direction::Left));
    ///     assert_eq!(allowed, Ok(false), "first column");
    /// }
    /// ```
    #[inline]
    #[must_use = "Use this check to enable a one-cell move."]
    pub fn can_move(
        &self,
        editor: &Editor,
        direction: Direction,
    ) -> bool {
        self.is_current(editor)
            && editor
                .editing_config()
                .widgets
                .iter()
                .find(|widget| widget.id == self.target)
                .is_some_and(|widget| {
                    editor
                        .editing_config()
                        .view_orientation(widget.view)
                        .and_then(|orientation| direction.placement_in(orientation.geometry(), widget.placement))
                        .is_some()
                })
    }

    /// Applies a one-cell `direction` move to this target in `editor`; returns current revision unchanged at grid
    /// boundaries. A committed or retained-invalid edit retires the captured field token.
    ///
    /// # Errors
    /// Propagate stale, lookup or validation errors. The editor keeps rejected overlapping layouts for repair.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_configurator::editor::{Editor, EditorError};
    /// use dashboard_configurator::widget_actions::{Direction, WidgetMenu};
    ///
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// let separate = Editor::try_default();
    /// assert!(separate.is_ok(), "independent editor admitted");
    /// if let (Ok(mut editor), Ok(mut another_editor)) = (initial, separate) {
    ///     assert_ne!(editor.stamp(), another_editor.stamp(), "distinct owners");
    ///     let menu = WidgetMenu::open(&mut editor, 1, None);
    ///     let revision = editor.revision();
    ///     let boundary = menu
    ///         .as_ref()
    ///         .map(|actions| WidgetMenu::move_widget(actions, &mut editor, Direction::Left));
    ///     assert_eq!(boundary, Ok(Ok(revision)), "no-op on left edge");
    ///     let foreign = menu.and_then(|actions| {
    ///         WidgetMenu::move_widget(&actions, &mut another_editor, Direction::Down)
    ///     });
    ///     assert_eq!(foreign, Err(EditorError::StaleToken), "foreign editor");
    /// }
    /// ```
    #[inline]
    pub fn move_widget(
        &self,
        editor: &mut Editor,
        direction: Direction,
    ) -> Result<Revision, EditorError> {
        self.check(editor)?;
        let widget = editor
            .editing_config()
            .widgets
            .iter()
            .find(|widget| widget.id == self.target)
            .ok_or(EditorError::MissingWidget(self.target))?;
        let Some(placement) = direction.placement_in(
            editor
                .editing_config()
                .view_orientation(widget.view)
                .ok_or(EditorError::MissingView(widget.view))?
                .geometry(),
            widget.placement,
        ) else {
            return Ok(editor.revision());
        };
        editor.apply_if_current(
            self.token,
            Edit::PlaceWidget {
                id: self.target,
                placement,
            },
        )
    }

    /// Deletes this captured target from `editor` through token-checked admission; returns new revision or editor
    /// rejection. Deletion can repair a retained invalid layout.
    ///
    /// # Errors
    /// Propagate stale, missing-widget or validation errors without refreshing menu authority.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_configurator::editor::{Editor, EditorError};
    /// use dashboard_configurator::widget_actions::WidgetMenu;
    ///
    /// let initial = Editor::try_default();
    /// assert!(initial.is_ok(), "default editor admitted");
    /// let separate = Editor::try_default();
    /// assert!(separate.is_ok(), "independent editor admitted");
    /// if let (Ok(mut editor), Ok(mut another_editor)) = (initial, separate) {
    ///     assert_ne!(editor.stamp(), another_editor.stamp(), "distinct owners");
    ///     let menu = WidgetMenu::open(&mut editor, 1, None);
    ///     let deleted = menu.and_then(|actions| WidgetMenu::delete(&actions, &mut another_editor));
    ///     assert_eq!(deleted, Err(EditorError::StaleToken), "foreign editor");
    /// }
    /// ```
    #[inline]
    pub fn delete(
        &self,
        editor: &mut Editor,
    ) -> Result<Revision, EditorError> {
        editor.apply_if_current(self.token, Edit::DeleteWidget(self.target))
    }
}

/// Returns a viewport-relative CSS-pixel origin for `anchor` and measured menu `size` within `viewport`.
///
/// None rejects nonfinite values or nonpositive sizes; 8-pixel margins apply only on axes above 16 pixels.
/// Oversized menus pin to the leading margin; CSS must constrain their actual extent.
///
/// # Examples
///
/// ```
/// use dashboard_configurator::widget_actions::menu_position;
/// assert_eq!(
///     menu_position(
///         (1.0_f64, 0.0_f64),
///         (0.0_f64, 10.0_f64),
///         (200.0_f64, 120.0_f64)
///     ),
///     None,
///     "zero width"
/// );
/// assert_eq!(
///     menu_position(
///         (1.0_f64, 0.0_f64),
///         (300.0_f64, 200.0_f64),
///         (200.0_f64, 120.0_f64)
///     ),
///     Some((8.0_f64, 8.0_f64)),
///     "oversized menu"
/// );
/// ```
#[inline]
#[must_use = "Position the menu only for valid measurements."]
pub fn menu_position(
    anchor: (f64, f64),
    size: (f64, f64),
    viewport: (f64, f64),
) -> Option<(f64, f64)> {
    /// Returns finite `anchor` clamped for positive `size`/`viewport` CSS pixels, pinning oversized menus to the
    /// leading margin.
    ///
    /// A menu wider than a 100-pixel viewport starts at pixel 8 in
    /// [`viewport_fit_handles_edges_oversized_menus_and_bad_measurements`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/tests/widget_actions.rs).
    fn axis(
        anchor: f64,
        size: f64,
        viewport: f64,
    ) -> f64 {
        let margin = if viewport > 16.0_f64 { 8.0_f64 } else { 0.0_f64 };
        anchor.clamp(margin, (viewport - size - margin).max(margin))
    }

    if ![anchor.0, anchor.1, size.0, size.1, viewport.0, viewport.1]
        .into_iter()
        .all(f64::is_finite)
        || size.0 <= 0.0_f64
        || size.1 <= 0.0_f64
        || viewport.0 <= 0.0_f64
        || viewport.1 <= 0.0_f64
    {
        return None;
    }
    Some((axis(anchor.0, size.0, viewport.0), axis(anchor.1, size.1, viewport.1)))
}

#[cfg(test)]
mod tests {
    //! Geometry and ownership checks independent of browser event routing.
    use dashboard_config::{Geometry, Placement, Span};

    use super::{Direction, Editor, EditorError, WidgetMenu};
    use crate::fixture_checks::{Checked as _, check_eq};

    /// Reject a move into bounds from an invalid span and a stale move in a different editor.
    ///
    /// # Errors
    /// Return a fixture failure or unexpected admission, selection change or revision.
    #[test]
    fn moves_require_a_valid_source_and_current_editor() -> Result<(), String> {
        let outside = Placement {
            column: 1,
            row: 0,
            span: Span::TwoByOne,
        };
        check_eq!(Direction::Left.placement_in(Geometry::Portrait, outside), None);
        let mut original = Editor::try_default().checked()?;
        let menu = WidgetMenu::open(&mut original, 1, None).checked()?;
        let mut other = Editor::try_default().checked()?;
        let before = (other.revision(), other.selection());
        check_eq!(
            menu.move_widget(&mut other, Direction::Down),
            Err(EditorError::StaleToken)
        );
        check_eq!((other.revision(), other.selection()), before);
        Ok(())
    }
}
