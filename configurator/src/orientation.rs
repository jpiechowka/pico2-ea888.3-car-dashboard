//! Deterministic complete search over the eight dashboard cells.
//!
//! # Examples
//!
//! ```
//! use dashboard_config::{default_config,Orientation};
//! use dashboard_configurator::orientation::repack_changed_views;
//! let before=default_config();
//! let mut after=before.clone();
//! after.orientation=Orientation::Portrait;
//! assert!(matches!(repack_changed_views(&before,&mut after),Ok(moved) if moved>0),"changed grid");
//! ```
use core::cmp::Reverse;
use core::iter;

use dashboard_config::{Config, Geometry, Orientation, Placement};

use crate::editor::EditorError;

/// Repack views whose effective geometry differs between `before` and `after`.
/// Returns the number of changed widget placements, preserving vector order/spans.
///
/// # Errors
/// Duplicate IDs or orphan widgets fail before mutation. A later view that cannot
/// fit returns `LayoutCannotFit` after earlier views may have moved. Callers therefore
/// operate on a candidate and publish only after this and full validation succeed.
///
/// # Examples
///
/// ```
/// use dashboard_config::{Orientation, default_config};
/// use dashboard_configurator::editor::EditorError;
/// use dashboard_configurator::orientation::repack_changed_views;
/// let before = default_config();
/// let mut after = before.clone();
/// after.orientation = Orientation::LandscapeInverted;
/// assert_eq!(
///     repack_changed_views(&before, &mut after),
///     Ok(0_usize),
///     "flip retains placements"
/// );
/// after.views.clear();
/// assert_eq!(
///     repack_changed_views(&before, &mut after),
///     Err(EditorError::AmbiguousTarget),
///     "orphan widgets"
/// );
/// ```
#[inline]
pub fn repack_changed_views(
    before: &Config,
    after: &mut Config,
) -> Result<usize, EditorError> {
    // Reject ambiguous inputs before any placement mutation.
    if after
        .views
        .iter()
        .enumerate()
        .any(|(index, view)| after.views.iter().take(index).any(|other| other.id == view.id))
        || after.widgets.iter().enumerate().any(|(index, widget)| {
            after.widgets.iter().take(index).any(|other| other.id == widget.id)
                || !after.views.iter().any(|view| view.id == widget.view)
        })
    {
        return Err(EditorError::AmbiguousTarget);
    }
    let mut moved = 0_usize;
    for view in &after.views {
        let geometry = after
            .view_orientation(view.id)
            .ok_or(EditorError::MissingView(view.id))?
            .geometry();
        if before.view_orientation(view.id).map(Orientation::geometry) == Some(geometry) {
            continue;
        }
        let mut placements: Vec<_> = after
            .widgets
            .iter_mut()
            .filter(|widget| widget.view == view.id)
            .map(|widget| {
                let candidate = widget.placement;
                (&mut widget.placement, candidate)
            })
            .collect();
        if placements.len() > 8 {
            return Err(EditorError::LayoutCannotFit(view.id));
        }
        // Stable ties retain widget order. No placement is committed until the whole view fits.
        placements.sort_by_key(|item| {
            let span = item.1.span;
            Reverse(span.columns().strict_mul(span.rows()))
        });
        if !pack(geometry, &mut placements, 0) {
            return Err(EditorError::LayoutCannotFit(view.id));
        }
        for (destination, placement) in placements {
            if *destination != placement {
                // Each widget belongs to exactly one view in this bounded vector.
                moved = moved.strict_add(1);
                *destination = placement;
            }
        }
    }
    Ok(moved)
}

/// Search the remaining `placements` in `geometry` against the `occupied` cell mask.
///
/// Return true with the first solution or false with every candidate restored.
/// At most eight widgets participate. Try the old position, then alternatives
/// in row-major order. Borrowed destinations are untouched during search.
///
/// Mixed spans preserve their original widget order after a portrait repack in
/// [`mixed_layout_repacking_is_complete_and_retains_overridden_views`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/tests/orientation.rs).
fn pack(
    geometry: Geometry,
    placements: &mut [(&mut Placement, Placement)],
    occupied: u8,
) -> bool {
    let Some((head, rest)) = placements.split_first_mut() else {
        return true;
    };
    let original = head.1;
    let alternatives = (0..geometry.rows())
        .flat_map(|row| {
            (0..geometry.columns()).map(move |column| {
                Placement {
                    row,
                    column,
                    span: original.span,
                }
            })
        })
        .filter(|placement| *placement != original);
    for candidate in iter::once(original).chain(alternatives) {
        if let Some(mask) = candidate.occupied_in(geometry).filter(|mask| mask & occupied == 0)
            && pack(geometry, rest, occupied | mask)
        {
            head.1 = candidate;
            return true;
        }
    }
    false
}
