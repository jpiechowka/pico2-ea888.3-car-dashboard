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
//! BLE editor admission and synthetic adapter-parser regressions; no radio or ECU traffic.
/// Shared failure diagnostics for checked fixture operations and comparisons.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod fixture_checks;

#[cfg(test)]
mod tests {
    //! BLE editor admission and synthetic adapter-parser regressions; no radio or ECU traffic.
    use dashboard_config_tools::project::{ExportMode, Project};
    use dashboard_configurator::ble::*;
    use dashboard_configurator::ble_simulator::BleSimulator;
    use dashboard_configurator::config::*;
    use dashboard_configurator::editor::*;
    use dashboard_configurator::field_registry::*;

    use super::fixture_checks::{Checked as _, check, check_eq};

    #[test]
    /// Only six colon-separated hexadecimal octets parse, with uppercase display and no whitespace/sign substitutions.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn address_is_strict_display_order() -> Result<(), String> {
        let address = [0xC1, 2, 3, 4, 5, 6];
        check_eq!(parse_address("c1:02:03:04:05:06"), Some(address));
        check_eq!(format_address(address), "C1:02:03:04:05:06");
        for bad in [
            "",
            "C1:02:03:04:05",
            "C1-02-03-04-05-06",
            " C1:02:03:04:05:06",
            "ZZ:02:03:04:05:06",
            "\u{e9}:02:03:04:05:06",
            "+1:02:03:04:05:06",
        ] {
            check_eq!(parse_address(bad), None);
        }

        Ok(())
    }
    #[test]
    /// Enabling without a valid peer retains an invalid draft; address repair admits one undoable configuration.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn rejected_enable_is_repairable_and_one_undo_transaction() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        let original = editor.export_binary().checked()?;
        let mut ble = editor.preview().config().ble;
        ble.enabled = true;
        check!(editor.apply(Edit::SetBle(ble)).is_err());
        check!(editor.has_invalid_draft());
        check!(editor.export_binary().is_err());
        check!(!editor.preview().config().ble.enabled);
        check!(editor.editing_config().ble.enabled);
        let targets = Registry::error_targets(&editor);
        check!(
            targets
                .iter()
                .any(|target| target.path == "/ble/peer/address" && target.field.is_some())
        );
        check_eq!(
            editor.set_raw(
                editor.field_token(),
                RawField::Ble(BleField::Address),
                "C1:02:03:04:05:06".into(),
            ),
            Ok(editor.revision())
        );
        check!(!editor.has_invalid_draft());
        check!(editor.preview().config().ble.enabled);
        let accepted = editor.export_binary().checked()?;
        check!(original != accepted);
        check_eq!(editor.undo(), Ok(editor.revision()));
        check_eq!(editor.export_binary().checked()?, original);
        check_eq!(editor.redo(), Ok(editor.revision()));
        check_eq!(editor.export_binary().checked()?, accepted);
        Ok(())
    }
    #[test]
    /// Repairing a peer or disabling BLE cannot silently discard a separate invalid timing draft.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn malformed_peer_and_timing_survive_other_repairs_and_disable() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        let initial = editor.accepted_config_key();
        check_eq!(
            editor.set_raw(editor.field_token(), RawField::Ble(BleField::Address), "bad".into()),
            Ok(editor.revision())
        );
        check_eq!(
            editor.set_raw(editor.field_token(), RawField::Ble(BleField::PollGap), "999".into()),
            Ok(editor.revision())
        );
        check_eq!(
            editor.set_raw(
                editor.field_token(),
                RawField::Ble(BleField::Address),
                "C1:02:03:04:05:06".into(),
            ),
            Ok(editor.revision())
        );
        check!(editor.has_invalid_draft());
        check_eq!(editor.accepted_config_key(), initial);
        check!(editor.apply(Edit::SetBle(BleSettings::DEFAULT)).is_err());
        check!(editor.has_invalid_draft());
        check_eq!(
            editor.set_raw(editor.field_token(), RawField::Ble(BleField::PollGap), "10".into()),
            Ok(editor.revision())
        );
        check!(!editor.has_invalid_draft());
        check_eq!(editor.preview().config().ble.poll_gap_ms, 10);
        Ok(())
    }
    #[test]
    /// BLE fields are registry-searchable and complete projects preserve profile, peer address/type and settings.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn ble_fields_are_searchable_and_project_round_trip_preserves_selection() -> Result<(), String> {
        let mut editor = Editor::try_default().checked()?;
        let ble = BleSettings {
            enabled: true,
            profile: BleProfile::ObdLinkCx,
            peer: BlePeer {
                address: [0xC1, 2, 3, 4, 5, 6],
                kind: BleAddressKind::RandomStatic,
            },
            ..BleSettings::DEFAULT
        };
        check_eq!(editor.apply(Edit::SetBle(ble)), Ok(editor.revision()));
        check!(Registry::search(&editor, "BLE").checked()?.results.len() >= 4);
        let project = editor.accepted_project().checked()?;
        let bytes = project.encode(ExportMode::Complete).checked()?;
        let decoded = Project::decode(&bytes).checked()?;
        check_eq!(decode(decoded.dashboard_bytes()).checked()?.config().ble, ble);
        Ok(())
    }

    /// Returns a synthetic enabled simulator for `profile` with a fixed random-static peer; creates no radio
    /// connection.
    fn simulator(profile: BleProfile) -> BleSimulator {
        BleSimulator::new(BleSettings {
            enabled: true,
            profile,
            peer: BlePeer {
                address: [0xC1, 2, 3, 4, 5, 6],
                kind: BleAddressKind::RandomStatic,
            },
            ..BleSettings::DEFAULT
        })
    }
    #[test]
    /// MC+/CX reach adapter-ready while `TestPeer` is synthetic-ready; fragmented replies share the parser and latency
    /// accounting.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn simulator_uses_profile_gate_and_fragmented_shared_parser() -> Result<(), String> {
        use dashboard_core::ble::link::LinkState;
        for (profile, state) in [
            (BleProfile::VlinkerMcPlus, LinkState::AdapterReady),
            (BleProfile::ObdLinkCx, LinkState::AdapterReady),
            (BleProfile::TestPeer, LinkState::SyntheticReady),
        ] {
            let mut sim = simulator(profile);
            sim.connect().checked()?;
            check_eq!(sim.snapshot().state, state);
            check_eq!(sim.snapshot().completed_transactions, 13);
            sim.begin_reply().checked()?;
            check!(sim.busy());
            sim.complete_fragmented().checked()?;
            check!(!sim.busy());
            check_eq!(sim.snapshot().completed_transactions, 14);
            check_eq!(sim.snapshot().last_latency_ms, Some(3));
        }

        Ok(())
    }
    #[test]
    /// Notification loss/timeout disconnect and retire streams; old epochs cannot finish a newly active transaction.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn simulator_faults_retire_stream_and_old_epochs_cannot_complete_new_work() -> Result<(), String> {
        use dashboard_core::ble::session::Error;
        let mut sim = simulator(BleProfile::TestPeer);
        sim.connect().checked()?;
        sim.begin_reply().checked()?;
        check_eq!(sim.lose_notification(), Err(Error::NotificationLoss));
        check!(!sim.connected());
        check!(!sim.busy());
        check_eq!(sim.snapshot().last_latency_ms, None);
        sim.connect().checked()?;
        check_eq!(sim.snapshot().epoch, 2);
        sim.begin_reply().checked()?;
        check_eq!(sim.stale_reply(), Err(Error::Epoch));
        check!(sim.busy());
        sim.complete_fragmented().checked()?;
        sim.begin_reply().checked()?;
        check_eq!(sim.expire_reply(), Err(Error::Timeout));
        check!(!sim.connected());
        sim.connect().checked()?;
        sim.disconnect();
        check!(!sim.connected());

        Ok(())
    }
    #[test]
    /// Disabled default settings deny synthetic connection without incrementing completed transactions.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn simulator_disabled_default_never_starts_a_session() -> Result<(), String> {
        let mut sim = BleSimulator::new(BleSettings::DEFAULT);
        check!(sim.connect().is_err());
        check_eq!(sim.snapshot().completed_transactions, 0);
        check!(!sim.connected());

        Ok(())
    }
}
