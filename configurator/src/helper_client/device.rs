//! Device confirmation is a user choice bound to a single inspection snapshot.
use core::fmt;

use dashboard_helper_protocol::{
    BoardAcknowledgement,
    BoardContract,
    DeviceInspection,
    DeviceStatus,
    DeviceSummary,
    Wire as _,
    serial_supported,
};

use super::Connection;

#[derive(Clone, Default)]
/// Selected BOOTSEL descriptor, matching inspection and explicit board confirmation.
/// Replacing selection or inspection clears any earlier confirmation.
///
/// # Examples
///
/// ```rust
/// use dashboard_configurator::helper_client::DeviceSelection;
/// let mut state = DeviceSelection::default();
/// assert!(state.selected().is_none(), "no descriptor");
/// assert!(state.inspection().is_none(), "no inspection");
/// assert!(
///     state.acknowledge(true).is_err(),
///     "confirmation requires inspection"
/// );
/// assert!(state.acknowledgement().is_none(), "no consent recorded");
/// ```
pub struct DeviceSelection {
    /// Descriptor-only device chosen by the user, absent before selection/reset.
    selected: Option<DeviceSummary>,
    /// Validated inspection matching the selected descriptor and current helper session.
    inspection: Option<DeviceInspection>,
    /// User-confirmed genuine Pico 2 W contract bound to the inspection information hash.
    acknowledgement: Option<BoardAcknowledgement>,
}

impl fmt::Debug for DeviceSelection {
    /// Write bounded state metadata for `DeviceSelection` to `f`.
    ///
    /// # Errors
    ///
    /// Return the first formatting error from `f`.
    ///
    /// A rejected replacement clears the selected flag without printing either serial. See
    /// [`unsupported_serial_never_retains_selection`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/configurator/src/helper_client.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("DeviceSelection")
            .field("has_selected", &self.selected.is_some())
            .field("has_inspection", &self.inspection.is_some())
            .field("has_acknowledgement", &self.acknowledgement.is_some())
            .finish_non_exhaustive()
    }
}
impl DeviceSelection {
    /// Returns the selected descriptor, or `None` after reset/failed selection.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::helper_client::DeviceSelection;
    /// let mut state = DeviceSelection::default();
    /// assert!(state.selected().is_none(), "no descriptor");
    /// assert!(state.inspection().is_none(), "no inspection");
    /// assert!(
    ///     state.acknowledge(true).is_err(),
    ///     "confirmation requires inspection"
    /// );
    /// assert!(state.acknowledgement().is_none(), "no consent recorded");
    /// ```
    #[must_use = "inspect the selected descriptor"]
    #[inline]
    pub const fn selected(&self) -> Option<&DeviceSummary> { self.selected.as_ref() }

    /// Returns the matching accepted inspection, including incomplete reports if present.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::helper_client::DeviceSelection;
    /// let mut state = DeviceSelection::default();
    /// assert!(state.selected().is_none(), "no descriptor");
    /// assert!(state.inspection().is_none(), "no inspection");
    /// assert!(
    ///     state.acknowledge(true).is_err(),
    ///     "confirmation requires inspection"
    /// );
    /// assert!(state.acknowledgement().is_none(), "no consent recorded");
    /// ```
    #[must_use = "inspect the observation for this device"]
    #[inline]
    pub const fn inspection(&self) -> Option<&DeviceInspection> { self.inspection.as_ref() }

    /// Returns the explicit board acknowledgement, or `None` until confirmed anew.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::helper_client::DeviceSelection;
    /// let mut state = DeviceSelection::default();
    /// assert!(state.selected().is_none(), "no descriptor");
    /// assert!(state.inspection().is_none(), "no inspection");
    /// assert!(
    ///     state.acknowledge(true).is_err(),
    ///     "confirmation requires inspection"
    /// );
    /// assert!(state.acknowledgement().is_none(), "no consent recorded");
    /// ```
    #[must_use = "check that the board was explicitly confirmed"]
    #[inline]
    pub const fn acknowledgement(&self) -> Option<&BoardAcknowledgement> { self.acknowledgement.as_ref() }

    /// Discard selection, inspection and board confirmation together.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::helper_client::DeviceSelection;
    /// use dashboard_helper_protocol::{
    ///     DeviceCapacity,
    ///     DeviceCapacityState,
    ///     DeviceId,
    ///     DeviceStatus,
    ///     DeviceSummary,
    ///     Error,
    ///     Sha256,
    ///     Text,
    /// };
    /// let fixture = || -> Result<DeviceSummary, Error> {
    ///     Ok(DeviceSummary {
    ///         device_id: DeviceId::new("e".repeat(32))?,
    ///         descriptor_sha256: Sha256::new("f".repeat(64))?,
    ///         vid: 0x2E8A,
    ///         pid: 0x000F,
    ///         serial: Some(Text::new("ABCD")?),
    ///         product: None,
    ///         status: DeviceStatus::DescriptorOnly,
    ///         reason: Text::new("observed")?,
    ///         capacity: DeviceCapacity {
    ///             state: DeviceCapacityState::Unverified,
    ///             bytes: None,
    ///             provenance: None,
    ///         },
    ///         flash_ready: false,
    ///     })
    /// };
    /// let descriptor = fixture();
    /// assert!(descriptor.is_ok(), "synthetic descriptor");
    /// let mut state = DeviceSelection::default();
    /// if let Ok(mut device) = descriptor {
    ///     assert!(state.select(device.clone()).is_ok(), "descriptor chosen");
    ///     state.clear();
    ///     assert!(state.selected().is_none(), "selection retired");
    ///     device.status = DeviceStatus::Ambiguous;
    ///     assert!(state.select(device).is_err(), "ambiguous selector");
    /// }
    /// ```
    #[inline]
    pub fn clear(&mut self) { *self = Self::default(); }

    /// Clear prior state and select `device` only when descriptor-only with RP2350
    /// BOOTSEL VID/PID 2E8A:000F and a supported serial. Returns `Ok(())` on admission
    /// or a diagnostic with all state cleared; does not inspect or write hardware.
    ///
    /// # Errors
    ///
    /// An unsupported descriptor clears all selection state.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::helper_client::DeviceSelection;
    /// use dashboard_helper_protocol::{
    ///     DeviceCapacity,
    ///     DeviceCapacityState,
    ///     DeviceId,
    ///     DeviceStatus,
    ///     DeviceSummary,
    ///     Error,
    ///     Sha256,
    ///     Text,
    /// };
    /// let fixture = || -> Result<DeviceSummary, Error> {
    ///     Ok(DeviceSummary {
    ///         device_id: DeviceId::new("e".repeat(32))?,
    ///         descriptor_sha256: Sha256::new("f".repeat(64))?,
    ///         vid: 0x2E8A,
    ///         pid: 0x000F,
    ///         serial: Some(Text::new("ABCD")?),
    ///         product: None,
    ///         status: DeviceStatus::DescriptorOnly,
    ///         reason: Text::new("observed")?,
    ///         capacity: DeviceCapacity {
    ///             state: DeviceCapacityState::Unverified,
    ///             bytes: None,
    ///             provenance: None,
    ///         },
    ///         flash_ready: false,
    ///     })
    /// };
    /// let descriptor = fixture();
    /// assert!(descriptor.is_ok(), "synthetic descriptor");
    /// let mut state = DeviceSelection::default();
    /// if let Ok(mut device) = descriptor {
    ///     assert!(state.select(device.clone()).is_ok(), "descriptor chosen");
    ///     state.clear();
    ///     assert!(state.selected().is_none(), "selection retired");
    ///     device.status = DeviceStatus::Ambiguous;
    ///     assert!(state.select(device).is_err(), "ambiguous selector");
    /// }
    /// ```
    #[inline]
    pub fn select(
        &mut self,
        device: DeviceSummary,
    ) -> Result<(), &'static str> {
        self.clear();
        if device.status != DeviceStatus::DescriptorOnly
            || device.vid != 0x2E8A
            || device.pid != 0x000F
            || device.flash_ready
            || !device.serial.as_deref().is_some_and(serial_supported)
        {
            return Err("Select a uniquely identified RP2350 BOOTSEL device");
        }
        self.selected = Some(device);
        Ok(())
    }

    /// Validate `report` against `connection`'s session and the selected descriptor.
    /// Returns `Ok(())` after retaining it, or a diagnostic for invalid/missing/changed
    /// identity. Always clears prior inspection and acknowledgement before checking.
    ///
    /// # Errors
    ///
    /// An invalid, foreign or mismatched inspection clears prior inspection and consent.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::helper_client::{Connection, DeviceSelection};
    /// use dashboard_helper_protocol::{
    ///     DeviceCapacity,
    ///     DeviceCapacityState,
    ///     DeviceId,
    ///     DeviceInspection,
    ///     DeviceStatus,
    ///     DeviceSummary,
    ///     Error,
    ///     Sha256,
    ///     Text,
    /// };
    /// let fixture = || -> Result<DeviceSummary, Error> {
    ///     Ok(DeviceSummary {
    ///         device_id: DeviceId::new("e".repeat(32))?,
    ///         descriptor_sha256: Sha256::new("f".repeat(64))?,
    ///         vid: 0x2E8A,
    ///         pid: 0x000F,
    ///         serial: Some(Text::new("ABCD")?),
    ///         product: None,
    ///         status: DeviceStatus::DescriptorOnly,
    ///         reason: Text::new("observed")?,
    ///         capacity: DeviceCapacity {
    ///             state: DeviceCapacityState::Unverified,
    ///             bytes: None,
    ///             provenance: None,
    ///         },
    ///         flash_ready: false,
    ///     })
    /// };
    /// let descriptor = fixture();
    /// assert!(descriptor.is_ok(), "synthetic descriptor");
    /// let mut state = DeviceSelection::default();
    /// let bytes = format!(
    ///     r#"{{"protocol_version":2,"session_id":"{}","capability":"{}"}}"#,
    ///     "a".repeat(32),
    ///     "b".repeat(64)
    /// );
    /// let decoded = Connection::decode(bytes.as_bytes());
    /// assert!(decoded.is_ok(), "synthetic session");
    /// if let (Ok(device), Ok(session)) = (descriptor, decoded) {
    ///     let report = DeviceInspection {
    ///         session_id: session.session().clone(),
    ///         device_id: device.device_id.clone(),
    ///         descriptor_sha256: device.descriptor_sha256.clone(),
    ///         complete: false,
    ///         facts: None,
    ///         information_sha256: None,
    ///         reason: device.reason.clone(),
    ///         capacity: device.capacity,
    ///         flash_ready: false,
    ///     };
    ///     assert!(
    ///         state.accept(&session, report.clone()).is_err(),
    ///         "no selection"
    ///     );
    ///     assert!(state.select(device).is_ok(), "descriptor selected");
    ///     assert!(
    ///         state.accept(&session, report).is_ok(),
    ///         "incomplete inspection stays visible"
    ///     );
    ///     assert!(state.acknowledge(true).is_err(), "incomplete observation");
    /// }
    /// ```
    #[inline]
    pub fn accept(
        &mut self,
        connection: &Connection,
        report: DeviceInspection,
    ) -> Result<(), &'static str> {
        self.inspection = None;
        self.acknowledgement = None;
        report.validate().map_err(|_cause| "Invalid device inspection")?;
        let selected = self.selected.as_ref().ok_or("No device selected")?;
        if report.session_id != *connection.session()
            || report.device_id != selected.device_id
            || report.descriptor_sha256 != selected.descriptor_sha256
        {
            return Err("Device identity changed; scan and inspect again");
        }
        self.inspection = Some(report);
        Ok(())
    }

    /// Replace confirmation according to `confirmed`. False clears it successfully;
    /// true requires a complete inspection with information hash and returns an error
    /// if its estimate contradicts the 4 MiB board contract. An incompatible
    /// inspection remains visible. Confirmation is a user assertion, not a measurement.
    ///
    /// # Errors
    ///
    /// Confirmation requires a complete inspection consistent with the named board capacity.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_configurator::helper_client::DeviceSelection;
    /// let mut state = DeviceSelection::default();
    /// assert!(state.selected().is_none(), "no descriptor");
    /// assert!(state.inspection().is_none(), "no inspection");
    /// assert!(
    ///     state.acknowledge(true).is_err(),
    ///     "confirmation requires inspection"
    /// );
    /// assert!(state.acknowledgement().is_none(), "no consent recorded");
    /// ```
    #[inline]
    pub fn acknowledge(
        &mut self,
        confirmed: bool,
    ) -> Result<(), &'static str> {
        self.acknowledgement = None;
        if confirmed {
            let report = self
                .inspection
                .as_ref()
                .filter(|inspection| inspection.complete)
                .ok_or("Inspect this device before confirming its board type")?;
            // Keep the inspection available for review. A smaller or absent estimate
            // also cannot prove the manufacturer capacity.
            if report
                .facts
                .as_ref()
                .and_then(|facts| facts.flash_size_estimate)
                .is_some_and(|bytes| bytes > 0x0040_0000)
            {
                return Err("Flash estimate contradicts the selected Pico 2 W capacity");
            }
            self.acknowledgement = Some(BoardAcknowledgement {
                device_id: report.device_id.clone(),
                session_id: report.session_id.clone(),
                information_sha256: report
                    .information_sha256
                    .clone()
                    .ok_or("Device inspection is incomplete")?,
                board: BoardContract::GenuinePico2W,
            });
        }
        Ok(())
    }
}
