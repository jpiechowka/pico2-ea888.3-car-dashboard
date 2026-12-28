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
//! Protocol guards separating descriptor observations from explicit flash authority.

/// Shared checked fixture diagnostics for fallible setup and comparisons.
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
#[cfg(test)]
pub mod checks;

#[cfg(test)]
mod tests {
    //! Exercise the public helper API with deterministic fixtures.
    use dashboard_helper_protocol::{
        BoundedVec,
        DeviceCapacity,
        DeviceCapacityState,
        DeviceId,
        DeviceInspection,
        DeviceScanReport,
        DeviceStatus,
        DeviceSummary,
        SessionId,
        Sha256,
        Text,
        Wire as _,
        encode,
    };

    use super::checks::{Checked as _, check, check_eq};
    /// Returns a complete descriptor-only scan with unknown capacity and no flash readiness.
    ///
    /// # Errors
    /// Return an unexpected field or descriptor limit error.
    fn report() -> Result<DeviceScanReport, String> {
        Ok(DeviceScanReport {
            schema_version: 1,
            session_id: SessionId::new("0".repeat(32)).checked()?,
            complete: true,
            reason: Text::new("descriptor scan").checked()?,
            devices: BoundedVec::new(vec![DeviceSummary {
                descriptor_sha256: Sha256::new("1".repeat(64)).checked()?,
                device_id: DeviceId::new("1".repeat(32)).checked()?,
                vid: 0x2E8A,
                pid: 0x000F,
                serial: None,
                product: None,
                status: DeviceStatus::DescriptorOnly,
                reason: Text::new("capacity unverified").checked()?,
                capacity: DeviceCapacity {
                    state: DeviceCapacityState::Unverified,
                    bytes: None,
                    provenance: None,
                },
                flash_ready: false,
            }])
            .checked()?,
        })
    }
    #[test]
    /// Setting readiness on descriptor-only evidence makes the otherwise-valid report inadmissible.
    ///
    /// # Errors
    /// Return an error for fixture failure or an invalid fixture or accepted descriptor-only flash claim.
    fn descriptors_cannot_claim_flash_readiness() -> Result<(), String> {
        let mut scan = report()?;
        check_eq!(scan.validate(), Ok(()));
        let mut devices = scan.devices.into_vec();
        devices.first_mut().checked()?.flash_ready = true;
        scan.devices = BoundedVec::new(devices).checked()?;
        check!(scan.validate().is_err());
        Ok(())
    }
    #[test]
    /// A raw 4 MiB capacity value cannot replace the required capacity state/provenance.
    ///
    /// # Errors
    /// Return an error for fixture failure or acceptance of a capacity with no source.
    fn capacity_requires_explicit_provenance() -> Result<(), String> {
        let mut scan = report()?;
        let mut devices = scan.devices.into_vec();
        devices.first_mut().checked()?.capacity.bytes = Some(0x0040_0000);
        scan.devices = BoundedVec::new(devices).checked()?;
        check!(scan.validate().is_err());
        Ok(())
    }

    #[test]
    /// Incomplete inspection cannot serialize a trusted information digest without completed facts.
    ///
    /// # Errors
    /// Return an error for fixture failure or acceptance of trusted data from an incomplete inspection.
    fn incomplete_inspection_cannot_retain_trusted_information_digest() -> Result<(), String> {
        let report = DeviceInspection {
            session_id: SessionId::new("1".repeat(32)).checked()?,
            device_id: DeviceId::new("2".repeat(32)).checked()?,
            descriptor_sha256: Sha256::new("3".repeat(64)).checked()?,
            complete: false,
            facts: None,
            information_sha256: Some(Sha256::new("4".repeat(64)).checked()?),
            reason: Text::new("incomplete").checked()?,
            capacity: DeviceCapacity {
                state: DeviceCapacityState::Unverified,
                bytes: None,
                provenance: None,
            },
            flash_ready: false,
        };
        check!(encode(&report).is_err());
        Ok(())
    }
}
