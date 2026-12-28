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
//! Immutable schema-six inputs exercise complete field preservation across host migration.
#![cfg(feature = "json")]

/// Checked fixture setup and failure diagnostics.
#[cfg(test)]
pub mod support;

/// Preserve admission and wire behavior for every case in this suite.
#[cfg(test)]
mod tests {
    use dashboard_config::*;

    use super::support::{Checked as _, check, check_eq};

    /// Frozen binary/JSON pairs from the pre-schema-seven production writers; never regenerate in tests.
    const FIXTURES: [(&[u8], &[u8]); 4] = [
        (
            include_bytes!("fixtures/v6-default.eav"),
            include_bytes!("fixtures/v6-default.json"),
        ),
        (
            include_bytes!("fixtures/v6-capacity-1x1.eav"),
            include_bytes!("fixtures/v6-capacity-1x1.json"),
        ),
        (
            include_bytes!("fixtures/v6-capacity-2x2.eav"),
            include_bytes!("fixtures/v6-capacity-2x2.json"),
        ),
        (
            include_bytes!("fixtures/v6-mixed.eav"),
            include_bytes!("fixtures/v6-mixed.json"),
        ),
    ];

    #[test]
    /// Imports preserve every historical field, add Global ignition popup layout and converge to current boot storage.
    ///
    /// # Errors
    ///
    /// Returns an error for an invalid fixture, lost historical field or differing migration, boot or canonical output.
    fn frozen_schema_six_preserves_every_field_and_canonical_output() -> Result<(), String> {
        for (binary, json) in FIXTURES {
            check_eq!(u16::from_le_bytes(binary.get(4..6).checked()?.try_into().checked()?), 6);
            let mut expected: serde_json::Value = serde_json::from_slice(json).checked()?;
            let version = expected.get_mut("version").checked()?;
            check_eq!(version.as_u64(), Some(6), "schema six fixture");
            *version = serde_json::json!(VERSION);
            let widgets = expected
                .get_mut("widgets")
                .and_then(serde_json::Value::as_array_mut)
                .checked()?;
            for widget in widgets {
                let advanced = widget
                    .get_mut("advanced")
                    .and_then(serde_json::Value::as_object_mut)
                    .checked()?;
                check_eq!(
                    advanced.insert("ignition_warning".into(), "Global".into()),
                    None,
                    "selector was absent before migration"
                );
            }
            let from_binary = decode(binary).checked()?;
            let from_json = from_json_bytes(json).checked()?;
            check_eq!(from_binary, from_json);
            // Compare JSON writer output so f32 values use the same shortest-decimal representation.
            let actual: serde_json::Value = serde_json::from_str(&to_json(&from_binary).checked()?).checked()?;
            check_eq!(actual, expected);
            let mut storage = [0; MAX_FILE_BYTES];
            let canonical = encode(&from_binary, &mut storage).checked()?;
            if VERSION == 6 {
                check_eq!(canonical, binary);
            }
            check_eq!(decode(canonical).checked()?, from_binary);
            let mut slot = ConfigSlot::new();
            let boot = slot.load_at_boot(canonical);
            check_eq!(boot.fault, None);
            check_eq!(boot.config, from_binary);
            check_eq!(
                from_json_bytes(to_json(&from_binary).checked()?.as_bytes()).checked()?,
                from_binary
            );
        }
        Ok(())
    }

    #[test]
    /// Frozen mixed content covers eight channels, ten historical readouts, full capacity and dormant BLE settings.
    ///
    /// # Errors
    ///
    /// Returns an error for a fixture decode error or the first lost channel, readout, view or dormant setting.
    fn mixed_schema_six_covers_all_scalar_channels_and_readouts() -> Result<(), String> {
        let mixed = decode(include_bytes!("fixtures/v6-mixed.eav")).checked()?;
        let config = mixed.config();
        check_eq!(config.views.len(), 8);
        check_eq!(config.widgets.len(), 64);
        check_eq!(config.boot_view, 8);
        check_eq!(config.orientation, Orientation::LandscapeInverted);
        check_eq!(
            config.views.first().checked()?.orientation,
            Some(Orientation::Landscape)
        );
        check_eq!(
            config.views.get(1).checked()?.orientation,
            Some(Orientation::LandscapeInverted)
        );
        check!(config.views.iter().skip(2).all(|view| view.orientation.is_none()));
        check_eq!(config.history_seconds, [10, 20, 30, 40, 50, 60, 70, 900]);
        check!(config.reduced_motion);
        check_eq!(config.controls.hold_ms, 1500);
        check!(!config.ble.enabled, "legacy adapter is dormant");
        check_eq!(config.ble.profile, BleProfile::ObdLinkCx);
        check_eq!(config.ble.peer.address, [0xC1, 2, 3, 4, 5, 6]);
        check_eq!(config.ble.peer.kind, BleAddressKind::RandomStatic);
        check_eq!(config.ble.connect_timeout_ms, 30000);
        check_eq!(config.ble.response_timeout_ms, 5000);
        check_eq!(config.ble.poll_gap_ms, 200);
        let channels = config
            .widgets
            .iter()
            .map(|widget| serde_json::to_value(widget.channel))
            .collect::<Result<Vec<_>, _>>()
            .checked()?;
        for channel in ["Boost", "Oil", "Water", "Dsg", "Iat", "Egt", "Battery", "Lambda"] {
            check_eq!(
                channels.iter().filter(|entry| entry.as_str() == Some(channel)).count(),
                8
            );
        }
        for readout in [
            Readout::Celsius,
            Readout::Fahrenheit,
            Readout::FollowBoost,
            Readout::Bar,
            Readout::Psi,
            Readout::Kpa,
            Readout::Volts,
            Readout::Lambda,
            Readout::Afr,
            Readout::LambdaAndAfr,
        ] {
            check!(config.widgets.iter().any(|widget| widget.advanced.readout == readout));
        }
        for (index, widget) in config.widgets.iter().enumerate() {
            check_eq!(usize::from(widget.id), index + 1);
            check_eq!(usize::from(widget.view), index.checked_div(8).checked()? + 1);
            check_eq!(widget.display.afr.enabled(), widget.advanced.readout.includes_afr());
        }
        Ok(())
    }

    #[test]
    /// Capacity fixtures retain rich warnings, bands, controls, fuel and wide labels without relying on current
    /// defaults.
    ///
    /// # Errors
    ///
    /// Returns an error for a rejected frozen document or any changed span, label length, warning or control.
    fn capacity_schema_six_retains_rich_small_and_large_widgets() -> Result<(), String> {
        for (binary, count, span, label_bytes) in [
            (
                include_bytes!("fixtures/v6-capacity-1x1.eav").as_slice(),
                64,
                Span::OneByOne,
                12,
            ),
            (
                include_bytes!("fixtures/v6-capacity-2x2.eav").as_slice(),
                16,
                Span::TwoByTwo,
                24,
            ),
        ] {
            let frozen = decode(binary).checked()?;
            let config = frozen.config();
            check_eq!(config.views.len(), 8);
            check_eq!(config.widgets.len(), count);
            check_eq!(config.boot_view, 248);
            check_eq!(config.history_seconds, [900; 8]);
            check_eq!(
                config.controls.screens[0].buttons[0].tap,
                ControlAction::AcknowledgeWarnings
            );
            check!(config.fuel.blend().is_some());
            for widget in &config.widgets {
                check_eq!(widget.placement.span, span);
                check_eq!(widget.label.len(), label_bytes);
                check_eq!(widget.advanced.bands().len(), 3);
                check_eq!(widget.advanced.readout, Readout::Fahrenheit);
                check_eq!(widget.advanced.smoothing_ms, 5000);
                check_eq!(widget.warning.mode, LimitMode::OutsideWindow);
                check!(widget.warning.advanced.latch);
                check_eq!(widget.warning.advanced.snooze_s, 900);
                check_eq!(widget.warning.advanced.priority, Priority::Critical);
            }
        }
        Ok(())
    }
}
