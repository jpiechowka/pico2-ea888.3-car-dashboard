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
//! Header status distinguishes qualified fresh vehicle data from startup, raw transport and BLE-only readiness.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[cfg(test)]
mod tests {
    //! Drive the production state transitions with synthetic input and compare each observation.
    use dashboard_host_validation::acquisition::{AcquisitionModel, DashboardSnapshot};
    use dashboard_host_validation::diagnostics::service::{LinkSnapshot, LinkState};
    use dashboard_host_validation::diagnostics::session::Counters;
    use dashboard_host_validation::samples::{Quantity, Sample, Source};
    use dashboard_host_validation::vehicle_status::VehicleStatus;

    use super::checks::{Checked as _, check, check_eq};

    /// Returns a synthetic link observation in `state` with no faults, raw records or diagnostic counters.
    fn link(state: LinkState) -> LinkSnapshot {
        LinkSnapshot {
            state,
            last_fault: None,
            faults: 0,
            handshakes_started: 0,
            raw_records: 0,
            raw_overwrites: 0,
            diagnostics: Counters::default(),
        }
    }

    /// Returns success if startup, raw and recovery states cannot imply live samples and demo mode retains
    /// its own status.
    ///
    /// # Errors
    /// A header reported live data before qualification or misidentified the selected backend.
    #[test]
    fn startup_raw_and_recovery_states_never_claim_vehicle_data() -> Result<(), String> {
        let samples = DashboardSnapshot::EMPTY;
        check_eq!(VehicleStatus::derive(false, None, &samples, 0), VehicleStatus::Disabled);
        check_eq!(VehicleStatus::derive(true, None, &samples, 0), VehicleStatus::Starting);
        for (state, expected) in [
            (LinkState::Recovering, VehicleStatus::Retrying),
            (LinkState::Quiet, VehicleStatus::Starting),
            (LinkState::Handshake, VehicleStatus::Starting),
            (LinkState::Unqualified, VehicleStatus::Raw),
            (LinkState::Polling, VehicleStatus::Waiting),
            (LinkState::Quarantined, VehicleStatus::ResetRequired),
            (LinkState::Maintenance, VehicleStatus::Maintenance),
        ] {
            check_eq!(VehicleStatus::derive(true, Some(link(state)), &samples, 0), expected);
        }
        let demo = AcquisitionModel::demo().snapshot();
        check_eq!(
            VehicleStatus::derive(false, Some(link(LinkState::Quarantined)), &demo, 0),
            VehicleStatus::Demo
        );
        Ok(())
    }

    /// Returns success if sample expiry changes status without a new publication and future or unqualified
    /// samples remain ineligible.
    ///
    /// # Errors
    /// Sample expiry failed to change header status at the expected age.
    #[test]
    fn actual_fresh_sample_is_required_and_staleness_changes_without_new_publication() -> Result<(), String> {
        let mut model = AcquisitionModel::new();
        model
            .ingest_sample(
                Sample {
                    value: Quantity::CoolantC(95.0),
                    received_at_ms: 10,
                    sequence: 1,
                    source: Source::Obd { ecu: 0x7E8, pid: 5 },
                },
                10,
            )
            .checked()?;
        let mut snapshot = model.snapshot();
        let polling = Some(link(LinkState::Polling));
        check_eq!(
            VehicleStatus::derive(true, polling, &snapshot, 3010),
            VehicleStatus::Data
        );
        check_eq!(
            VehicleStatus::derive(true, polling, &snapshot, 3011),
            VehicleStatus::Stale
        );
        check_eq!(
            VehicleStatus::derive(true, polling, &snapshot, 9),
            VehicleStatus::Waiting
        );
        snapshot.metadata_mut()[2].source = Source::Unknown;
        check_eq!(
            VehicleStatus::derive(true, polling, &snapshot, 10),
            VehicleStatus::Waiting
        );
        check_eq!(
            VehicleStatus::derive(true, Some(link(LinkState::Quarantined)), &snapshot, 10),
            VehicleStatus::ResetRequired
        );
        Ok(())
    }

    /// Returns success if each status transition repaints both retained headers despite unchanged sensor
    /// values and FPS.
    ///
    /// # Errors
    /// A retained header failed to repaint for a link-only transition.
    #[test]
    fn each_link_status_repairs_both_retained_headers_without_sensor_changes() -> Result<(), String> {
        use dashboard_host_validation::dashboard::{DashboardCache, DashboardScene};
        use dashboard_host_validation::display::St7789Renderer;
        use dashboard_host_validation::render::FpsMode;
        use dashboard_host_validation::{AlignedFrame, colors};
        let samples = DashboardSnapshot::EMPTY;
        let mut cache = DashboardCache::new();
        let mut frames = [AlignedFrame::boxed(), AlignedFrame::boxed()];
        let mut reference = AlignedFrame::boxed();
        for status in [
            VehicleStatus::Disabled,
            VehicleStatus::Starting,
            VehicleStatus::Raw,
            VehicleStatus::Waiting,
            VehicleStatus::Data,
            VehicleStatus::Stale,
            VehicleStatus::ResetRequired,
            VehicleStatus::Retrying,
            VehicleStatus::Maintenance,
            VehicleStatus::AdapterOnly,
            VehicleStatus::SyntheticPeer,
            VehicleStatus::Pairing,
            VehicleStatus::Starting,
        ] {
            let scene = DashboardScene {
                readings: None,
                layout: None,
                measurements: &samples,
                status,
                now_ms: 0,
                blink_on: false,
                boost_psi: false,
                fps_mode: FpsMode::Instant,
                fps_instant: 40.0,
                fps_average: 40.0,
                backgrounds: [colors::BLACK; 8],
                overlay: None,
            };
            scene.draw_full(&mut St7789Renderer::new(&mut reference.0));
            for (buffer, frame) in frames.iter_mut().enumerate() {
                let redraw = cache.draw(&mut St7789Renderer::new(&mut frame.0), buffer, &scene);
                check!(redraw.header);
                check!(frame.0 == reference.0, "status {status:?}, buffer {buffer}");
            }
            check!(!cache.prepare(0, &scene).header);
        }
        Ok(())
    }

    /// Returns success if adapter, synthetic and security phases of BLE never imply vehicle data or demo
    /// mode.
    ///
    /// # Errors
    /// A BLE link without qualified measurements claimed live or simulated data.
    #[test]
    fn ble_readiness_never_claims_qualified_vehicle_data() -> Result<(), String> {
        use dashboard_host_validation::ble::link::LinkState as Ble;
        for state in [
            Ble::Disabled,
            Ble::Starting,
            Ble::Connecting,
            Ble::Securing,
            Ble::Discovering,
            Ble::Identifying,
            Ble::AdapterReady,
            Ble::SyntheticReady,
            Ble::Backoff,
            Ble::Maintenance,
            Ble::Fault,
        ] {
            check!(VehicleStatus::from_ble(state) != VehicleStatus::Data);
            check!(VehicleStatus::from_ble(state) != VehicleStatus::Demo);
        }
        check_eq!(VehicleStatus::from_ble(Ble::AdapterReady).label(), "BLE ONLY");
        check_eq!(VehicleStatus::from_ble(Ble::SyntheticReady).label(), "TEST PEER");
        check_eq!(VehicleStatus::from_ble(Ble::Securing).label(), "PAIRING");
        check_eq!(VehicleStatus::from_ble(Ble::Fault), VehicleStatus::ResetRequired);
        Ok(())
    }
}
