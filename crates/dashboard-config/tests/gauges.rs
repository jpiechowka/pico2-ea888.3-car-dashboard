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
//! Gauge range, palette and frozen v1 migration contracts.
#![cfg(feature = "json")]
#[cfg(test)]
pub mod support;
#[cfg(test)]
mod tests {
    //! Exercise complete admission and rejection paths without publishing partial state.
    use dashboard_config::*;

    use super::support::{Checked as _, check, check_eq};

    #[test]
    /// Frozen v1 forms migrate identically, export current version and reject every truncated legacy prefix.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn v1_json_and_binary_upgrade_to_the_same_current_document() -> Result<(), String> {
        let json = from_json_bytes(include_bytes!("fixtures/v1-default.json")).checked()?;
        let binary = decode(include_bytes!("fixtures/v1-default.eav")).checked()?;
        check_eq!(json, binary);
        check_eq!(json.config(), &default_config());
        let mut buffer = [0; MAX_FILE_BYTES];
        let bytes = encode(&binary, &mut buffer).checked()?;
        check_eq!(*bytes.get(4).checked()?, u8::try_from(VERSION).checked()?);
        check_eq!(decode(bytes).checked()?, binary);
        for cut in 0..include_bytes!("fixtures/v1-default.eav").len() {
            check!(decode(include_bytes!("fixtures/v1-default.eav").get(..cut).checked()?).is_err());
        }
        Ok(())
    }

    #[test]
    /// Gauge expansion respects fixed mode, ignores nonfinite extrema and rejects invalid declared ranges.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn ranges_are_bounded_and_expand_only_from_finite_accepted_extrema() -> Result<(), String> {
        for channel in Channel::ALL {
            let mut gauge = Gauge::for_channel(channel);
            check!(gauge.valid(channel));
            check_eq!(
                gauge.limits(Some(-1_000_000.0), Some(1_000_000.0)),
                (gauge.min, gauge.max)
            );
            gauge.expand = true;
            check_eq!(
                gauge.limits(Some(gauge.min + 0.1), Some(gauge.max - 0.1)),
                (gauge.min, gauge.max)
            );
            check_eq!(
                gauge.limits(Some(gauge.min - 1.0), Some(gauge.max + 1.0)),
                (gauge.min - 1.0, gauge.max + 1.0)
            );
            check_eq!(
                gauge.limits(Some(f32::NAN), Some(f32::INFINITY)),
                (gauge.min, gauge.max)
            );
            for (min, max) in [
                (0.0, 0.0),
                (1.0, 0.0),
                (f32::NAN, 1.0),
                (0.0, f32::INFINITY),
                (-1_000_001.0, 1.0),
                (1.0, 1.00001),
            ] {
                check!(!Gauge { min, max, ..gauge }.valid(channel));
            }
        }
        Ok(())
    }

    #[test]
    /// All 65536 two-byte RGB565 values roundtrip hex; malformed lengths, syntax and Unicode reject.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn colours_roundtrip_all_panel_values_without_widening_ram() -> Result<(), String> {
        check_eq!(size_of::<Color>(), 2);
        for code in 0..=u16::MAX {
            let color = Color(code);
            check_eq!(Color::parse(&color.hex()), Some(color));
        }
        for bad in [
            "red",
            "#123",
            "#FFFFFFFF",
            "#GG0000",
            "#\u{ff11}\u{ff12}\u{ff13}\u{ff14}\u{ff15}\u{ff16}",
            " #FFFFFF",
            "#FFFFFF\n",
        ] {
            check_eq!(Color::parse(bad), None);
        }
        Ok(())
    }

    #[test]
    /// JSON preserves separately editable gauge shape/range/expansion and palette values.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn new_documents_store_independent_gauge_ranges_and_colours() -> Result<(), String> {
        let valid = validate(default_config()).checked()?;
        let mut json: serde_json::Value = serde_json::from_str(&to_json(&valid).checked()?).checked()?;
        *json
            .get_mut("widgets")
            .checked()?
            .get_mut(0)
            .checked()?
            .get_mut("gauge")
            .checked()? = serde_json::json!({
            "kind": "Circular", "min": -1.0_f64, "max": 3.0_f64, "expand": true
        });
        let imported = from_json_bytes(&serde_json::to_vec(&json).checked()?);
        check!(imported.is_ok(), "gauge settings must be parseable: {imported:?}");
        let restored: serde_json::Value = serde_json::from_str(&to_json(&imported.checked()?).checked()?).checked()?;
        check_eq!(
            *restored
                .get("widgets")
                .checked()?
                .get(0)
                .checked()?
                .get("gauge")
                .checked()?
                .get("max")
                .checked()?,
            3.0_f64
        );
        check_eq!(
            *restored
                .get("widgets")
                .checked()?
                .get(0)
                .checked()?
                .get("gauge")
                .checked()?
                .get("expand")
                .checked()?,
            true
        );
        check!(
            restored
                .get("widgets")
                .checked()?
                .get(0)
                .checked()?
                .get("colors")
                .checked()?
                .get("value")
                .checked()?
                .is_string()
        );
        Ok(())
    }
}
