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
//! RGB565 storage, conservative contrast and dormant-role validation.
#[cfg(test)]
pub mod support;
#[cfg(test)]
mod tests {
    //! Exercise complete admission and rejection paths without publishing partial state.
    use dashboard_config::*;

    use super::support::{Checked as _, check, check_eq};

    #[test]
    /// Hidden roles still require usable contrast, and popup foreground/background cannot become identical.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn invisible_palette_is_rejected_even_when_role_is_currently_hidden() -> Result<(), String> {
        let mut invisible = default_config();
        invisible.widgets.first_mut().checked()?.colors.value = invisible.widgets.first().checked()?.colors.background;
        check!(validate(invisible).is_err());
        let mut hidden = default_config();
        hidden.widgets.first_mut().checked()?.display.graph = false;
        hidden.widgets.first_mut().checked()?.colors.graph = hidden.widgets.first().checked()?.colors.background;
        check!(
            validate(hidden).is_err(),
            "enabling a role must never trap a valid palette"
        );
        let mut raw = default_config();
        raw.warning_colors.foreground = raw.warning_colors.background;
        check!(validate(raw).is_err());
        Ok(())
    }

    #[test]
    /// All RGB565 codes match an independent floating-point reference without false 3:1 admission.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn quantized_contrast_matches_independent_srgb_reference_conservatively() -> Result<(), String> {
        /// Return relative linear-sRGB luminance of represented RGB565 color `palette`, using independent f64 math.
        fn luminance(palette: Color) -> f64 {
            let channels = palette.rgb888().map(|component| {
                let normalized = f64::from(component) / 255.0_f64;
                if normalized <= 0.040_45_f64 {
                    normalized / 12.92_f64
                } else {
                    ((normalized + 0.055) / 1.055).powf(2.4)
                }
            });
            let [red, green, blue] = channels;
            let red_weight = red * 0.2126_f64;
            let green_weight = green * 0.7152_f64;
            let blue_weight = blue * 0.0722_f64;
            red_weight + green_weight + blue_weight
        }
        for code in 0..=u16::MAX {
            for other in [Color(0), Color(0xFFFF), Color(code.wrapping_mul(12345))] {
                let color = Color(code);
                let (left, right) = (luminance(color), luminance(other));
                let ratio = (left.max(right) + 0.05_f64) / (left.min(right) + 0.05_f64);
                check_eq!(color.contrasts(other), other.contrasts(color));
                if color.contrasts(other) {
                    check!(ratio >= 3.0_f64, "false admission {code}/{other:?}: {ratio}");
                }
                if ratio > 3.002_f64 {
                    check!(color.contrasts(other), "excessive conservatism: {ratio}");
                }
            }
        }
        Ok(())
    }

    #[test]
    /// Every palette role roundtrips through accessors and enforces its documented contrast exemption or requirement.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn every_stored_role_has_the_expected_visibility_contract() -> Result<(), String> {
        for role in ColorRole::ALL {
            let mut raw = default_config();
            let palette = &mut raw.widgets.first_mut().checked()?.colors;
            let (value, valid) = match role {
                ColorRole::Background => (Color(0xFFFF), false),
                ColorRole::Border | ColorRole::Track => (palette.background, true),
                ColorRole::WarningBackground => (palette.warning.foreground, false),
                ColorRole::WarningForeground => (palette.warning.background, false),
                ColorRole::Label
                | ColorRole::Value
                | ColorRole::Secondary
                | ColorRole::Graph
                | ColorRole::Gauge
                | ColorRole::Ticks
                | ColorRole::Average
                | ColorRole::Minimum
                | ColorRole::Maximum
                | ColorRole::Trend
                | ColorRole::Peak => (palette.background, false),
            };
            role.set(palette, value);
            check_eq!(role.get(palette), value);
            check_eq!(validate(raw).is_ok(), valid, "{role:?}");
        }
        check!(validate(default_config()).is_ok());
        Ok(())
    }

    #[test]
    /// Custom quantized widget and popup colors survive current binary and optional JSON roundtrips.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn palette_changes_preserve_binary_and_json_roundtrips() -> Result<(), String> {
        let mut raw = default_config();
        raw.widgets.first_mut().checked()?.colors.background = Color::rgb(0, 16, 32);
        raw.widgets.first_mut().checked()?.colors.value = Color::rgb(64, 255, 192);
        raw.widgets.first_mut().checked()?.gauge.kind = GaugeKind::Circular;
        raw.warning_colors = WarningColors {
            foreground: Color(0),
            background: Color(0xFFE0),
        };
        let config = validate(raw).checked()?;
        let mut bytes = [0; MAX_FILE_BYTES];
        check_eq!(decode(encode(&config, &mut bytes).checked()?).checked()?, config);
        #[cfg(feature = "json")]
        check_eq!(
            from_json_bytes(to_json(&config).checked()?.as_bytes()).checked()?,
            config
        );
        Ok(())
    }

    #[test]
    /// Eight populated views with large IDs/text/palettes remain inside declared file ceilings.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn maximum_palette_document_stays_inside_binary_and_json_file_limits() -> Result<(), String> {
        let mut raw = default_config();
        raw.views.clear();
        raw.widgets.clear();
        raw.boot_view = 248;
        for view in 248..=255 {
            raw.views
                .push(View {
                    id: view,
                    name: "WWWWWWWWWWWWWW".try_into().checked()?,
                    orientation: None,
                })
                .checked()?;
            for (i, channel) in Channel::ALL.into_iter().enumerate() {
                let mut widget = default_widget(
                    channel,
                    65000_u16
                        .checked_add(u16::from(view).checked_sub(248).checked()?.checked_mul(8).checked()?)
                        .checked()?
                        .checked_add(u16::try_from(i).checked()?)
                        .checked()?,
                    view,
                    Placement {
                        column: u8::try_from(i & 3).checked()?,
                        row: u8::try_from(i >> 2_u8).checked()?,
                        span: Span::OneByOne,
                    },
                );
                widget.label = "WWWWWWWWWWWW".try_into().checked()?;
                widget.warning.message = "WWWWWWWWWWWWWWWWWWWW".try_into().checked()?;
                widget.warning.on_ms = 30000;
                widget.warning.off_ms = 30000;
                for role in ColorRole::ALL {
                    role.set(&mut widget.colors, Color(0xFFFF));
                }
                widget.colors.background = Color(0x4000);
                widget.colors.track = Color(0x4000);
                widget.colors.warning.background = Color(0x4000);
                widget.gauge.kind = *GaugeKind::ALL.get(i.checked_rem(6).checked()?).checked()?;
                widget.gauge.expand = true;
                raw.widgets.push(widget).checked()?;
            }
        }
        let config = validate(raw).checked()?;
        let mut output = [0; MAX_FILE_BYTES];
        let bytes = encode(&config, &mut output).checked()?;
        check!(bytes.len() < MAX_FILE_BYTES);
        check_eq!(decode(bytes).checked()?, config);
        #[cfg(feature = "json")]
        {
            let json = to_json(&config).checked()?;
            check!(json.len() < MAX_JSON_BYTES);
            check_eq!(from_json_bytes(json.as_bytes()).checked()?, config);
        }
        Ok(())
    }

    #[cfg(not(feature = "json"))]
    #[test]
    /// The device-only decoder rejects left v1 envelope instead of enabling host migration implicitly.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn device_rejects_v1_without_json_migration_and_loads_default_with_fault() -> Result<(), String> {
        let bytes = include_bytes!("fixtures/v1-default.eav");
        check!(matches!(decode(bytes), Err(ConfigError::Version)));
        Ok(())
    }
}
