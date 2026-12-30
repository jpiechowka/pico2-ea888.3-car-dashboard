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
//! Synthetic device/inspection identity and explicit genuine-board confirmation contracts.
/// Shared failure diagnostics for checked fixture operations and comparisons.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod fixture_checks;

#[cfg(test)]
mod tests {
    //! Synthetic device/inspection identity and explicit genuine-board confirmation contracts.
    use dashboard_config_tools::project::Project;
    use dashboard_configurator::helper_client::{Connection, DeviceSelection};
    use dashboard_helper_protocol::*;

    use super::fixture_checks::{Checked as _, check, check_eq};
    /// Returns a decoded synthetic protocol2 session/capability; invalid fixture encoding returns an error.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn connection() -> Result<Connection, String> {
        Connection::decode(
            format!(
                r#"{{"protocol_version":2,"session_id":"{}","capability":"{}"}}"#,
                "a".repeat(32),
                "b".repeat(64)
            )
            .as_bytes(),
        )
        .checked()
    }
    /// Returns descriptor-only RP2350 BOOTSEL evidence with unknown capacity and no flash readiness.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn device() -> Result<DeviceSummary, String> {
        Ok(DeviceSummary {
            device_id: DeviceId::new("c".repeat(32)).checked()?,
            descriptor_sha256: Sha256::new("d".repeat(64)).checked()?,
            vid: 0x2E8A,
            pid: 0x000F,
            serial: Some(Text::new("ABC123").checked()?),
            product: None,
            status: DeviceStatus::DescriptorOnly,
            reason: Text::new("Detected").checked()?,
            capacity: DeviceCapacity {
                state: DeviceCapacityState::Unverified,
                bytes: None,
                provenance: None,
            },
            flash_ready: false,
        })
    }
    /// Returns complete synthetic picotool facts tied to the fixture session/device; the capacity estimate remains
    /// unverified.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn inspection() -> Result<DeviceInspection, String> {
        let summary = device()?;
        Ok(DeviceInspection {
            session_id: connection()?.session().clone(),
            device_id: summary.device_id,
            descriptor_sha256: summary.descriptor_sha256,
            complete: true,
            facts: Some(BootselFacts {
                revision: Text::new("A3").checked()?,
                chip_id: Text::new("0x0123456789abcdef").checked()?,
                boot_random: Text::new("00000001:00000002:00000003:00000004").checked()?,
                available_cpus: Text::new("ARM, RISC-V").checked()?,
                secure_boot: false,
                debug_enabled: true,
                secure_debug_enabled: true,
                unpartitioned_families: Text::new("rp2350-arm-s").checked()?,
                flash_size_estimate: Some(4 * 1024 * 1024),
            }),
            information_sha256: Some(Sha256::new("e".repeat(64)).checked()?),
            reason: Text::new("Inspected").checked()?,
            capacity: summary.capacity,
            flash_ready: false,
        })
    }
    #[test]
    /// Genuine-Pico-2-W acknowledgment requires current complete inspection plus explicit choice and resets on
    /// reselection.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn confirmation_requires_current_complete_inspection_and_explicit_choice() -> Result<(), String> {
        let connected = connection()?;
        let mut state = DeviceSelection::default();
        check!(state.acknowledge(true).is_err());
        state.select(device()?).checked()?;
        check!(state.acknowledge(true).is_err());
        state.accept(&connected, inspection()?).checked()?;
        check!(state.acknowledgement().is_none());
        state.acknowledge(true).checked()?;
        let ack = state.acknowledgement().checked()?;
        check_eq!(ack.board, BoardContract::GenuinePico2W);
        check_eq!(ack.session_id, *connected.session());
        check_eq!(ack.information_sha256.as_str(), "e".repeat(64));
        state.acknowledge(false).checked()?;
        check!(state.acknowledgement().is_none());
        state.acknowledge(true).checked()?;
        state.select(device()?).checked()?;
        check!(state.acknowledgement().is_none());
        check!(state.inspection().is_none());

        Ok(())
    }
    #[test]
    /// Wrong session/device/descriptor, missing facts, forged readiness and ambiguous descriptors cannot authorize
    /// flashing.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn foreign_and_changed_inspection_cannot_authorize_selected_device() -> Result<(), String> {
        for variant in 0_i32..5_i32 {
            let mut state = DeviceSelection::default();
            state.select(device()?).checked()?;
            let mut report = inspection()?;
            match variant {
                0_i32 => report.session_id = SessionId::new("f".repeat(32)).checked()?,
                1_i32 => report.device_id = DeviceId::new("f".repeat(32)).checked()?,
                2_i32 => report.descriptor_sha256 = Sha256::new("f".repeat(64)).checked()?,
                3_i32 => report.facts = None,
                _ => report.flash_ready = true,
            }
            check!(state.accept(&connection()?, report).is_err());
            check!(state.acknowledge(true).is_err());
        }
        let mut state = DeviceSelection::default();
        let mut summary = device()?;
        summary.status = DeviceStatus::Ambiguous;
        check!(state.select(summary).is_err());
        check!(state.selected().is_none());

        Ok(())
    }
    #[test]
    /// Incomplete reinspection removes prior confirmation, and clearing selection also drops inspection authority.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with the expected observations.
    fn failed_reinspection_removes_previous_confirmation() -> Result<(), String> {
        let mut state = DeviceSelection::default();
        state.select(device()?).checked()?;
        state.accept(&connection()?, inspection()?).checked()?;
        state.acknowledge(true).checked()?;
        let mut report = inspection()?;
        report.complete = false;
        report.facts = None;
        report.information_sha256 = None;
        state.accept(&connection()?, report).checked()?;
        check!(state.acknowledgement().is_none());
        check!(state.acknowledge(true).is_err());
        state.clear();
        check!(state.selected().is_none());
        check!(state.inspection().is_none());

        Ok(())
    }

    #[test]
    /// Flash requests bind project/config/startup identities, options, session and confirmed device;
    /// changed source, artwork, session or cleared selection denies authorization.
    ///
    /// # Errors
    /// Returns the first editor operation failure or mismatch with the expected state.
    fn flash_request_binds_complete_project_artifact_options_and_confirmed_device() -> Result<(), String> {
        use dashboard_configurator::build_flash::BuildSelection;
        use dashboard_configurator::editor::Editor;
        use dashboard_configurator::helper_client::PreparedBuild;
        let selection = BuildSelection::default();
        let mut editor = Editor::try_default().checked()?;
        let prepared = PreparedBuild::capture(&editor, &selection, 0).checked()?;
        let project = Project::decode(prepared.bytes()).checked()?;
        let hash = |bytes: &[u8]| Sha256::new(dashboard_config_tools::sha256_hex(bytes)).checked();
        let artifact = ArtifactSummary {
            artifact_id: ArtifactId::new("1".repeat(64)).checked()?,
            session_id: connection()?.session().clone(),
            editor_revision: 12,
            project_sha256: hash(prepared.bytes())?,
            config_sha256: hash(project.dashboard_bytes())?,
            startup_profile_sha256: hash(&project.profile().encode().checked()?)?,
            startup_asset_sha256: hash(&[])?,
            source_sha256: hash(b"source")?,
            elf_sha256: hash(b"elf")?,
            uf2_sha256: hash(b"uf2")?,
            converter_sha256: hash(b"converter")?,
            options: selection.normalized().checked()?,
            uf2_bytes: 512,
            hardware_qualified: false,
            flash_ready: false,
        };
        let mut device_state = DeviceSelection::default();
        device_state.select(device()?).checked()?;
        device_state.accept(&connection()?, inspection()?).checked()?;
        device_state.acknowledge(true).checked()?;
        let request = prepared
            .authorize_flash(&artifact, &connection()?, &device_state)
            .checked()?;
        check_eq!(request.device_id, device()?.device_id);
        check_eq!(
            request.board_acknowledgement.information_sha256.as_str(),
            "e".repeat(64)
        );
        check_eq!(request.project_sha256, artifact.project_sha256);
        check_eq!(request.editor_revision, 12);
        for variant in 0_i32..3_i32 {
            let mut wrong = artifact.clone();
            match variant {
                0_i32 => wrong.project_sha256 = hash(b"other")?,
                1_i32 => wrong.session_id = SessionId::new("f".repeat(32)).checked()?,
                _ => wrong.startup_asset_sha256 = hash(b"newart")?,
            }
            check!(prepared.authorize_flash(&wrong, &connection()?, &device_state).is_err());
        }
        let mut profile = editor.startup_profile();
        profile.duration_ms += 1;
        check_eq!(editor.set_startup_profile(profile), Ok(editor.revision()));
        let changed = PreparedBuild::capture(&editor, &selection, 0).checked()?;
        check!(
            changed
                .authorize_flash(&artifact, &connection()?, &device_state)
                .is_err()
        );
        device_state.clear();
        check!(
            prepared
                .authorize_flash(&artifact, &connection()?, &device_state)
                .is_err()
        );
        Ok(())
    }
}
