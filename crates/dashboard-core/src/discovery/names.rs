//! Untrusted name observations. Learning a name never initiates a connection.
//!
//! # Examples
//!
//! ```
//! use dashboard_core::discovery::Payload;
//! use dashboard_core::discovery::names::{NameSource, ObservedName};
//! let cached = ObservedName {
//!     data: Payload::new(b"Car"),
//!     source: NameSource::ScanResponse,
//!     complete: true,
//!     at_ms: 20,
//! };
//! let name = cached.as_ref();
//! assert_eq!(name.source, NameSource::ScanResponse, "original packet");
//! assert!(name.cached, "not a current scan response");
//! ```
use super::archive::{CaptureView, Record};
use super::{AdFields, Device, Payload, Peer, ReadResult};

/// Origin of untrusted name bytes; does not certify the device's identity.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::names::NameSource;
/// let source = NameSource::from_code(3);
/// assert_eq!(source, Some(NameSource::Gap), "explicit read");
/// assert_eq!(NameSource::from_code(0), None, "reserved");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameSource {
    /// Local-name AD field in an advertising packet.
    Advertisement,
    /// Local-name AD field in the corresponding peer's scan response.
    ScanResponse,
    /// Allowlisted GAP Device Name characteristic read during explicit inspection.
    Gap,
}
impl NameSource {
    /// Returns `self`'s stable capture code: advertisement 1, scan response 2, GAP 3.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::names::NameSource;
    /// assert_eq!(NameSource::ScanResponse.code(), 2, "scan response code");
    /// ```
    #[must_use = "Use the stable origin code on the wire."]
    #[inline]
    pub const fn code(self) -> u8 {
        match self {
            Self::Advertisement => 1,
            Self::ScanResponse => 2,
            Self::Gap => 3,
        }
    }

    /// Decodes capture `code`; returns `None` for zero or codes outside 1..=3.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::names::NameSource;
    /// assert_eq!(
    ///     NameSource::from_code(1),
    ///     Some(NameSource::Advertisement),
    ///     "advertising packet"
    /// );
    /// assert_eq!(NameSource::from_code(4), None, "unknown provenance");
    /// ```
    #[must_use = "Check for unknown source codes before using the origin."]
    #[inline]
    pub const fn from_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::Advertisement),
            2 => Some(Self::ScanResponse),
            3 => Some(Self::Gap),
            _ => None,
        }
    }

    /// Returns `self`'s stable ASCII provenance label for export and diagnostics.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::names::NameSource;
    /// assert_eq!(
    ///     NameSource::Gap.label(),
    ///     "gap_device_name",
    ///     "read provenance"
    /// );
    /// ```
    #[must_use = "Display the actual source of the selected bytes."]
    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Advertisement => "advertisement",
            Self::ScanResponse => "scan_response",
            Self::Gap => "gap_device_name",
        }
    }
}

/// Cached name observation; raw packet evidence is retained independently.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::Payload;
/// use dashboard_core::discovery::names::{NameSource, ObservedName};
/// let cached = ObservedName {
///     data: Payload::new(b"Car"),
///     source: NameSource::ScanResponse,
///     complete: true,
///     at_ms: 20,
/// };
/// assert_eq!(cached.data.as_slice(), b"Car", "original bytes");
/// assert_eq!(cached.at_ms, 20, "boot-relative observation time");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ObservedName {
    /// At most 64 original bytes; not necessarily UTF-8 or printable.
    pub data: Payload<64>,
    /// Packet/read origin of these bytes.
    pub source: NameSource,
    /// Source declared a complete name; independent of local payload truncation.
    pub complete: bool,
    /// Boot-relative packet time, or end of the explicit inspection for GAP.
    pub at_ms: u64,
}
impl ObservedName {
    /// Returns a borrowed view of `self` marked cached, retaining its observation time
    /// and truncation; no capture record index is available for cached observations.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::Payload;
    /// use dashboard_core::discovery::names::{NameSource, ObservedName};
    /// let cached = ObservedName {
    ///     data: Payload::new(b"Car"),
    ///     source: NameSource::ScanResponse,
    ///     complete: true,
    ///     at_ms: 20,
    /// };
    /// let view = cached.as_ref();
    /// assert!(view.cached, "not a live packet");
    /// assert_eq!(view.observed_at_ms, Some(20), "age preserved");
    /// assert_eq!(view.record_index, None, "cache has no read index");
    /// ```
    #[must_use = "Borrow the cached name with its original timestamp."]
    #[inline]
    pub fn as_ref(&self) -> NameRef<'_> {
        NameRef {
            bytes: self.data.as_slice(),
            source: self.source,
            complete: self.complete,
            truncated: self.data.truncated,
            record_index: None,
            observed_at_ms: Some(self.at_ms),
            cached: true,
        }
    }
}

/// Selected name and provenance borrowed from live or admitted saved evidence.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::Payload;
/// use dashboard_core::discovery::names::{NameRef, NameSource, ObservedName};
/// let cached = ObservedName {
///     data: Payload::new(b"\xff"),
///     source: NameSource::ScanResponse,
///     complete: true,
///     at_ms: 20,
/// };
/// let name: NameRef<'_> = cached.as_ref();
/// assert_eq!(name.bytes, &[255], "non-UTF-8 data is preserved");
/// ```
#[derive(Clone, Copy, Debug)]
pub struct NameRef<'evidence> {
    /// Original bytes; display code must sanitize rather than assume UTF-8.
    pub bytes: &'evidence [u8],
    /// Advertising, scan-response or GAP origin.
    pub source: NameSource,
    /// Name was declared complete by its source, independently of `truncated`.
    pub complete: bool,
    /// The retained byte prefix or containing packet lost source bytes.
    pub truncated: bool,
    /// Zero-based capture record containing a GAP read; absent for packet/cache names.
    pub record_index: Option<usize>,
    /// Boot-relative milliseconds when observed; absent for older evidence without a time.
    pub observed_at_ms: Option<u64>,
    /// Selected from retained observation cache rather than the current packet/read.
    pub cached: bool,
}

/// Returns the first nonempty complete name or first shortened name in
/// `bytes` with its completeness flag. Empty fields cannot replace a name.
///
/// A supplied `invalid` sink receives one fault for a `truncated` packet or bad
/// framing, including after a complete name. Reuse the same iterator so a
/// damaged suffix or padding cannot expose any trailing fields.
#[inline]
pub(super) fn packet_field<'packet>(
    bytes: &'packet [u8],
    truncated: bool,
    invalid: Option<&dyn Fn()>,
) -> Option<(&'packet [u8], bool)> {
    let mut short = None;
    let mut full = None;
    let mut malformed = truncated;
    let mut fields = AdFields::new(bytes);
    for field in fields.by_ref() {
        let Ok(item) = field else {
            malformed = true;
            break;
        };
        if !item.data.is_empty() {
            match item.kind {
                9 => {
                    full = Some((item.data, true));
                    break;
                }
                8 if short.is_none() => short = Some((item.data, false)),
                _ => {}
            }
        }
    }
    if let Some(record) = invalid
        && (malformed || fields.any(|rest| rest.is_err()))
    {
        record();
    }
    full.or(short)
}

/// Returns the selected intact name in `bytes` with packet `source`, `truncated`
/// and optional boot-relative `at_ms`. Display never publishes new faults.
fn packet_observation(
    bytes: &[u8],
    truncated: bool,
    source: NameSource,
    at_ms: Option<u64>,
) -> Option<NameRef<'_>> {
    packet_field(bytes, truncated, None).map(|(data, complete)| {
        NameRef {
            bytes: data,
            source,
            complete,
            truncated,
            record_index: None,
            observed_at_ms: at_ms,
            cached: false,
        }
    })
}

/// Returns the best of two already admitted `packets` in response-first
/// order. Complete beats shortened, ties keep the earlier source.
fn preferred_packet<'packet>(packets: impl IntoIterator<Item = Option<NameRef<'packet>>>) -> Option<NameRef<'packet>> {
    let mut short = None;
    for observation in packets.into_iter().flatten() {
        if observation.complete {
            return Some(observation);
        }
        if short.is_none() {
            short = Some(observation);
        }
    }
    short
}

/// Borrows the best name in `device`: complete current packet, complete untruncated
/// cache, shortened packet, then any cache. Scan response wins equal packet priority.
///
/// Returns `None` if no nonempty packet field or cached observation exists; no I/O occurs.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::names::device_name;
/// use dashboard_core::discovery::{Advertisement, Catalog, Peer, ReportKind};
/// let peer = Peer {
///     address: [1; 6],
///     random: false,
/// };
/// let mut catalog = Catalog::new();
/// catalog.observe(Advertisement::new(
///     peer,
///     ReportKind::Connectable,
///     -50,
///     &[],
///     1,
/// ));
/// let first = catalog.devices().first();
/// assert!(first.is_some(), "catalogue retained the peer");
/// if let Some(device) = first {
///     assert!(device_name(device).is_none(), "no field");
/// }
/// catalog.observe(Advertisement::new(
///     peer,
///     ReportKind::ScanResponse,
///     -50,
///     &[2, 9, b'A'],
///     2,
/// ));
/// let latest = catalog.devices().first();
/// assert!(latest.is_some(), "peer retained after response");
/// if let Some(device) = latest {
///     let observed = device_name(device);
///     assert_eq!(
///         observed.map(|name| name.bytes),
///         Some(b"A".as_slice()),
///         "scan response"
///     );
/// }
/// ```
#[must_use = "Use the selected live bytes with their provenance."]
#[inline]
pub fn device_name(device: &Device) -> Option<NameRef<'_>> {
    let packets = [
        (&device.response, device.response_meta, NameSource::ScanResponse),
        (
            &device.advertisement,
            device.advertisement_meta,
            NameSource::Advertisement,
        ),
    ];
    let packet = preferred_packet(packets.into_iter().map(|(packet, observation, origin)| {
        packet_observation(
            packet.as_slice(),
            packet.truncated,
            origin,
            observation.map(|meta| meta.at_ms),
        )
    }));
    packet
        .filter(|observed| observed.complete)
        .or_else(|| {
            device
                .cached_name
                .as_ref()
                .filter(|observed| observed.complete && !observed.data.truncated)
                .map(ObservedName::as_ref)
        })
        .or(packet)
        .or_else(|| device.cached_name.as_ref().map(ObservedName::as_ref))
}

/// Returns a borrowed selected name from admitted `view`: complete packet, successful complete
/// GAP read, complete untruncated cache, shortened packet, then cache; otherwise `None`.
///
/// Scan response wins equal packet priority. GAP selection includes the zero-based
/// record index and inspection end time. Capture admission binds reads to GAP declarations.
///
/// # Examples
///
/// ```
/// # use dashboard_core::discovery::capture::{
/// #     BuildIdentity,
/// #     BuildProfile,
/// #     CaptureError,
/// #     decode,
/// #     encode,
/// # };
/// use dashboard_core::discovery::names::{NameSource, capture_name};
/// # use dashboard_core::discovery::{Advertisement, Peer, Probe, ReportKind};
/// for (packet, named) in [(&[2_u8, 1, 6], false), (&[2, 9, b'A'], true)] {
/// #     let build = BuildIdentity {
/// #         source_digest: [0; 32],
/// #         source_identity_available: false,
/// #         cpu_hz: 150_000_000,
/// #         spi_hz: 37_500_000,
/// #         profile: BuildProfile::Stock,
/// #     };
/// #     let mut probe = Probe::new();
/// #     let peer = Peer {
/// #         address: [1; 6],
/// #         random: false,
/// #     };
/// #     probe.state_mut().catalog.observe(Advertisement::new(
/// #         peer,
/// #         ReportKind::Connectable,
/// #         -50,
/// #         packet,
/// #         10,
/// #     ));
/// #     let mut output = [0; 512];
/// #     let payload = encode(&probe, build, 12, &mut output)
/// #         .and_then(|length| output.get(..length).ok_or(CaptureError::Truncated));
/// #     let decoded = payload.and_then(decode);
///     if named {
///         let observed = decoded.map(|saved| capture_name(&saved.view()).map(|name| name.source));
///         assert_eq!(
///             observed,
///             Ok(Some(NameSource::Advertisement)),
///             "complete AD name"
///         );
///     } else {
///         let observed = decoded.map(|saved| capture_name(&saved.view()).map(|name| name.source));
///         assert_eq!(observed, Ok(None), "flags alone do not supply a name");
///     }
/// }
/// ```
#[must_use = "Distinguish a missing name from a saved packet or read."]
#[inline]
pub fn capture_name<'evidence>(view: &'evidence CaptureView<'_>) -> Option<NameRef<'evidence>> {
    let metadata = view.metadata();
    let packets = [
        (&metadata.response, NameSource::ScanResponse),
        (&metadata.advertisement, NameSource::Advertisement),
    ];
    let packet = preferred_packet(packets.into_iter().map(|(packet, origin)| {
        packet_observation(
            packet.bytes(),
            packet.truncated(),
            origin,
            packet.observation().map(|meta| meta.at_ms),
        )
    }));
    packet
        .filter(|observed| observed.complete)
        .or_else(|| {
            view.records().enumerate().find_map(|(index, record)| {
                match record {
                    Record::Value(value)
                        if value.uuid == 0x2A00
                            && value.result == ReadResult::Ok
                            && !value.truncated
                            && !value.bytes.is_empty() =>
                    {
                        Some(NameRef {
                            bytes: value.bytes,
                            source: NameSource::Gap,
                            complete: true,
                            truncated: false,
                            record_index: Some(index),
                            observed_at_ms: metadata.ended_at_ms,
                            cached: false,
                        })
                    }
                    Record::Service(_)
                    | Record::Characteristic(_)
                    | Record::Descriptor(_)
                    | Record::Value(_)
                    | Record::Collection(_)
                    | Record::CollectionEnvelope(_) => None,
                }
            })
        })
        .or_else(|| {
            metadata
                .cached_name
                .as_ref()
                .filter(|observed| observed.complete && !observed.data.truncated)
                .map(ObservedName::as_ref)
        })
        .or(packet)
        .or_else(|| metadata.cached_name.as_ref().map(ObservedName::as_ref))
}

/// Shared slot/export identity retaining exact peer type and a bounded display-name prefix.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::names::SavedIdentity;
/// use dashboard_core::discovery::{Payload, Peer};
/// let peer = Peer {
///     address: [1; 6],
///     random: true,
/// };
/// let identity = SavedIdentity {
///     peer,
///     name: Payload::empty(),
/// };
/// assert!(identity.peer.random, "retain random address type");
/// assert!(identity.name.as_slice().is_empty(), "no fabricated name");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SavedIdentity {
    /// Frozen address and address type from the capture header.
    pub peer: Peer,
    /// Up to 31 selected raw name bytes; empty when absent, truncation remains explicit.
    pub name: Payload<31>,
}
impl SavedIdentity {
    /// Returns identity from admitted `view`, using [`capture_name`] for the name.
    /// Copies at most 31 name bytes and propagates earlier truncation; performs no BLE I/O.
    ///
    /// # Examples
    ///
    /// ```
    /// # use dashboard_core::discovery::capture::{
    /// #     BuildIdentity,
    /// #     BuildProfile,
    /// #     CaptureError,
    /// #     decode,
    /// #     encode,
    /// # };
    /// use dashboard_core::discovery::names::SavedIdentity;
    /// # use dashboard_core::discovery::{Advertisement, Peer, Probe, ReportKind};
    /// # let build = BuildIdentity {
    /// #     source_digest: [0; 32],
    /// #     source_identity_available: false,
    /// #     cpu_hz: 150_000_000,
    /// #     spi_hz: 37_500_000,
    /// #     profile: BuildProfile::Stock,
    /// # };
    /// # let mut probe = Probe::new();
    /// # let peer = Peer {
    /// #     address: [1; 6],
    /// #     random: false,
    /// # };
    /// # probe.state_mut().catalog.observe(Advertisement::new(
    /// #     peer,
    /// #     ReportKind::Connectable,
    /// #     -50,
    /// #     &[2, 9, b'A'],
    /// #     10,
    /// # ));
    /// # let mut output = [0; 512];
    /// # let payload = encode(&probe, build, 12, &mut output)
    /// #     .and_then(|length| output.get(..length).ok_or(CaptureError::Truncated));
    /// # let decoded = payload.and_then(decode);
    /// let saved = decoded.map(|capture| SavedIdentity::from_capture(&capture.view()));
    /// assert_eq!(
    ///     saved.as_ref().map(|identity| identity.peer),
    ///     Ok(peer),
    ///     "exact peer"
    /// );
    /// assert_eq!(
    ///     saved.as_ref().map(|identity| identity.name.as_slice()),
    ///     Ok(b"A".as_slice()),
    ///     "advertised name"
    /// );
    /// ```
    #[must_use = "Preserve the exact peer type with the selected name."]
    #[inline]
    pub fn from_capture(view: &CaptureView<'_>) -> Self {
        Self {
            peer: view.metadata().peer,
            name: capture_name(view).map_or_else(Payload::empty, |observed| {
                let mut name = Payload::new(observed.bytes);
                name.truncated |= observed.truncated;
                name
            }),
        }
    }
}

#[cfg(test)]
/// Packet selection borrows exact raw bytes while retaining observation provenance.
mod tests {
    extern crate alloc;
    use core::cell::Cell;

    use self::alloc::format;
    use self::alloc::string::String as Message;
    use self::alloc::vec::Vec;
    use super::*;
    use crate::ble::session::fixture_checks::{Checked as _, check, check_eq};

    /// Validate every ordered pair of short, full, absent, padded and damaged
    /// fields against separate priority and malformed-framing walks.
    ///
    /// # Errors
    /// Returns an error for an incorrect field origin, bad truncation flag or crossed padding.
    #[test]
    fn one_scan_matches_independent_priority_and_framing_walks() -> Result<(), Message> {
        let fields: [&[u8]; 8] = [
            &[0],
            &[1, 9],
            &[2, 8, b'A'],
            &[2, 9, b'B'],
            &[2, 9, b'C'],
            &[2, 8, 0xFF],
            &[2, 1, 6],
            &[31, 9],
        ];
        for first in fields {
            for second in fields {
                for tail in 0..=u8::MAX {
                    let mut raw = Vec::from(first);
                    raw.extend_from_slice(second);
                    raw.extend_from_slice(&[tail, 9, b'Z']);
                    let damaged = AdFields::new(&raw).any(|field| field.is_err());
                    let expected = [9_u8, 8].into_iter().find_map(|kind| {
                        AdFields::new(&raw)
                            .flatten()
                            .find(|field| field.kind == kind && !field.data.is_empty())
                            .map(|field| (kind == 9, field.data))
                    });
                    for truncated in [false, true] {
                        let invalid = Cell::new(0_usize);
                        let selected =
                            packet_field(&raw, truncated, Some(&|| invalid.set(invalid.get().saturating_add(1))));
                        check_eq!(invalid.get(), usize::from(damaged || truncated), "{raw:?}");
                        check_eq!(selected.map(|(bytes, complete)| (complete, bytes)), expected);
                        let name = packet_observation(&raw, truncated, NameSource::Advertisement, None);
                        check_eq!(name.map(|value| (value.complete, value.bytes)), expected, "{raw:?}");
                        if let Some(value) = name {
                            check_eq!(value.truncated, truncated);
                            check_eq!(value.observed_at_ms, None);
                            check_eq!(value.source, NameSource::Advertisement);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Complete fields win over earlier shortened fields; source truncation and
    /// timestamp survive, and empty/malformed fields cannot supply a name.
    ///
    /// # Errors
    /// Returns an error for lost provenance, copied bytes or an accepted malformed field.
    #[test]
    fn packet_observation_borrows_selected_raw_field() -> Result<(), Message> {
        let mut packet = Payload::<31>::new(b"\x02\x08S\x04\x09A\xFFZ");
        packet.truncated = true;
        let damaged = Cell::new(0_usize);
        let observed = packet_field(
            packet.as_slice(),
            packet.truncated,
            Some(&|| damaged.set(damaged.get().saturating_add(1))),
        );
        check_eq!(damaged.get(), 1);
        let selected = packet_observation(
            packet.as_slice(),
            packet.truncated,
            NameSource::ScanResponse,
            Some(u64::MAX),
        );
        let name = selected.checked()?;
        check_eq!(observed, Some((name.bytes, name.complete)));
        check_eq!(name.bytes, b"A\xFFZ");
        check_eq!(name.bytes.as_ptr(), packet.bytes.get(5..).checked()?.as_ptr());
        check_eq!(name.source, NameSource::ScanResponse);
        check!(name.complete && name.truncated && !name.cached);
        check_eq!(name.observed_at_ms, Some(u64::MAX));
        check_eq!(name.record_index, None);
        for raw in [&b"\x01\x09"[..], &b"\x04\x09X"[..], &b""[..]] {
            check!(packet_observation(raw, false, NameSource::Advertisement, Some(0)).is_none());
        }

        Ok(())
    }
}
