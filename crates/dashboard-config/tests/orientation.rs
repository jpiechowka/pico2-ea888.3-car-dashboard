#![feature(
    marked_unchecked_type_aliases,
    multiple_supertrait_upcastable,
    must_not_suspend,
    non_exhaustive_omitted_patterns_lint,
    strict_provenance_lints,
    supertrait_item_shadowing,
    unqualified_local_imports
)]
#![cfg_attr(doc, feature(rustdoc_missing_doc_code_examples))]
#![cfg_attr(doc, deny(rustdoc::missing_doc_code_examples))]
#![doc(test(attr(deny(warnings))))]
#![deny(clippy::print_stderr, clippy::print_stdout, unsafe_code)]
//! Shared landscape/portrait geometry, mounting inheritance and migration contracts.

/// Require a typed admission failure before inspecting the repair field.
#[cfg(test)]
#[path = "support/rejected.rs"]
pub mod rejected;
/// Checked fixture setup and failure diagnostics.
#[cfg(test)]
pub mod support;

/// Preserve admission and wire behavior for every case in this suite.
#[cfg(test)]
mod tests {
    use dashboard_config::*;

    use super::rejected::Rejected as _;
    use super::support::{Checked as _, check, check_eq};
    #[cfg(feature = "json")]
    #[test]
    /// A current 2x4 portrait grid imports without treating its rows as landscape coordinates.
    ///
    /// # Errors
    ///
    /// Returns an error for missing JSON fields, a rejected portrait import or a misplaced final cell.
    fn current_json_accepts_a_complete_portrait_grid() -> Result<(), String> {
        let mut value: serde_json::Value =
            serde_json::from_str(include_str!("../../../configs/default.json")).checked()?;
        *value.get_mut("version").checked()? = VERSION.into();
        *value.get_mut("orientation").checked()? = "Portrait".into();
        *value.pointer_mut("/views/0/orientation").checked()? = serde_json::Value::Null;
        let widgets = value
            .get_mut("widgets")
            .and_then(serde_json::Value::as_array_mut)
            .checked()?;
        check_eq!(widgets.len(), 8, "one widget per portrait cell");
        for (row, pair) in widgets.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            for (column, widget) in pair.iter_mut().enumerate() {
                *widget.pointer_mut("/placement/column").checked()? = column.into();
                *widget.pointer_mut("/placement/row").checked()? = row.into();
            }
        }
        let json = serde_json::to_vec(&value).checked()?;
        let parsed = from_json_bytes(&json).map_err(|error| format!("valid 2x4 portrait configuration: {error:?}"))?;
        check_eq!(parsed.config().widgets.get(7).checked()?.placement.row, 3);
        Ok(())
    }

    #[test]
    /// Both grids partition every body pixel exactly once, exclude the header and reject outside hit coordinates.
    ///
    /// # Errors
    ///
    /// Returns an error for the first gap, collision, wrong boundary or out-of-range hit.
    fn every_cell_owns_exactly_its_pixels_and_no_header_pixels() -> Result<(), String> {
        for geometry in Geometry::ALL {
            let mut area = 0;
            let mut mask = 0;
            for row in 0..geometry.rows() {
                for column in 0..geometry.columns() {
                    let placement = Placement {
                        column,
                        row,
                        span: Span::OneByOne,
                    };
                    let rect = placement.rect_in(geometry).checked()?;
                    let occupied = placement.occupied_in(geometry).checked()?;
                    check_eq!(occupied.count_ones(), 1);
                    check_eq!(mask & occupied, 0);
                    mask |= occupied;
                    area += usize::from(rect.width) * usize::from(rect.height);
                    for vertical in rect.y..rect.y + rect.height {
                        for horizontal in rect.x..rect.x + rect.width {
                            check_eq!(
                                geometry.cell_at(i32::from(horizontal), i32::from(vertical)),
                                Some((column, row))
                            );
                        }
                    }
                }
            }
            check_eq!(mask, 255);
            check_eq!(
                area,
                Geometry::PIXELS - usize::from(Geometry::HEADER_HEIGHT * geometry.width())
            );
            for (horizontal, vertical) in [
                (0_i32, 0_i32),
                (0_i32, 25_i32),
                (-1_i32, 26_i32),
                (i32::from(geometry.width()), 26_i32),
                (0_i32, i32::from(geometry.height())),
                (i32::MAX, i32::MAX),
                (i32::MIN, i32::MIN),
            ] {
                check_eq!(geometry.cell_at(horizontal, vertical), None);
            }
        }
        check_eq!(
            (0..=4)
                .map(|row| Geometry::Portrait.row_edge(row))
                .collect::<Option<Vec<_>>>()
                .checked()?,
            [26, 99, 173, 246, 320]
        );
        check_eq!(
            Placement {
                column: 1,
                row: 3,
                span: Span::OneByOne
            }
            .rect_in(Geometry::Portrait),
            Some(PixelRect {
                x: 120,
                y: 246,
                width: 120,
                height: 74
            })
        );
        Ok(())
    }

    #[test]
    /// Exhaust all byte coordinates and spans against independent widened geometry bounds.
    ///
    /// # Errors
    ///
    /// Returns an error for disagreement with the widened fit calculation, rectangle bounds or occupied-cell count.
    fn every_span_and_byte_coordinate_is_checked_without_overflow() -> Result<(), String> {
        for geometry in Geometry::ALL {
            for span in [Span::OneByOne, Span::TwoByOne, Span::TwoByTwo] {
                for row in 0..=u8::MAX {
                    for column in 0..=u8::MAX {
                        let placement = Placement { column, row, span };
                        let fits = u16::from(column) + u16::from(span.columns()) <= u16::from(geometry.columns())
                            && u16::from(row) + u16::from(span.rows()) <= u16::from(geometry.rows());
                        let projected = placement.rect_in(geometry);
                        check_eq!(projected.is_some(), fits);
                        check_eq!(placement.occupied_in(geometry).is_some(), fits);
                        if let Some(rect) = projected {
                            check!(rect.width > 0 && rect.height > 0, "nonempty usable rectangle");
                            check!(rect.x + rect.width <= geometry.width());
                            check!(rect.y + rect.height <= geometry.height());
                            check_eq!(
                                placement.occupied_in(geometry).checked()?.count_ones(),
                                u32::from(span.columns() * span.rows())
                            );
                        }
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    /// All mounting modes roundtrip and inherit correctly; an incompatible view override rejects placement.
    ///
    /// # Errors
    ///
    /// Returns an error for an invalid orientation roundtrip, unexpected fallback or incorrect override rejection.
    fn inherited_and_explicit_geometry_controls_validation_and_roundtrip() -> Result<(), String> {
        for orientation in Orientation::ALL {
            let mut config = default_config();
            config.orientation = orientation;
            let geometry = orientation.geometry();
            let cells = (0..geometry.rows()).flat_map(|row| (0..geometry.columns()).map(move |column| (column, row)));
            check_eq!(config.widgets.len(), cells.clone().count(), "complete default grid");
            for (widget, (column, row)) in config.widgets.iter_mut().zip(cells) {
                widget.placement.column = column;
                widget.placement.row = row;
            }
            check_eq!(config.view_orientation(1), Some(orientation));
            check_eq!(config.view_orientation(200), None);
            let valid = validate(config.clone()).checked()?;
            let mut output = [0; MAX_FILE_BYTES];
            let bytes = encode(&valid, &mut output).checked()?;
            check_eq!(decode(bytes).checked()?, valid);
            let mut slot = ConfigSlot::new();
            let boot = slot.load_at_boot(bytes);
            check_eq!(boot.fault, None);
            check_eq!(boot.config, valid);
            check_eq!(
                slot.load_at_boot(b"").config.config().orientation,
                Orientation::Landscape
            );
            config.views.first_mut().checked()?.orientation = Some(if geometry == Geometry::Portrait {
                Orientation::Landscape
            } else {
                Orientation::Portrait
            });
            check_eq!(validate(config).rejected()?.field, Field::Placement);
        }
        Ok(())
    }

    #[test]
    /// Portrait overlap and an outside column retain distinct Overlap and Bounds failures.
    ///
    /// # Errors
    ///
    /// Returns an error for a missing default cell, unexpected acceptance or incorrect placement error code.
    fn portrait_overlap_and_outside_cells_remain_rejected() -> Result<(), String> {
        let mut config = default_config();
        config.orientation = Orientation::Portrait;
        config.widgets.truncate(2);
        config.widgets.first_mut().checked()?.placement = Placement {
            column: 0,
            row: 2,
            span: Span::TwoByTwo,
        };
        config.widgets.get_mut(1).checked()?.placement = Placement {
            column: 1,
            row: 3,
            span: Span::OneByOne,
        };
        check_eq!(validate(config.clone()).rejected()?.code, ErrorCode::Overlap);
        config.widgets.get_mut(1).checked()?.placement.column = 2;
        check_eq!(validate(config).rejected()?.code, ErrorCode::Bounds);
        Ok(())
    }

    #[cfg(feature = "json")]
    #[test]
    /// Host v4 migration adds landscape/inheritance consistently; firmware boot still rejects legacy bytes.
    ///
    /// # Errors
    ///
    /// Returns an error for divergence between v4 readers, the landscape defaults or boot rejection.
    fn frozen_v4_migrates_identically_from_binary_and_json() -> Result<(), String> {
        let binary = decode(include_bytes!("fixtures/v4-default.eav")).checked()?;
        let json = from_json_bytes(include_bytes!("fixtures/v4-default.json")).checked()?;
        check_eq!(binary, json);
        check_eq!(binary, validate(default_config()).checked()?);
        check_eq!(binary.config().orientation, Orientation::Landscape);
        check!(binary.config().views.iter().all(|view| view.orientation.is_none()));
        check_eq!(
            ConfigSlot::new()
                .load_at_boot(include_bytes!("fixtures/v4-default.eav"))
                .fault,
            Some(ConfigError::Version)
        );
        Ok(())
    }

    #[cfg(feature = "json")]
    #[test]
    /// Required nullable overrides cannot be omitted/duplicated, and legacy records reject current-only fields.
    ///
    /// # Errors
    ///
    /// Returns an error for encoding failure, rejection of the current form or admission of a malformed override.
    fn orientation_unknowns_duplicates_and_legacy_field_injection_fail() -> Result<(), String> {
        let current = to_json(&validate(default_config()).checked()?).checked()?;
        let missing = current.replace(",\"orientation\":null", "");
        check!(parse_current_json_candidate(missing.as_bytes()).is_err());
        check!(parse_current_json_candidate(current.as_bytes()).is_ok());
        for bad in [
            current.replace(",\"orientation\":null", ""),
            current.replace("\"orientation\":\"Landscape\"", "\"orientation\":\"Sideways\""),
            current.replace("\"orientation\":\"Landscape\"", "\"orientation\":99"),
            current.replace("\"orientation\":null", "\"orientation\":\"Sideways\""),
            current.replace("\"orientation\":null", "\"orientation\":null,\"orientation\":null"),
            current.replace(
                "\"orientation\":\"Landscape\"",
                "\"orientation\":\"Landscape\",\"orientation\":\"Portrait\"",
            ),
            include_str!("fixtures/v4-default.json").replacen(
                "\"name\":\"Overview\"",
                "\"name\":\"Overview\",\"orientation\":null",
                1,
            ),
        ] {
            check!(from_json_bytes(bad.as_bytes()).is_err());
        }
        Ok(())
    }
}
