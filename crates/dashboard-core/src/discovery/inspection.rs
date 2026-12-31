//! Bounded GATT inventory, declaration relationships and standard-read allowlist.
//!
//! Declaration layout follows [Bluetooth GATT, section 3.3](https://www.bluetooth.com/wp-content/uploads/Files/Specification/HTML/Core-61/out/en/host/generic-attribute-profile--gatt-.html).
use core::fmt;

use heapless::Vec;

use super::{FailureReason, Payload, collection, identity};

/// UUID bytes use Bluetooth wire order (least significant byte first).
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::Uuid;
///
/// let assignment = Uuid::from_wire(&[0x0A, 0x18]);
/// assert_eq!(
///     assignment.map(|uuid| uuid.len),
///     Some(2),
///     "preserve the encoded width"
/// );
/// assert_eq!(Uuid::from_wire(&[0x18]), None, "one byte is not a UUID");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Uuid {
    /// Little-endian UUID prefix, zero-padded by `from_wire`; not display-string order.
    pub bytes: [u8; 16],
    /// Encoded width in bytes: 2, 4 or 16 for an admitted UUID.
    pub len: u8,
}
impl Uuid {
    /// Returns an owned UUID copied from little-endian `bytes`, accepting exactly
    /// 2, 4 or 16 bytes; returns `None` for every other encoded width.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::Uuid;
    ///
    /// let parsed = Uuid::from_wire(&[0x29, 0x2A]);
    /// assert_eq!(
    ///     parsed.and_then(Uuid::short),
    ///     Some(0x2A29),
    ///     "little-endian manufacturer name"
    /// );
    /// assert!(
    ///     Uuid::from_wire(&[1, 2, 3]).is_none(),
    ///     "reject a partial 32-bit value"
    /// );
    /// ```
    #[must_use = "invalid wire widths must be rejected"]
    #[inline]
    pub fn from_wire(bytes: &[u8]) -> Option<Self> {
        if !matches!(bytes.len(), 2 | 4 | 16) {
            return None;
        }
        let mut uuid = Self {
            bytes: [0; 16],
            len: u8::try_from(bytes.len()).ok()?,
        };
        uuid.bytes.get_mut(..bytes.len())?.copy_from_slice(bytes);
        Some(uuid)
    }

    /// Returns `self` as a 16-bit assigned UUID when encoded directly, zero-extended
    /// to 32 bits, or embedded in the exact Bluetooth base UUID; otherwise returns `None`.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::Uuid;
    ///
    /// let assigned = Uuid {
    ///     bytes: [0x29, 0x2A, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    ///     len: 4,
    /// };
    /// let vendor = Uuid {
    ///     bytes: [0x29, 0x2A, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    ///     len: 4,
    /// };
    /// assert_eq!(assigned.short(), Some(0x2A29), "zero extension");
    /// assert_eq!(vendor.short(), None, "upper bits are significant");
    /// ```
    #[must_use = "vendor UUIDs can lack a short alias"]
    #[inline]
    pub const fn short(self) -> Option<u16> {
        let [low, high, upper_low, upper_high, ..] = self.bytes;
        match (self.len, self.bytes) {
            (2, _) => Some(u16::from_le_bytes([low, high])),
            (4, _) if upper_low == 0 && upper_high == 0 => Some(u16::from_le_bytes([low, high])),
            // Wire order reverses the canonical 0000xxxx-0000-1000-8000-00805f9b34fb.
            (16, [0xFB, 0x34, 0x9B, 0x5F, 0x80, 0, 0, 0x80, 0, 0x10, 0, 0, lsb, msb, 0, 0]) => {
                Some(u16::from_le_bytes([lsb, msb]))
            }
            _ => None,
        }
    }
}
/// Primary-service declaration and inclusive attribute range.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::{Inspection, InspectionItem, Service, Uuid};
///
/// let uuid = Uuid {
///     bytes: [0, 0x18, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
///     len: 2,
/// };
/// let mut inventory = Inspection::new();
/// let service = Service {
///     start: 1,
///     end: 5,
///     uuid,
/// };
/// inventory.accept(InspectionItem::Service(service));
/// inventory.accept(InspectionItem::Service(Service {
///     start: 5,
///     end: 6,
///     uuid,
/// }));
/// assert_eq!(
///     inventory.services.as_slice(),
///     &[service],
///     "overlap at the inclusive end"
/// );
/// assert_eq!(inventory.malformed, 1, "reject the second range");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Service {
    /// Nonzero service declaration handle after admission.
    pub start: u16,
    /// Inclusive last attribute handle, at least `start` after admission.
    pub end: u16,
    /// Service UUID in Bluetooth wire order.
    pub uuid: Uuid,
}
/// Characteristic declaration associated with an admitted primary service.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::{Characteristic, Uuid, may_read};
///
/// let service = Uuid {
///     bytes: [0x0A, 0x18, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
///     len: 2,
/// };
/// let name = Characteristic {
///     service_start: 1,
///     declaration: 2,
///     handle: 3,
///     properties: 2,
///     uuid: Uuid {
///         bytes: [0x29, 0x2A, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
///         len: 2,
///     },
/// };
/// assert!(
///     may_read(service, name.uuid, name.properties),
///     "readable manufacturer name"
/// );
/// assert!(!may_read(service, name.uuid, 0), "property is mandatory");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Characteristic {
    /// Owning service's declaration handle, used as its inventory identity.
    pub service_start: u16,
    /// Characteristic declaration handle; strictly before its value handle.
    pub declaration: u16,
    /// Characteristic value handle, bounded by the owning service.
    pub handle: u16,
    /// Raw GATT property bitmask; bit 1 permits the read allowlist check.
    pub properties: u8,
    /// Characteristic UUID in Bluetooth wire order.
    pub uuid: Uuid,
}
/// Outcome of one standard-information read, independently of retained payload length.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::{FailureReason, InfoValue, Payload, ReadResult};
///
/// let denied = InfoValue {
///     service_start: 1,
///     handle: 3,
///     uuid: 0x2A29,
///     value: Payload::empty(),
///     result: ReadResult::Protected,
///     failure: Some(FailureReason::Att(5)),
///     elapsed_ms: 37,
/// };
/// assert_eq!(
///     denied.result,
///     ReadResult::Protected,
///     "preserve the access decision"
/// );
/// assert_eq!(
///     denied.failure,
///     Some(FailureReason::Att(5)),
///     "retain the precise ATT failure"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadResult {
    /// Read succeeded; `InfoValue::failure` must be absent.
    Ok,
    /// Read requires authentication, authorization or encryption unavailable to the probe.
    Protected,
    /// Standard value was unavailable; raw reason remains in failure evidence.
    Unavailable,
    /// Other failed read, with a retained failure classification.
    Error,
}
/// Information-read observation; standard inventory and explicit identity trials
/// separately admit only their matching allowlisted declarations.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::{InfoValue, Payload, ReadResult, info_length_valid};
///
/// let read = InfoValue {
///     service_start: 1,
///     handle: 3,
///     uuid: 0x2A01,
///     value: Payload::new(&[1]),
///     result: ReadResult::Ok,
///     failure: None,
///     elapsed_ms: 12,
/// };
/// assert!(
///     !info_length_valid(read.uuid, usize::from(read.value.len)),
///     "a successful read can be too short"
/// );
/// ```
#[derive(Clone, Copy, Debug)]
pub struct InfoValue {
    /// Owning primary-service declaration handle.
    pub service_start: u16,
    /// Read characteristic value handle.
    pub handle: u16,
    /// Normalized 16-bit characteristic UUID, scoped by the admitting operation.
    pub uuid: u16,
    /// Up to 64 returned bytes; truncation remains explicit and bytes need not be text.
    pub value: Payload<64>,
    /// Read outcome, required to agree with presence/absence of `failure`.
    pub result: ReadResult,
    /// Absent exactly for successful reads; otherwise the read's failure classification.
    pub failure: Option<FailureReason>,
    /// Read duration in milliseconds as measured by the producer.
    pub elapsed_ms: u32,
}
/// Descriptor declaration bounded by its owning characteristic and service.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::{Characteristic, Descriptor, Service, Uuid, descriptor_range};
///
/// let service = Service {
///     start: 1,
///     end: 4,
///     uuid: Uuid {
///         bytes: [1, 0x18, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
///         len: 2,
///     },
/// };
/// let owner = Characteristic {
///     service_start: 1,
///     declaration: 2,
///     handle: 3,
///     properties: 0x20,
///     uuid: Uuid {
///         bytes: [5, 0x2A, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
///         len: 2,
///     },
/// };
/// let cccd = Descriptor {
///     service_start: 1,
///     characteristic_handle: 3,
///     handle: 4,
///     uuid: Uuid {
///         bytes: [2, 0x29, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
///         len: 2,
///     },
/// };
/// assert_eq!(
///     descriptor_range(service, &[owner], 0, true),
///     Some((cccd.handle, cccd.handle)),
///     "last attribute only"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Descriptor {
    /// Owning primary-service declaration handle.
    pub service_start: u16,
    /// Owning characteristic's value handle, strictly before this descriptor.
    pub characteristic_handle: u16,
    /// Descriptor attribute handle; precedes the next characteristic declaration.
    pub handle: u16,
    /// Descriptor UUID in Bluetooth wire order; descriptor values are not read here.
    pub uuid: Uuid,
}
/// Observed HCI link parameters, distinct from requested limits and `CoC` MTU.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::{Inspection, InspectionItem, LinkInfo};
///
/// let mut inventory = Inspection::new();
/// let link = LinkInfo {
///     connected_at_ms: 120,
///     connect_elapsed_ms: 20,
///     interval_us: 15_000,
///     latency: 0,
///     supervision_timeout_us: 2_000_000,
///     att_mtu: None,
/// };
/// inventory.accept(InspectionItem::Link(link));
/// assert_eq!(inventory.link, Some(link), "MTU exchange still pending");
/// assert!(
///     !inventory.complete,
///     "connection alone never completes inventory"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LinkInfo {
    /// Boot-relative milliseconds when connection completion was observed.
    pub connected_at_ms: u64,
    /// Elapsed milliseconds from connect request to connection completion.
    pub connect_elapsed_ms: u32,
    /// Observed connection-event interval in microseconds.
    pub interval_us: u32,
    /// Observed peripheral latency in skipped connection events.
    pub latency: u16,
    /// Observed link supervision timeout in microseconds.
    pub supervision_timeout_us: u32,
    /// Negotiated ATT MTU in bytes, or unavailable before successful exchange.
    pub att_mtu: Option<u16>,
}

impl LinkInfo {
    /// Returns whether any observed MTU fits the capture format. The
    /// [LE default](https://www.bluetooth.com/wp-content/uploads/Files/Specification/HTML/Core_v6.3/out/en/host/generic-attribute-profile--gatt-.html)
    /// is 23 bytes. This project's upper bound is 517. Missing is valid for partial evidence only.
    pub(super) const fn mtu_valid(self) -> bool { matches!(self.att_mtu, None | Some(23..=517)) }

    /// Returns whether the connection belongs to the inclusive boot-millisecond window.
    /// `start` is required. `end` may be absent only for unfinished evidence.
    pub(super) fn within(
        self,
        start: Option<u64>,
        end: Option<u64>,
    ) -> bool {
        start.is_some_and(|at| at <= self.connected_at_ms) && end.is_none_or(|at| self.connected_at_ms <= at)
    }
}
/// Independent enumeration acknowledgments indexed into `Inspection::stages`.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::{Inspection, InspectionItem, InventoryStage};
///
/// let mut inventory = Inspection::new();
/// let stage = InventoryStage::Descriptors;
/// inventory.accept(InspectionItem::StageComplete(stage));
/// assert_eq!(
///     (stage, inventory.stages),
///     (InventoryStage::Descriptors, [false, false, true, false]),
///     "only descriptor enumeration was acknowledged"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InventoryStage {
    /// All primary services have been enumerated.
    Services,
    /// All characteristic declarations have been enumerated.
    Characteristics,
    /// All eligible descriptor ranges have been enumerated.
    Descriptors,
    /// All eligible standard reads have reached outcomes.
    Reads,
}
/// Owned event payload admitted to the current inspection by its outer request generation.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::{Inspection, InspectionItem, InventoryStage};
///
/// let stage = InspectionItem::StageComplete(InventoryStage::Reads);
/// let mut inventory = Inspection::new();
/// inventory.accept_ref(&stage);
/// inventory.accept_ref(&stage);
/// assert!(
///     matches!(stage, InspectionItem::StageComplete(InventoryStage::Reads)),
///     "a borrowed event remains available for replay"
/// );
/// assert_eq!(
///     inventory.stages,
///     [false, false, false, true],
///     "duplicate acknowledgments are idempotent"
/// );
/// ```
#[derive(Clone, Copy, Debug)]
pub enum InspectionItem {
    /// Small update to separately confirmed raw engine collection; never a standard GATT read.
    Collection(
        /// Outer model fences generation; collection admission checks ordering and raw bounds.
        collection::Update,
    ),
    /// Small update to a separately requested identity trial, never a standard read.
    Identity(
        /// Revision fencing occurs in the outer model; relationships are checked here.
        identity::Update,
    ),
    /// Primary-service declaration candidate.
    Service(
        /// Service and inclusive attribute range.
        Service,
    ),
    /// Characteristic declaration candidate.
    Characteristic(
        /// Declaration and value handle association.
        Characteristic,
    ),
    /// Allowlisted information read candidate.
    Value(
        /// Read bytes, outcome and timing.
        InfoValue,
    ),
    /// Descriptor declaration candidate.
    Descriptor(
        /// Descriptor and characteristic association.
        Descriptor,
    ),
    /// Connection metadata, replacing an earlier link observation if present.
    Link(
        /// Observed link parameters and optional negotiated ATT MTU.
        LinkInfo,
    ),
    /// Producer acknowledgment that an inventory stage ended.
    StageComplete(
        /// Stage whose completion bit is set.
        InventoryStage,
    ),
}

/// Returns the display label for allowlisted standard characteristic `uuid`, or
/// `None` for other UUIDs. A label alone does not authorize a read; use [`may_read`].
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::info_label;
///
/// assert_eq!(
///     info_label(0x2B2A),
///     Some("Database Hash"),
///     "GATT database fingerprint"
/// );
/// assert!(
///     info_label(0xFFF2).is_none(),
///     "no standard label for vendor data"
/// );
/// ```
#[must_use = "unknown characteristics have no display label"]
#[inline]
pub const fn info_label(uuid: u16) -> Option<&'static str> {
    match uuid {
        0x2A29 => Some("Manufacturer"),
        0x2A24 => Some("Model"),
        0x2A25 => Some("Serial"),
        0x2A27 => Some("Hardware"),
        0x2A26 => Some("Firmware"),
        0x2A28 => Some("Software"),
        0x2A23 => Some("System ID"),
        0x2A50 => Some("PnP ID"),
        0x2A00 => Some("Device Name"),
        0x2A01 => Some("Appearance"),
        0x2A04 => Some("Preferred Parameters"),
        0x2B2A => Some("Database Hash"),
        _ => None,
    }
}
/// Returns whether `service`/`characteristic` form an allowlisted DIS, GAP or GATT
/// pair and raw `properties` includes the Read bit (0x02).
///
/// Bluetooth-base aliases are accepted. Vendor UUIDs grant no read, write or pairing access here.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::{Uuid, may_read};
///
/// let gap = Uuid {
///     bytes: [0, 0x18, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
///     len: 2,
/// };
/// let name = Uuid {
///     bytes: [0, 0x2A, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
///     len: 2,
/// };
/// assert!(may_read(gap, name, 2), "GAP device name");
/// assert!(
///     !may_read(gap, name, 8),
///     "a write property never authorizes a read"
/// );
/// ```
#[must_use = "the allowlist must be checked before submitting the read"]
#[inline]
pub const fn may_read(
    service: Uuid,
    characteristic: Uuid,
    properties: u8,
) -> bool {
    properties & 2 != 0
        && matches!(
            (service.short(), characteristic.short()),
            (
                Some(0x180A),
                Some(0x2A29 | 0x2A24 | 0x2A25 | 0x2A27 | 0x2A26 | 0x2A28 | 0x2A23 | 0x2A50)
            ) | (Some(0x1800), Some(0x2A00 | 0x2A01 | 0x2A04))
                | (Some(0x1801), Some(0x2B2A))
        )
}

/// Returns whether byte `length` matches fixed-width standard characteristic `uuid`:
///
/// Appearance 2, Preferred Parameters/System ID 8, `PnP` ID 7, Database Hash 16.
/// Other UUIDs return true; this helper does not establish allowlist membership.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::info_length_valid;
///
/// assert!(info_length_valid(0x2B2A, 16), "complete database hash");
/// assert!(
///     !info_length_valid(0x2B2A, 15),
///     "a short prefix is not a hash"
/// );
/// ```
#[must_use = "malformed values must remain unqualified"]
#[inline]
pub const fn info_length_valid(
    uuid: u16,
    length: usize,
) -> bool {
    match uuid {
        0x2A01 => length == 2,
        0x2A04 | 0x2A23 => length == 8,
        0x2A50 => length == 7,
        0x2B2A => length == 16,
        _ => true,
    }
}

impl Characteristic {
    /// Return whether the declaration and value are strictly ordered inside
    /// the nonzero service beginning at this row's parent handle and ending at `end`.
    /// Attribute handles may have gaps. See the [GATT characteristic definition](https://www.bluetooth.com/wp-content/uploads/Files/Specification/HTML/Core-61/out/en/host/generic-attribute-profile--gatt-.html).
    /// [`descriptor_ranges_end_before_the_next_declaration_and_never_wrap`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/tests/discovery_evidence.rs) rejects an out-of-service value.
    pub(super) const fn fits_service(
        &self,
        end: u16,
    ) -> bool {
        self.service_start != 0
            && self.service_start < self.declaration
            && self.declaration < self.handle
            && self.handle <= end
    }

    /// Return whether this declaration/value span overlaps `declaration` through `handle`.
    /// Both rows must already belong to valid, nonoverlapping service ranges.
    /// Handles are global on one server, so a cross-service collision also fails.
    /// An adjacent declaration after the previous value stays usable in
    /// [`descriptor_ownership_is_stable_across_out_of_order_characteristics`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/tests/discovery_evidence.rs).
    pub(super) const fn overlaps(
        &self,
        declaration: u16,
        handle: u16,
    ) -> bool {
        self.declaration <= handle && declaration <= self.handle
    }
}

impl Descriptor {
    /// Return whether a declaration at `declaration` under `service_start` separates
    /// this descriptor from its value, including a collision at the descriptor itself.
    /// [`descriptor_ownership_is_stable_across_out_of_order_characteristics`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/tests/discovery_evidence.rs) covers both orders.
    pub(super) const fn separated_by(
        &self,
        service_start: u16,
        declaration: u16,
    ) -> bool {
        self.service_start == service_start && self.characteristic_handle < declaration && declaration <= self.handle
    }
}

/// A partial characteristic list cannot define its final characteristic's end.
///
/// Returns the inclusive descriptor range after `rows[index]` within `service`.
/// `index` selects the owning characteristic in `rows`.
/// `rows` must preserve declaration order; `complete` permits using the service end
/// for the final row. Returns `None` for missing/mismatched rows, arithmetic limits,
/// empty/reversed bounds, or an incomplete final range. Both the selected and
/// next row must fit their declared service. Performs no discovery itself.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::{Characteristic, Service, Uuid, descriptor_range};
/// let uuid = Uuid {
///     bytes: [0; 16],
///     len: 16,
/// };
/// let service = Service {
///     start: 1,
///     end: 5,
///     uuid,
/// };
/// let owner = Characteristic {
///     service_start: 1,
///     declaration: 2,
///     handle: 3,
///     properties: 2,
///     uuid,
/// };
/// assert_eq!(
///     descriptor_range(service, &[owner], 0, true),
///     Some((4, 5)),
///     "includes service end"
/// );
/// assert_eq!(
///     descriptor_range(service, &[owner], 0, false),
///     None,
///     "unknown final boundary"
/// );
/// ```
#[must_use = "an absent range must not trigger discovery"]
#[inline]
pub fn descriptor_range(
    service: Service,
    rows: &[Characteristic],
    index: usize,
    complete: bool,
) -> Option<(u16, u16)> {
    let row = rows.get(index)?;
    if row.service_start != service.start || !row.fits_service(service.end) {
        return None;
    }
    let end = match rows.get(index.checked_add(1)?) {
        Some(next) if next.service_start == service.start && next.fits_service(service.end) => {
            next.declaration.checked_sub(1)?
        }
        None if complete => service.end,
        Some(_) | None => return None,
    };
    let start = row.handle.checked_add(1)?;
    (start <= end && end <= service.end).then_some((start, end))
}

/// Bounded, partial inventory retained even when enumeration fails or is cancelled.
///
/// # Examples
///
/// ```
/// use dashboard_core::discovery::{Inspection, InspectionItem, Service, Uuid};
///
/// let mut inventory = Inspection::new();
/// let uuid = Uuid {
///     bytes: [0x0A, 0x18, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
///     len: 2,
/// };
/// inventory.accept(InspectionItem::Service(Service {
///     start: 0,
///     end: 3,
///     uuid,
/// }));
/// assert_eq!(inventory.malformed, 1, "handle zero is invalid");
/// assert!(inventory.services.is_empty(), "no partial insertion");
/// ```
pub struct Inspection {
    /// Explicit raw engine collection, absent for standard and identity-only inspections.
    pub collection: collection::Storage,
    /// Explicit identity-trial evidence, absent for ordinary standard-only inspections.
    pub identity: Option<identity::Evidence>,
    /// Admitted, nonoverlapping primary services; at most 24.
    pub services: Vec<Service, 24>,
    /// Admitted nonoverlapping declaration/value pairs; at most 64.
    pub characteristics: Vec<Characteristic, 64>,
    /// Admitted descriptor handles with ownership relationships; at most 128.
    pub descriptors: Vec<Descriptor, 128>,
    /// Latest read outcome for each admitted service/value pair; at most 16.
    pub values: Vec<InfoValue, 16>,
    /// Most recent observed connection metadata; absent before a link exists.
    pub link: Option<LinkInfo>,
    /// Boot-relative inspection start time in milliseconds, absent before an explicit request.
    pub started_at_ms: Option<u64>,
    /// Boot-relative lifecycle end time in milliseconds, absent while unfinished.
    pub ended_at_ms: Option<u64>,
    /// Controller-confirmed HCI disconnect reason, absent without terminal evidence.
    pub disconnect_reason: Option<u8>,
    /// Radio owner acknowledged termination; independent of inventory completeness.
    pub cleanup_complete: bool,
    /// Service, characteristic, descriptor and read completion acknowledgments in enum order.
    pub stages: [bool; 4],
    /// Saturating number of items/producer limits omitted due to capacity.
    pub omitted: u32,
    /// Saturating count of declarations or reads rejected by admission guards.
    pub malformed: u32,
    /// Outer model accepted a clean completion; cleanup status is tracked separately.
    pub complete: bool,
}
impl Default for Inspection {
    /// Returns empty incomplete inventory with no timing or link evidence.
    #[inline]
    fn default() -> Self { Self::new() }
}
impl Inspection {
    /// Returns empty incomplete inventory; all stage/cleanup flags and counters start clear.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::Inspection;
    ///
    /// let pending = Inspection::new();
    /// assert!(pending.services.is_empty(), "no remote evidence yet");
    /// assert!(
    ///     pending.started_at_ms.is_none(),
    ///     "zero is a valid timestamp, not the initial state"
    /// );
    /// ```
    #[must_use = "the returned inventory owns the retained evidence"]
    #[inline]
    pub const fn new() -> Self {
        Self {
            collection: collection::Storage::new(),
            identity: None,
            services: Vec::new(),
            characteristics: Vec::new(),
            descriptors: Vec::new(),
            values: Vec::new(),
            link: None,
            started_at_ms: None,
            ended_at_ms: None,
            disconnect_reason: None,
            cleanup_complete: false,
            stages: [false; 4],
            omitted: 0,
            malformed: 0,
            complete: false,
        }
    }

    /// Clears inventory, optional evidence, timing, counters and completion flags in place.
    /// Runtime navigation uses this instead of constructing a whole replacement inspection;
    /// it performs no I/O and does not acknowledge cleanup of an active connection.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::{Inspection, InspectionItem, InventoryStage};
    ///
    /// let mut inventory = Inspection::new();
    /// inventory.accept(InspectionItem::StageComplete(InventoryStage::Reads));
    /// inventory.clear();
    /// assert_eq!(inventory.stages, [false; 4], "no stale completion on reuse");
    /// assert!(
    ///     !inventory.cleanup_complete,
    ///     "clearing local evidence does not disconnect a link"
    /// );
    /// ```
    #[inline(never)]
    pub fn clear(&mut self) {
        self.collection.clear();
        self.identity = None;
        self.services.clear();
        self.characteristics.clear();
        self.descriptors.clear();
        self.values.clear();
        self.link = None;
        self.started_at_ms = None;
        self.ended_at_ms = None;
        self.disconnect_reason = None;
        self.cleanup_complete = false;
        self.stages = [false; 4];
        self.omitted = 0;
        self.malformed = 0;
        self.complete = false;
    }

    /// Applies `item` to `self`, returning unit. Validates UUID widths, handle ownership,
    /// range overlap, read allowlisting and read-result/failure consistency before insertion.
    /// Rejected structure increments `malformed`; full vectors increment `omitted`;
    /// both saturate. Repeated valid reads replace their prior outcome. Link and stage
    /// events update metadata directly; this method never declares the whole inspection complete.
    /// Fixed-width standard values with unexpected lengths remain evidence; consumers can
    /// mark them using [`info_length_valid`]. The outer model checks request generation.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::{Inspection, InspectionItem, InventoryStage};
    ///
    /// let mut inventory = Inspection::new();
    /// inventory.accept(InspectionItem::StageComplete(InventoryStage::Services));
    /// assert_eq!(
    ///     inventory.stages,
    ///     [true, false, false, false],
    ///     "one acknowledged stage"
    /// );
    /// assert!(!inventory.complete, "the outer owner must finish the probe");
    /// ```
    #[inline]
    pub fn accept(
        &mut self,
        item: InspectionItem,
    ) {
        self.accept_ref(&item);
    }

    /// Admits borrowed `item` under [`Self::accept`]'s unchanged validation and counters.
    /// Copies accepted evidence into resident storage; no reference survives this call.
    /// The outer model still owns generation admission and completion publication.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::discovery::{Inspection, InspectionItem, Service, Uuid};
    ///
    /// let mut inventory = Inspection::new();
    /// let uuid = Uuid {
    ///     bytes: [0, 0x18, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    ///     len: 2,
    /// };
    /// let row = InspectionItem::Service(Service {
    ///     start: 1,
    ///     end: 3,
    ///     uuid,
    /// });
    /// inventory.accept_ref(&row);
    /// inventory.accept_ref(&row);
    /// assert_eq!(
    ///     inventory.services.len(),
    ///     1,
    ///     "duplicate range retained only once"
    /// );
    /// assert_eq!(inventory.malformed, 1, "duplicate service rejected");
    /// ```
    #[inline]
    pub fn accept_ref(
        &mut self,
        item: &InspectionItem,
    ) {
        self.accept_live::<true, true>(item);
    }

    /// Admit `item` under the linked live producer's `IDENTITY` and `COLLECTION` limits.
    /// A forbidden update increments malformed without opening or changing a record.
    /// Stored data uses the versioned decoder independently of these live paths.
    #[inline]
    pub(super) fn accept_live<const IDENTITY: bool, const COLLECTION: bool>(
        &mut self,
        item: &InspectionItem,
    ) {
        let accepted = match *item {
            InspectionItem::Collection(update) => {
                if !IDENTITY || !COLLECTION || !self.accept_collection(&update) {
                    self.malformed = self.malformed.saturating_add(1);
                }
                return;
            }
            InspectionItem::Identity(update) => {
                if !IDENTITY || !self.accept_identity(&update) {
                    self.malformed = self.malformed.saturating_add(1);
                }
                return;
            }
            InspectionItem::Service(service) => {
                if !matches!(service.uuid.len, 2 | 4 | 16)
                    || service.start == 0
                    || service.end < service.start
                    || self
                        .services
                        .iter()
                        .any(|prior| service.start <= prior.end && service.end >= prior.start)
                {
                    self.malformed = self.malformed.saturating_add(1);
                    return;
                }
                self.services.push(service).is_ok()
            }
            InspectionItem::Characteristic(characteristic) => {
                let valid = self.services.iter().any(|service| {
                    service.start == characteristic.service_start && characteristic.fits_service(service.end)
                });
                if !valid
                    || !matches!(characteristic.uuid.len, 2 | 4 | 16)
                    || self.characteristics.iter().any(|prior| characteristic.overlaps(prior.declaration, prior.handle))
                    // Normal inventory finishes characteristics first. Do not let a
                    // late row silently move an already accepted descriptor.
                    || self.descriptors.iter().any(|saved| saved.separated_by(characteristic.service_start, characteristic.declaration))
                {
                    self.malformed = self.malformed.saturating_add(1);
                    return;
                }
                self.characteristics.push(characteristic).is_ok()
            }
            InspectionItem::Value(value) => {
                if !self.admits_value(&value) {
                    self.malformed = self.malformed.saturating_add(1);
                    return;
                }
                if let Some(previous) = self
                    .values
                    .iter_mut()
                    .find(|saved| saved.handle == value.handle && saved.service_start == value.service_start)
                {
                    *previous = value;
                    true
                } else {
                    self.values.push(value).is_ok()
                }
            }
            InspectionItem::Descriptor(descriptor) => {
                if !self.admits_descriptor(&descriptor) {
                    self.malformed = self.malformed.saturating_add(1);
                    return;
                }
                self.descriptors.push(descriptor).is_ok()
            }
            InspectionItem::Link(link) => {
                if !link.mtu_valid() {
                    self.malformed = self.malformed.saturating_add(1);
                    return;
                }
                self.link = Some(link);
                true
            }
            InspectionItem::StageComplete(stage) => {
                match stage {
                    InventoryStage::Services => self.stages[0] = true,
                    InventoryStage::Characteristics => self.stages[1] = true,
                    InventoryStage::Descriptors => self.stages[2] = true,
                    InventoryStage::Reads => self.stages[3] = true,
                }
                true
            }
        };
        if !accepted {
            self.omitted = self.omitted.saturating_add(1);
        }
    }

    /// Return whether `update` started or advanced the existing collection.
    /// A duplicate start must leave the saved authorization time unchanged in
    /// [`evidence_starts_are_ordered_and_bound_to_one_inspection`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/tests/discovery_evidence.rs).
    #[inline]
    fn accept_collection(
        &mut self,
        update: &collection::Update,
    ) -> bool {
        if let collection::Update::Start { at_ms } = *update {
            return self.started_at_ms.is_some_and(|start| at_ms >= start) && self.collection.start(at_ms);
        }
        self.collection
            .as_mut()
            .is_some_and(|evidence| evidence.apply_ref(update))
    }

    /// Return whether `update` has a current attempt and, for vendor reads,
    /// a complete inventory and a unique readable characteristic.
    /// Early and repeated starts are rejected in
    /// [`evidence_starts_are_ordered_and_bound_to_one_inspection`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/tests/discovery_evidence.rs).
    #[inline]
    fn accept_identity(
        &mut self,
        update: &identity::Update,
    ) -> bool {
        if let identity::Update::Start { at_ms } = *update {
            if self.identity.is_some() || self.started_at_ms.is_none_or(|start| at_ms < start) {
                return false;
            }
            self.identity = Some(identity::Evidence::new(at_ms));
            return true;
        }
        if let identity::Update::Vendor(value) = *update
            && (!self.stages.iter().all(|&done| done)
                || !identity::vendor_relationship(&value, &self.services, &self.characteristics))
        {
            return false;
        }
        self.identity
            .as_mut()
            .is_some_and(|evidence| evidence.apply_ref(update))
    }

    /// Return whether `value` has a coherent result and an allowlisted owner.
    /// Two DIS services retain separate protected reads in
    /// [`repeated_dis_instances_retain_separate_handle_values_and_exact_errors`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/tests/discovery_evidence.rs).
    #[inline]
    fn admits_value(
        &self,
        value: &InfoValue,
    ) -> bool {
        usize::from(value.value.len) <= value.value.bytes.len()
            && (value.result == ReadResult::Ok) == value.failure.is_none()
            && self.characteristics.iter().any(|owner| {
                owner.handle == value.handle
                    && owner.service_start == value.service_start
                    && owner.uuid.short() == Some(value.uuid)
                    && self.services.iter().any(|service| {
                        service.start == owner.service_start && may_read(service.uuid, owner.uuid, owner.properties)
                    })
            })
    }

    /// Return whether `descriptor` follows its value inside one service without
    /// crossing another declaration or reusing a handle. Both event orders in
    /// [`descriptor_ownership_is_stable_across_out_of_order_characteristics`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/tests/discovery_evidence.rs)
    /// retain the first valid claim.
    #[inline]
    fn admits_descriptor(
        &self,
        descriptor: &Descriptor,
    ) -> bool {
        if !matches!(descriptor.uuid.len, 2 | 4 | 16) || descriptor.handle <= descriptor.characteristic_handle {
            return false;
        }
        let owner_key = (descriptor.service_start, descriptor.characteristic_handle);
        let owner_exists = self
            .characteristics
            .iter()
            .any(|owner| (owner.service_start, owner.handle) == owner_key);
        owner_exists
            && self
                .services
                .iter()
                .any(|service| service.start == descriptor.service_start && descriptor.handle <= service.end)
            && !self
                .characteristics
                .iter()
                .any(|next| descriptor.separated_by(next.service_start, next.declaration))
            && !self.descriptors.iter().any(|saved| saved.handle == descriptor.handle)
    }
}

impl fmt::Debug for Inspection {
    /// Report GATT counts and cleanup without exposing UUIDs or device data.
    ///
    /// # Errors
    ///
    /// Returns any error writing this summary to `f`.
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("Inspection")
            .field("services_len", &self.services.len())
            .field("characteristics_len", &self.characteristics.len())
            .field("descriptors_len", &self.descriptors.len())
            .field("cleanup_complete", &self.cleanup_complete)
            .finish_non_exhaustive()
    }
}
