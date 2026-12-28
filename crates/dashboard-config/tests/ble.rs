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
//! Explicit BLE peer identity, inactive timing admission and disabled legacy migration.
#[cfg(test)]
#[path = "support/rejected.rs"]
pub mod rejected;
#[cfg(test)]
pub mod support;
#[cfg(test)]
mod tests {
    //! Exercise complete admission and rejection paths without publishing partial state.
    use dashboard_config::*;

    use super::rejected::Rejected as _;
    use super::support::{Checked as _, check, check_eq};

    #[test]
    /// Enabling BLE requires an admitted peer; valid bytes roundtrip and failed boot restores disabled defaults.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn enabled_ble_requires_explicit_peer_and_preserves_bytes() -> Result<(), String> {
        let mut draft = default_config();
        check!(!draft.ble.enabled);
        draft.ble.enabled = true;
        check_eq!(validate(draft.clone()).rejected()?.field, Field::BlePeer);
        draft.ble.peer.address = [0xC1, 2, 3, 4, 5, 6];
        draft.ble.peer.kind = BleAddressKind::RandomStatic;
        draft.ble.profile = BleProfile::TestPeer;
        let expected = validate(draft).checked()?;
        let mut buffer = [0; MAX_FILE_BYTES];
        let bytes = encode(&expected, &mut buffer).checked()?;
        check_eq!(decode(bytes).checked()?, expected);
        let mut slot = ConfigSlot::new();
        check_eq!(slot.load_at_boot(bytes).config, expected);
        check_eq!(slot.load_at_boot(b"bad").config.config().ble, BleSettings::DEFAULT);
        Ok(())
    }

    #[test]
    /// Reject reserved/random-static identities and check inclusive timing endpoints even while BLE is disabled.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn random_static_and_inactive_timings_are_validated() -> Result<(), String> {
        for address in [
            [0xFF; 6],
            [0xC0, 0, 0, 0, 0, 0],
            [0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF],
            [0x41, 2, 3, 4, 5, 6],
        ] {
            let mut draft = default_config();
            draft.ble.peer = BlePeer {
                address,
                kind: BleAddressKind::RandomStatic,
            };
            check_eq!(validate(draft).rejected()?.field, Field::BlePeer);
        }
        for (connect, response, gap, valid) in [
            (5000, 250, 10, true),
            (30000, 5000, 200, true),
            (4999, 1500, 20, false),
            (30001, 1500, 20, false),
            (10000, 249, 20, false),
            (10000, 5001, 20, false),
            (10000, 1500, 9, false),
            (10000, 1500, 201, false),
        ] {
            let mut draft = default_config();
            draft.ble.connect_timeout_ms = connect;
            draft.ble.response_timeout_ms = response;
            draft.ble.poll_gap_ms = gap;
            check_eq!(validate(draft).is_ok(), valid);
        }
        Ok(())
    }

    #[cfg(feature = "json")]
    #[test]
    /// Frozen v5 binary/JSON add disabled BLE; a current document cannot omit that required field.
    ///
    /// # Errors
    /// Returns the first fixture failure or violated comparison with its source location.
    fn frozen_v5_migrates_without_enabling_radio() -> Result<(), String> {
        let binary = decode(include_bytes!("fixtures/v5-default.eav")).checked()?;
        let document = from_json_bytes(include_bytes!("fixtures/v5-default.json")).checked()?;
        check_eq!(binary, document);
        check_eq!(binary.config().ble, BleSettings::DEFAULT);
        check_eq!(binary.config().version, VERSION);
        check_eq!(binary, validate(default_config()).checked()?);
        let mut json = serde_json::to_value(binary.config()).checked()?;
        check!(
            json.as_object_mut().checked()?.remove("ble").is_some(),
            "missing fixture property"
        );
        check!(from_json_bytes(&serde_json::to_vec(&json).checked()?).is_err());
        Ok(())
    }
    /// Return success when the rejected operation preserves its error or reports the unexpected value.
    ///
    /// # Errors
    /// Returns a diagnostic if an error changes or a successful result is accepted.
    #[test]
    fn unexpected_success_identifies_the_actual_value() -> Result<(), String> {
        let rejected = Err::<u8, _>("CRC").rejected()?;
        if rejected != "CRC" {
            return Err(format!("lost rejection detail: {rejected}"));
        }
        match Ok::<_, u8>(42_u8).rejected() {
            Err(message) if message.contains(file!()) && message.contains("got 42") => Ok(()),
            observed => Err(format!("missing unexpected value: {observed:?}")),
        }
    }
}
