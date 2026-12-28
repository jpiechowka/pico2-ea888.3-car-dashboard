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

use dashboard_configurator::ble::*;
use dashboard_configurator::config::*;
use dashboard_configurator::editor::*;
use dashboard_configurator::field_registry::*;

#[test]
/// Only six colon-separated hexadecimal octets parse, with uppercase display and no whitespace/sign substitutions.
fn address_is_strict_display_order() {
    let address = [0xC1, 2, 3, 4, 5, 6];
    assert_eq!(parse_address("c1:02:03:04:05:06"), Some(address));
    assert_eq!(format_address(address), "C1:02:03:04:05:06");
    for bad in [
        "",
        "C1:02:03:04:05",
        "C1-02-03-04-05-06",
        " C1:02:03:04:05:06",
        "ZZ:02:03:04:05:06",
        "é:02:03:04:05:06",
        "+1:02:03:04:05:06",
    ] {
        assert_eq!(parse_address(bad), None);
    }
}
#[test]
/// Enabling without a valid peer retains an invalid draft; address repair admits one undoable configuration.
///
/// # Errors
/// Returns a default configuration or editor identity error during fixture setup.
fn rejected_enable_is_repairable_and_one_undo_transaction() -> Result<(), EditorError> {
    let mut editor = Editor::try_default()?;
    let original = editor.export_binary().unwrap();
    let mut ble = editor.preview().config().ble;
    ble.enabled = true;
    assert!(editor.apply(Edit::SetBle(ble)).is_err());
    assert!(editor.has_invalid_draft());
    assert!(editor.export_binary().is_err());
    assert!(!editor.preview().config().ble.enabled);
    assert!(editor.editing_config().ble.enabled);
    let targets = Registry::error_targets(&editor);
    assert!(
        targets
            .iter()
            .any(|t| t.path == "/ble/peer/address" && t.field.is_some())
    );
    assert_eq!(
        editor.set_raw(
            editor.field_token(),
            RawField::Ble(BleField::Address),
            "C1:02:03:04:05:06".into(),
        ),
        Ok(editor.revision())
    );
    assert!(!editor.has_invalid_draft());
    assert!(editor.preview().config().ble.enabled);
    let accepted = editor.export_binary().unwrap();
    assert_ne!(original, accepted);
    assert_eq!(editor.undo(), Ok(editor.revision()));
    assert_eq!(editor.export_binary().unwrap(), original);
    assert_eq!(editor.redo(), Ok(editor.revision()));
    assert_eq!(editor.export_binary().unwrap(), accepted);
    Ok(())
}
#[test]
/// Repairing a peer or disabling BLE cannot silently discard a separate invalid timing draft.
///
/// # Errors
/// Returns a default configuration or editor identity error during fixture setup.
fn malformed_peer_and_timing_survive_other_repairs_and_disable() -> Result<(), EditorError> {
    let mut e = Editor::try_default()?;
    let initial = e.accepted_config_key();
    assert_eq!(
        e.set_raw(e.field_token(), RawField::Ble(BleField::Address), "bad".into()),
        Ok(e.revision())
    );
    assert_eq!(
        e.set_raw(e.field_token(), RawField::Ble(BleField::PollGap), "999".into()),
        Ok(e.revision())
    );
    assert_eq!(
        e.set_raw(
            e.field_token(),
            RawField::Ble(BleField::Address),
            "C1:02:03:04:05:06".into(),
        ),
        Ok(e.revision())
    );
    assert!(e.has_invalid_draft());
    assert_eq!(e.accepted_config_key(), initial);
    assert!(e.apply(Edit::SetBle(BleSettings::DEFAULT)).is_err());
    assert!(e.has_invalid_draft());
    assert_eq!(
        e.set_raw(e.field_token(), RawField::Ble(BleField::PollGap), "10".into()),
        Ok(e.revision())
    );
    assert!(!e.has_invalid_draft());
    assert_eq!(e.preview().config().ble.poll_gap_ms, 10);
    Ok(())
}
#[test]
/// BLE fields are registry-searchable and complete projects preserve profile, peer address/type and settings.
///
/// # Errors
/// Returns a default configuration or editor identity error during fixture setup.
fn ble_fields_are_searchable_and_project_round_trip_preserves_selection() -> Result<(), EditorError> {
    let mut e = Editor::try_default()?;
    let ble = BleSettings {
        enabled: true,
        profile: BleProfile::ObdLinkCx,
        peer: BlePeer {
            address: [0xC1, 2, 3, 4, 5, 6],
            kind: BleAddressKind::RandomStatic,
        },
        ..BleSettings::DEFAULT
    };
    assert_eq!(e.apply(Edit::SetBle(ble)), Ok(e.revision()));
    assert!(Registry::search(&e, "BLE").unwrap().results.len() >= 4);
    let project = e.accepted_project().unwrap();
    let bytes = project
        .encode(dashboard_config_tools::project::ExportMode::Complete)
        .unwrap();
    let decoded = dashboard_config_tools::project::Project::decode(&bytes).unwrap();
    assert_eq!(decode(decoded.dashboard_bytes()).unwrap().config().ble, ble);
    Ok(())
}

/// Returns a synthetic enabled simulator for `profile` with a fixed random-static peer; creates no radio connection.
fn simulator(profile: BleProfile) -> dashboard_configurator::ble_simulator::BleSimulator {
    dashboard_configurator::ble_simulator::BleSimulator::new(BleSettings {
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
/// MC+/CX reach adapter-ready while TestPeer is synthetic-ready; fragmented replies share the parser and latency
/// accounting.
fn simulator_uses_profile_gate_and_fragmented_shared_parser() {
    use dashboard_core::ble::link::LinkState;
    for (profile, state) in [
        (BleProfile::VlinkerMcPlus, LinkState::AdapterReady),
        (BleProfile::ObdLinkCx, LinkState::AdapterReady),
        (BleProfile::TestPeer, LinkState::SyntheticReady),
    ] {
        let mut sim = simulator(profile);
        sim.connect().unwrap();
        assert_eq!(sim.snapshot().state, state);
        assert_eq!(sim.snapshot().completed_transactions, 13);
        sim.begin_reply().unwrap();
        assert!(sim.busy());
        sim.complete_fragmented().unwrap();
        assert!(!sim.busy());
        assert_eq!(sim.snapshot().completed_transactions, 14);
        assert_eq!(sim.snapshot().last_latency_ms, Some(3));
    }
}
#[test]
/// Notification loss/timeout disconnect and retire streams; old epochs cannot finish a newly active transaction.
fn simulator_faults_retire_stream_and_old_epochs_cannot_complete_new_work() {
    use dashboard_core::ble::session::Error;
    let mut sim = simulator(BleProfile::TestPeer);
    sim.connect().unwrap();
    sim.begin_reply().unwrap();
    assert_eq!(sim.lose_notification(), Err(Error::NotificationLoss));
    assert!(!sim.connected());
    assert!(!sim.busy());
    assert_eq!(sim.snapshot().last_latency_ms, None);
    sim.connect().unwrap();
    assert_eq!(sim.snapshot().epoch, 2);
    sim.begin_reply().unwrap();
    assert_eq!(sim.stale_reply(), Err(Error::Epoch));
    assert!(sim.busy());
    sim.complete_fragmented().unwrap();
    sim.begin_reply().unwrap();
    assert_eq!(sim.expire_reply(), Err(Error::Timeout));
    assert!(!sim.connected());
    sim.connect().unwrap();
    sim.disconnect();
    assert!(!sim.connected());
}
#[test]
/// Disabled default settings deny synthetic connection without incrementing completed transactions.
fn simulator_disabled_default_never_starts_a_session() {
    let mut sim = dashboard_configurator::ble_simulator::BleSimulator::new(BleSettings::DEFAULT);
    assert!(sim.connect().is_err());
    assert_eq!(sim.snapshot().completed_transactions, 0);
    assert!(!sim.connected());
}
