//! Stable-order bounded peer catalogue with per-packet provenance and monotonic admission.
use core::fmt;

use heapless::{String, Vec};

use super::{Advertisement, Payload, Peer, ReportKind, names, printable};
/// Metadata belongs to the packet it accompanied, not the newest peer report.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::{PacketObservation, ReportKind};
/// let packet = PacketObservation {
///     at_ms: 20,
///     rssi: None,
///     kind: ReportKind::ScanResponse,
/// };
/// assert_eq!(packet.rssi, None, "no measured signal strength");
/// assert_eq!(packet.at_ms, 20, "original packet timestamp");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PacketObservation {
    /// Boot-relative receipt time in milliseconds.
    pub at_ms: u64,
    /// RSSI in dBm in -127..=20, or unavailable for controller sentinel/out-of-range values.
    pub rssi: Option<i8>,
    /// Report category belonging to this particular packet.
    pub kind: ReportKind,
}
/// Latest admitted packet pair and retained name for one exact address/type identity.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::{Advertisement, Catalog, Device, Peer, ReportKind};
/// let mut catalog = Catalog::new();
/// let peer = Peer {
///     address: [2; 6],
///     random: true,
/// };
/// let report = Advertisement::new(peer, ReportKind::Connectable, -60, &[2, 9, b'A'], 4);
/// catalog.observe(report);
/// let entry: Option<&Device> = catalog.devices().first();
/// assert_eq!(
///     entry.map(|device| device.peer),
///     Some(peer),
///     "exact address and type"
/// );
/// ```
#[derive(Copy, Clone, Debug)]
pub struct Device {
    /// Address and address type; both participate in catalogue equality.
    pub peer: Peer,
    /// Latest connectable/directed packet prefix; never overwritten by a scan response.
    pub advertisement: Payload<31>,
    /// Latest scan-response prefix, independent of the advertising packet.
    pub response: Payload<31>,
    /// Metadata for `advertisement`; absent before that packet exists.
    pub advertisement_meta: Option<PacketObservation>,
    /// Metadata for `response`; absent before that packet exists.
    pub response_meta: Option<PacketObservation>,
    /// Latest accepted report time in boot-relative milliseconds.
    pub last_seen_ms: u64,
    /// First admitted report time in boot-relative milliseconds; never advanced.
    pub first_seen_ms: u64,
    /// Saturating count of accepted reports, including equal-time reports.
    pub reports: u32,
    /// Latest accepted report RSSI in dBm, or unavailable outside -127..=20.
    pub rssi: Option<i8>,
    /// Last eligible name observation; does not replace raw packet evidence.
    pub cached_name: Option<names::ObservedName>,
}
impl Device {
    /// Returns `self`'s selected name as at most 31 printable ASCII bytes, replacing
    /// nonprintable bytes with `?`; returns an empty string when no name is available.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::{Advertisement, Catalog, Device, Peer, ReportKind};
    /// let mut catalog = Catalog::new();
    /// let peer = Peer {
    ///     address: [2; 6],
    ///     random: true,
    /// };
    /// let report = Advertisement::new(peer, ReportKind::Connectable, -60, &[2, 9, b'A'], 4);
    /// catalog.observe(report);
    /// let entry = catalog.devices().first();
    /// assert!(entry.is_some(), "catalogued peer");
    /// if let Some(found) = entry {
    ///     let device: &Device = found;
    ///     assert_eq!(Device::name(device).as_str(), "A", "local name field");
    /// }
    /// ```
    #[must_use = "Use the sanitized name for display."]
    #[inline]
    pub fn name(&self) -> String<31> { names::device_name(self).map_or_else(String::new, |name| printable(name.bytes)) }

    /// Admits `source`/`complete`/`truncated` at boot-relative `at_ms` only when not older
    /// than the cache and not downgrading a complete untruncated name. Rejection returns
    /// None without mutation. Success updates metadata and returns resident storage;
    /// the caller must synchronously replace its byte array and length before publishing.
    ///
    /// A newer complete GAP name displaces a shortened advertisement. See
    /// [`gap_names_require_matching_address_type_and_current_observation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/catalog.rs).
    fn name_destination(
        &mut self,
        source: names::NameSource,
        complete: bool,
        truncated: bool,
        at_ms: u64,
    ) -> Option<&mut names::ObservedName> {
        if self
            .cached_name
            .as_ref()
            .is_some_and(|old| at_ms < old.at_ms || (old.complete && !old.data.truncated && (!complete || truncated)))
        {
            return None;
        }
        let name = self.cached_name.get_or_insert_with(|| {
            names::ObservedName {
                data: Payload::empty(),
                source,
                complete,
                at_ms,
            }
        });
        name.source = source;
        name.complete = complete;
        name.at_ms = at_ms;
        name.data.truncated = truncated;
        Some(name)
    }

    /// Returns milliseconds since `self`'s last report at boot-relative `now_ms`;
    /// time reversal saturates to zero and does not alter the stored timestamp.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::{Advertisement, Catalog, Device, Peer, ReportKind};
    /// let mut catalog = Catalog::new();
    /// let peer = Peer {
    ///     address: [2; 6],
    ///     random: true,
    /// };
    /// let report = Advertisement::new(peer, ReportKind::Connectable, -60, &[2, 9, b'A'], 4);
    /// catalog.observe(report);
    /// let entry = catalog.devices().first();
    /// assert!(entry.is_some(), "catalogued peer");
    /// if let Some(found) = entry {
    ///     let device: &Device = found;
    ///     assert_eq!(Device::age_ms(device, 9), 5, "elapsed milliseconds");
    ///     assert_eq!(Device::age_ms(device, 3), 0, "saturating reversal");
    /// }
    /// ```
    #[must_use = "Compare this age with the display freshness limit."]
    #[inline]
    pub const fn age_ms(
        &self,
        now_ms: u64,
    ) -> u64 {
        now_ms.saturating_sub(self.last_seen_ms)
    }
}
/// Up to 48 peers in first-admission order; overflow never evicts prior evidence.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::{Advertisement, Catalog, Peer, ReportKind};
/// let mut catalog = Catalog::new();
/// let peer = Peer {
///     address: [2; 6],
///     random: true,
/// };
/// let report = Advertisement::new(peer, ReportKind::Connectable, -60, &[2, 9, b'A'], 4);
/// catalog.observe(report);
/// catalog.observe(report);
/// assert_eq!(
///     catalog.devices().len(),
///     1,
///     "duplicate reports share one peer"
/// );
/// assert_eq!(
///     catalog.devices().first().map(|device| device.reports),
///     Some(2),
///     "both reports counted"
/// );
/// ```
pub struct Catalog {
    /// Stable-order entries indexed by exact address and address type.
    devices: Vec<Device, 48>,
    /// Saturating count of reports rejected because a new peer could not fit.
    overflow_reports: u32,
}
impl Default for Catalog {
    /// Returns an empty catalogue with zero rejected-report count.
    #[inline]
    fn default() -> Self { Self::new() }
}
impl Catalog {
    /// Returns the saturating count of new-peer reports rejected at capacity.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::Catalog;
    /// assert_eq!(Catalog::new().overflow_reports(), 0, "no rejected reports");
    /// ```
    #[must_use = "Check whether the catalogue omitted new peers."]
    #[inline]
    pub const fn overflow_reports(&self) -> u32 { self.overflow_reports }

    /// Return mutable access to the synthetic overflow count without exposing catalogue storage.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::Catalog;
    /// let mut catalog = Catalog::new();
    /// *catalog.overflow_reports_mut() = 8;
    /// assert_eq!(catalog.overflow_reports(), 8, "eight rejected reports");
    /// ```
    #[inline]
    pub const fn overflow_reports_mut(&mut self) -> &mut u32 { &mut self.overflow_reports }

    /// Returns an empty catalogue with capacity for 48 peers and no overflow evidence.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::Catalog;
    /// let catalog = Catalog::new();
    /// assert!(catalog.devices().is_empty(), "no reports yet");
    /// assert_eq!(catalog.overflow_reports(), 0, "no losses");
    /// ```
    #[must_use = "Retain the catalogue to accumulate observations."]
    #[inline]
    pub const fn new() -> Self {
        Self {
            devices: Vec::new(),
            overflow_reports: 0,
        }
    }

    /// Returns `self`'s borrowed admitted peers in first-seen order, without sorting by RSSI.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::{Advertisement, Catalog, Peer, ReportKind};
    /// let mut catalog = Catalog::new();
    /// let peer = Peer {
    ///     address: [2; 6],
    ///     random: true,
    /// };
    /// let report = Advertisement::new(peer, ReportKind::Connectable, -60, &[2, 9, b'A'], 4);
    /// catalog.observe(report);
    /// assert_eq!(
    ///     catalog.devices().first().map(|device| device.rssi),
    ///     Some(Some(-60)),
    ///     "RSSI in dBm"
    /// );
    /// ```
    #[must_use = "Read the observed devices in discovery order."]
    #[inline]
    pub fn devices(&self) -> &[Device] { &self.devices }

    /// Caches complete GAP `data` for exact `peer` at boot-relative `at_ms` milliseconds.
    /// Empty/truncated data, unknown peers and observations older than the peer's last
    /// packet are ignored. Returns unit; raw packets and report timestamps stay intact.
    /// Accepted payload storage is copied directly into the resident cache; `data` is
    /// borrowed only during the call and its bytes/length/truncation remain unchanged.
    ///
    /// A read for a different address type leaves the cached name intact. See
    /// [`gap_names_require_matching_address_type_and_current_observation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/catalog.rs).
    pub(super) fn remember_gap_name(
        &mut self,
        peer: Peer,
        data: &Payload<64>,
        at_ms: u64,
    ) {
        if data.as_slice().is_empty() || data.truncated {
            return;
        }
        if let Some(device) = self
            .devices
            .iter_mut()
            .find(|entry| entry.peer == peer && at_ms >= entry.last_seen_ms)
            && let Some(name) = device.name_destination(names::NameSource::Gap, true, false, at_ms)
        {
            name.data.bytes.copy_from_slice(&data.bytes);
            name.data.len = data.len;
        }
    }

    /// Admits owned `report` into `self`, returning unit. Unsupported reports, orphan
    /// scan responses and reports older than the peer's last timestamp are ignored.
    /// New connectable/directed peers append until capacity; further new-peer reports
    /// saturating-increment overflow. Equal-time reports may replace the corresponding
    /// packet. RSSI outside -127..=20 becomes unavailable; counters saturate.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::{Advertisement, Catalog, Peer, ReportKind};
    /// let mut catalog = Catalog::new();
    /// let peer = Peer {
    ///     address: [2; 6],
    ///     random: true,
    /// };
    /// let report = Advertisement::new(peer, ReportKind::Connectable, -60, &[2, 9, b'A'], 4);
    /// catalog.observe(report);
    /// catalog.observe(Advertisement::new(
    ///     peer,
    ///     ReportKind::Connectable,
    ///     -30,
    ///     &[],
    ///     3,
    /// ));
    /// assert_eq!(
    ///     catalog.devices().first().map(|device| device.last_seen_ms),
    ///     Some(4),
    ///     "late report rejected"
    /// );
    /// ```
    #[inline]
    pub fn observe(
        &mut self,
        report: Advertisement,
    ) {
        self.observe_ref(&report);
    }

    /// Admits borrowed `report` with [`Self::observe`]'s identity, time and capacity checks.
    /// Retained packet/name bytes are copied into the catalogue; no borrow survives return.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::{Advertisement, Catalog, Peer, ReportKind};
    /// let mut catalog = Catalog::new();
    /// let peer = Peer {
    ///     address: [2; 6],
    ///     random: true,
    /// };
    /// let report = Advertisement::new(peer, ReportKind::Connectable, -60, &[2, 9, b'A'], 4);
    /// catalog.observe_ref(&report);
    /// assert_eq!(
    ///     catalog.devices().first().map(|device| device.peer),
    ///     Some(report.peer),
    ///     "borrowed report"
    /// );
    /// ```
    #[inline]
    pub fn observe_ref(
        &mut self,
        report: &Advertisement,
    ) {
        self.observe_checked(report, None);
    }

    /// Admits `report` in discovery order and calls `invalid`, when supplied,
    /// once for truncated or malformed AD framing before any catalogue updates.
    ///
    /// An older timestamp or full catalogue can reject an otherwise current
    /// report but cannot suppress its framing fault. Unsupported kinds stay inert.
    #[inline]
    pub(super) fn observe_checked(
        &mut self,
        report: &Advertisement,
        invalid: Option<&dyn Fn()>,
    ) {
        if report.kind == ReportKind::Other {
            return;
        }
        let source = if report.kind == ReportKind::ScanResponse {
            names::NameSource::ScanResponse
        } else {
            names::NameSource::Advertisement
        };
        let observed = names::packet_field(report.data.as_slice(), report.data.truncated, invalid);
        let device = match self.devices.iter_mut().find(|candidate| candidate.peer == report.peer) {
            Some(found) => found,
            None if report.kind == ReportKind::ScanResponse => return,
            None => {
                if self
                    .devices
                    .push(Device {
                        peer: report.peer,
                        advertisement: Payload::empty(),
                        response: Payload::empty(),
                        advertisement_meta: None,
                        response_meta: None,
                        last_seen_ms: report.at_ms,
                        first_seen_ms: report.at_ms,
                        reports: 0,
                        rssi: None,
                        cached_name: None,
                    })
                    .is_err()
                {
                    self.overflow_reports = self.overflow_reports.saturating_add(1);
                    return;
                }
                let Some(inserted) = self.devices.last_mut() else {
                    return;
                };
                inserted
            }
        };
        // Late queue entries never regress timestamps or overwrite newer payloads.
        if report.at_ms < device.last_seen_ms {
            return;
        }
        device.last_seen_ms = report.at_ms;
        device.reports = device.reports.saturating_add(1);
        device.rssi = (-127..=20).contains(&report.rssi).then_some(report.rssi);
        let metadata = Some(PacketObservation {
            at_ms: report.at_ms,
            rssi: device.rssi,
            kind: report.kind,
        });
        let prior_gap = device
            .cached_name
            .as_ref()
            .is_some_and(|old| old.source == names::NameSource::Gap);
        if let Some((bytes, complete)) = observed
            && let Ok(length) = u8::try_from(bytes.len())
            && let Some(cached) = device.name_destination(source, complete, report.data.truncated, report.at_ms)
        {
            // AD names contain at most 29 bytes. New storage starts zeroed.
            // Shrinks must erase old suffix bytes. A preceding GAP read may
            // carry unspecified padding across its full 64-byte storage.
            let (prefix, tail) = cached.data.bytes.split_at_mut(bytes.len());
            prefix.copy_from_slice(bytes);
            if prior_gap || length < cached.data.len {
                tail.fill(0);
            }
            cached.data.len = length;
        }
        if report.kind == ReportKind::ScanResponse {
            device.response = report.data;
            device.response_meta = metadata;
        } else {
            device.advertisement = report.data;
            device.advertisement_meta = metadata;
        }
    }
}

impl fmt::Debug for Catalog {
    /// Report catalogue saturation without logging addresses or advertised names.
    ///
    /// # Errors
    ///
    /// Returns any error writing this summary to `f`.
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("Catalog")
            .field("overflow_reports", &self.overflow_reports)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
/// Peer and time checks on names learned from explicit inspection.
mod tests {
    use super::*;

    /// AD growth, equal-length replacement and source changes must preserve
    /// exact active bytes and zero padding, even after an untrusted GAP tail.
    ///
    /// # Panics
    /// Fails if any current or stale byte differs from a fresh bounded copy.
    #[test]
    fn advertisement_replacement_clears_gap_padding_and_preserves_a_zero_tail() {
        let peer = Peer {
            address: [1; 6],
            random: false,
        };
        let mut catalog = Catalog::new();
        catalog.observe(Advertisement::new(peer, ReportKind::Connectable, -40, &[], 0));
        let mut gap = Payload::<64>::new(b"G");
        gap.bytes.split_at_mut(1).1.fill(0xBE);
        for length in 1_u8..=29 {
            catalog.remember_gap_name(peer, &gap, 1);
            assert_eq!(
                catalog
                    .devices()
                    .first()
                    .and_then(|entry| entry.cached_name)
                    .map(|name| name.data),
                Some(gap)
            );
            let mut field = [length; 31];
            field[0] = length.strict_add(1);
            field[1] = 9;
            let occupied = usize::from(length).strict_add(2);
            for kind in [ReportKind::ScanResponse, ReportKind::Connectable] {
                field[2] ^= 0x80;
                let raw = field.split_at(occupied).0;
                catalog.observe(Advertisement::new(peer, kind, -40, raw, 1));
                let expected = Payload::<64>::new(raw.split_at(2).1);
                assert_eq!(
                    catalog
                        .devices()
                        .first()
                        .and_then(|entry| entry.cached_name)
                        .map(|name| name.data),
                    Some(expected)
                );
            }
        }
    }

    /// A valid prefix remains available when the AD field after a complete
    /// name is damaged. Even discarded old reports must signal the framing fault.
    ///
    /// # Panics
    /// Fails for a missing or repeated callback, a crossed timestamp or stale name.
    #[test]
    fn damaged_suffix_is_observed_even_when_catalogue_admission_rejects_the_packet() {
        use core::cell::Cell;
        let peer = Peer {
            address: [2; 6],
            random: true,
        };
        let mut catalog = Catalog::new();
        let faults = Cell::new(0_usize);
        let record = || faults.set(faults.get().saturating_add(1));
        for (at_ms, value, suffix, total) in [(2_u64, b'A', 7_u8, 1_usize), (1, b'B', 7, 2), (3, b'C', 0, 2)] {
            let raw = [2, 9, value, 2, 8, b'S', suffix, 9, b'D'];
            let report = Advertisement::new(peer, ReportKind::Connectable, -42, &raw, at_ms);
            catalog.observe_checked(&report, Some(&record));
            assert_eq!(faults.get(), total);
            let expected = if at_ms == 1 { b'A' } else { value };
            assert_eq!(
                catalog.devices().first().map(|device| device.advertisement.bytes[2]),
                Some(expected)
            );
        }
    }

    /// Replacing a long cached name must clear every tail byte even when the new
    /// name contains embedded zeros or the packet ends with a malformed field.
    ///
    /// # Panics
    /// Fails for a missing observation, stale prefix, lost raw bytes or nonzero padding.
    #[test]
    fn shorter_names_zero_the_entire_cached_suffix() {
        let peer = Peer {
            address: [7; 6],
            random: false,
        };
        let mut catalog = Catalog::new();
        let mut packet = [0xFF; 31];
        packet[1] = 9;
        for length in (1_u8..=29).rev() {
            packet[0] = length.strict_add(1);
            let end = usize::from(length).strict_add(2);
            packet[2] = 0;
            catalog.observe(Advertisement::new(peer, ReportKind::Connectable, -20, &packet, 1));
            let expected = Payload::<64>::new(packet.split_at(end).0.split_at(2).1);
            assert_eq!(
                catalog
                    .devices()
                    .first()
                    .and_then(|entry| entry.cached_name)
                    .map(|name| name.data),
                Some(expected)
            );
            assert_eq!(
                catalog.devices().first().map(|entry| entry.advertisement),
                Some(Payload::new(&packet))
            );
        }
    }

    /// GAP reads for an older packet or another address type cannot overwrite the selected name.
    ///
    /// # Panics
    /// Fails if name provenance crosses a peer or time boundary or a valid read is dropped.
    #[test]
    fn gap_names_require_matching_address_type_and_current_observation() {
        let mut catalog = Catalog::new();
        let peer = Peer {
            address: [1; 6],
            random: false,
        };
        catalog.observe(Advertisement::new(peer, ReportKind::Connectable, -80, &[2, 8, b'A'], 4));
        let read = Payload::new(b"Car");
        catalog.remember_gap_name(
            Peer {
                random: true,
                address: peer.address,
            },
            &read,
            6,
        );
        catalog.remember_gap_name(peer, &read, 3);
        assert_eq!(catalog.devices().first().map(Device::name).as_deref(), Some("A"));
        catalog.remember_gap_name(peer, &read, 6);
        assert_eq!(catalog.devices().first().map(Device::name).as_deref(), Some("Car"));
    }
}
