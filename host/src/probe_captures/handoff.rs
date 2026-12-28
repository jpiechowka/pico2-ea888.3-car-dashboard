//! Host-only projection of validated evidence for a future connection editor.
//!
//! Hints are not settings, protocol identification, permissions or cached handles.
use dashboard_config::{BleAddressKind, BlePeer};
use dashboard_core::discovery::capture::{DecodedCapture, Record};
use dashboard_core::discovery::{ReadResult, Uuid};
use serde_json::{Value, json};

/// Returns canonical display text for an admitted 16-, 32- or 128-bit Bluetooth `uuid`.
///
/// The two-byte and four-byte aliases of `0xfff1` expand to the same Bluetooth base UUID.
/// See [`uuid_normalization_preserves_original_width_bytes_and_base_aliases`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/probe_handoff.rs).
///
/// # Errors
///
/// Rejects a width outside the capture schema before emitting any hint.
fn canonical(uuid: Uuid) -> Result<String, String> {
    let mut wire = [0xFB, 0x34, 0x9B, 0x5F, 0x80, 0, 0, 0x80, 0, 0x10, 0, 0, 0, 0, 0, 0];
    match uuid.len {
        2 => wire[12..14].copy_from_slice(&uuid.bytes[..2]),
        4 => wire[12..].copy_from_slice(&uuid.bytes[..4]),
        16 => wire = uuid.bytes,
        _ => return Err("invalid captured UUID width".to_owned()),
    }
    wire.reverse();
    Ok(format!(
        "{}-{}-{}-{}-{}",
        super::hex(&wire[..4]),
        super::hex(&wire[4..6]),
        super::hex(&wire[6..8]),
        super::hex(&wire[8..10]),
        super::hex(&wire[10..])
    ))
}

/// Return both the original wire-order bytes and canonical display text for `uuid`.
///
/// The two-byte alias keeps wire hex `f1ff` even though its display UUID begins with `0000fff1`.
/// See [`uuid_normalization_preserves_original_width_bytes_and_base_aliases`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/probe_handoff.rs).
///
/// # Errors
///
/// Rejects a width outside the capture schema.
pub(super) fn uuid(uuid: Uuid) -> Result<Value, String> {
    let wire = uuid
        .bytes
        .get(..usize::from(uuid.len))
        .ok_or("invalid captured UUID width")?;
    Ok(json!({"wire_hex":super::hex(wire), "width_bytes":uuid.len,
        "assigned_u16":uuid.short(),"canonical":canonical(uuid)?}))
}

/// Returns all eight GATT characteristic-property booleans from `bits`; advertised properties prove no access rights.
///
/// Bit `0x04` advertises a write command, while `0x08` advertises a write request.
/// See [`properties_keep_write_request_command_notify_and_indicate_distinct`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/probe_handoff.rs).
pub(super) fn properties(bits: u8) -> Value {
    json!({
        "broadcast":bits & 0x01 != 0,
        "read":bits & 0x02 != 0,
        "write_without_response":bits & 0x04 != 0,
        "write_request":bits & 0x08 != 0,
        "notify":bits & 0x10 != 0,
        "indicate":bits & 0x20 != 0,
        "authenticated_signed_writes":bits & 0x40 != 0,
        "extended_properties":bits & 0x80 != 0,
    })
}

/// Returns disabled, evidence-only connection hints from validated `view`, preserving original record indexes.
///
/// Uses shared address admission and UUID-pair uniqueness; saved handles remain explicitly nonreusable.
/// Scope and unobserved categories cover standard advertisement/GATT hints only;
/// independent INFO/CoC evidence is referenced at the separate `ngm_identity` export path.
///
/// Two aliases of service `0xfff0` leave all three exported endpoints ambiguous.
/// See [`duplicate_services_and_characteristics_are_never_silently_selected`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/probe_handoff.rs).
///
/// # Errors
///
/// Rejects invalid UUIDs and orphaned characteristics before producing endpoint hints.
pub(super) fn connection(view: &DecodedCapture<'_>) -> Result<Value, String> {
    let metadata = view.metadata();
    let kind = if !metadata.peer.random {
        Some(BleAddressKind::Public)
    } else if metadata.peer.address[0] >> 6_u8 == 3 {
        Some(BleAddressKind::RandomStatic)
    } else {
        None
    };
    // Share actual Studio/firmware admission. A static address is still only an
    // observation, and can change after a peer power cycle.
    let peer = kind
        .map(|accepted| {
            BlePeer {
                address: metadata.peer.address,
                kind: accepted,
            }
        })
        .filter(|candidate| candidate.valid(true));
    let blocker = if peer.is_some() {
        None
    } else if kind.is_none() {
        Some("random_address_not_supported")
    } else {
        Some("invalid_dashboard_address")
    };
    // Indexes refer to the original JSON records, including duplicate UUIDs.
    // At most 24 services, 64 characteristics, 128 descriptors and 16 reads.
    let mut services = Vec::new();
    let mut characteristics = Vec::new();
    let mut hashes = Vec::new();
    for (index, record) in view.records().enumerate() {
        match record {
            Record::Service(service) => services.push((index, service.start, canonical(service.uuid)?)),
            Record::Characteristic(characteristic) => {
                characteristics.push((index, characteristic, canonical(characteristic.uuid)?));
            }
            Record::Value(read) => {
                if read.uuid == 0x2B2A && read.result == ReadResult::Ok && read.length_valid() && !read.truncated {
                    hashes.push(index);
                }
            }
            Record::Collection(_) | Record::CollectionEnvelope(_) | Record::Descriptor(_) => {}
        }
    }
    let mut endpoints = Vec::with_capacity(characteristics.len());
    for (index, characteristic, key) in characteristics.iter().map(|item| (item.0, item.1, &item.2)) {
        let parent = services
            .iter()
            .find(|service| service.1 == characteristic.service_start)
            .ok_or("missing characteristic parent service")?;
        let unique = services.iter().filter(|service| service.2 == parent.2).count() == 1
            && characteristics
                .iter()
                .filter(|entry| entry.1.service_start == characteristic.service_start && &entry.2 == key)
                .count()
                == 1;
        let cccds: Vec<_> = view
            .records()
            .enumerate()
            .filter_map(|(record_index, record)| {
                let Record::Descriptor(descriptor) = record else {
                    return None;
                };
                let parent_handle = descriptor.characteristic_handle;
                (descriptor.service_start == characteristic.service_start
                    && parent_handle == characteristic.handle
                    && descriptor.uuid.short() == Some(0x2902))
                .then_some(record_index)
            })
            .collect();
        let subscription = if characteristic.properties & 0x30 == 0 {
            "not_advertised"
        } else {
            match cccds.len() {
                0 => "cccd_not_observed",
                1 => "cccd_observed",
                _ => "multiple_cccd_observed",
            }
        };
        endpoints.push(
            json!({"service_record_index":parent.0,"characteristic_record_index":index,
            "service_uuid":parent.2,"characteristic_uuid":key,
            "uuid_pair_unique_in_capture":unique,"cccd_record_indices":cccds,
            "subscription_evidence":subscription}),
        );
    }
    Ok(
        json!({"version":1_u8,"status":"evidence_only","enabled":false,"profile":null,
        "observation_scope":"standard_advertisement_and_gatt_hints_only",
        "independent_identity_evidence_path":"ngm_identity",
        "address_candidate":peer,"address_blocker":blocker,
        "inventory_complete":metadata.gatt_requested && metadata.stages[..3].iter().all(|complete| *complete)
            && metadata.omitted == 0 && metadata.malformed == 0,
        "saved_handles_reusable":false,"endpoints":endpoints,
        "database_hash_read_record_indices":hashes,
        "unobserved":["application_protocol","application_authentication","l2cap_spsm_and_channel_limits",
            "vendor_write_acceptance","notification_payloads"],
        "review_required":"Identify a supported protocol, verify peer identity, rediscover live endpoints and validate security before use; never enable from UUID/name matches alone."}),
    )
}
