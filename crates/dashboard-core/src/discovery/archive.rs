//! Canonical, bounded selected-peer evidence. All times are boot-relative.
//!
//! The 24-byte header and body have separate CRCs. Only a fully decoded
//! capture is suitable for browsing. Neither check authorizes radio traffic.
//!
//! # Examples
//!
//! ```rust
//! use dashboard_core::discovery::capture::{CaptureError, Decoder};
//!
//! let mut decoder = Decoder::new();
//! let result = decoder.decode(b"BLECAP01");
//! assert_eq!(
//!     result.err(),
//!     Some(CaptureError::Truncated),
//!     "magic alone is insufficient"
//! );
//! ```
use core::fmt;
use core::num::NonZeroUsize;

use super::capture_store::{PAYLOAD_MAX, crc32};
use super::names::{NameSource, ObservedName};
use super::{
    Action,
    Characteristic,
    ConnectionFailureContext,
    Descriptor,
    FailureReason,
    FailureStage,
    FaultLatch,
    InspectionFailure,
    LinkInfo,
    PacketObservation,
    Payload,
    Peer,
    Probe,
    ProbeError,
    RadioPhase,
    ReadResult,
    RejectedDeclaration,
    ReportKind,
    ScanDiagnostics,
    ScanErrorKind,
    ScanFailure,
    Service,
    Uuid,
    collection,
    identity,
    info_length_valid,
    may_read,
};
use crate::ble::canyonero::validate_frame;
use crate::health::restarts::{BootEvidence, ResetRecord, ResetStage};

/// Borrowed v6/v7 collection rows and compact summary, separate from GATT counts.
mod collection_codec;
/// Stable bounded identity metadata extension; legacy schemas omit it.
mod identity_codec;
pub use self::collection_codec::TerminalRef;

/// Capture producer's supported clock-profile label; rates are retained separately.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::discovery::capture::BuildProfile;
/// assert_ne!(
///     BuildProfile::Stock,
///     BuildProfile::Expert280,
///     "different producer profiles"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuildProfile {
    /// Stock build profile.
    Stock,
    /// Explicit experimental 280 MHz profile; not electrical qualification.
    Expert280,
}
/// Producer-supplied build provenance; neither a runtime self-check nor measured clocks.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::discovery::capture::{BuildIdentity, BuildProfile};
/// let build = BuildIdentity {
///     source_digest: [0; 32],
///     source_identity_available: false,
///     cpu_hz: 150_000_000,
///     spi_hz: 37_500_000,
///     profile: BuildProfile::Stock,
/// };
/// assert!(
///     !build.source_identity_available,
///     "frequency does not establish provenance"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BuildIdentity {
    /// Full source-inventory digest; must be nonzero when declared available.
    pub source_digest: [u8; 32],
    /// Configured CPU frequency in hertz, nonzero for admitted captures.
    pub cpu_hz: u32,
    /// Configured LCD SPI frequency in hertz, nonzero for admitted captures.
    pub spi_hz: u32,
    /// Producer profile classification, independent of the exact frequency fields.
    pub profile: BuildProfile,
    /// Source digest was supplied by the checked build route; false preserves unavailable provenance.
    pub source_identity_available: bool,
}
/// Capture framing, schema or semantic-admission failure; no partially decoded view escapes.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::discovery::capture::{CaptureError, check_header};
/// assert_eq!(
///     check_header(b"BLE", 24),
///     Err(CaptureError::Truncated),
///     "partial magic"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureError {
    /// Caller output buffer cannot hold the next bounded write.
    BufferTooSmall,
    /// Encoding/declared payload exceeds 8192 bytes or length arithmetic overflowed.
    TooLarge,
    /// Probe has no selected peer to capture.
    NoPeer,
    /// Producer bookkeeping/timestamps/completion or inspection identity is inconsistent.
    InvalidState,
    /// Required input bytes are absent or total length disagrees with the envelope.
    Truncated,
    /// Capture discriminator does not match the supported format family.
    Magic,
    /// Capture schema is outside supported versions 1..=7.
    Version,
    /// Header or body CRC disagrees with the input bytes.
    Integrity,
    /// Field code, boolean, width, count or representable metadata violates the schema.
    InvalidData,
    /// GATT ownership, range, uniqueness or standard-read relationship fails.
    Relationships,
    /// Metadata/record/body contains bytes beyond its declared structure.
    Trailing,
}

impl CaptureError {
    /// Returns this unit error's exact Debug name without allocating or formatting.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::discovery::capture::CaptureError;
    /// assert_eq!(CaptureError::NoPeer.label(), "NoPeer", "stable diagnostic");
    /// ```
    #[must_use = "retain the capture error label"]
    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::BufferTooSmall => "BufferTooSmall",
            Self::TooLarge => "TooLarge",
            Self::NoPeer => "NoPeer",
            Self::InvalidState => "InvalidState",
            Self::Truncated => "Truncated",
            Self::Magic => "Magic",
            Self::Version => "Version",
            Self::Integrity => "Integrity",
            Self::InvalidData => "InvalidData",
            Self::Relationships => "Relationships",
            Self::Trailing => "Trailing",
        }
    }
}

/// Frozen legacy packet prefix with its own optional observation metadata.
///
/// # Examples
///
/// One advertisement at 10 ms was captured at 12 ms without an inspection.
///
/// ```rust
/// # use dashboard_core::discovery::capture::{
/// #     BuildIdentity,
/// #     BuildProfile,
/// #     CaptureError,
/// #     PacketEvidence,
/// #     decode,
/// #     encode,
/// # };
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
/// #     &[2, 1, 6],
/// #     10,
/// # ));
/// # let mut output = [0; 512];
/// # let payload = encode(&probe, build, 12, &mut output)
/// #     .and_then(|length| output.get(..length).ok_or(CaptureError::Truncated));
/// # let decoded = payload.and_then(decode);
/// let observed = decoded.map(|saved| {
///     let packet: &PacketEvidence = &saved.metadata().advertisement;
///     packet.truncated()
/// });
/// assert_eq!(observed, Ok(false), "three bytes fit");
/// ```
#[derive(Clone, Copy, Debug)]
pub struct PacketEvidence {
    /// Zero-padded owned raw packet storage; only `len` bytes are meaningful.
    bytes: [u8; 31],
    /// Admitted byte count in 0..=31.
    len: u8,
    /// Producer omitted source packet bytes; independent of AD Complete Local Name type.
    truncated: bool,
    /// Packet-specific timestamp/RSSI/kind; absent only with empty, untruncated bytes.
    observation: Option<PacketObservation>,
}
impl PacketEvidence {
    /// Returns whether the producer omitted packet bytes, independently of any name length.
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
    /// #     &[2, 1, 6],
    /// #     10,
    /// # ));
    /// # let mut output = [0; 512];
    /// # let payload = encode(&probe, build, 12, &mut output)
    /// #     .and_then(|length| output.get(..length).ok_or(CaptureError::Truncated));
    /// # let decoded = payload.and_then(decode);
    /// assert_eq!(
    ///     decoded.map(|saved| saved.metadata().advertisement.truncated()),
    ///     Ok(false),
    ///     "packet fits"
    /// );
    /// ```
    #[must_use = "Check for omitted packet bytes before interpreting fields."]
    #[inline]
    pub const fn truncated(&self) -> bool { self.truncated }

    /// Returns the packet time, RSSI and kind, or None for an unobserved packet.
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
    /// #     &[2, 1, 6],
    /// #     10,
    /// # ));
    /// # let mut output = [0; 512];
    /// # let payload = encode(&probe, build, 12, &mut output)
    /// #     .and_then(|length| output.get(..length).ok_or(CaptureError::Truncated));
    /// # let decoded = payload.and_then(decode);
    /// assert_eq!(
    ///     decoded.map(|saved| {
    ///         saved
    ///             .metadata()
    ///             .advertisement
    ///             .observation()
    ///             .map(|obs| obs.at_ms)
    ///     }),
    ///     Ok(Some(10)),
    ///     "packet time in boot milliseconds"
    /// );
    /// ```
    #[must_use = "Check the packet source and observation time."]
    #[inline]
    pub const fn observation(&self) -> Option<PacketObservation> { self.observation }

    /// Returns `self`'s admitted raw packet prefix, without sanitizing text or parsing AD fields.
    ///
    /// # Examples
    ///
    /// One advertisement at 10 ms was captured at 12 ms without an inspection.
    ///
    /// ```rust
    /// # use dashboard_core::discovery::capture::{
    /// #     BuildIdentity,
    /// #     BuildProfile,
    /// #     CaptureError,
    /// #     PacketEvidence,
    /// #     decode,
    /// #     encode,
    /// # };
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
    /// #     &[2, 1, 6],
    /// #     10,
    /// # ));
    /// # let mut output = [0; 512];
    /// # let payload = encode(&probe, build, 12, &mut output)
    /// #     .and_then(|length| output.get(..length).ok_or(CaptureError::Truncated));
    /// # let decoded = payload.and_then(decode);
    /// let observed =
    ///     decoded.map(|saved| PacketEvidence::bytes(&saved.metadata().advertisement) == [2, 1, 6]);
    /// assert_eq!(observed, Ok(true), "preserve AD flags");
    /// ```
    #[must_use = "inspect the admitted packet prefix"]
    #[inline]
    pub fn bytes(&self) -> &[u8] { self.bytes.split_at(usize::from(self.len).min(self.bytes.len())).0 }
}
/// Borrowed standard-read evidence with admitted declaration relationships and lossless bytes.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::discovery::ReadResult;
/// use dashboard_core::discovery::capture::ValueRef;
/// let value = ValueRef {
///     service_start: 1,
///     handle: 3,
///     uuid: 0x2A01,
///     result: ReadResult::Ok,
///     failure: None,
///     elapsed_ms: 5,
///     bytes: &[0],
///     truncated: false,
/// };
/// assert_eq!(value.bytes, &[0], "preserve malformed appearance evidence");
/// ```
#[derive(Clone, Copy, Debug)]
pub struct ValueRef<'capture> {
    /// Owning service declaration handle.
    pub service_start: u16,
    /// Allowlisted characteristic's value handle.
    pub handle: u16,
    /// Normalized 16-bit standard characteristic UUID.
    pub uuid: u16,
    /// Read outcome, coherent with optional failure evidence.
    pub result: ReadResult,
    /// Present exactly for failed/protected/unavailable reads.
    pub failure: Option<FailureReason>,
    /// Producer-measured read duration in milliseconds.
    pub elapsed_ms: u32,
    /// Original retained read prefix, at most 64 bytes; not necessarily UTF-8.
    pub bytes: &'capture [u8],
    /// Read had more bytes than retained; does not make the retained prefix a complete value.
    pub truncated: bool,
}
impl ValueRef<'_> {
    /// Returns whether `self`'s retained byte count matches a fixed-width standard UUID.
    /// Variable-width UUIDs return true; this does not clear truncation or certify a value.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::discovery::ReadResult;
    /// use dashboard_core::discovery::capture::ValueRef;
    /// let value = ValueRef {
    ///     service_start: 1,
    ///     handle: 3,
    ///     uuid: 0x2A01,
    ///     result: ReadResult::Ok,
    ///     failure: None,
    ///     elapsed_ms: 5,
    ///     bytes: &[0],
    ///     truncated: false,
    /// };
    /// assert!(!value.length_valid(), "appearance requires two bytes");
    /// ```
    #[must_use = "do not confuse malformed and valid lengths"]
    #[inline]
    pub const fn length_valid(&self) -> bool { info_length_valid(self.uuid, self.bytes.len()) }
}
/// One admitted record, iterated in service/characteristic/descriptor/value group order.
///
/// # Examples
///
/// ```rust
/// # use dashboard_core::discovery::ReadResult;
/// # use dashboard_core::discovery::capture::ValueRef;
/// # use dashboard_core::discovery::capture::Record;
/// # let value = ValueRef {
/// #     service_start: 1, handle: 3, uuid: 0x2A01,
/// #     result: ReadResult::Ok, failure: None, elapsed_ms: 5,
/// #     bytes: &[0], truncated: false,
/// # };
/// let row = Record::Value(value);
/// assert!(matches!(row, Record::Value(raw) if raw.uuid == 0x2A01), "retain UUID");
/// ```
#[derive(Clone, Copy, Debug)]
pub enum Record<'capture> {
    /// Bounded raw engine-read evidence, never a qualified live measurement.
    Collection(
        /// Fixed-manifest identity, timing, result and borrowed raw prefix.
        collection::RowRef<'capture>,
    ),
    /// Latest terminal transport prefix, not a full wire transcript.
    CollectionEnvelope(
        /// Borrowed raw terminal prefix with explicit observed length/provenance.
        TerminalRef<'capture>,
    ),
    /// Nonoverlapping primary-service range.
    Service(
        /// Owned service declaration.
        Service,
    ),
    /// Characteristic linked to an admitted service.
    Characteristic(
        /// Owned characteristic declaration.
        Characteristic,
    ),
    /// Descriptor within its admitted characteristic range.
    Descriptor(
        /// Owned descriptor declaration.
        Descriptor,
    ),
    /// Standard-read outcome tied to its actual allowlisted declaration.
    Value(
        /// Borrowed raw bytes and owned read metadata.
        ValueRef<'capture>,
    ),
}

/// Frozen producer and selected-peer context; optional legacy fields remain unavailable.
///
/// # Examples
///
/// One advertisement at 10 ms was captured at 12 ms without an inspection.
///
/// ```rust
/// # use dashboard_core::discovery::capture::{
/// #     BuildIdentity,
/// #     BuildProfile,
/// #     CaptureError,
/// #     CaptureMetadata,
/// #     decode,
/// #     encode,
/// # };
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
/// #     &[2, 1, 6],
/// #     10,
/// # ));
/// # let mut output = [0; 512];
/// # let payload = encode(&probe, build, 12, &mut output)
/// #     .and_then(|length| output.get(..length).ok_or(CaptureError::Truncated));
/// # let decoded = payload.and_then(decode);
/// let observed = decoded.map(|saved| {
///     let metadata: &CaptureMetadata = saved.metadata();
///     metadata.reports
/// });
/// assert_eq!(observed, Ok(1), "one observation");
/// ```
#[derive(Clone, Copy, Debug)]
pub struct CaptureMetadata {
    /// Small v6/v7 collection context with optional v7 trace. Rows are borrowed separately.
    pub collection: Option<collection::Summary>,
    /// Collection row count, exactly28 when present, otherwise zero; excludes GATT counts.
    pub collection_row_count: u8,
    /// Actual admitted payload schema version in 1..=7, independent of journal/USB versions.
    pub schema_version: u16,
    /// Producer image selected identity mode; absent in legacy v1-v4, never inferred.
    pub identity_mode: Option<bool>,
    /// Explicit source-configured identity trial; absent in v1-v4 and ordinary probe captures.
    pub identity: Option<identity::Evidence>,
    /// Absent in legacy v1/v2 captures, never inferred from current firmware.
    pub fault_latch: Option<FaultLatch>,
    /// Configured radio bus hertz, absent before v3 or when encoded as unavailable zero.
    pub radio_bus_hz: Option<u32>,
    /// Absent in v1/v2/v3; never filled from the current Pico when loading.
    pub cached_name: Option<ObservedName>,
    /// Frozen boot/reset evidence added in v4; absent is never filled from the current device.
    pub boot: Option<BootEvidence>,
    /// Producer-supplied source identity, profile and configured clocks.
    pub build: BuildIdentity,
    /// Boot-relative time in milliseconds when this evidence was frozen.
    pub captured_at_ms: u64,
    /// Nonzero discovery request generation associated with this snapshot.
    pub revision: u32,
    /// An explicit inspection was requested for this exact captured peer.
    pub gatt_requested: bool,
    /// Radio-owner phase at capture, retained without pretending partial work completed.
    pub phase: RadioPhase,
    /// Coarse probe error at capture time.
    pub error: ProbeError,
    /// Observed address/type identity; not an authenticated permanent physical identity.
    pub peer: Peer,
    /// First admitted peer report time in boot-relative milliseconds.
    pub first_seen_ms: u64,
    /// Latest admitted peer report time in boot-relative milliseconds.
    pub last_seen_ms: u64,
    /// Nonzero saturating count of admitted reports for this peer.
    pub reports: u32,
    /// Latest peer-report RSSI in -127..=20 dBm, or unavailable.
    pub rssi: Option<i8>,
    /// Latest advertising packet and its independent original metadata.
    pub advertisement: PacketEvidence,
    /// Latest scan response and its independent metadata; may be absent/empty.
    pub response: PacketEvidence,
    /// Observed link parameters, absent when no connection was observed.
    pub link: Option<LinkInfo>,
    /// Boot-relative inspection start milliseconds; absent for advertisement-only capture.
    pub started_at_ms: Option<u64>,
    /// Boot-relative inspection end milliseconds; absent while unfinished/unrequested.
    pub ended_at_ms: Option<u64>,
    /// Raw HCI disconnect reason from inspection termination, if observed.
    pub disconnect_reason: Option<u8>,
    /// Radio owner acknowledged cleanup; does not itself certify clean termination.
    pub cleanup_complete: bool,
    /// Services/characteristics/descriptors/reads stage acknowledgments in enum order.
    pub stages: [bool; 4],
    /// Saturating count of bounded inventory omissions.
    pub omitted: u32,
    /// Saturating count of rejected inventory structures.
    pub malformed: u32,
    /// Producer's clean-inventory claim, checked against stages/errors/loss counters.
    pub complete: bool,
    /// First detailed inspection failure, including optional rejected tuple evidence.
    pub failure: Option<InspectionFailure>,
    /// Independent local receive failure and terminal-link reason evidence.
    pub failure_context: ConnectionFailureContext,
    /// Global producer report losses; not attributed to the selected peer.
    pub dropped_reports: u32,
    /// Global malformed-report count; not attributed to the selected peer.
    pub malformed_reports: u32,
    /// Global catalogue capacity rejections; not selected-peer failures.
    pub catalog_overflow_reports: u32,
    /// Global scan batch failures, possibly predating this peer's first report.
    pub scan_diagnostics: ScanDiagnostics,
}

impl CaptureMetadata {
    /// Private invalid parsing seed, never published before full field/relationship admission.
    const EMPTY: Self = Self {
        collection: None,
        collection_row_count: 0,
        schema_version: 0,
        identity_mode: None,
        identity: None,
        fault_latch: None,
        radio_bus_hz: None,
        cached_name: None,
        boot: None,
        build: BuildIdentity {
            source_digest: [0; 32],
            cpu_hz: 0,
            spi_hz: 0,
            profile: BuildProfile::Stock,
            source_identity_available: false,
        },
        captured_at_ms: 0,
        revision: 0,
        gatt_requested: false,
        phase: RadioPhase::Starting,
        error: ProbeError::None,
        peer: Peer {
            address: [0; 6],
            random: false,
        },
        first_seen_ms: 0,
        last_seen_ms: 0,
        reports: 0,
        rssi: None,
        advertisement: PacketEvidence {
            bytes: [0; 31],
            len: 0,
            truncated: false,
            observation: None,
        },
        response: PacketEvidence {
            bytes: [0; 31],
            len: 0,
            truncated: false,
            observation: None,
        },
        link: None,
        started_at_ms: None,
        ended_at_ms: None,
        disconnect_reason: None,
        cleanup_complete: false,
        stages: [false; 4],
        omitted: 0,
        malformed: 0,
        complete: false,
        failure: None,
        failure_context: ConnectionFailureContext {
            local_error: None,
            disconnect_reason: None,
        },
        dropped_reports: 0,
        malformed_reports: 0,
        catalog_overflow_reports: 0,
        scan_diagnostics: ScanDiagnostics::new(),
    };
}

/// Fully admitted capture borrowing metadata and immutable encoded record bytes.
///
/// # Examples
///
/// One advertisement at 10 ms was captured at 12 ms without an inspection.
///
/// ```rust
/// # use dashboard_core::discovery::capture::{
/// #     BuildIdentity,
/// #     BuildProfile,
/// #     CaptureError,
/// #     CaptureView,
/// #     Decoder,
/// #     encode,
/// # };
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
/// #     &[2, 1, 6],
/// #     10,
/// # ));
/// # let mut output = [0; 512];
/// # let payload = encode(&probe, build, 12, &mut output)
/// #     .and_then(|length| output.get(..length).ok_or(CaptureError::Truncated));
/// # let mut scratch = Decoder::new();
/// # let decoded = payload.and_then(|bytes| scratch.decode(bytes));
/// let observed = decoded.map(|view| CaptureView::metadata(&view).reports);
/// assert_eq!(observed, Ok(1), "one report");
/// ```
#[derive(Clone, Copy, Debug)]
pub struct CaptureView<'capture> {
    /// Validated metadata owned by a decoder or host convenience owner.
    metadata: &'capture CaptureMetadata,
    /// Fully parsed record stream borrowing original capture bytes.
    records: &'capture [u8],
    /// Record counts in service/characteristic/descriptor/value order.
    counts: [u16; 4],
    /// Only set when reborrowing a previously validated, unchanged UI byte lease.
    pages: Option<NonZeroUsize>,
}
impl<'capture> CaptureView<'capture> {
    /// Returns the page count of this exact UI lease or None for uncached decodes.
    pub(super) const fn known_pages(&self) -> Option<NonZeroUsize> { self.pages }

    /// Returns `self`'s admitted frozen metadata by reference.
    ///
    /// # Examples
    ///
    /// One advertisement at 10 ms was captured at 12 ms without an inspection.
    ///
    /// ```rust
    /// # use dashboard_core::discovery::capture::{
    /// #     BuildIdentity,
    /// #     BuildProfile,
    /// #     CaptureError,
    /// #     CaptureView,
    /// #     Decoder,
    /// #     encode,
    /// # };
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
    /// #     &[2, 1, 6],
    /// #     10,
    /// # ));
    /// # let mut output = [0; 512];
    /// # let payload = encode(&probe, build, 12, &mut output)
    /// #     .and_then(|length| output.get(..length).ok_or(CaptureError::Truncated));
    /// # let mut scratch = Decoder::new();
    /// # let decoded = payload.and_then(|bytes| scratch.decode(bytes));
    /// let observed = decoded.map(|view| CaptureView::metadata(&view).last_seen_ms);
    /// assert_eq!(observed, Ok(10), "report timestamp");
    /// ```
    #[must_use = "read the borrowed metadata"]
    #[inline]
    pub const fn metadata(&self) -> &CaptureMetadata { self.metadata }

    /// Returns `self`'s service/characteristic/descriptor/value counts, bounded by 24/64/128/16.
    ///
    /// # Examples
    ///
    /// One advertisement at 10 ms was captured at 12 ms without an inspection.
    ///
    /// ```rust
    /// # use dashboard_core::discovery::capture::{
    /// #     BuildIdentity,
    /// #     BuildProfile,
    /// #     CaptureError,
    /// #     CaptureView,
    /// #     Decoder,
    /// #     encode,
    /// # };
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
    /// #     &[2, 1, 6],
    /// #     10,
    /// # ));
    /// # let mut output = [0; 512];
    /// # let payload = encode(&probe, build, 12, &mut output)
    /// #     .and_then(|length| output.get(..length).ok_or(CaptureError::Truncated));
    /// # let mut scratch = Decoder::new();
    /// # let decoded = payload.and_then(|bytes| scratch.decode(bytes));
    /// let observed = decoded.map(|view| CaptureView::counts(&view));
    /// assert_eq!(observed, Ok([0; 4]), "no GATT rows");
    /// ```
    #[must_use = "inspect the bounded record counts"]
    #[inline]
    pub const fn counts(&self) -> [u16; 4] { self.counts }

    /// Returns a fresh zero-allocation iterator over `self`'s already admitted record stream.
    ///
    /// # Examples
    ///
    /// One advertisement at 10 ms was captured at 12 ms without an inspection.
    ///
    /// ```rust
    /// # use dashboard_core::discovery::capture::{
    /// #     BuildIdentity,
    /// #     BuildProfile,
    /// #     CaptureError,
    /// #     CaptureView,
    /// #     Decoder,
    /// #     encode,
    /// # };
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
    /// #     &[2, 1, 6],
    /// #     10,
    /// # ));
    /// # let mut output = [0; 512];
    /// # let payload = encode(&probe, build, 12, &mut output)
    /// #     .and_then(|length| output.get(..length).ok_or(CaptureError::Truncated));
    /// # let mut scratch = Decoder::new();
    /// # let decoded = payload.and_then(|bytes| scratch.decode(bytes));
    /// let observed = decoded.map(|view| CaptureView::records(&view).count());
    /// assert_eq!(observed, Ok(0), "no inspection");
    /// ```
    #[must_use = "consume the admitted records"]
    #[inline]
    pub const fn records(&self) -> Records<'capture> { Records { bytes: self.records } }
}
/// Reusable parsing storage. Contains no references into a capture buffer.
/// A returned view borrows this decoder, preventing another decode while in use.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::discovery::capture::{CaptureError, Decoder};
/// let mut decoder = Decoder::new();
/// assert_eq!(
///     decoder.decode(b"BADMAGIC").err(),
///     Some(CaptureError::Magic),
///     "wrong capture"
/// );
/// ```
pub struct Decoder {
    /// Reused parsing destination; partial failed parses cannot escape through a view.
    metadata: CaptureMetadata,
}
impl Default for Decoder {
    /// Returns reusable decoder storage without any admitted capture.
    ///
    /// Fresh storage reports its size without exposing scratch fields.
    /// See [`scratch_debug_omits_payloads`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
    #[inline]
    fn default() -> Self { Self::new() }
}
impl Decoder {
    /// Returns reusable decoder storage initialized with private invalid metadata.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::discovery::capture::{CaptureError, Decoder};
    /// let mut decoder = Decoder::new();
    /// assert_eq!(
    ///     decoder.decode(&[]).err(),
    ///     Some(CaptureError::Truncated),
    ///     "no stale capture"
    /// );
    /// ```
    #[must_use = "retain this scratch space for reuse"]
    #[inline]
    pub const fn new() -> Self {
        Self {
            metadata: CaptureMetadata::EMPTY,
        }
    }

    /// Returns an admitted view borrowing `self` and immutable `bytes` after envelope,
    /// CRC, field, count, metadata and record-relationship checks. Supports schema 1..=7;
    /// legacy absent fields are cleared on every reuse. Errors leave unpublished partial
    /// metadata in `self`, so no previous view survives this mutable call.
    ///
    /// # Errors
    ///
    /// Rejects oversized, truncated, corrupt, unsupported or inconsistent captures.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::discovery::capture::{CaptureError, Decoder};
    /// let mut decoder = Decoder::new();
    /// assert!(
    ///     matches!(decoder.decode(&[]), Err(CaptureError::Truncated)),
    ///     "empty input"
    /// );
    /// ```
    #[inline]
    pub fn decode<'capture>(
        &'capture mut self,
        bytes: &'capture [u8],
    ) -> Result<CaptureView<'capture>, CaptureError> {
        decode_into(&mut self.metadata, bytes)
    }

    /// Encodes selected-peer `probe` with producer `build` at boot-relative `captured_at_ms`
    /// milliseconds into `output`, then validates by decoding with `self`'s reusable storage.
    /// Returns the admitted v5/v6/v7 byte count, at most 8192. The output tail is unchanged.
    /// Errors leave a partial or fully encoded but untrusted prefix. Performs no allocation,
    /// radio or storage I/O and never turns incomplete evidence into complete evidence.
    ///
    /// # Errors
    ///
    /// Missing peers, invalid state, space limits and failed readback leave the output untrusted.
    ///
    /// # Examples
    ///
    /// Even an empty catalogue needs space for the envelope before peer validation.
    ///
    /// ```rust
    /// # use dashboard_core::discovery::Probe;
    /// # use dashboard_core::discovery::capture::{BuildIdentity, BuildProfile, CaptureError, Decoder};
    /// # let build = BuildIdentity {
    /// #     source_digest: [0; 32],
    /// #     source_identity_available: false,
    /// #     cpu_hz: 150_000_000,
    /// #     spi_hz: 37_500_000,
    /// #     profile: BuildProfile::Stock,
    /// # };
    /// # let probe = Probe::new();
    /// let mut decoder = Decoder::new();
    /// assert_eq!(
    ///     decoder.encode(&probe, build, 0, &mut []),
    ///     Err(CaptureError::BufferTooSmall),
    ///     "no header space"
    /// );
    /// ```
    #[inline]
    pub fn encode(
        &mut self,
        probe: &Probe,
        build: BuildIdentity,
        captured_at_ms: u64,
        output: &mut [u8],
    ) -> Result<usize, CaptureError> {
        let length = encode_bytes(probe, build, captured_at_ms, output)?;
        let view = self.decode(output.get(..length).ok_or(CaptureError::BufferTooSmall)?)?;
        if view.metadata().captured_at_ms != captured_at_ms {
            return Err(CaptureError::InvalidState);
        }
        Ok(length)
    }
}

/// A checked index may only be used while both the bytes and decoder are exclusively held.
struct SavedIndex {
    /// Byte offset of the ordered record suffix, possibly the end of the payload.
    start: usize,
    /// Exclusive payload end in bytes, excluding unused storage.
    end: usize,
    /// Admitted service, characteristic, descriptor and standard read counts.
    counts: [u16; 4],
    /// Cached number of ten-row evidence pages, including the final partial page.
    pages: NonZeroUsize,
}

/// One reusable UI decoder with an optional exclusive payload buffer. Mutable
/// access revokes the index before either resource can be changed or transferred.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::discovery::capture::{Decoder, SavedLease};
/// use dashboard_core::discovery::capture_store::PAYLOAD_MAX;
/// let mut bytes = [0; PAYLOAD_MAX];
/// let mut decoder = Decoder::new();
/// let saved = SavedLease::new(&mut decoder, &mut bytes);
/// assert!(saved.view().is_none(), "new bytes require admission");
/// ```
pub struct SavedLease<'owner> {
    /// Reused resident metadata, never copied into this index.
    decoder: &'owner mut Decoder,
    /// Some while held by the UI and None while held by the journal.
    bytes: Option<&'owner mut [u8; PAYLOAD_MAX]>,
    /// Valid only between a successful admission and the next dismissal or mutable access.
    index: Option<SavedIndex>,
}

impl<'owner> SavedLease<'owner> {
    /// Exclusively borrows `decoder` and `bytes` without assuming that either is valid.
    /// Returns an owner with no admitted view.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::discovery::capture::{Decoder, SavedLease};
    /// use dashboard_core::discovery::capture_store::PAYLOAD_MAX;
    /// let mut bytes = [0; PAYLOAD_MAX];
    /// let mut decoder = Decoder::new();
    /// let mut saved = SavedLease::new(&mut decoder, &mut bytes);
    /// assert!(saved.parts().1.is_some(), "UI owns the buffer");
    /// ```
    #[inline]
    #[must_use = "retain the exclusive decoder and payload owner"]
    pub const fn new(
        decoder: &'owner mut Decoder,
        bytes: &'owner mut [u8; PAYLOAD_MAX],
    ) -> Self {
        Self {
            decoder,
            bytes: Some(bytes),
            index: None,
        }
    }

    /// Revokes the saved view and returns the mutable decoder and optional buffer
    /// slot. Taking the bytes transfers exclusive ownership until they are restored.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::discovery::capture::{Decoder, SavedLease};
    /// use dashboard_core::discovery::capture_store::PAYLOAD_MAX;
    /// let mut bytes = [0; PAYLOAD_MAX];
    /// let mut decoder = Decoder::new();
    /// let mut saved = SavedLease::new(&mut decoder, &mut bytes);
    /// let loan = saved.parts().1.take();
    /// assert!(saved.parts().1.is_none(), "exclusive loan");
    /// *saved.parts().1 = loan;
    /// assert!(saved.view().is_none(), "return requires fresh admission");
    /// ```
    #[inline]
    pub const fn parts(&mut self) -> (&mut Decoder, &mut Option<&'owner mut [u8; PAYLOAD_MAX]>) {
        self.dismiss();
        (self.decoder, &mut self.bytes)
    }

    /// Invalidates the previous index, validates the first `length` bytes of the
    /// current lease, and retains offsets, counts and pagination on success.
    ///
    /// Returns the nonzero page count for comparison with the storage reply.
    ///
    /// # Errors
    /// Missing bytes, an overlong payload, any full decoder error or invalid
    /// pagination leaves no view, including after a prior successful admission.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::discovery::capture::{CaptureError, Decoder, SavedLease};
    /// use dashboard_core::discovery::capture_store::PAYLOAD_MAX;
    /// let mut bytes = [0; PAYLOAD_MAX];
    /// let mut decoder = Decoder::new();
    /// let mut saved = SavedLease::new(&mut decoder, &mut bytes);
    /// assert_eq!(
    ///     saved.admit(0),
    ///     Err(CaptureError::Truncated),
    ///     "missing header"
    /// );
    /// ```
    #[inline]
    pub fn admit(
        &mut self,
        length: usize,
    ) -> Result<usize, CaptureError> {
        self.dismiss();
        let payload = self
            .bytes
            .as_deref()
            .ok_or(CaptureError::InvalidState)?
            .get(..length)
            .ok_or(CaptureError::TooLarge)?;
        let view = self.decoder.decode(payload)?;
        let pages = NonZeroUsize::new(super::saved_page_count(&view)).ok_or(CaptureError::InvalidState)?;
        self.index = Some(SavedIndex {
            start: length.checked_sub(view.records.len()).ok_or(CaptureError::Truncated)?,
            end: length,
            counts: view.counts,
            pages,
        });
        Ok(pages.get())
    }

    /// Revokes saved-page admission on exit, including recovery. Keeps both
    /// ownership and any outstanding loan unchanged.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::discovery::capture::{Decoder, SavedLease};
    /// use dashboard_core::discovery::capture_store::PAYLOAD_MAX;
    /// let mut bytes = [0; PAYLOAD_MAX];
    /// let mut decoder = Decoder::new();
    /// let mut saved = SavedLease::new(&mut decoder, &mut bytes);
    /// saved.dismiss();
    /// assert!(saved.view().is_none(), "dismissal is idempotent");
    /// ```
    #[inline]
    pub const fn dismiss(&mut self) { self.index = None; }

    /// Reborrows only the immutable admitted metadata and records of this lease.
    /// Returns None before admission or after any invalidation. No display telemetry is cached.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::discovery::capture::{Decoder, SavedLease};
    /// use dashboard_core::discovery::capture_store::PAYLOAD_MAX;
    /// let mut bytes = [0; PAYLOAD_MAX];
    /// let mut decoder = Decoder::new();
    /// let mut saved = SavedLease::new(&mut decoder, &mut bytes);
    /// assert!(saved.admit(24).is_err(), "bad magic");
    /// assert!(saved.view().is_none(), "partial metadata is unavailable");
    /// ```
    #[inline]
    #[must_use = "only an admitted view may be rendered"]
    pub fn view(&self) -> Option<CaptureView<'_>> {
        let checked = self.index.as_ref()?;
        Some(CaptureView {
            metadata: &self.decoder.metadata,
            records: self.bytes.as_deref()?.get(checked.start..checked.end)?,
            counts: checked.counts,
            pages: Some(checked.pages),
        })
    }
}

impl fmt::Debug for SavedLease<'_> {
    /// Writes ownership and admission state to `f`, excluding all captured bytes.
    ///
    /// # Errors
    /// Returns any error writing the summary.
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("SavedLease")
            .field("owned", &self.bytes.is_some())
            .field("admitted", &self.index.is_some())
            .finish_non_exhaustive()
    }
}

/// Convenience owner for host callers. Firmware uses a reusable Decoder instead.
///
/// # Examples
///
/// One advertisement at 10 ms was captured at 12 ms without an inspection.
///
/// ```rust
/// # use dashboard_core::discovery::capture::{
/// #     BuildIdentity,
/// #     BuildProfile,
/// #     CaptureError,
/// #     DecodedCapture,
/// #     decode,
/// #     encode,
/// # };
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
/// #     &[2, 1, 6],
/// #     10,
/// # ));
/// # let mut output = [0; 512];
/// # let payload = encode(&probe, build, 12, &mut output)
/// #     .and_then(|length| output.get(..length).ok_or(CaptureError::Truncated));
/// # let decoded = payload.and_then(decode);
/// let observed = decoded.map(|saved| DecodedCapture::metadata(&saved).captured_at_ms);
/// assert_eq!(observed, Ok(12), "frozen capture time");
/// ```
#[derive(Debug)]
pub struct DecodedCapture<'capture> {
    /// Independently owned admitted metadata, avoiding a decoder lifetime on host callers.
    metadata: CaptureMetadata,
    /// Admitted encoded records borrowing the input payload.
    records: &'capture [u8],
    /// Service/characteristic/descriptor/value counts.
    counts: [u16; 4],
}
impl<'capture> DecodedCapture<'capture> {
    /// Returns a lightweight admitted view borrowing `self`'s metadata and input records.
    ///
    /// # Examples
    ///
    /// One advertisement at 10 ms was captured at 12 ms without an inspection.
    ///
    /// ```rust
    /// # use dashboard_core::discovery::capture::{
    /// #     BuildIdentity,
    /// #     BuildProfile,
    /// #     CaptureError,
    /// #     DecodedCapture,
    /// #     decode,
    /// #     encode,
    /// # };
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
    /// #     &[2, 1, 6],
    /// #     10,
    /// # ));
    /// # let mut output = [0; 512];
    /// # let payload = encode(&probe, build, 12, &mut output)
    /// #     .and_then(|length| output.get(..length).ok_or(CaptureError::Truncated));
    /// # let decoded = payload.and_then(decode);
    /// let observed = decoded.map(|saved| DecodedCapture::view(&saved).metadata().captured_at_ms);
    /// assert_eq!(observed, Ok(12), "same frozen time");
    /// ```
    #[must_use = "use the admitted capture view"]
    #[inline]
    pub const fn view(&self) -> CaptureView<'_> {
        CaptureView {
            metadata: &self.metadata,
            records: self.records,
            counts: self.counts,
            pages: None,
        }
    }

    /// Returns `self`'s owned frozen metadata by reference.
    ///
    /// # Examples
    ///
    /// One advertisement at 10 ms was captured at 12 ms without an inspection.
    ///
    /// ```rust
    /// # use dashboard_core::discovery::capture::{
    /// #     BuildIdentity,
    /// #     BuildProfile,
    /// #     CaptureError,
    /// #     DecodedCapture,
    /// #     decode,
    /// #     encode,
    /// # };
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
    /// #     &[2, 1, 6],
    /// #     10,
    /// # ));
    /// # let mut output = [0; 512];
    /// # let payload = encode(&probe, build, 12, &mut output)
    /// #     .and_then(|length| output.get(..length).ok_or(CaptureError::Truncated));
    /// # let decoded = payload.and_then(decode);
    /// let observed = decoded.map(|saved| DecodedCapture::metadata(&saved).captured_at_ms);
    /// assert_eq!(observed, Ok(12), "capture timestamp");
    /// ```
    #[must_use = "read the admitted metadata"]
    #[inline]
    pub const fn metadata(&self) -> &CaptureMetadata { &self.metadata }

    /// Returns a fresh iterator over `self`'s admitted records, borrowing original input bytes.
    ///
    /// # Examples
    ///
    /// One advertisement at 10 ms was captured at 12 ms without an inspection.
    ///
    /// ```rust
    /// # use dashboard_core::discovery::capture::{
    /// #     BuildIdentity,
    /// #     BuildProfile,
    /// #     CaptureError,
    /// #     DecodedCapture,
    /// #     decode,
    /// #     encode,
    /// # };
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
    /// #     &[2, 1, 6],
    /// #     10,
    /// # ));
    /// # let mut output = [0; 512];
    /// # let payload = encode(&probe, build, 12, &mut output)
    /// #     .and_then(|length| output.get(..length).ok_or(CaptureError::Truncated));
    /// # let decoded = payload.and_then(decode);
    /// let observed = decoded.map(|saved| DecodedCapture::records(&saved).next().is_none());
    /// assert_eq!(observed, Ok(true), "empty inventory");
    /// ```
    #[must_use = "consume the borrowed records"]
    #[inline]
    pub const fn records(&self) -> Records<'capture> { Records { bytes: self.records } }

    /// Returns `self`'s bounded service/characteristic/descriptor/value counts.
    ///
    /// # Examples
    ///
    /// One advertisement at 10 ms was captured at 12 ms without an inspection.
    ///
    /// ```rust
    /// # use dashboard_core::discovery::capture::{
    /// #     BuildIdentity,
    /// #     BuildProfile,
    /// #     CaptureError,
    /// #     DecodedCapture,
    /// #     decode,
    /// #     encode,
    /// # };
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
    /// #     &[2, 1, 6],
    /// #     10,
    /// # ));
    /// # let mut output = [0; 512];
    /// # let payload = encode(&probe, build, 12, &mut output)
    /// #     .and_then(|length| output.get(..length).ok_or(CaptureError::Truncated));
    /// # let decoded = payload.and_then(decode);
    /// let observed = decoded.map(|saved| DecodedCapture::counts(&saved));
    /// assert_eq!(observed, Ok([0; 4]), "no discovered attributes");
    /// ```
    #[must_use = "inspect the admitted counts"]
    #[inline]
    pub const fn counts(&self) -> [u16; 4] { self.counts }
}

/// Zero-allocation iterator constructed only over already-admitted immutable record bytes.
///
/// # Examples
///
/// One advertisement at 10 ms was captured at 12 ms without an inspection.
///
/// ```rust
/// # use dashboard_core::discovery::capture::{
/// #     BuildIdentity,
/// #     BuildProfile,
/// #     CaptureError,
/// #     Records,
/// #     decode,
/// #     encode,
/// # };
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
/// #     &[2, 1, 6],
/// #     10,
/// # ));
/// # let mut output = [0; 512];
/// # let payload = encode(&probe, build, 12, &mut output)
/// #     .and_then(|length| output.get(..length).ok_or(CaptureError::Truncated));
/// # let decoded = payload.and_then(decode);
/// let observed = decoded.map(|saved| {
///     let records: Records<'_> = saved.records();
///     records.count()
/// });
/// assert_eq!(observed, Ok(0), "no GATT discovery");
/// ```
pub struct Records<'capture> {
    /// Remaining encoded suffix; successful iteration consumes one complete record.
    bytes: &'capture [u8],
}
impl<'capture> Iterator for Records<'capture> {
    /// Admitted declaration or borrowed standard-read evidence.
    type Item = Record<'capture>;

    /// Consumes and returns `self`'s next admitted record, or `None` at stream end.
    /// Defensive parse failure also returns `None`; public constructors validate the
    /// entire immutable stream first, so no partial parse is exposed as evidence.
    ///
    /// The iterator yields both duplicated service records for rejection.
    /// See [`borrowed_relationship_scans_keep_nonlocal_rejections`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if self.bytes.is_empty() {
            return None;
        }
        let mut reader = Reader { bytes: self.bytes };
        let record = read_record(&mut reader).ok()?;
        self.bytes = reader.bytes;
        Some(record)
    }
}

/// Capture-family discriminator shared by supported schema versions.
const MAGIC: &[u8; 8] = b"BLECAP01";
/// Payload version that requires a frozen 16-byte trace after the collection summary.
const TRACE_SCHEMA: u16 = 7;
/// Fixed envelope bytes preceding variable metadata and records.
const HEADER: usize = 24;
/// Prefix size needed to identify the format and validate its current envelope.
pub const HEADER_BYTES: usize = HEADER;

/// Checked writer into caller-owned output, bounded by both slice size and payload maximum.
struct Writer<'capture> {
    /// Mutable caller storage; errors may leave an already written prefix.
    bytes: &'capture mut [u8],
    /// Next write offset, always no greater than admitted output capacity.
    pos: usize,
    /// Dry-run mode executes identical serializers and bounds without touching output storage.
    measuring: bool,
}
impl Writer<'_> {
    /// Appends `data` to `self`, returning unit; checked overflow/payload limit returns
    /// `TooLarge` and insufficient caller space returns `BufferTooSmall`, without advancing
    /// or partially applying this individual write.
    ///
    /// The 31-byte buffer rejects a 32nd byte without advancing.
    /// See [`bounded_record_fields`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
    ///
    /// # Errors
    ///
    /// Fails on offset overflow, insufficient output or a payload above 8192 bytes.
    fn bytes(
        &mut self,
        data: &[u8],
    ) -> Result<(), CaptureError> {
        let end = self.pos.checked_add(data.len()).ok_or(CaptureError::TooLarge)?;
        if end > PAYLOAD_MAX {
            return Err(CaptureError::TooLarge);
        }
        if !self.measuring {
            self.bytes
                .get_mut(self.pos..end)
                .ok_or(CaptureError::BufferTooSmall)?
                .copy_from_slice(data);
        }
        self.pos = end;
        Ok(())
    }

    /// Appends raw octet `value` to `self`; returns unit or the bounded-write error without this byte.
    ///
    /// The record tag occupies exactly one octet with value four.
    /// See [`bounded_record_fields`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
    ///
    /// # Errors
    ///
    /// Fails when one more octet would exceed the payload or destination.
    fn u8(
        &mut self,
        value: u8,
    ) -> Result<(), CaptureError> {
        self.bytes(&[value])
    }

    /// Appends `value` as canonical 0/1 to `self`; returns unit or the bounded-write error.
    ///
    /// The optional octet uses one for present and zero for absent.
    /// See [`bounded_record_fields`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
    ///
    /// # Errors
    ///
    /// Fails if the flag would exceed the payload or destination.
    fn bool(
        &mut self,
        value: bool,
    ) -> Result<(), CaptureError> {
        self.u8(u8::from(value))
    }

    /// Appends `value` as two little-endian bytes to `self`; returns unit or a bounded-write error.
    ///
    /// The 28-byte record body has length bytes 28 and zero.
    /// See [`bounded_record_fields`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
    ///
    /// # Errors
    ///
    /// Requires two bytes within both the payload and destination.
    fn u16(
        &mut self,
        value: u16,
    ) -> Result<(), CaptureError> {
        self.bytes(&value.to_le_bytes())
    }

    /// Appends `value` as four little-endian bytes to `self`; returns unit or a bounded-write error.
    ///
    /// The low byte of `0x1234_5678` is stored first.
    /// See [`bounded_record_fields`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
    ///
    /// # Errors
    ///
    /// Requires four bytes within both the payload and destination.
    fn u32(
        &mut self,
        value: u32,
    ) -> Result<(), CaptureError> {
        self.bytes(&value.to_le_bytes())
    }

    /// Appends `value` as eight little-endian bytes to `self`; returns unit or a bounded-write error.
    ///
    /// The eight distinct timestamp bytes decode in little-endian order.
    /// See [`bounded_record_fields`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
    ///
    /// # Errors
    ///
    /// Requires eight bytes within both the payload and destination.
    fn u64(
        &mut self,
        value: u64,
    ) -> Result<(), CaptureError> {
        self.bytes(&value.to_le_bytes())
    }

    /// Appends presence plus optional octet `value` to `self`; returns unit or a write error.
    /// Failure after presence may leave an incomplete optional field.
    ///
    /// The present octet 0xAB and absent octet remain distinct.
    /// See [`bounded_record_fields`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
    ///
    /// # Errors
    ///
    /// Lack of space can leave only the presence flag written.
    fn opt_u8(
        &mut self,
        value: Option<u8>,
    ) -> Result<(), CaptureError> {
        self.bool(value.is_some())?;
        if let Some(present) = value {
            self.u8(present)?;
        }
        Ok(())
    }

    /// Appends presence plus optional little-endian `value` to `self`; returns unit or a
    /// write error that may leave the presence byte without its value.
    ///
    /// The present word `0x1234_5678` survives alongside an absent word.
    /// See [`bounded_record_fields`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
    ///
    /// # Errors
    ///
    /// If four value bytes do not fit, the presence flag can remain written.
    fn opt_u32(
        &mut self,
        value: Option<u32>,
    ) -> Result<(), CaptureError> {
        self.bool(value.is_some())?;
        if let Some(present) = value {
            self.u32(present)?;
        }
        Ok(())
    }

    /// Appends presence plus optional little-endian `value` to `self`; returns unit or a
    /// write error that may leave the presence byte without its value.
    ///
    /// The timestamp survives byte for byte and absence carries no timestamp.
    /// See [`bounded_record_fields`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
    ///
    /// # Errors
    ///
    /// If eight value bytes do not fit, the presence flag can remain written.
    fn opt_u64(
        &mut self,
        value: Option<u64>,
    ) -> Result<(), CaptureError> {
        self.bool(value.is_some())?;
        if let Some(present) = value {
            self.u64(present)?;
        }
        Ok(())
    }

    /// Appends width and wire-order UUID `value` to `self`, returning unit. Invalid widths
    /// fail before writing; bounded-write errors can leave only the width prefix.
    ///
    /// The two-byte service UUID survives full inspection admission.
    /// See [`borrowed_relationship_scans_keep_nonlocal_rejections`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
    ///
    /// # Errors
    ///
    /// Invalid UUID widths fail before any write. Insufficient space may leave the width alone.
    fn uuid(
        &mut self,
        value: Uuid,
    ) -> Result<(), CaptureError> {
        if !matches!(value.len, 2 | 4 | 16) {
            return Err(CaptureError::InvalidData);
        }
        self.u8(value.len)?;
        self.bytes(
            value
                .bytes
                .get(..usize::from(value.len))
                .ok_or(CaptureError::InvalidData)?,
        )
    }

    /// Appends `tag`, a reserved u16 length and the body produced by `write` into `self`.
    /// Returns unit after backfilling body length; callback/bounds errors leave an
    /// untrusted partial record. Global 8192-byte bounds make the u16 length cast exact.
    ///
    /// Tag four has an exact 28-byte test body and a three-byte envelope.
    /// See [`bounded_record_fields`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
    ///
    /// # Errors
    ///
    /// Propagates header, body or length errors. Do not reuse the unfinished record.
    fn record(
        &mut self,
        tag: u8,
        write: impl FnOnce(&mut Self) -> Result<(), CaptureError>,
    ) -> Result<(), CaptureError> {
        self.u8(tag)?;
        let length = self.pos;
        self.u16(0)?;
        let start = self.pos;
        write(self)?;
        if !self.measuring {
            let size = self.pos.checked_sub(start).ok_or(CaptureError::InvalidState)?;
            let wire = u16::try_from(size).map_err(|_overflow| CaptureError::TooLarge)?;
            self.bytes
                .get_mut(length..start)
                .ok_or(CaptureError::BufferTooSmall)?
                .copy_from_slice(&wire.to_le_bytes());
        }
        Ok(())
    }
}
/// Checked forward reader over immutable capture bytes; failed fields may consume prefixes.
struct Reader<'capture> {
    /// Unconsumed input suffix.
    bytes: &'capture [u8],
}
impl<'capture> Reader<'capture> {
    /// Returns and consumes exactly `length` bytes from `self`, or Truncated without advancing
    /// when insufficient bytes remain. Zero consumes nothing and returns an empty slice.
    ///
    /// One requested byte past the record end returns a truncation error.
    /// See [`bounded_record_fields`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
    ///
    /// # Errors
    ///
    /// Returns Truncated without moving the reader if fewer than the requested bytes remain.
    fn take(
        &mut self,
        length: usize,
    ) -> Result<&'capture [u8], CaptureError> {
        let (head, remaining) = self.bytes.split_at_checked(length).ok_or(CaptureError::Truncated)?;
        self.bytes = remaining;

        Ok(head)
    }

    /// Returns and consumes one octet from `self`, or Truncated without advancing.
    ///
    /// The record tag occupies exactly one octet with value four.
    /// See [`bounded_record_fields`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
    ///
    /// # Errors
    ///
    /// Returns Truncated at end of input.
    fn u8(&mut self) -> Result<u8, CaptureError> {
        Ok(u8::from_le_bytes(
            self.take(1)?
                .try_into()
                .map_err(|_wrong_width| CaptureError::Truncated)?,
        ))
    }

    /// Returns and consumes canonical boolean from `self`; bytes other than 0/1 are
    /// consumed then rejected as `InvalidData`. Missing byte returns Truncated.
    ///
    /// The optional octet uses one for present and zero for absent.
    /// See [`bounded_record_fields`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
    ///
    /// # Errors
    ///
    /// Rejects missing flags and noncanonical values above one.
    fn bool(&mut self) -> Result<bool, CaptureError> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(CaptureError::InvalidData),
        }
    }

    /// Returns and consumes a little-endian u16 from `self`, or Truncated without advancing.
    ///
    /// The 28-byte record body has length bytes 28 and zero.
    /// See [`bounded_record_fields`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
    ///
    /// # Errors
    ///
    /// Returns Truncated for fewer than two remaining bytes.
    fn u16(&mut self) -> Result<u16, CaptureError> {
        Ok(u16::from_le_bytes(
            self.take(2)?
                .try_into()
                .map_err(|_wrong_width| CaptureError::Truncated)?,
        ))
    }

    /// Returns and consumes a little-endian u32 from `self`, or Truncated without advancing.
    ///
    /// The low byte of `0x1234_5678` is stored first.
    /// See [`bounded_record_fields`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
    ///
    /// # Errors
    ///
    /// Returns Truncated for fewer than four remaining bytes.
    fn u32(&mut self) -> Result<u32, CaptureError> {
        Ok(u32::from_le_bytes(
            self.take(4)?
                .try_into()
                .map_err(|_wrong_width| CaptureError::Truncated)?,
        ))
    }

    /// Returns and consumes a little-endian u64 from `self`, or Truncated without advancing.
    ///
    /// The eight distinct timestamp bytes decode in little-endian order.
    /// See [`bounded_record_fields`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
    ///
    /// # Errors
    ///
    /// Returns Truncated for fewer than eight remaining bytes.
    fn u64(&mut self) -> Result<u64, CaptureError> {
        Ok(u64::from_le_bytes(
            self.take(8)?
                .try_into()
                .map_err(|_wrong_width| CaptureError::Truncated)?,
        ))
    }

    /// Returns optional octet from `self` after canonical presence decoding; absence is
    /// `None`. Errors can consume presence while leaving a missing/invalid value untrusted.
    ///
    /// The present octet 0xAB and absent octet remain distinct.
    /// See [`bounded_record_fields`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
    ///
    /// # Errors
    ///
    /// Rejects missing or invalid presence and a missing declared octet.
    fn opt_u8(&mut self) -> Result<Option<u8>, CaptureError> {
        if self.bool()? { Ok(Some(self.u8()?)) } else { Ok(None) }
    }

    /// Returns optional little-endian u32 from `self`; absence is `None`. Invalid
    /// presence/truncation errors can leave the reader after the presence byte.
    ///
    /// The present word `0x1234_5678` survives alongside an absent word.
    /// See [`bounded_record_fields`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
    ///
    /// # Errors
    ///
    /// Rejects malformed presence or an incomplete declared four-byte field.
    fn opt_u32(&mut self) -> Result<Option<u32>, CaptureError> {
        if self.bool()? { Ok(Some(self.u32()?)) } else { Ok(None) }
    }

    /// Returns optional little-endian u64 from `self`; absence is `None`. Invalid
    /// presence/truncation errors can leave the reader after the presence byte.
    ///
    /// The timestamp survives byte for byte and absence carries no timestamp.
    /// See [`bounded_record_fields`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
    ///
    /// # Errors
    ///
    /// Rejects malformed presence or an incomplete declared eight-byte field.
    fn opt_u64(&mut self) -> Result<Option<u64>, CaptureError> {
        if self.bool()? { Ok(Some(self.u64()?)) } else { Ok(None) }
    }

    /// Returns width-prefixed wire-order UUID from `self`; rejects widths other than
    /// 2/4/16 or truncated bytes. Width/body prefixes may already be consumed on error.
    ///
    /// The two-byte service UUID survives full inspection admission.
    /// See [`borrowed_relationship_scans_keep_nonlocal_rejections`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
    ///
    /// # Errors
    ///
    /// Rejects truncated UUIDs and unsupported widths.
    fn uuid(&mut self) -> Result<Uuid, CaptureError> {
        Uuid::from_wire(self.uuid_bytes()?).ok_or(CaptureError::InvalidData)
    }

    /// Borrows width-prefixed UUID bytes from `self`; preserves width/truncation error order.
    /// Only 2/4/16-byte bodies are returned, with no owned UUID array or normalization.
    ///
    /// A three-byte UUID fails both declaration projections.
    /// See [`borrowed_gatt_fields_match_full_parser_and_share_envelope_errors`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
    ///
    /// # Errors
    ///
    /// Truncated input fails before checking for an unsupported width.
    fn uuid_bytes(&mut self) -> Result<&'capture [u8], CaptureError> {
        let len = usize::from(self.u8()?);
        let bytes = self.take(len)?;
        if matches!(len, 2 | 4 | 16) {
            Ok(bytes)
        } else {
            Err(CaptureError::InvalidData)
        }
    }
}

/// Defines exhaustive enum-to-octet encoding and rejecting octet-to-enum decoding
/// from an explicit stable schema mapping; generated functions carry their own contracts.
///
/// The fault phase maps to seven and eight is rejected.
/// See [`stable_capture_codes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
macro_rules! codes {
    ($encode:ident,$decode:ident,$typ:ty,{$($variant:path=>$code:literal),+$(,)?})=>{
        #[doc = concat!("Returns the stable capture octet for `value` of type `", stringify!($typ), "`; mapping is exhaustive and performs no mutation.")]
        #[doc = "\n\nSee the last assigned code and its next invalid value in [`stable_capture_codes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs)."]
        const fn $encode(value:$typ)->u8{match value{$($variant=>$code),+}}
        #[doc = concat!("Returns `", stringify!($typ), "` decoded from stable capture octet `value`; unknown codes return `CaptureError::InvalidData` without a fallback variant.")]
        #[doc = "\n\n# Errors\n\nRejects any unassigned capture code."]
        #[doc = "\n\nSee the last assigned code and its next invalid value in [`stable_capture_codes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs)."]
        const fn $decode(value:u8)->Result<$typ,CaptureError>{match value{$($code=>Ok($variant)),+,_=>Err(CaptureError::InvalidData)}}
    }
}
codes!(phase_code,read_phase,RadioPhase,{RadioPhase::Starting=>0,RadioPhase::Scanning=>1,RadioPhase::Paused=>2,RadioPhase::Stopping=>3,RadioPhase::Connecting=>4,RadioPhase::Discovering=>5,RadioPhase::Disconnecting=>6,RadioPhase::Fault=>7});
codes!(error_code,read_error,ProbeError,{ProbeError::None=>0,ProbeError::Scan=>1,ProbeError::Connect=>2,ProbeError::Timeout=>3,ProbeError::Discovery=>4,ProbeError::Capacity=>5,ProbeError::Disconnected=>6,ProbeError::Cleanup=>7,ProbeError::Transport=>8,ProbeError::InvalidPeer=>9});
codes!(stage_code,read_stage,FailureStage,{FailureStage::Connect=>0,FailureStage::Mtu=>1,FailureStage::Services=>2,FailureStage::Characteristics=>3,FailureStage::Descriptors=>4,FailureStage::DeviceInfo=>5,FailureStage::ConnectionEvents=>6,FailureStage::ClientTask=>7,FailureStage::Inspection=>8});
codes!(kind_code,read_kind,ReportKind,{ReportKind::Connectable=>0,ReportKind::Directed=>1,ReportKind::ScanResponse=>2,ReportKind::Other=>3});
codes!(result_code,read_result,ReadResult,{ReadResult::Ok=>0,ReadResult::Protected=>1,ReadResult::Unavailable=>2,ReadResult::Error=>3});

/// Appends optional failure `reason` as stable tag plus raw-code octet to `writer`, returning unit.
/// No-reason/local reasons use code zero. Bounded-write errors may leave the tag prefix.
///
/// ATT error five carries its raw octet while an absent reason carries zero.
/// See [`bounded_record_fields`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
///
/// # Errors
///
/// Insufficient space may leave the tag without its code.
fn write_reason(
    writer: &mut Writer<'_>,
    reason: Option<FailureReason>,
) -> Result<(), CaptureError> {
    let (tag, code) = match reason {
        None => (0, 0),
        Some(FailureReason::Controller) => (1, 0),
        Some(FailureReason::Hardware(raw)) => (2, raw),
        Some(FailureReason::Timeout) => (3, 0),
        Some(FailureReason::Disconnected) => (4, 0),
        Some(FailureReason::DisconnectCode(raw)) => (5, raw),
        Some(FailureReason::Capacity) => (6, 0),
        Some(FailureReason::Att(raw)) => (7, raw),
        Some(FailureReason::Hci(raw)) => (8, raw),
        Some(FailureReason::HciDecode) => (9, 0),
        Some(FailureReason::UnexpectedResponse) => (10, 0),
        Some(FailureReason::InvalidValue) => (11, 0),
        Some(FailureReason::Codec) => (12, 0),
        Some(FailureReason::InvalidState) => (13, 0),
        Some(FailureReason::NotFound) => (14, 0),
        Some(FailureReason::Unsupported) => (15, 0),
        Some(FailureReason::Busy) => (16, 0),
        Some(FailureReason::Other) => (17, 0),
        Some(FailureReason::DeclarationLength) => (18, 0),
        Some(FailureReason::DeclarationOrder) => (19, 0),
        Some(FailureReason::ValueHandle) => (20, 0),
        Some(FailureReason::PeerMismatch) => (21, 0),
    };
    writer.u8(tag)?;
    writer.u8(code)
}
/// Returns optional failure decoded from two consumed bytes in `reader`; tag zero is None.
///
/// Unknown tags or nonzero unused code bytes return `InvalidData`; short input returns
/// Truncated after any consumed prefix. Raw-code categories preserve all octet values.
///
/// ATT error five carries its raw octet while an absent reason carries zero.
/// See [`bounded_record_fields`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
///
/// # Errors
///
/// Rejects truncation, unknown tags and nonzero codes for reasons without payloads.
fn read_reason(reader: &mut Reader<'_>) -> Result<Option<FailureReason>, CaptureError> {
    let tag = reader.u8()?;
    let code = reader.u8()?;
    if !matches!(tag, 2 | 5 | 7 | 8) && code != 0 {
        return Err(CaptureError::InvalidData);
    }
    Ok(match tag {
        0 => None,
        1 => Some(FailureReason::Controller),
        2 => Some(FailureReason::Hardware(code)),
        3 => Some(FailureReason::Timeout),
        4 => Some(FailureReason::Disconnected),
        5 => Some(FailureReason::DisconnectCode(code)),
        6 => Some(FailureReason::Capacity),
        7 => Some(FailureReason::Att(code)),
        8 => Some(FailureReason::Hci(code)),
        9 => Some(FailureReason::HciDecode),
        10 => Some(FailureReason::UnexpectedResponse),
        11 => Some(FailureReason::InvalidValue),
        12 => Some(FailureReason::Codec),
        13 => Some(FailureReason::InvalidState),
        14 => Some(FailureReason::NotFound),
        15 => Some(FailureReason::Unsupported),
        16 => Some(FailureReason::Busy),
        17 => Some(FailureReason::Other),
        18 => Some(FailureReason::DeclarationLength),
        19 => Some(FailureReason::DeclarationOrder),
        20 => Some(FailureReason::ValueHandle),
        21 => Some(FailureReason::PeerMismatch),
        _ => return Err(CaptureError::InvalidData),
    })
}
/// Appends optional little-endian handle pair `pair` to `writer`, returning unit or first write error.
/// Presence/first handle may remain on failure; handle ordering is not validated here.
///
/// The handle range from one through twenty is present in wire order.
/// See [`bounded_record_fields`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
///
/// # Errors
///
/// Space limits can interrupt the pair after the flag or first handle.
fn write_pair(
    writer: &mut Writer<'_>,
    pair: Option<(u16, u16)>,
) -> Result<(), CaptureError> {
    writer.bool(pair.is_some())?;
    if let Some((first, second)) = pair {
        writer.u16(first)?;
        writer.u16(second)?;
    }
    Ok(())
}
/// Returns optional little-endian handle pair from `reader`, without validating handle order.
/// Invalid presence/truncated members return errors after any consumed prefix.
///
/// The handle range from one through twenty is present in wire order.
/// See [`bounded_record_fields`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
///
/// # Errors
///
/// Rejects malformed presence or missing declared handles.
fn read_pair(reader: &mut Reader<'_>) -> Result<Option<(u16, u16)>, CaptureError> {
    if reader.bool()? {
        Ok(Some((reader.u16()?, reader.u16()?)))
    } else {
        Ok(None)
    }
}
/// Writes packet prefix `packet` and optional packet-specific `meta` into `writer`, returning unit.
///
/// Rejects `packet.len` above 31 before writing. Other coherence checks occur on decode;
/// bounded-write errors can leave a partial packet field.
///
/// The empty connectable advertisement retains its observation at 10 ms.
/// See [`first_fault_wire_codes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
///
/// # Errors
///
/// Rejects lengths above 31 and propagates capacity failures.
fn write_packet(
    writer: &mut Writer<'_>,
    packet: &Payload<31>,
    meta: Option<PacketObservation>,
) -> Result<(), CaptureError> {
    if usize::from(packet.len) > 31 {
        return Err(CaptureError::InvalidData);
    }
    writer.u8(packet.len)?;
    writer.bytes(packet.as_slice())?;
    writer.bool(packet.truncated)?;
    writer.bool(meta.is_some())?;
    if let Some(observed) = meta {
        writer.u64(observed.at_ms)?;
        writer.opt_u8(observed.rssi.map(i8::cast_unsigned))?;
        writer.u8(kind_code(observed.kind))?;
    }
    Ok(())
}
/// Decodes one packet from `reader` into unpublished `packet`, returning unit after byte-count,
/// canonical boolean, RSSI and report-kind checks.
///
/// Metadata absence requires empty,
/// untruncated bytes. Errors may partially modify both reader position and destination.
///
/// The empty connectable advertisement retains its observation at 10 ms.
/// See [`first_fault_wire_codes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
///
/// # Errors
///
/// Rejects missing fields, oversized data, invalid observations or a prefix without evidence.
fn read_packet(
    reader: &mut Reader<'_>,
    packet: &mut PacketEvidence,
) -> Result<(), CaptureError> {
    let wire_len = reader.u8()?;
    let length = usize::from(wire_len);
    if length > 31 {
        return Err(CaptureError::InvalidData);
    }
    packet.bytes.fill(0);
    packet
        .bytes
        .get_mut(..length)
        .ok_or(CaptureError::InvalidData)?
        .copy_from_slice(reader.take(length)?);
    packet.len = wire_len;
    packet.truncated = reader.bool()?;
    packet.observation = if reader.bool()? {
        Some(PacketObservation {
            at_ms: reader.u64()?,
            rssi: read_rssi(reader)?,
            kind: read_kind(reader.u8()?)?,
        })
    } else {
        None
    };
    if packet.observation.is_none() && (packet.len != 0 || packet.truncated) {
        return Err(CaptureError::InvalidData);
    }
    Ok(())
}

/// Returns optional signed dBm RSSI from `reader`, accepting -127..=20 and preserving absence.
///
/// For all 256 octets and missing values see [`signed_measurement_boundaries`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
/// Out-of-range values return `InvalidData` after consumption; prefix errors propagate.
///
/// # Errors
///
/// Rejects malformed optional bytes and measurements outside -127 through +20 dBm.
fn read_rssi(reader: &mut Reader<'_>) -> Result<Option<i8>, CaptureError> {
    let value = reader.opt_u8()?.map(u8::cast_signed);
    if value.is_some_and(|dbm| !(-127..=20).contains(&dbm)) {
        return Err(CaptureError::InvalidData);
    }
    Ok(value)
}
/// Writes global counters and optional latest batch failure from `scan` into `writer`.
///
/// Returns unit or a bounded-write error with a possibly written prefix; timestamps
/// are validated against capture time by full decode, not by this serializer.
///
/// Fresh scan diagnostics carry zero failures and no batch context.
/// See [`first_fault_wire_codes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
///
/// # Errors
///
/// A bounded write may fail after some counters are already written.
fn write_scan(
    writer: &mut Writer<'_>,
    scan: &ScanDiagnostics,
) -> Result<(), CaptureError> {
    writer.u32(scan.total)?;
    writer.u32(scan.invalid_size)?;
    writer.u32(scan.invalid_value)?;
    writer.bool(scan.last.is_some())?;
    if let Some(failure) = scan.last.as_ref() {
        writer.u8(match failure.kind {
            ScanErrorKind::InvalidSize => 0,
            ScanErrorKind::InvalidValue => 1,
        })?;
        writer.u32(failure.revision)?;
        writer.u8(failure.index)?;
        writer.u8(failure.total_reports)?;
        writer.u16(failure.report_bytes)?;
        writer.u16(failure.remaining_bytes)?;
        writer.opt_u8(failure.declared_data_len)?;
        writer.u64(failure.at_ms)?;
    }
    Ok(())
}
/// Decodes global scan counters/latest context from `reader` into unpublished `scan`, returning
/// unit or framing/code errors.
///
/// Mutations may be partial; global failure time is checked
/// against capture time later, not against selected-peer first-seen time.
///
/// Fresh scan diagnostics carry zero failures and no batch context.
/// See [`first_fault_wire_codes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
///
/// # Errors
///
/// Truncation, invalid presence and unknown error kinds leave partial scan state.
fn read_scan(
    reader: &mut Reader<'_>,
    scan: &mut ScanDiagnostics,
) -> Result<(), CaptureError> {
    scan.total = reader.u32()?;
    scan.invalid_size = reader.u32()?;
    scan.invalid_value = reader.u32()?;
    scan.last = if reader.bool()? {
        Some(ScanFailure {
            kind: match reader.u8()? {
                0 => ScanErrorKind::InvalidSize,
                1 => ScanErrorKind::InvalidValue,
                _ => return Err(CaptureError::InvalidData),
            },
            revision: reader.u32()?,
            index: reader.u8()?,
            total_reports: reader.u8()?,
            report_bytes: reader.u16()?,
            remaining_bytes: reader.u16()?,
            declared_data_len: reader.opt_u8()?,
            at_ms: reader.u64()?,
        })
    } else {
        None
    };
    Ok(())
}

/// Appends schema-v5 metadata from selected-peer probe `probe`, producer `build` and boot-relative
/// capture time `at` milliseconds into `writer`, returning unit.
///
/// Rejects no peer, a requested inspection for another peer, impossible payload widths and explicit zero radio clock.
/// Full semantic checks follow encode by decode; any error leaves output untrusted.
///
/// A stock capture retains the first latched fault on readback.
/// See [`first_fault_wire_codes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
///
/// # Errors
///
/// Rejects absent or mismatched peers, inconsistent state, malformed evidence and capacity failures.
fn write_metadata(
    writer: &mut Writer<'_>,
    probe: &Probe,
    build: BuildIdentity,
    at: u64,
) -> Result<(), CaptureError> {
    let device = probe.selected_device().ok_or(CaptureError::NoPeer)?;
    let inspection = &probe.state().inspection;
    let requested = probe.state().request.action.peer() == Some(device.peer);
    if probe
        .state()
        .request
        .action
        .peer()
        .is_some_and(|peer| peer != device.peer)
        || (inspection.collection.is_some()
            && (!matches!(probe.state().request.action, Action::Collect(_)) || !probe.state().identity_mode))
    {
        return Err(CaptureError::InvalidState);
    }
    writer.bytes(&build.source_digest)?;
    writer.u32(build.cpu_hz)?;
    writer.u32(build.spi_hz)?;
    writer.u8(match build.profile {
        BuildProfile::Stock => 0,
        BuildProfile::Expert280 => 1,
    })?;
    writer.bool(build.source_identity_available)?;
    writer.u64(at)?;
    writer.u32(probe.state().request.revision)?;
    writer.bool(requested)?;
    writer.u8(phase_code(probe.state().phase))?;
    writer.u8(error_code(probe.state().error))?;
    writer.bytes(&device.peer.address)?;
    writer.bool(device.peer.random)?;
    writer.u64(device.first_seen_ms)?;
    writer.u64(device.last_seen_ms)?;
    writer.u32(device.reports)?;
    writer.opt_u8(device.rssi.map(i8::cast_unsigned))?;
    write_packet(writer, &device.advertisement, device.advertisement_meta)?;
    write_packet(writer, &device.response, device.response_meta)?;
    write_inspection(writer, inspection, probe)?;
    writer.u16(probe.state().fault_latch.bits())?;
    write_observations(writer, probe, device)
}

/// Returns unit after appending `inspection` link data and `probe` failure and scan fields to `writer`.
///
/// The selected peer has a started but unfinished inspection at 11 ms.
/// See [`first_fault_wire_codes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
///
/// # Errors
///
/// Propagates bounded field failures. The output prefix remains untrusted.
fn write_inspection(
    writer: &mut Writer<'_>,
    inspection: &super::Inspection,
    probe: &Probe,
) -> Result<(), CaptureError> {
    writer.bool(inspection.link.is_some())?;
    if let Some(link) = inspection.link {
        writer.u64(link.connected_at_ms)?;
        writer.u32(link.connect_elapsed_ms)?;
        writer.u32(link.interval_us)?;
        writer.u16(link.latency)?;
        writer.u32(link.supervision_timeout_us)?;
        writer.bool(link.att_mtu.is_some())?;
        if let Some(mtu) = link.att_mtu {
            writer.u16(mtu)?;
        }
    }
    writer.opt_u64(inspection.started_at_ms)?;
    writer.opt_u64(inspection.ended_at_ms)?;
    writer.opt_u8(inspection.disconnect_reason)?;
    writer.bool(inspection.cleanup_complete)?;
    for stage in inspection.stages {
        writer.bool(stage)?;
    }
    writer.u32(inspection.omitted)?;
    writer.u32(inspection.malformed)?;
    writer.bool(inspection.complete)?;
    writer.bool(probe.state().failure.is_some())?;
    if let Some(failure) = probe.state().failure {
        writer.u8(stage_code(failure.stage))?;
        write_reason(writer, Some(failure.reason))?;
        write_pair(writer, failure.range)?;
        write_pair(writer, failure.last_accepted)?;
        writer.opt_u32(failure.elapsed_ms)?;
        writer.bool(failure.rejected.is_some())?;
        if let Some(rejected) = failure.rejected {
            writer.u16(rejected.handle())?;
            writer.u16(rejected.length())?;
            writer.bytes(rejected.bytes())?;
        }
    }
    write_reason(writer, probe.state().failure_context.local_error)?;
    writer.opt_u8(probe.state().failure_context.disconnect_reason)?;
    writer.u32(probe.state().dropped_reports)?;
    writer.u32(probe.state().malformed_reports)?;
    writer.u32(probe.state().catalog.overflow_reports())?;
    write_scan(writer, &probe.state().scan_diagnostics)
}

/// Returns unit after appending `probe` fault, boot and identity fields and the `device` cached name to `writer`.
///
/// A singleton mask must round-trip with the same first fault in [`first_fault_wire_codes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
///
/// # Errors
///
/// Fails on an invalid observation, zero clock or bounded write error.
fn write_observations(
    writer: &mut Writer<'_>,
    probe: &Probe,
    device: &super::Device,
) -> Result<(), CaptureError> {
    // Fault bits are singletons; the persisted code is their one-based position.
    let first = probe
        .state()
        .fault_latch
        .first()
        .map_or(0, |fault| u16::BITS.strict_sub(fault.bit().leading_zeros()));
    writer.u8(u8::try_from(first).map_err(|_unknown_fault| CaptureError::InvalidData)?)?;
    if probe.state().radio_bus_hz == Some(0) {
        return Err(CaptureError::InvalidData);
    }
    writer.u32(probe.state().radio_bus_hz.unwrap_or(0))?;
    writer.bool(device.cached_name.is_some())?;
    if let Some(name) = device.cached_name {
        if usize::from(name.data.len) > 64 {
            return Err(CaptureError::InvalidData);
        }
        writer.u8(name.source.code())?;
        writer.bool(name.complete)?;
        writer.u64(name.at_ms)?;
        writer.u8(name.data.len)?;
        writer.bytes(name.data.as_slice())?;
        writer.bool(name.data.truncated)?;
    }
    writer.bool(probe.state().boot.is_some())?;
    if let Some(boot) = probe.state().boot {
        writer.u32(boot.raw_reason)?;
        writer.opt_u8(boot.boot_type)?;
        writer.bool(boot.previous.is_some())?;
        if let Some(previous) = boot.previous {
            writer.u8(previous.stage.code())?;
            writer.u32(previous.elapsed_ms)?;
        }
    }
    writer.bool(probe.state().identity_mode)?;
    identity_codec::write(writer, probe.state().inspection.identity.as_ref())?;
    Ok(())
}
/// Decodes schema `version` metadata from `reader` into unpublished reusable `metadata`, returning unit.
///
/// Caller first bounds version to 1..=7. Validates primitive codes, RSSI, UUID-independent
/// lengths, ATT MTU 23..=517, positive build clocks and radio clock at most 50 MHz/CPU half.
/// Explicitly clears fields absent in legacy schemas. Errors leave partial `metadata` and reader
/// progress; complete temporal/relationship validation occurs before any view is returned.
///
/// A stock capture retains the first latched fault on readback.
/// See [`first_fault_wire_codes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
///
/// # Errors
///
/// Rejects truncated or invalid version-specific metadata. Partial fields remain unpublished.
#[inline]
fn read_metadata(
    reader: &mut Reader<'_>,
    metadata: &mut CaptureMetadata,
    version: u16,
) -> Result<(), CaptureError> {
    metadata.schema_version = version;
    metadata.build.source_digest.copy_from_slice(reader.take(32)?);
    metadata.build.cpu_hz = reader.u32()?;
    metadata.build.spi_hz = reader.u32()?;
    metadata.build.profile = match reader.u8()? {
        0 => BuildProfile::Stock,
        1 => BuildProfile::Expert280,
        _ => return Err(CaptureError::InvalidData),
    };
    metadata.build.source_identity_available = reader.bool()?;
    if metadata.build.cpu_hz == 0
        || metadata.build.spi_hz == 0
        || (metadata.build.source_identity_available && metadata.build.source_digest == [0; 32])
    {
        return Err(CaptureError::InvalidData);
    }
    metadata.captured_at_ms = reader.u64()?;
    metadata.revision = reader.u32()?;
    metadata.gatt_requested = reader.bool()?;
    metadata.phase = read_phase(reader.u8()?)?;
    metadata.error = read_error(reader.u8()?)?;
    metadata.peer.address.copy_from_slice(reader.take(6)?);
    metadata.peer.random = reader.bool()?;
    metadata.first_seen_ms = reader.u64()?;
    metadata.last_seen_ms = reader.u64()?;
    metadata.reports = reader.u32()?;
    metadata.rssi = read_rssi(reader)?;
    read_packet(reader, &mut metadata.advertisement)?;
    read_packet(reader, &mut metadata.response)?;
    if metadata
        .advertisement
        .observation
        .is_some_and(|observation| !matches!(observation.kind, ReportKind::Connectable | ReportKind::Directed))
        || metadata
            .response
            .observation
            .is_some_and(|observation| observation.kind != ReportKind::ScanResponse)
    {
        return Err(CaptureError::InvalidData);
    }
    read_inspection(reader, metadata, version)?;
    read_extensions(reader, metadata, version)
}

/// Reads the inspection from `reader` into `metadata`, returning unit. A `version` of two or later includes rejected
/// declarations.
///
/// The selected peer has a started but unfinished inspection at 11 ms.
/// See [`first_fault_wire_codes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
///
/// # Errors
///
/// Truncated or malformed fields can leave partial inspection state.
fn read_inspection(
    reader: &mut Reader<'_>,
    metadata: &mut CaptureMetadata,
    version: u16,
) -> Result<(), CaptureError> {
    metadata.link = if reader.bool()? {
        let link = LinkInfo {
            connected_at_ms: reader.u64()?,
            connect_elapsed_ms: reader.u32()?,
            interval_us: reader.u32()?,
            latency: reader.u16()?,
            supervision_timeout_us: reader.u32()?,
            att_mtu: if reader.bool()? { Some(reader.u16()?) } else { None },
        };
        if !link.mtu_valid() {
            return Err(CaptureError::InvalidData);
        }
        Some(link)
    } else {
        None
    };
    metadata.started_at_ms = reader.opt_u64()?;
    metadata.ended_at_ms = reader.opt_u64()?;
    metadata.disconnect_reason = reader.opt_u8()?;
    metadata.cleanup_complete = reader.bool()?;
    metadata.stages = [reader.bool()?, reader.bool()?, reader.bool()?, reader.bool()?];
    metadata.omitted = reader.u32()?;
    metadata.malformed = reader.u32()?;
    metadata.complete = reader.bool()?;
    metadata.failure = if reader.bool()? {
        Some(InspectionFailure {
            stage: read_stage(reader.u8()?)?,
            reason: read_reason(reader)?.ok_or(CaptureError::InvalidData)?,
            range: read_pair(reader)?,
            last_accepted: read_pair(reader)?,
            elapsed_ms: reader.opt_u32()?,
            rejected: if version >= 2 && reader.bool()? {
                let handle = reader.u16()?;
                let length = reader.u16()?;
                Some(
                    RejectedDeclaration::from_prefix(handle, length, reader.take(usize::from(length).min(19))?)
                        .ok_or(CaptureError::InvalidData)?,
                )
            } else {
                None
            },
        })
    } else {
        None
    };
    metadata.failure_context = ConnectionFailureContext {
        local_error: read_reason(reader)?,
        disconnect_reason: reader.opt_u8()?,
    };
    metadata.dropped_reports = reader.u32()?;
    metadata.malformed_reports = reader.u32()?;
    metadata.catalog_overflow_reports = reader.u32()?;
    read_scan(reader, &mut metadata.scan_diagnostics)
}

/// Clears stale extensions in `metadata` and returns unit after consuming the fields for `version` from `reader`.
///
/// A version-five inspection accepts each singleton fault mask with its matching code.
/// See [`first_fault_wire_codes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
///
/// # Errors
///
/// Returns framing and field errors before exposing any metadata to a caller.
fn read_extensions(
    reader: &mut Reader<'_>,
    metadata: &mut CaptureMetadata,
    version: u16,
) -> Result<(), CaptureError> {
    // Always overwrite these when reusing a decoder across schema versions.
    metadata.fault_latch = None;
    metadata.radio_bus_hz = None;
    metadata.cached_name = None;
    metadata.boot = None;
    metadata.identity = None;
    metadata.identity_mode = None;
    metadata.collection = None;
    metadata.collection_row_count = 0;
    if version >= 3 {
        metadata.fault_latch =
            Some(FaultLatch::from_parts(reader.u16()?, reader.u8()?).ok_or(CaptureError::InvalidData)?);
        let hz = reader.u32()?;
        // Admit evidence independently of this build's conservative ceiling.
        if hz > 50_000_000 || hz > metadata.build.cpu_hz >> 1_u32 {
            return Err(CaptureError::InvalidData);
        }
        metadata.radio_bus_hz = (hz != 0).then_some(hz);
    }
    if version >= 4 {
        if reader.bool()? {
            let source = NameSource::from_code(reader.u8()?).ok_or(CaptureError::InvalidData)?;
            let complete = reader.bool()?;
            let at_ms = reader.u64()?;
            let wire_len = reader.u8()?;
            let len = usize::from(wire_len);
            if len == 0 || len > 64 {
                return Err(CaptureError::InvalidData);
            }
            // Fill unpublished metadata in place. The decoder returns no view
            // until the entire record and its relationships have passed.
            let name = metadata.cached_name.insert(ObservedName {
                data: Payload::empty(),
                source: NameSource::Advertisement,
                complete: false,
                at_ms: 0,
            });
            name.source = source;
            name.complete = complete;
            name.at_ms = at_ms;
            name.data
                .bytes
                .get_mut(..len)
                .ok_or(CaptureError::InvalidData)?
                .copy_from_slice(reader.take(len)?);
            name.data.len = wire_len;
            name.data.truncated = reader.bool()?;
        }
        if reader.bool()? {
            let raw_reason = reader.u32()?;
            let boot_type = reader.opt_u8()?;
            let previous = if reader.bool()? {
                Some(ResetRecord {
                    stage: ResetStage::from_code(reader.u8()?).ok_or(CaptureError::InvalidData)?,
                    elapsed_ms: reader.u32()?,
                })
            } else {
                None
            };
            metadata.boot = Some(BootEvidence {
                raw_reason,
                boot_type,
                previous,
            });
        }
    }
    if version >= 5 {
        metadata.identity_mode = Some(reader.bool()?);
        identity_codec::read(reader, &mut metadata.identity)?;
    }
    if version >= 6 {
        metadata.collection_row_count =
            collection_codec::read_summary(reader, &mut metadata.collection, version == TRACE_SCHEMA)?;
    }
    Ok(())
}

/// Consumes the common tag/u16-length envelope from `reader`, returning its tag and borrowed body.
/// Truncation can consume the header; body semantics and trailing bytes remain caller checks.
///
/// An incomplete service envelope fails before projecting its UUID.
/// See [`borrowed_gatt_fields_match_full_parser_and_share_envelope_errors`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
///
/// # Errors
///
/// Returns Truncated for incomplete tags, lengths or bodies.
fn record_body<'capture>(reader: &mut Reader<'capture>) -> Result<(u8, Reader<'capture>), CaptureError> {
    let tag = reader.u8()?;
    let length = usize::from(reader.u16()?);
    Ok((
        tag,
        Reader {
            bytes: reader.take(length)?,
        },
    ))
}

/// Returns the next tag/u16-length record consumed from `reader`, validating exact body
/// consumption, UUID widths and read outcome/failure consistency.
///
/// Value bytes borrow the source and are at most 64. Errors may consume the envelope/body; cross-record
/// ownership and ordering require the subsequent full-stream checks.
///
/// A trailing byte in a service body fails both projections.
/// See [`borrowed_gatt_fields_match_full_parser_and_share_envelope_errors`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
///
/// # Errors
///
/// Rejects truncation, unknown tags, malformed fields or bytes left in the body.
#[inline(never)]
fn read_record<'capture>(reader: &mut Reader<'capture>) -> Result<Record<'capture>, CaptureError> {
    let (tag, mut row) = record_body(reader)?;
    let record = match tag {
        1 => {
            Record::Service(Service {
                start: row.u16()?,
                end: row.u16()?,
                uuid: row.uuid()?,
            })
        }
        2 => {
            Record::Characteristic(Characteristic {
                service_start: row.u16()?,
                declaration: row.u16()?,
                handle: row.u16()?,
                properties: row.u8()?,
                uuid: row.uuid()?,
            })
        }
        3 => {
            Record::Descriptor(Descriptor {
                service_start: row.u16()?,
                characteristic_handle: row.u16()?,
                handle: row.u16()?,
                uuid: row.uuid()?,
            })
        }
        4 => {
            let service_start = row.u16()?;
            let handle = row.u16()?;
            let uuid = row.u16()?;
            let result = read_result(row.u8()?)?;
            let failure = read_reason(&mut row)?;
            let elapsed_ms = row.u32()?;
            let truncated = row.bool()?;
            let len = usize::from(row.u8()?);
            if len > 64 || (result == ReadResult::Ok) != failure.is_none() {
                return Err(CaptureError::InvalidData);
            }
            Record::Value(ValueRef {
                service_start,
                handle,
                uuid,
                result,
                failure,
                elapsed_ms,
                truncated,
                bytes: row.take(len)?,
            })
        }
        5 => Record::Collection(collection_codec::read_row(&mut row)?),
        6 => Record::CollectionEnvelope(collection_codec::read_terminal(&mut row)?),
        _ => return Err(CaptureError::InvalidData),
    };
    if !row.bytes.is_empty() {
        return Err(CaptureError::Trailing);
    }
    Ok(record)
}

/// Returns the collection payload version required by `summary`. Legacy evidence
/// keeps its v6 layout without fabricating any diagnostic observations.
const fn collection_version(summary: &collection::Summary) -> u16 {
    if summary.trace.is_some() { TRACE_SCHEMA } else { 6 }
}

/// Serializes a capture without allocation or a complete-model clone.
///
/// Writes `probe`, producer `build` and boot-relative `captured_at_ms` into `output`,
/// returning the v5 (ordinary/identity), v6 (collection) or v7 (collection with trace)
/// byte count with CRCs and grouped records.
///
/// Returns bounds/field errors with possible partial writes. The caller must run full decode
/// before accepting this prefix; raw encoding alone does not establish metadata consistency.
///
/// A version-five inspection accepts each singleton fault mask with its matching code.
/// See [`first_fault_wire_codes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
///
/// # Errors
///
/// Propagates invalid probe or field data and payload or destination capacity failures.
fn encode_bytes(
    probe: &Probe,
    build: BuildIdentity,
    captured_at_ms: u64,
    output: &mut [u8],
) -> Result<usize, CaptureError> {
    let mut writer = Writer {
        bytes: output,
        pos: 0,
        measuring: false,
    };
    let metadata_len = write_body(&mut writer, probe, build, captured_at_ms, false)?;
    let total = writer.pos;
    let inspection = &probe.state().inspection;
    let count = [
        inspection.services.len(),
        inspection.characteristics.len(),
        inspection.descriptors.len(),
        inspection.values.len(),
        inspection.collection.as_ref().map_or(0, |evidence| {
            if evidence.summary().terminal_kind.is_some() {
                29
            } else {
                28
            }
        }),
    ]
    .into_iter()
    .try_fold(0_usize, usize::checked_add)
    .ok_or(CaptureError::TooLarge)?;
    let version = inspection
        .collection
        .as_ref()
        .map_or(5, |evidence| collection_version(evidence.summary()));
    let (header, body) = writer
        .bytes
        .get_mut(..total)
        .and_then(|bytes| bytes.split_at_mut_checked(HEADER))
        .ok_or(CaptureError::BufferTooSmall)?;
    let mut prefix = Writer {
        bytes: header,
        pos: 0,
        measuring: false,
    };
    prefix.bytes(MAGIC)?;
    prefix.u16(version)?;
    for field in [total, count, metadata_len] {
        prefix.u16(u16::try_from(field).map_err(|_overflow| CaptureError::TooLarge)?)?;
    }
    prefix.u32(crc32(body))?;
    let header_crc = crc32(prefix.bytes.get(..prefix.pos).ok_or(CaptureError::BufferTooSmall)?);
    prefix.u32(header_crc)?;

    Ok(total)
}

/// Serializes the exact body for `probe`/`build`/`captured_at_ms`; `reserve` replaces
/// collection fields by their maximal encoded budget. Returns metadata length in bytes.
///
/// Writer dry-run mode shares every ordinary field/record serializer and capacity error.
/// `writer` receives the body or counts its bytes; failures may leave an untrusted written prefix.
// Share the serializer across writing, sizing and reservation even under the
// utility binary's aggressive inlining policy; preserve one bounded call frame.
/// A version-five inspection accepts each singleton fault mask with its matching code.
/// See [`first_fault_wire_codes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
///
/// # Errors
///
/// Propagates metadata, record and reservation errors. Output may contain an unfinished prefix.
#[inline(never)]
fn write_body(
    writer: &mut Writer<'_>,
    probe: &Probe,
    build: BuildIdentity,
    captured_at_ms: u64,
    reserve: bool,
) -> Result<usize, CaptureError> {
    writer.bytes(&[0; HEADER])?;
    write_metadata(writer, probe, build, captured_at_ms)?;
    if !reserve && let Some(evidence) = probe.state().inspection.collection.as_ref() {
        collection_codec::write_summary(writer, evidence.summary())?;
    }
    let metadata_len = writer.pos.checked_sub(HEADER).ok_or(CaptureError::InvalidState)?;
    for row in &probe.state().inspection.services {
        writer.record(1, |record| {
            record.u16(row.start)?;
            record.u16(row.end)?;
            record.uuid(row.uuid)
        })?;
    }
    for row in &probe.state().inspection.characteristics {
        writer.record(2, |record| {
            record.u16(row.service_start)?;
            record.u16(row.declaration)?;
            record.u16(row.handle)?;
            record.u8(row.properties)?;
            record.uuid(row.uuid)
        })?;
    }
    for row in &probe.state().inspection.descriptors {
        writer.record(3, |record| {
            record.u16(row.service_start)?;
            record.u16(row.characteristic_handle)?;
            record.u16(row.handle)?;
            record.uuid(row.uuid)
        })?;
    }
    for row in &probe.state().inspection.values {
        writer.record(4, |record| {
            if usize::from(row.value.len) > 64 {
                return Err(CaptureError::InvalidData);
            }
            record.u16(row.service_start)?;
            record.u16(row.handle)?;
            record.u16(row.uuid)?;
            record.u8(result_code(row.result))?;
            write_reason(record, row.failure)?;
            record.u32(row.elapsed_ms)?;
            record.bool(row.value.truncated)?;
            record.u8(row.value.len)?;
            record.bytes(row.value.as_slice())
        })?;
    }
    match (reserve, probe.state().inspection.collection.as_ref()) {
        (true, _) => collection_codec::reserve(writer)?,
        (false, Some(evidence)) => collection_codec::write_records(writer, evidence)?,
        (false, None) => {}
    }

    Ok(metadata_len)
}

/// Returns exact serialized size of current `probe` evidence at `captured_at_ms` with `build`.
///
/// Executes the production body serializers without an 8192-byte scratch allocation.
/// Field/capacity errors are preserved; this does not replace full semantic decode admission.
///
/// # Errors
///
/// Rejects missing or inconsistent selections, malformed wire fields and payloads above 8192 bytes.
///
/// # Examples
///
/// An empty catalogue has no serializable peer.
///
/// ```rust
/// # use dashboard_core::discovery::Probe;
/// # use dashboard_core::discovery::capture::{
/// #     BuildIdentity,
/// #     BuildProfile,
/// #     CaptureError,
/// #     encoded_size,
/// # };
/// # let build = BuildIdentity {
/// #     source_digest: [0; 32],
/// #     source_identity_available: false,
/// #     cpu_hz: 150_000_000,
/// #     spi_hz: 37_500_000,
/// #     profile: BuildProfile::Stock,
/// # };
/// # let probe = Probe::new();
/// assert_eq!(
///     encoded_size(&probe, build, 0),
///     Err(CaptureError::NoPeer),
///     "no selection"
/// );
/// ```
#[inline]
pub fn encoded_size(
    probe: &Probe,
    build: BuildIdentity,
    captured_at_ms: u64,
) -> Result<usize, CaptureError> {
    let mut writer = Writer {
        bytes: &mut [],
        pos: 0,
        measuring: true,
    };
    let metadata_len = write_body(&mut writer, probe, build, captured_at_ms, false)?;
    if metadata_len > writer.pos.saturating_sub(HEADER) {
        return Err(CaptureError::InvalidState);
    }
    Ok(writer.pos)
}

/// Returns whether frozen GATT/INFO plus maximal collection and final metadata fit 8192 bytes.
/// The 3276-byte collection allowance includes all 16 bytes of the v7 trace.
///
/// Requires explicit Collect, full GATT stages, complete submitted INFO and a selected peer.
/// Caller must freeze GATT/vendor/raw INFO after admission and reserve before the voltage command.
///
/// The 512-byte finalization allowance exceeds upper bounds for remaining optional growth:
/// packet prefixes/observations 84, peer RSSI 1, link 26, lifecycle 18, failure 48,
/// scan 22, name 77, boot 14, identity channel 16, fault 16 and end 8 total 430 bytes.
/// These conservatively include complete optional bodies/presence bytes; bounded UUIDs,
/// GATT values, vendor values and INFO bytes are frozen. Fixed counters/flags do not grow.
/// False permits no collection traffic; this function performs no I/O or model mutation.
/// `probe` supplies the live selected operation/evidence; `build` supplies its frozen build identity.
/// `captured_at_ms` is the boot-relative snapshot time used to admit existing INFO timestamps.
///
/// # Examples
///
/// A fresh probe has no authorized collection.
///
/// ```rust
/// # use dashboard_core::discovery::Probe;
/// # use dashboard_core::discovery::capture::{BuildIdentity, BuildProfile, collection_fits};
/// # let build = BuildIdentity {
/// #     source_digest: [0; 32],
/// #     source_identity_available: false,
/// #     cpu_hz: 150_000_000,
/// #     spi_hz: 37_500_000,
/// #     profile: BuildProfile::Stock,
/// # };
/// # let probe = Probe::new();
/// assert!(!collection_fits(&probe, build, 0), "no active operation");
/// ```
#[must_use = "collection requires a successful reservation"]
#[inline]
pub fn collection_fits(
    probe: &Probe,
    build: BuildIdentity,
    captured_at_ms: u64,
) -> bool {
    if !matches!(probe.state().request.action, Action::Collect(_))
        || !probe.state().identity_mode
        || !probe.state().collection_enabled
        || probe.state().phase != RadioPhase::Discovering
        || probe.state().inspection.started_at_ms.is_none()
        || probe.state().inspection.ended_at_ms.is_some()
        || probe.state().inspection.cleanup_complete
        || probe.state().inspection.omitted != 0
        || probe.state().inspection.malformed != 0
        || probe.state().error != ProbeError::None
        || probe.state().failure.is_some()
        || !probe.state().inspection.stages.iter().all(|&row| row)
        || probe.state().inspection.identity.as_ref().is_none_or(|evidence| {
            !evidence.valid(captured_at_ms)
                || evidence.metadata().channel.is_none()
                || evidence.metadata().fault.is_some()
                || evidence.metadata().ended_at_ms.is_some()
                || evidence.metadata().request_submitted_at_ms.is_none()
                || evidence.raw_incomplete()
                || validate_frame(evidence.raw()).is_err()
        })
    {
        return false;
    }
    let mut writer = Writer {
        bytes: &mut [],
        pos: 0,
        measuring: true,
    };
    write_body(&mut writer, probe, build, captured_at_ms, true).is_ok()
        && writer.pos.checked_add(512).is_some_and(|length| length <= PAYLOAD_MAX)
}

/// Checked envelopes of one `tag` in an immutable, fully primitive-validated record stream.
/// Nested relationship scans borrow only matching bodies instead of constructing every Record.
struct Bodies<'capture> {
    /// Unconsumed envelopes; shared framing checks remain active even for skipped tags.
    reader: Reader<'capture>,
    /// Desired GATT tag, supplied only by private relationship checks.
    tag: u8,
}
impl<'capture> Iterator for Bodies<'capture> {
    /// Matching body or a framing error; errors stop further iteration.
    type Item = Result<Reader<'capture>, CaptureError>;

    /// Returns the next matching checked envelope, None at end, or one terminal framing error.
    /// Body semantics are established by `decode_into`'s preceding complete `read_record` pass.
    ///
    /// A truncated envelope ends the scan after a single framing error.
    /// See [`borrowed_gatt_fields_match_full_parser_and_share_envelope_errors`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
    fn next(&mut self) -> Option<Self::Item> {
        while !self.reader.bytes.is_empty() {
            match record_body(&mut self.reader) {
                Ok((tag, body)) if tag == self.tag => return Some(Ok(body)),
                Ok(_) => {}
                Err(error) => {
                    self.reader.bytes = &[];
                    return Some(Err(error));
                }
            }
        }
        None
    }
}

/// Returns checked borrowed envelopes of `tag` from primitive-admitted `view`; no allocation.
///
/// A second identical service fails the scan for overlapping ranges.
/// See [`borrowed_relationship_scans_keep_nonlocal_rejections`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
const fn bodies<'capture>(
    view: &CaptureView<'capture>,
    tag: u8,
) -> Bodies<'capture> {
    Bodies {
        reader: Reader { bytes: view.records },
        tag,
    }
}

/// Service fields needed by relationships; UUID bytes borrow the immutable capture.
struct ServiceRef<'capture> {
    /// Service declaration handle.
    start: u16,
    /// Inclusive final service handle.
    end: u16,
    /// Checked 2/4/16-byte wire UUID, interpreted only for read allowlisting.
    uuid: &'capture [u8],
}

/// Characteristic fields needed by relationships without an owned UUID array.
struct CharacteristicRef<'capture> {
    /// Parent service declaration handle.
    service_start: u16,
    /// Characteristic declaration handle.
    declaration: u16,
    /// Characteristic value handle.
    handle: u16,
    /// Original property bits, including Read at bit1.
    properties: u8,
    /// Checked 2/4/16-byte wire UUID.
    uuid: &'capture [u8],
}

/// A short declaration fails as in [`borrowed_gatt_fields_match_full_parser_and_share_envelope_errors`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
///
/// Reads service `body` through shared primitive readers; requires exact consumption.
/// Returns borrowed fields or the same truncation, width or trailing-byte error.
///
/// # Errors
///
/// Rejects truncated fields, unsupported UUID widths and trailing bytes.
fn service_ref(mut body: Reader<'_>) -> Result<ServiceRef<'_>, CaptureError> {
    let row = ServiceRef {
        start: body.u16()?,
        end: body.u16()?,
        uuid: body.uuid_bytes()?,
    };
    if !body.bytes.is_empty() {
        return Err(CaptureError::Trailing);
    }
    Ok(row)
}

/// A truncated declaration fails as in [`borrowed_gatt_fields_match_full_parser_and_share_envelope_errors`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
///
/// Reads characteristic `body` through shared primitive readers; requires exact consumption.
/// Returns borrowed fields or the same truncation, width or trailing-byte error.
///
/// # Errors
///
/// Rejects truncated declarations, unsupported UUID widths and extra bytes.
fn characteristic_ref(mut body: Reader<'_>) -> Result<CharacteristicRef<'_>, CaptureError> {
    let row = CharacteristicRef {
        service_start: body.u16()?,
        declaration: body.u16()?,
        handle: body.u16()?,
        properties: body.u8()?,
        uuid: body.uuid_bytes()?,
    };
    if !body.bytes.is_empty() {
        return Err(CaptureError::Trailing);
    }
    Ok(row)
}

/// Finds service declaration `start` in primitive-validated `view`, borrowing its UUID.
/// Returns None when absent; checked envelope/body errors propagate without mutation.
///
/// A declaration pointing to missing service 99 is rejected.
/// See [`borrowed_relationship_scans_keep_nonlocal_rejections`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
///
/// # Errors
///
/// Propagates malformed service records encountered before a match.
fn find_service<'capture>(
    view: &CaptureView<'capture>,
    start: u16,
) -> Result<Option<ServiceRef<'capture>>, CaptureError> {
    for body in bodies(view, 1) {
        let row = service_ref(body?)?;
        if row.start == start {
            return Ok(Some(row));
        }
    }
    Ok(None)
}

/// Finds characteristic value `handle` in primitive-validated `view`, borrowing its UUID.
/// Returns None when absent; checked envelope/body errors propagate without mutation.
///
/// The read on handle three must resolve to the original characteristic.
/// See [`borrowed_relationship_scans_keep_nonlocal_rejections`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
///
/// # Errors
///
/// Propagates malformed characteristic records encountered before a match.
fn find_characteristic<'capture>(
    view: &CaptureView<'capture>,
    handle: u16,
) -> Result<Option<CharacteristicRef<'capture>>, CaptureError> {
    for body in bodies(view, 2) {
        let row = characteristic_ref(body?)?;
        if row.handle == handle {
            return Ok(Some(row));
        }
    }
    Ok(None)
}
/// Duplicate handles or missing parents fail in [`borrowed_relationship_scans_keep_nonlocal_rejections`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
///
/// Returns unit if bounded, fully parsed `view` has coherent metadata and GATT relationships.
///
/// Checks nonoverlap/uniqueness, parent handles, descriptor boundaries and service-qualified
/// standard-read allowlisting; advertisement-only captures must carry no inspection state.
/// Fails with InvalidState/Relationships without mutation. Repeated scans are bounded by
/// previously admitted 24/64/128/16 record limits, avoiding another inventory allocation.
///
/// # Errors
///
/// Rejects inconsistent metadata, malformed references, duplicate handles and unqualified reads.
fn relationships(view: &CaptureView<'_>) -> Result<(), CaptureError> {
    metadata_valid(view.metadata)?;
    vendor_relationships(view)?;
    record_relationships(view)?;
    inspection_state(view)
}

/// Returns unit if vendor reads in `view` match the unique service and its readable declarations.
///
/// An ordinary DIS inspection requires no vendor observations.
/// See [`borrowed_relationship_scans_keep_nonlocal_rejections`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
///
/// # Errors
///
/// Rejects missing stages, ambiguous declarations, wrong handles or missing read permission.
fn vendor_relationships(view: &CaptureView<'_>) -> Result<(), CaptureError> {
    if let Some(identity) = view.metadata.identity.as_ref()
        && identity.metadata().vendor_values.iter().any(Option::is_some)
    {
        if !view.metadata.stages.iter().all(|&done| done) {
            return Err(CaptureError::Relationships);
        }
        // Ordered records put every service before characteristics. Retain only
        // scope/count/match scalars, not copied service/characteristic payloads.
        let mut service_start = None;
        let mut declarations = [0_u8; 4];
        let mut matched = 0_u8;
        for record in view.records() {
            match record {
                Record::Service(service) if service.uuid.short() == Some(0xFFF1) => {
                    if service_start.replace(service.start).is_some() {
                        return Err(CaptureError::Relationships);
                    }
                }
                Record::Characteristic(characteristic) if Some(characteristic.service_start) == service_start => {
                    let short = characteristic.uuid.short();
                    if let Some(index) = identity::VENDOR_UUIDS.iter().position(|&uuid| Some(uuid) == short) {
                        // Full-stream admission bounds all characteristics to 64.
                        let count = declarations.get_mut(index).ok_or(CaptureError::Relationships)?;
                        *count = count.checked_add(1).ok_or(CaptureError::Relationships)?;
                        if let Some(value) = identity.metadata().vendor_values.get(index).and_then(Option::as_ref)
                            && value.service_start == characteristic.service_start
                            && value.handle == characteristic.handle
                            && characteristic.properties & 2 != 0
                        {
                            matched |= 1 << index;
                        }
                    }
                }
                Record::Service(_)
                | Record::Characteristic(_)
                | Record::Descriptor(_)
                | Record::Value(_)
                | Record::Collection(_)
                | Record::CollectionEnvelope(_) => {}
            }
        }
        for (index, slot) in identity.metadata().vendor_values.iter().enumerate() {
            if let Some(value) = slot.as_ref()
                && (Some(value.service_start) != service_start
                    || declarations.get(index) != Some(&1)
                    || matched & (1 << index) == 0)
            {
                return Err(CaptureError::Relationships);
            }
        }
    }
    Ok(())
}

/// Returns unit for ordered GATT ranges, valid ownership and monotonic collection progress in `view`.
///
/// Two reads of handle three fail the uniqueness check.
/// See [`borrowed_relationship_scans_keep_nonlocal_rejections`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
///
/// # Errors
///
/// Returns a relationship error for a missing parent, duplicate or invalid collection sequence.
fn record_relationships(view: &CaptureView<'_>) -> Result<(), CaptureError> {
    let mut services = 0_u16;
    let mut chars = 0_u16;
    let mut descriptors = 0_u16;
    let mut values = 0_u16;
    let mut collection_rows = 0_usize;
    let mut terminal_rows = 0_usize;
    let mut previous_collection_complete = true;
    let mut previous_collection_time = 0;
    let mut default_session = false;
    for record in view.records() {
        let valid = match record {
            Record::Collection(row) => {
                let Some(summary) = view.metadata.collection.as_ref() else {
                    return Err(CaptureError::Relationships);
                };
                let valid = row.id().index() == collection_rows
                    && row.valid(summary)
                    && (row.attempted_at_ms().is_none()
                        || (previous_collection_complete
                            && (collection_rows == 0 || default_session)
                            && row.attempted_at_ms().is_some_and(|at| at >= previous_collection_time)));
                if collection_rows == 0 {
                    default_session = row.complete() && row.raw() == [0x62, 0xF1, 0x86, 1];
                }
                previous_collection_complete = row.complete();
                previous_collection_time = row.completed_at_ms().unwrap_or(previous_collection_time);
                collection_rows = collection_rows.checked_add(1).ok_or(CaptureError::Relationships)?;
                valid
            }
            Record::CollectionEnvelope(raw) => {
                terminal_rows = terminal_rows.checked_add(1).ok_or(CaptureError::Relationships)?;
                view.metadata.collection.as_ref().is_some_and(|summary| {
                    summary.terminal_kind == Some(raw.kind) && summary.terminal_len == raw.declared_len
                }) && terminal_rows == 1
            }
            Record::Service(service) => {
                let prior = services;
                services = services.checked_add(1).ok_or(CaptureError::Relationships)?;
                let mut valid = service.start != 0 && service.end >= service.start;
                for body in bodies(view, 1).take(usize::from(prior)) {
                    let previous = service_ref(body?)?;
                    valid &= service.start > previous.end || service.end < previous.start;
                }
                valid
            }
            Record::Characteristic(characteristic) => {
                let prior = chars;
                chars = chars.checked_add(1).ok_or(CaptureError::Relationships)?;
                let mut valid = find_service(view, characteristic.service_start)?
                    .is_some_and(|parent| characteristic.fits_service(parent.end));
                for body in bodies(view, 2).take(usize::from(prior)) {
                    let previous = characteristic_ref(body?)?;
                    valid &= !characteristic.overlaps(previous.declaration, previous.handle);
                }
                valid
            }
            Record::Descriptor(descriptor) => {
                let prior = descriptors;
                descriptors = descriptors.checked_add(1).ok_or(CaptureError::Relationships)?;
                descriptor_valid(view, descriptor, prior)?
            }
            Record::Value(value) => {
                let prior = values;
                values = values.checked_add(1).ok_or(CaptureError::Relationships)?;
                value_valid(view, value, prior)?
            }
        };
        if !valid {
            return Err(CaptureError::Relationships);
        }
    }
    check_collection_counts(view, collection_rows, terminal_rows)
}

/// Returns whether `descriptor` has a parent in `view` with no intervening declaration or duplicate among `prior`
/// descriptors.
///
/// A descriptor on handle five crosses the declaration at four.
/// See [`borrowed_relationship_scans_keep_nonlocal_rejections`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
///
/// # Errors
///
/// Propagates structural failures from the borrowed service and characteristic scans.
fn descriptor_valid(
    view: &CaptureView<'_>,
    descriptor: Descriptor,
    prior: u16,
) -> Result<bool, CaptureError> {
    let mut valid = false;
    if let Some(parent) = find_characteristic(view, descriptor.characteristic_handle)? {
        valid = parent.service_start == descriptor.service_start
            && descriptor.handle > descriptor.characteristic_handle
            && find_service(view, descriptor.service_start)?.is_some_and(|service| descriptor.handle <= service.end);
        for body in bodies(view, 2) {
            let previous = characteristic_ref(body?)?;
            valid &= !descriptor.separated_by(previous.service_start, previous.declaration);
        }
    }
    for envelope in bodies(view, 3).take(usize::from(prior)) {
        let mut body = envelope?;
        // Skip the service and characteristic handles. Their links
        // were validated above. Descriptor handles are globally unique.
        body.bytes = body.bytes.get(4..).ok_or(CaptureError::Truncated)?;
        valid &= body.u16()? != descriptor.handle;
    }
    Ok(valid)
}

/// Returns whether `value` matches a readable characteristic in `view` and none of the `prior` reads used its handle.
///
/// The first manufacturer name is admitted but a second on the same handle fails.
/// See [`borrowed_relationship_scans_keep_nonlocal_rejections`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
///
/// # Errors
///
/// Propagates malformed declaration, UUID or envelope errors found during lookup.
fn value_valid(
    view: &CaptureView<'_>,
    value: ValueRef<'_>,
    prior: u16,
) -> Result<bool, CaptureError> {
    let mut valid = false;
    if let Some(parent) = find_characteristic(view, value.handle)? {
        let characteristic = Uuid::from_wire(parent.uuid).ok_or(CaptureError::InvalidData)?;
        if parent.service_start == value.service_start
            && characteristic.short() == Some(value.uuid)
            && let Some(owner) = find_service(view, parent.service_start)?
        {
            let service = Uuid::from_wire(owner.uuid).ok_or(CaptureError::InvalidData)?;
            valid = may_read(service, characteristic, parent.properties);
        }
    }
    for envelope in bodies(view, 4).take(usize::from(prior)) {
        let mut body = envelope?;
        // Ignore the parent service while matching the value handle.
        body.bytes = body.bytes.get(2..).ok_or(CaptureError::Truncated)?;
        valid &= body.u16()? != value.handle;
    }
    Ok(valid)
}

/// Returns unit when `collection_rows` and `terminal_rows` match the counts declared by `view`.
///
/// An inspection without collection data admits zero collection rows and no terminal.
/// See [`borrowed_relationship_scans_keep_nonlocal_rejections`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
///
/// # Errors
///
/// Returns a relationship error when either observed count differs.
fn check_collection_counts(
    view: &CaptureView<'_>,
    collection_rows: usize,
    terminal_rows: usize,
) -> Result<(), CaptureError> {
    if collection_rows != usize::from(view.metadata.collection_row_count)
        || terminal_rows
            != usize::from(
                view.metadata
                    .collection
                    .as_ref()
                    .is_some_and(|summary| summary.terminal_kind.is_some()),
            )
    {
        return Err(CaptureError::Relationships);
    }
    Ok(())
}

/// Returns unit if `view` carries no inspection or cleanup evidence without a corresponding request.
///
/// Selecting the peer permits its inspection records.
/// See [`borrowed_relationship_scans_keep_nonlocal_rejections`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
///
/// # Errors
///
/// Rejects any inspection evidence when the producer did not request GATT.
fn inspection_state(view: &CaptureView<'_>) -> Result<(), CaptureError> {
    if !view.metadata.gatt_requested
        && (view.counts != [0; 4]
            || view.metadata.collection.is_some()
            || view.metadata.link.is_some()
            || view.metadata.started_at_ms.is_some()
            || view.metadata.ended_at_ms.is_some()
            || view.metadata.complete
            || view.metadata.stages.iter().any(|&complete| complete)
            || view.metadata.failure.is_some()
            || view.metadata.cleanup_complete
            || view.metadata.disconnect_reason.is_some()
            || view.metadata.omitted != 0
            || view.metadata.malformed != 0
            || view.metadata.failure_context.local_error.is_some()
            || view.metadata.failure_context.disconnect_reason.is_some())
    {
        return Err(CaptureError::InvalidState);
    }
    Ok(())
}

/// Check producer bookkeeping separately from raw peer values. Invalid standard
/// value lengths and controller observations remain inspectable evidence.
///
/// Returns unit for coherent `metadata` timestamps, peer-report presence, cached-name/reset
/// provenance, stage order and completion claims; otherwise `InvalidState`. Global scan
/// failures may precede peer discovery but cannot postdate capture. Does not reinterpret
/// legacy termination claims or qualify raw link timing as a valid controller configuration.
///
/// The observed report at 10 ms precedes the 11 ms inspection and 12 ms snapshot.
/// See [`borrowed_relationship_scans_keep_nonlocal_rejections`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
///
/// # Errors
///
/// Rejects conflicting timestamps, stage flags or observation provenance.
fn metadata_valid(metadata: &CaptureMetadata) -> Result<(), CaptureError> {
    let packet_time_valid = |packet: &PacketEvidence| {
        packet
            .observation
            .is_none_or(|observation| (metadata.first_seen_ms..=metadata.last_seen_ms).contains(&observation.at_ms))
    };
    if metadata.revision == 0
        || metadata.collection.as_ref().is_some_and(|summary| {
            metadata.schema_version != collection_version(summary)
                || metadata.identity_mode != Some(true)
                || !metadata.gatt_requested
                || metadata.started_at_ms.is_none_or(|start| summary.started_at_ms < start)
                || !summary.valid(metadata.captured_at_ms)
                || metadata.collection_row_count != 28
        })
        || (metadata.collection.is_none() && metadata.collection_row_count != 0)
        || metadata.identity.as_ref().is_some_and(|identity| {
            metadata.identity_mode != Some(true)
                || !metadata.gatt_requested
                || metadata
                    .started_at_ms
                    .is_none_or(|start| identity.metadata().started_at_ms < start)
                || !identity.valid(metadata.captured_at_ms)
        })
        || metadata.cached_name.as_ref().is_some_and(|name| {
            name.at_ms < metadata.first_seen_ms
                || name.at_ms > metadata.captured_at_ms
                || match name.source {
                    NameSource::Gap => !name.complete || name.data.truncated,
                    NameSource::Advertisement | NameSource::ScanResponse => {
                        name.data.len > 29 || name.at_ms > metadata.last_seen_ms
                    }
                }
        })
        || metadata
            .boot
            .is_some_and(|boot| boot.previous.is_some() && !boot.watchdog_fault())
        || metadata.reports == 0
        || metadata.first_seen_ms > metadata.last_seen_ms
        || metadata.last_seen_ms > metadata.captured_at_ms
        || metadata
            .scan_diagnostics
            .last
            .as_ref()
            .is_some_and(|last| last.at_ms > metadata.captured_at_ms)
        || metadata.advertisement.observation.is_none()
        || !packet_time_valid(&metadata.advertisement)
        || !packet_time_valid(&metadata.response)
        || metadata
            .started_at_ms
            .is_some_and(|start| start > metadata.captured_at_ms)
        || metadata
            .ended_at_ms
            .is_some_and(|end| end > metadata.captured_at_ms || metadata.started_at_ms.is_none_or(|start| end < start))
        || metadata.link.as_ref().is_some_and(|link| {
            link.connected_at_ms > metadata.captured_at_ms || !link.within(metadata.started_at_ms, metadata.ended_at_ms)
        })
        || (metadata.cleanup_complete || metadata.disconnect_reason.is_some()) && metadata.ended_at_ms.is_none()
        || matches!(
            metadata.stages,
            [false, true, _, _] | [false, _, true, _] | [false, _, _, true]
        )
        || matches!(metadata.stages, [_, false, true, _] | [_, false, _, true])
        || metadata.failure.as_ref().is_some_and(|failure| {
            failure.rejected.is_some()
                && (failure.stage != FailureStage::Characteristics
                    || failure.range.is_none()
                    || !matches!(
                        failure.reason,
                        FailureReason::DeclarationLength | FailureReason::DeclarationOrder | FailureReason::ValueHandle
                    ))
        })
        || metadata.complete
            && (!metadata.stages.iter().all(|&complete| complete)
                || metadata.error != ProbeError::None
                || metadata.failure.is_some()
                || metadata.omitted != 0
                || metadata.malformed != 0)
    {
        return Err(CaptureError::InvalidState);
    }
    Ok(())
}

/// Identify a bounded prefix and check the current envelope header against the
/// journal payload length. This does not validate body bytes or relationships.
///
/// Returns unit when `prefix` contains a supported 24-byte header whose total equals
/// `payload_length` (at most 8192) and whose CRC matches. Additional prefix bytes are
/// ignored. Returns `TooLarge`, Truncated, Magic, Version or Integrity on the first failure.
///
/// # Errors
///
/// Rejects excessive size, wrong magic, unsupported version, length mismatch, truncation or bad CRC.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::discovery::capture::{CaptureError, check_header};
/// assert_eq!(
///     check_header(&[], 8193),
///     Err(CaptureError::TooLarge),
///     "bound checked first"
/// );
/// ```
#[inline]
pub fn check_header(
    prefix: &[u8],
    payload_length: usize,
) -> Result<(), CaptureError> {
    checked_header(&mut Reader { bytes: prefix }, payload_length).map(|_header| ())
}

/// Header fields from the same immutable prefix as the checked length and CRC.
/// The body, record bounds and relationships are still untrusted.
struct CheckedHeader {
    /// Supported capture format discriminator.
    version: u16,
    /// Declared number of ordered records after the metadata.
    count: u16,
    /// Declared metadata length in bytes, excluding the envelope.
    metadata_len: u16,
    /// Expected CRC of every byte following the 24-byte envelope.
    body_crc: u32,
}

/// Consumes the envelope in `reader`, comparing its declared size with
/// `payload_length` bytes. Returns the parsed fields with the cursor at the body.
///
/// # Errors
/// Preserves the size, framing, version, length and integrity error order of
/// [`check_header`]. Discard the partially advanced cursor on failure.
fn checked_header(
    reader: &mut Reader<'_>,
    payload_length: usize,
) -> Result<CheckedHeader, CaptureError> {
    if payload_length > PAYLOAD_MAX {
        return Err(CaptureError::TooLarge);
    }
    let prefix = reader.bytes;
    if reader.take(8)? != MAGIC {
        return Err(CaptureError::Magic);
    }
    let version = reader.u16()?;
    if !matches!(version, 1..=TRACE_SCHEMA) {
        return Err(CaptureError::Version);
    }
    let total = usize::from(reader.u16()?);
    if total != payload_length || total < HEADER {
        return Err(CaptureError::Truncated);
    }
    let header = CheckedHeader {
        version,
        count: reader.u16()?,
        metadata_len: reader.u16()?,
        body_crc: reader.u32()?,
    };
    let header_crc = reader.u32()?;
    if crc32(prefix.get(..20).ok_or(CaptureError::Truncated)?) != header_crc {
        return Err(CaptureError::Integrity);
    }
    Ok(header)
}

/// Validate the full body and its relationships; header admission alone does not.
///
/// Parses immutable `bytes` into unpublished reusable `metadata`, returning a view
/// borrowing both only after all CRC, schema, ordered-record/count and relationship checks.
/// Errors may partially update metadata but expose no view; at most 8192 input bytes
/// and 24/64/128/16 GATT records plus 28 collection rows/one terminal prefix are admitted.
/// No heap allocation or hardware I/O occurs.
// Reuse the complete validator across UI and journal call sites without duplicating
// its record traversal under the utility binary's aggressive inlining policy.
/// A version-five inspection accepts each singleton fault mask with its matching code.
/// See [`first_fault_wire_codes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
///
/// # Errors
///
/// Propagates framing, integrity, schema, field and relationship errors before publication.
#[inline(never)]
fn decode_into<'capture>(
    metadata: &'capture mut CaptureMetadata,
    bytes: &'capture [u8],
) -> Result<CaptureView<'capture>, CaptureError> {
    let mut reader = Reader { bytes };
    let header = checked_header(&mut reader, bytes.len())?;
    if crc32(reader.bytes) != header.body_crc {
        return Err(CaptureError::Integrity);
    }
    let mut meta = Reader {
        bytes: reader.take(usize::from(header.metadata_len))?,
    };
    read_metadata(&mut meta, metadata, header.version)?;
    let mut view = CaptureView {
        metadata,
        records: reader.bytes,
        counts: [0; 4],
        pages: None,
    };
    if !meta.bytes.is_empty() {
        return Err(CaptureError::Trailing);
    }
    let mut previous = 0;
    let mut collection_count = 0_u16;
    let mut terminal_count = 0_u16;
    for _ in 0..header.count {
        let tag = *reader.bytes.first().ok_or(CaptureError::Truncated)?;
        if !(1..=6).contains(&tag) || tag < previous || (tag >= 5 && metadata.schema_version < 6) {
            return Err(CaptureError::InvalidData);
        }
        previous = tag;
        if tag <= 4 {
            let index = usize::from(tag.strict_sub(1));
            let seen = view.counts.get_mut(index).ok_or(CaptureError::InvalidData)?;
            *seen = seen.checked_add(1).ok_or(CaptureError::InvalidData)?;
            let maximum = [24, 64, 128, 16];
            if *seen > *maximum.get(index).ok_or(CaptureError::InvalidData)? {
                return Err(CaptureError::InvalidData);
            }
        } else if tag == 5 {
            collection_count = collection_count.checked_add(1).ok_or(CaptureError::InvalidData)?;
            if collection_count > 28 {
                return Err(CaptureError::InvalidData);
            }
        } else {
            terminal_count = terminal_count.checked_add(1).ok_or(CaptureError::InvalidData)?;
            if terminal_count > 1 {
                return Err(CaptureError::InvalidData);
            }
        }
        // Validate the entire record here. The immutable iterator later reads
        // the same bytes without retaining borrowed values in decoder storage.
        read_record(&mut reader).map(|_validated| ())?;
    }
    if !reader.bytes.is_empty() {
        return Err(CaptureError::Trailing);
    }
    relationships(&view)?;
    Ok(view)
}

/// Convenience decoding for host callers that need an independently owned view.
/// Firmware should retain a Decoder and borrow its small view instead.
///
/// Returns admitted owned metadata with records borrowing immutable `bytes`, or the
/// same framing/CRC/schema/state/relationship errors as [`Decoder::decode`].
///
/// # Errors
///
/// Propagates the same envelope, field and relationship failures as the reusable decoder.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::discovery::capture::{CaptureError, decode};
/// assert!(
///     matches!(decode(b"BLECAP01"), Err(CaptureError::Truncated)),
///     "missing version"
/// );
/// ```
#[inline]
pub fn decode(bytes: &[u8]) -> Result<DecodedCapture<'_>, CaptureError> {
    let mut decoder = Decoder::new();
    let view = decoder.decode(bytes)?;
    let records_offset = bytes
        .len()
        .checked_sub(view.records.len())
        .ok_or(CaptureError::Truncated)?;
    let counts = view.counts;
    Ok(DecodedCapture {
        metadata: decoder.metadata,
        records: bytes.get(records_offset..).ok_or(CaptureError::Truncated)?,
        counts,
    })
}
/// Convenience encoder; firmware should reuse `Decoder::encode`.
///
/// Returns admitted v5/v6/v7 prefix length written to `output` from selected-peer `probe`,
/// producer `build` and boot-relative `captured_at_ms` milliseconds. Uses temporary decoder
/// storage to revalidate all encoded state; errors leave output untrusted. No I/O occurs.
///
/// # Errors
///
/// An invalid selection, insufficient space or inconsistent readback leaves the prefix untrusted.
///
/// # Examples
///
/// With room for a header, an empty probe fails peer selection.
///
/// ```rust
/// # use dashboard_core::discovery::Probe;
/// # use dashboard_core::discovery::capture::{BuildIdentity, BuildProfile, CaptureError, encode};
/// # let build = BuildIdentity {
/// #     source_digest: [0; 32],
/// #     source_identity_available: false,
/// #     cpu_hz: 150_000_000,
/// #     spi_hz: 37_500_000,
/// #     profile: BuildProfile::Stock,
/// # };
/// # let probe = Probe::new();
/// let mut output = [0; 24];
/// assert_eq!(
///     encode(&probe, build, 0, &mut output),
///     Err(CaptureError::NoPeer),
///     "no selection"
/// );
/// ```
#[inline]
pub fn encode(
    probe: &Probe,
    build: BuildIdentity,
    captured_at_ms: u64,
    output: &mut [u8],
) -> Result<usize, CaptureError> {
    Decoder::new().encode(probe, build, captured_at_ms, output)
}

impl fmt::Debug for Decoder {
    /// Report scratch capacity without exposing metadata left by a failed decode.
    ///
    /// A summary must expose only storage size or unread length.
    /// See [`scratch_debug_omits_payloads`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
    ///
    /// # Errors
    ///
    /// Returns any error writing this summary to `f`.
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("Decoder")
            .field("storage_bytes", &size_of::<CaptureMetadata>())
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for Records<'_> {
    /// Report the unread byte count, never captured values or identifiers.
    ///
    /// A summary must expose only storage size or unread length.
    /// See [`scratch_debug_omits_payloads`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
    ///
    /// # Errors
    ///
    /// Returns any error writing this summary to `f`.
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("Records")
            .field("bytes_len", &self.bytes.len())
            .finish_non_exhaustive()
    }
}
#[cfg(test)]
/// Borrowed nested scans retain framing checks and complete capture relationship admission.
mod borrowed_lookup_tests {
    use super::*;
    use crate::discovery::{Advertisement, Fault, InfoValue, Input, Request};

    /// Borrowed and owned projections reject every truncated declaration with the same error.
    ///
    /// # Panics
    ///
    /// Panics if the fixture observations or expected admission decisions change.
    #[test]
    fn borrowed_gatt_fields_match_full_parser_and_share_envelope_errors() {
        for bytes in [
            &[1, 7, 0, 1, 0, 20, 0, 2, 0x0A, 0x18][..],
            &[2, 10, 0, 1, 0, 2, 0, 3, 0, 2, 2, 0x29, 0x2A][..],
        ] {
            for length in 0..=bytes.len() {
                let input = bytes.split_at(length).0;
                let owned = read_record(&mut Reader { bytes: input });
                let borrowed = record_body(&mut Reader { bytes: input }).and_then(|(tag, body)| {
                    if tag == 1 {
                        service_ref(body).map(|row| (row.start, row.end, 0, row.uuid))
                    } else {
                        characteristic_ref(body).map(|row| (row.service_start, row.declaration, row.handle, row.uuid))
                    }
                });
                let projection = owned.map(|record| {
                    match record {
                        Record::Service(parsed) => Some((parsed.start, parsed.end, 0, Some(parsed.uuid))),
                        Record::Characteristic(parsed) => {
                            Some((
                                parsed.service_start,
                                parsed.declaration,
                                parsed.handle,
                                Some(parsed.uuid),
                            ))
                        }
                        Record::Descriptor(_)
                        | Record::Value(_)
                        | Record::Collection(_)
                        | Record::CollectionEnvelope(_) => None,
                    }
                });
                assert_eq!(
                    projection.is_ok(),
                    length == bytes.len(),
                    "only complete declarations are admitted"
                );
                assert_eq!(
                    projection,
                    borrowed.map(|(start, end, handle, uuid)| Some((start, end, handle, Uuid::from_wire(uuid)))),
                    "parser disagreement at byte {length}"
                );
            }
        }
        // Skipped tags still require a complete envelope, then the iterator stops on error.
        let mut scan = Bodies {
            reader: Reader { bytes: &[2, 8, 0, 1] },
            tag: 1,
        };
        assert!(matches!(scan.next(), Some(Err(CaptureError::Truncated))));
        assert!(scan.next().is_none());
        // Invalid widths and trailing fields cannot be hidden by the borrowed projection.
        for bytes in [
            &[1, 8, 0, 1, 0, 20, 0, 3, 1, 2, 3][..],
            &[1, 8, 0, 1, 0, 20, 0, 2, 1, 2, 3][..],
        ] {
            let owned = read_record(&mut Reader { bytes }).err();
            let borrowed = record_body(&mut Reader { bytes })
                .and_then(|(_, body)| service_ref(body))
                .err();
            assert_eq!(owned, borrowed);
            assert!(owned.is_some());
        }
    }

    /// Returns a synthetic inspection started at 11 ms with one DIS service and a readable characteristic.
    ///
    /// The selected peer starts inspection at 11 ms.
    /// See [`borrowed_relationship_scans_keep_nonlocal_rejections`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
    ///
    /// # Errors
    ///
    /// Rejects an unexpected request, timestamp, invalid UUID or a full inventory.
    fn probe() -> Result<Probe, CaptureError> {
        let mut probe = Probe::new();
        let peer = Peer {
            address: [1; 6],
            random: false,
        };
        probe
            .state_mut()
            .catalog
            .observe(Advertisement::new(peer, ReportKind::Connectable, -50, &[], 10));
        if probe.input(Input::Click, 11)
            != Some(Request {
                revision: 2,
                action: Action::Inspect(peer),
            })
            || probe.state().inspection.started_at_ms != Some(11)
        {
            return Err(CaptureError::InvalidState);
        }
        probe
            .state_mut()
            .inspection
            .services
            .push(Service {
                start: 1,
                end: 20,
                uuid: Uuid::from_wire(&[0x0A, 0x18]).ok_or(CaptureError::InvalidData)?,
            })
            .map_err(|_overflow| CaptureError::TooLarge)?;
        probe
            .state_mut()
            .inspection
            .characteristics
            .push(Characteristic {
                service_start: 1,
                declaration: 2,
                handle: 3,
                properties: 2,
                uuid: Uuid::from_wire(&[0x29, 0x2A]).ok_or(CaptureError::InvalidData)?,
            })
            .map_err(|_overflow| CaptureError::TooLarge)?;
        Ok(probe)
    }

    /// Encodes untrusted `probe` with valid CRCs, then runs complete production decoding.
    /// Returns semantic/format errors without relying on the live model to reject invalid rows first.
    ///
    /// Duplicate services fail even when the checksums are valid.
    /// See [`borrowed_relationship_scans_keep_nonlocal_rejections`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
    ///
    /// # Errors
    ///
    /// Propagates encoding or admission failures for the supplied inspection.
    fn admitted(probe: &Probe) -> Result<(), CaptureError> {
        let mut bytes = [0; PAYLOAD_MAX];
        let len = encode_bytes(
            probe,
            BuildIdentity {
                source_digest: [1; 32],
                cpu_hz: 150_000_000,
                spi_hz: 75_000_000,
                profile: BuildProfile::Stock,
                source_identity_available: true,
            },
            12,
            &mut bytes,
        )?;
        decode(bytes.get(..len).ok_or(CaptureError::Truncated)?).map(|_| ())
    }

    /// Returns the admission result after applying `edit` to a fresh inspection.
    ///
    /// Changing the parent to service 99 triggers a relationship failure.
    /// See [`borrowed_relationship_scans_keep_nonlocal_rejections`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/discovery/archive.rs).
    ///
    /// # Errors
    ///
    /// Reports setup or edit failures before attempting admission.
    fn edited(edit: impl FnOnce(&mut Probe) -> Result<(), CaptureError>) -> Result<(), CaptureError> {
        let mut sample = probe()?;
        edit(&mut sample)?;
        admitted(&sample)
    }

    /// Checks the exact byte order, optional presence flags and header of a bounded record.
    ///
    /// # Panics
    ///
    /// Panics if a fixed-width field, rejection or remaining length differs from the wire fixture.
    #[test]
    fn bounded_record_fields() {
        let mut output = [0; 31];
        let mut writer = Writer {
            bytes: &mut output,
            pos: 0,
            measuring: false,
        };
        let result = writer.record(4, |row| {
            row.opt_u8(Some(0xAB))?;
            row.opt_u32(Some(0x1234_5678))?;
            row.opt_u64(Some(0x0102_0304_0506_0708))?;
            write_reason(row, Some(FailureReason::Att(5)))?;
            write_pair(row, Some((1, 20)))?;
            row.opt_u8(None)?;
            row.opt_u32(None)?;
            row.opt_u64(None)?;
            write_reason(row, None)
        });
        assert_eq!(result, Ok(()));
        assert_eq!(writer.u8(1), Err(CaptureError::BufferTooSmall));
        assert_eq!(writer.pos, 31);
        assert_eq!(
            output,
            [
                4, 28, 0, 1, 0xAB, 1, 0x78, 0x56, 0x34, 0x12, 1, 8, 7, 6, 5, 4, 3, 2, 1, 7, 5, 1, 1, 0, 20, 0, 0, 0, 0,
                0, 0
            ]
        );
        let mut reader = Reader { bytes: &output };
        assert_eq!(reader.u8(), Ok(4));
        assert_eq!(reader.u16(), Ok(28));
        assert_eq!(reader.opt_u8(), Ok(Some(0xAB)));
        assert_eq!(reader.opt_u32(), Ok(Some(0x1234_5678)));
        assert_eq!(reader.opt_u64(), Ok(Some(0x0102_0304_0506_0708)));
        assert_eq!(read_reason(&mut reader), Ok(Some(FailureReason::Att(5))));
        assert_eq!(read_pair(&mut reader), Ok(Some((1, 20))));
        assert_eq!(reader.opt_u8(), Ok(None));
        assert_eq!(reader.opt_u32(), Ok(None));
        assert_eq!(reader.opt_u64(), Ok(None));
        assert_eq!(read_reason(&mut reader), Ok(None));
        assert_eq!(reader.take(1), Err(CaptureError::Truncated));
        assert!(reader.bytes.is_empty(), "decoder left trailing octets");
        assert_eq!(
            read_reason(&mut Reader { bytes: &[1, 5] }),
            Err(CaptureError::InvalidData)
        );
        assert_eq!(
            read_pair(&mut Reader { bytes: &[1, 1, 0] }),
            Err(CaptureError::Truncated)
        );
    }

    /// Checks the stable code points of all five independent enumeration tables.
    ///
    /// # Panics
    ///
    /// Panics on shifted encodings or if an unassigned code is accepted.
    #[test]
    fn stable_capture_codes() {
        assert_eq!(phase_code(RadioPhase::Fault), 7);
        assert_eq!(read_phase(7), Ok(RadioPhase::Fault));
        assert_eq!(read_phase(8), Err(CaptureError::InvalidData));
        assert_eq!(error_code(ProbeError::InvalidPeer), 9);
        assert_eq!(read_error(9), Ok(ProbeError::InvalidPeer));
        assert_eq!(read_error(10), Err(CaptureError::InvalidData));
        assert_eq!(stage_code(FailureStage::Inspection), 8);
        assert_eq!(read_stage(8), Ok(FailureStage::Inspection));
        assert_eq!(read_stage(9), Err(CaptureError::InvalidData));
        assert_eq!(kind_code(ReportKind::Other), 3);
        assert_eq!(read_kind(3), Ok(ReportKind::Other));
        assert_eq!(read_kind(4), Err(CaptureError::InvalidData));
        assert_eq!(result_code(ReadResult::Error), 3);
        assert_eq!(read_result(3), Ok(ReadResult::Error));
        assert_eq!(read_result(4), Err(CaptureError::InvalidData));
    }

    /// Diagnostic formatting must not publish the retained bytes of a record or a decoder.
    ///
    /// # Panics
    ///
    /// Panics on formatting errors, an unexpected byte count or raw data exposure.
    #[test]
    fn scratch_debug_omits_payloads() {
        use core::fmt::Write as _;

        use heapless::String;
        let mut message = String::<128>::new();
        let records = Records { bytes: b"sensitive" };
        assert_eq!(write!(&mut message, "{records:?}"), Ok(()));
        assert_eq!(message.as_str(), "Records { bytes_len: 9, .. }");
        message.clear();
        let decoder = Decoder::default();
        assert_eq!(write!(&mut message, "{decoder:?}"), Ok(()));
        assert!(message.starts_with("Decoder { storage_bytes: "));
        assert!(message.ends_with(", .. }"));
    }

    /// Every signed radio octet retains its two's-complement meaning, including invalid RSSI.
    ///
    /// # Panics
    ///
    /// Panics if a signed boundary or absent measurement changes meaning.
    #[test]
    fn signed_measurement_boundaries() {
        for dbm in i8::MIN..=i8::MAX {
            let [octet] = dbm.to_le_bytes();
            let mut reader = Reader { bytes: &[1, octet] };
            let expected = if (-127..=20).contains(&dbm) {
                Ok(Some(dbm))
            } else {
                Err(CaptureError::InvalidData)
            };
            assert_eq!(read_rssi(&mut reader), expected, "RSSI {dbm} dBm");
            assert!(reader.bytes.is_empty(), "decoder left trailing octets");
        }
        assert_eq!(read_rssi(&mut Reader { bytes: &[0] }), Ok(None));
        assert_eq!(read_rssi(&mut Reader { bytes: &[1] }), Err(CaptureError::Truncated));
    }

    /// The one-based first-fault octet must remain consistent with the bit mask.
    ///
    /// # Panics
    ///
    /// Panics if any defined latch fails full encoding and readback.
    #[test]
    fn first_fault_wire_codes() {
        for fault in Fault::ALL {
            let result = edited(|sample| {
                sample.state_mut().fault_latch = FaultLatch::single(fault);
                Ok(())
            });
            assert_eq!(result, Ok(()), "fault {fault:?}");
        }
    }

    /// Narrow repeated scans still reject duplicate, crossing and missing-parent relationships.
    ///
    /// # Panics
    ///
    /// Panics if setup fails or the admission outcome changes.
    #[test]
    fn borrowed_relationship_scans_keep_nonlocal_rejections() {
        assert_eq!(
            probe().as_ref().map(|sample| sample.state().inspection.started_at_ms),
            Ok(Some(11))
        );
        assert_eq!(probe().and_then(|sample| admitted(&sample)), Ok(()));
        assert_eq!(
            edited(|duplicate| {
                let first = *duplicate
                    .state()
                    .inspection
                    .services
                    .first()
                    .ok_or(CaptureError::InvalidState)?;
                duplicate
                    .state_mut()
                    .inspection
                    .services
                    .push(first)
                    .map_err(|_full| CaptureError::TooLarge)
            }),
            Err(CaptureError::Relationships)
        );
        assert_eq!(
            edited(|missing| {
                missing
                    .state_mut()
                    .inspection
                    .characteristics
                    .first_mut()
                    .ok_or(CaptureError::InvalidState)?
                    .service_start = 99;
                Ok(())
            }),
            Err(CaptureError::Relationships)
        );
        assert_eq!(
            edited(|crossing| {
                let first = *crossing
                    .state()
                    .inspection
                    .characteristics
                    .first()
                    .ok_or(CaptureError::InvalidState)?;
                crossing
                    .state_mut()
                    .inspection
                    .characteristics
                    .push(Characteristic {
                        declaration: 4,
                        handle: 5,
                        ..first
                    })
                    .map_err(|_full| CaptureError::TooLarge)?;
                crossing
                    .state_mut()
                    .inspection
                    .descriptors
                    .push(Descriptor {
                        service_start: 1,
                        characteristic_handle: 3,
                        handle: 5,
                        uuid: Uuid::from_wire(&[1, 0x29]).ok_or(CaptureError::InvalidData)?,
                    })
                    .map_err(|_full| CaptureError::TooLarge)
            }),
            Err(CaptureError::Relationships)
        );
        let value = InfoValue {
            service_start: 1,
            handle: 3,
            uuid: 0x2A29,
            value: Payload::new(b"x"),
            result: ReadResult::Ok,
            failure: None,
            elapsed_ms: 0,
        };
        let add_value = |sample: &mut Probe| {
            sample
                .state_mut()
                .inspection
                .values
                .push(value)
                .map_err(|_full| CaptureError::TooLarge)
        };
        assert_eq!(edited(add_value), Ok(()));
        assert_eq!(
            edited(|sample| {
                add_value(sample)?;
                add_value(sample)
            }),
            Err(CaptureError::Relationships)
        );
    }
}
