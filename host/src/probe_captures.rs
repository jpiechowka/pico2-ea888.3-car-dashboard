//! Read-only capture export, source assessment and disabled Studio handoff hints, separate from hardware discovery.
//!
//! # Examples
//!
//! Preserve raw wire order for diagnostics even when a short prefix cannot decode.
//!
//! ```
//! use dashboard_host_validation::probe_captures::{decode_json, hex};
//!
//! let prefix = [0x02, 0x01, 0x06];
//! assert_eq!(hex(&prefix), "020106", "keep leading zeroes");
//! assert!(decode_json(&prefix).is_err(), "a packet is not a capture");
//! ```
/// Derived termination policy kept separate from historical capture flags.
mod assessment;
/// Separate offline raw engine collection evidence; legacy exports remain unchanged.
mod collection;
/// Disabled connection hints derived from validated inventory and shared address rules.
mod handoff;
/// Content identity and portable names preserving raw observed-name provenance.
mod identity;
/// Offline projection of bounded INFO-only evidence, independent of capture naming.
mod ngm;

use core::fmt::{self, Debug, Formatter};
use core::str::from_utf8;
use core::time::Duration;
use std::io::{ErrorKind, Read, Write};
use std::path::Path;
use std::time::Instant;

use dashboard_core::discovery::capture::{self, PacketEvidence, Record};
use dashboard_core::discovery::capture_wire::{FrameHeader, FrameKind, HEADER_BYTES, Request};
use dashboard_core::discovery::{FailureReason, Fault};
use serde_json::{Value, json};
use serialport::{SerialPortInfo, SerialPortType};

use self::handoff::uuid;

/// One admitted framed USB response, excluding the terminating End frame.
///
/// # Examples
///
/// ```
/// use dashboard_host_validation::discovery::capture_wire::{FrameHeader, FrameKind, FrameStatus};
/// use dashboard_host_validation::probe_captures::Reply;
///
/// let empty = Reply {
///     header: FrameHeader {
///         kind: FrameKind::ListEntry,
///         status: FrameStatus::Empty,
///         slot: Some(0),
///         generation: 0,
///         length: 0,
///         payload_crc: 0,
///     },
///     payload: Vec::new(),
/// };
/// assert_eq!(
///     empty.header.validate_payload(&empty.payload),
///     Ok(()),
///     "empty entry is valid"
/// );
/// ```
pub struct Reply {
    /// Validated kind, slot, generation, length and CRC envelope.
    pub header: FrameHeader,
    /// Owned payload whose length/CRC match the header; captures also passed schema decoding.
    pub payload: Vec<u8>,
}
impl Debug for Reply {
    /// Summarize framing without dumping peer identifiers or capture bytes.
    ///
    /// A three-byte reply reports `payload_len: 3` and the header without the payload.
    /// See [`capture_debug_summaries_expose_lengths_without_private_fields`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/src/probe_captures.rs).
    ///
    /// # Errors
    ///
    /// Returns any error writing the summary to `f`.
    #[inline]
    fn fmt(
        &self,
        f: &mut Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("Reply")
            .field("header", &self.header)
            .field("payload_len", &self.payload.len())
            .finish()
    }
}
/// Fills `bytes` from `io` before absolute `deadline`, retrying interrupted/timeout/would-block reads.
///
/// Returns Err for expiry, EOF or other I/O failure; a prefix may already have been overwritten.
/// Individual reads must have finite timeouts because the deadline is checked only between calls.
///
/// Single-byte reads still reconstruct four empty directory entries followed by End.
/// See [`list_requires_four_unique_slots_and_end_with_fragmented_io`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/probe_capture_export.rs).
///
/// # Errors
///
/// Expired deadlines, EOF and I/O contract violations may leave partial input in the destination.
fn read_exact<Stream>(
    io: &mut Stream,
    mut bytes: &mut [u8],
    deadline: Instant,
) -> Result<(), String>
where
    Stream: Read + ?Sized,
{
    while !bytes.is_empty() {
        if Instant::now() >= deadline {
            return Err("capture transaction timed out".into());
        }
        match io.read(bytes) {
            Ok(0) => return Err("capture stream ended early".into()),
            Ok(count) => bytes = bytes.get_mut(count..).ok_or("invalid capture read count")?,
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::Interrupted | ErrorKind::TimedOut | ErrorKind::WouldBlock
                ) => {}
            Err(error) => return Err(format!("capture read failed: {error}")),
        }
    }
    Ok(())
}
/// The caller must configure finite individual I/O timeouts. This deadline bounds
/// partial-progress streams too; no flushing call can wait for a non-reading peer.
///
/// Sends `request` over `io` within total `timeout`, then returns four unique List replies or one Get reply.
/// Requires a valid End frame and validates every header/payload plus capture schema for Get.
/// Returns descriptive errors on bounds, I/O, remote rejection, framing or sequencing failures;
/// command bytes may already have been sent and partial responses consumed. Does not flush or resynchronize.
///
/// # Errors
///
/// Rejects invalid slots, timeout, malformed framing, schema or response order and remote failures.
///
/// # Examples
///
/// ```
/// use core::time::Duration;
/// use std::io::Cursor;
///
/// use dashboard_host_validation::discovery::capture_wire::Request;
/// use dashboard_host_validation::probe_captures::exchange;
/// let mut stream = Cursor::new(Vec::new());
/// let result = exchange(&mut stream, Request::Get(4), Duration::from_secs(1));
/// assert_eq!(
///     result.map(|replies| replies.len()),
///     Err("slot must be 1..4".to_owned()),
///     "out-of-range slot"
/// );
/// assert!(stream.into_inner().is_empty(), "rejected before writing");
/// ```
#[inline]
pub fn exchange<Stream>(
    io: &mut Stream,
    request: Request,
    timeout: Duration,
) -> Result<Vec<Reply>, String>
where
    Stream: Read + Write + ?Sized,
{
    let deadline = Instant::now().checked_add(timeout).ok_or("invalid timeout")?;
    let command = match request {
        Request::List => "BLECAP LIST\n".to_owned(),
        Request::Get(slot) if slot < 4 => format!("BLECAP GET {}\n", u16::from(slot) + 1),
        Request::Get(_) => return Err("slot must be 1..4".into()),
    };
    let mut pending = command.as_bytes();
    while !pending.is_empty() {
        if Instant::now() >= deadline {
            return Err("capture command timed out".into());
        }
        match io.write(pending) {
            Ok(0) => return Err("capture command write stopped".into()),
            Ok(count) => pending = pending.get(count..).ok_or("invalid capture write count")?,
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::Interrupted | ErrorKind::TimedOut | ErrorKind::WouldBlock
                ) => {}
            Err(error) => return Err(format!("capture write failed: {error}")),
        }
    }
    let mut replies = Vec::with_capacity(4);
    let mut seen = 0_u8;
    let limit: usize = if request == Request::List { 5 } else { 2 };
    let mut remote_error = None;
    for _ in 0..limit {
        let mut bytes = [0; HEADER_BYTES];
        read_exact(io, &mut bytes, deadline)?;
        let header = FrameHeader::decode(&bytes).map_err(|error| format!("invalid frame header: {error:?}"))?;
        let mut payload = vec![0; usize::from(header.length)];
        read_exact(io, &mut payload, deadline)?;
        header
            .validate_payload(&payload)
            .map_err(|error| format!("invalid frame payload: {error:?}"))?;
        if header.kind == FrameKind::End {
            if let Some(error) = remote_error {
                return Err(error);
            }
            if (request == Request::List && seen == 15) || (matches!(request, Request::Get(_)) && replies.len() == 1) {
                return Ok(replies);
            }
            return Err("incomplete capture response before End".into());
        }
        if remote_error.is_some() {
            return Err("unexpected frame after error".into());
        }
        if header.kind == FrameKind::Error {
            if !replies.is_empty() || header.slot.is_some_and(|slot| request != Request::Get(slot)) {
                return Err("error frame has unexpected slot or position".into());
            }
            remote_error = Some(format!("probe reported {:?}", header.status));
            continue;
        }
        match request {
            Request::List => {
                if header.kind != FrameKind::ListEntry {
                    return Err("expected slot list entry".into());
                }
                let slot = header.slot.ok_or("missing list slot")?;
                if seen & (1 << slot) != 0 {
                    return Err("duplicate list slot".into());
                }
                seen |= 1 << slot;
            }
            Request::Get(slot) => {
                if header.kind != FrameKind::Capture || header.slot != Some(slot) || !replies.is_empty() {
                    return Err("unexpected capture slot or sequence".into());
                }
                // A GET response owns the original bytes. Admission validates the
                // entire schema here without retaining a second decoded copy.
                if let Err(error) = capture::decode(&payload) {
                    return Err(format!("capture schema rejected: {error:?}"));
                }
            }
        }
        replies.push(Reply { header, payload });
    }
    Err("missing End frame".into())
}

/// Returns two lowercase hexadecimal characters per input byte in `bytes`, preserving byte order.
///
/// # Examples
///
/// ```
/// use dashboard_host_validation::probe_captures::hex;
/// assert_eq!(
///     hex(&[0x0A, 0x18]),
///     "0a18",
///     "retain leading zero and wire order"
/// );
/// ```
#[must_use = "the encoded text is the result"]
#[inline]
pub fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .flat_map(|byte| [byte >> 4_u8, byte & 15])
        .map(|nibble| {
            let digit = if nibble < 10 {
                b'0'.saturating_add(nibble)
            } else {
                b'a'.saturating_add(nibble.saturating_sub(10))
            };
            char::from(digit)
        })
        .collect()
}
/// Returns JSON null for absent `reason`, otherwise its category and optional raw HCI/ATT/hardware byte.
///
/// A protected ATT read retains raw failure code 5 in the exported record.
/// See [`structured_export_includes_every_gatt_row_raw_status_link_and_cleanup`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/probe_capture_export.rs).
fn reason(reason: Option<FailureReason>) -> Value {
    reason.map_or(Value::Null, |failure| {
        json!({"kind":format!("{failure:?}").split('(').next().unwrap_or("Unknown"),"raw_code":failure.code()})
    })
}
/// Returns raw hex, truncation and optional boot-time/RSSI/kind observation from packet evidence `packet_data`.
///
/// An advertising flags field retains its exact wire bytes as `020106`.
/// See [`json_contains_raw_selected_peer_packet_and_truthful_boot_relative_identity`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/probe_capture_export.rs).
fn packet(packet_data: &PacketEvidence) -> Value {
    json!({"raw_hex":hex(packet_data.bytes()),"truncated":packet_data.truncated(),"observation":packet_data.observation().map(|observation|json!({"at_boot_ms":observation.at_ms,"rssi_dbm":observation.rssi,"kind":format!("{:?}",observation.kind)}))})
}

/// Returns a structured evidence export for fully validated capture `bytes`, or a schema error string.
///
/// Preserves frozen/raw observations; derived identity and disabled connection hints establish no authenticity.
///
/// # Errors
///
/// Returns the capture admission error for malformed or unsupported evidence.
///
/// # Examples
///
/// ```
/// use dashboard_host_validation::probe_captures::decode_json;
/// assert_eq!(
///     decode_json(&[]),
///     Err("capture schema rejected: Truncated".to_owned()),
///     "no fabricated evidence"
/// );
/// ```
#[inline]
pub fn decode_json(bytes: &[u8]) -> Result<Value, String> { decode_export(bytes).map(|(value, _)| value) }

/// Returns JSON and artifact identity from validated capture `bytes`, hashing the entire binary.
///
/// Schema failures return Err before projection; raw metadata is retained alongside explicitly derived assessments.
///
/// The export uses a full binary digest for identity and only its first 16 digits in the filename.
/// See [`name_address_and_full_content_id_are_derived_from_validated_bytes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/probe_capture_identity.rs).
///
/// # Errors
///
/// Schema errors and inconsistent UUID or record relationships prevent publication.
fn decode_export(bytes: &[u8]) -> Result<(Value, PublishedCapture), String> {
    let view = capture::decode(bytes).map_err(|error| format!("capture schema rejected: {error:?}"))?;
    let digest = hex(&sha2_const_stable::Sha256::new().update(bytes).finalize());
    let (identity, publication) = identity::derive(&view.view(), &digest);
    let metadata = view.metadata();
    let mut records = Vec::new();
    for record in view.records() {
        records.push(match record {
        Record::Collection(_)|Record::CollectionEnvelope(_)=>continue,
        Record::Service(item)=>json!({"type":"service","start_handle":item.start,"end_handle":item.end,"uuid":uuid(item.uuid)?}),
        Record::Characteristic(item)=>json!({"type":"characteristic","service_start_handle":item.service_start,"declaration_handle":item.declaration,"value_handle":item.handle,"properties":item.properties,"property_flags":handoff::properties(item.properties),"uuid":uuid(item.uuid)?}),
        Record::Descriptor(item)=>json!({"type":"descriptor","service_start_handle":item.service_start,"characteristic_value_handle":item.characteristic_handle,"handle":item.handle,"uuid":uuid(item.uuid)?}),
        Record::Value(item)=>json!({"type":"standard_read","service_start_handle":item.service_start,"handle":item.handle,"uuid_u16":item.uuid,"result":format!("{:?}",item.result),"failure":reason(item.failure),"elapsed_ms":item.elapsed_ms,"raw_hex":hex(item.bytes),"utf8":from_utf8(item.bytes).ok(),"truncated":item.truncated,"standard_length_valid":item.length_valid()})
    });
    }
    let mut value = json!({"format":"BLECAP01","schema":metadata.schema_version,"export_schema":1_u8,
        "binary":{"byte_length":bytes.len(),"sha256":digest},
        "connection_handoff":handoff::connection(&view)?,
        "policy":"manual-selected-peer-no-pairing-standard-read-allowlist-v1","time_basis":"device boot monotonic milliseconds; no UTC recorded","captured_at_boot_ms":metadata.captured_at_ms,
        "build":{"source_digest_hex":hex(&metadata.build.source_digest),"source_identity_available":metadata.build.source_identity_available,"profile":format!("{:?}",metadata.build.profile),"cpu_hz":metadata.build.cpu_hz,"spi_hz":metadata.build.spi_hz,"radio_gspi_hz":metadata.radio_bus_hz},
        "led_latch":metadata.fault_latch.map(|details|json!({"scope":"global since recovery; first is atomic recording order, not proven root cause","mask":details.bits(),"first":details.first().map(Fault::label),"sources":Fault::ALL.into_iter().filter(|failure|details.contains(*failure)).map(Fault::label).collect::<Vec<_>>()})),
        "revision":metadata.revision,"gatt_requested":metadata.gatt_requested,"phase":format!("{:?}",metadata.phase),"error":format!("{:?}",metadata.error),
        "peer":{"address_display_hex":hex(&metadata.peer.address),"address_display":metadata.peer.to_string().as_str(),"random":metadata.peer.random,"address_kind":metadata.peer.kind_label(),"first_seen_boot_ms":metadata.first_seen_ms,"last_seen_boot_ms":metadata.last_seen_ms,"reports":metadata.reports,"rssi_dbm":metadata.rssi},
        "advertisement":packet(&metadata.advertisement),"scan_response":packet(&metadata.response),
        "link":metadata.link.map(|details|json!({"connected_at_boot_ms":details.connected_at_ms,"connect_elapsed_ms":details.connect_elapsed_ms,"interval_us":details.interval_us,"latency":details.latency,"supervision_timeout_us":details.supervision_timeout_us,"att_mtu":details.att_mtu})),
        "inspection":{"termination_assessment":assessment::termination(metadata),"started_at_boot_ms":metadata.started_at_ms,"ended_at_boot_ms":metadata.ended_at_ms,"disconnect_reason":metadata.disconnect_reason,"cleanup_complete":metadata.cleanup_complete,"stages_complete":{"services":metadata.stages[0],"characteristics":metadata.stages[1],"descriptors":metadata.stages[2],"reads":metadata.stages[3]},"omitted":metadata.omitted,"malformed":metadata.malformed,"complete":metadata.complete,
          "failure":metadata.failure.map(|failure|json!({"stage":format!("{:?}",failure.stage),"reason":reason(Some(failure.reason)),"range":failure.range,"last_accepted":failure.last_accepted,"rejected":failure.rejected.map(|rejected|json!({"declaration_handle":rejected.handle(),"value_handle":rejected.value_handle(),"length":rejected.length(),"raw_prefix_hex":hex(rejected.bytes()),"prefix_truncated":usize::from(rejected.length())>rejected.bytes().len()})),"elapsed_ms":failure.elapsed_ms})),"failure_context":{"local_error":reason(metadata.failure_context.local_error),"disconnect_reason":metadata.failure_context.disconnect_reason}},
        "global_scan":{"attribution":"global counters; not proven to belong to selected peer","dropped_reports":metadata.dropped_reports,"malformed_reports":metadata.malformed_reports,"catalog_overflow_reports":metadata.catalog_overflow_reports,"total_errors":metadata.scan_diagnostics.total,"invalid_size":metadata.scan_diagnostics.invalid_size,"invalid_value":metadata.scan_diagnostics.invalid_value,"last_error":metadata.scan_diagnostics.last.map(|scan|json!({"kind":format!("{:?}",scan.kind),"revision":scan.revision,"index":scan.index,"total_reports":scan.total_reports,"report_bytes":scan.report_bytes,"remaining_bytes":scan.remaining_bytes,"declared_data_len":scan.declared_data_len,"at_boot_ms":scan.at_ms}))},
        "record_counts":{"services":view.counts()[0],"characteristics":view.counts()[1],"descriptors":view.counts()[2],"reads":view.counts()[3]},"records":records,
        "limits":"Inventory and standard reads do not establish proprietary authentication, L2CAP PSM acceptance, application commands, ECU support or vehicle data."});
    let object = value.as_object_mut().ok_or("expected capture metadata object")?;
    object.extend([("identity".to_owned(), identity)]);
    object.extend([("identity_tool_mode".to_owned(), json!(metadata.identity_mode))]);
    object.extend([("ngm_identity".to_owned(), ngm::project(metadata.identity.as_ref()))]);
    if metadata.collection.is_some() {
        object.extend([("collection".to_owned(), collection::project(&view.view()))]);
        object
            .get_mut("record_counts")
            .and_then(Value::as_object_mut)
            .ok_or("missing record counts")?
            .extend([("collection_rows".to_owned(), json!(metadata.collection_row_count))]);
    }
    if metadata.identity_mode == Some(true) {
        object.extend([("policy".to_owned(), json!(ngm::POLICY))]);
    }
    if metadata.collection.is_some() {
        object.extend([("tool_mode".to_owned(), json!("ngm-collector"))]);
        object.extend([(
            "policy".to_owned(),
            json!("explicit-fixed-engine-single-DID-raw-collection-v1"),
        )]);
        object.extend([(
            "limits".to_owned(),
            json!(
                "The adapter INFO subsection is adapter-only. Collection contains active diagnostic request evidence \
                 and optional unqualified family interpretations; no live measurement, exact ECU support or \
                 adapter-autonomous behavior is established."
            ),
        )]);
    }
    object.extend([("cached_name".to_owned(), metadata.cached_name.map_or(Value::Null,|observed|json!({"source":observed.source.label(),"raw_hex":hex(observed.data.as_slice()),"utf8":from_utf8(observed.data.as_slice()).ok(),"complete":observed.complete,"truncated":observed.data.truncated,"observed_at_boot_ms":observed.at_ms})))]);
    object.extend([("boot".to_owned(), metadata.boot.map_or(Value::Null,|boot|json!({"raw_watchdog_reason":boot.raw_reason,"rom_boot_type":boot.boot_type,"classification":boot.label(),"watchdog_fault":boot.watchdog_fault(),"previous":boot.previous.map(|packet_data|json!({"stage_code":packet_data.stage.code(),"stage":packet_data.stage.label(),"observed_at_previous_boot_ms":packet_data.elapsed_ms})),"scope":"Last retained observation, not proven reset cause or exact reset time. Power removal may erase it; producer image unknown."})))]);
    Ok((value, publication))
}

/// Returns a flattened human-readable report of `value`, prefixed with byte-order and evidence limitations.
///
/// JSON formatting escapes scalar strings; this projection does not itself validate an arbitrary input value.
///
/// # Examples
///
/// ```
/// use dashboard_host_validation::probe_captures::text_report;
/// let report = text_report(&serde_json::json!({"entries": [true, null]}));
/// assert!(report.ends_with("entries[0]: true\nentries[1]: null\n"), "index order and unavailable values");
/// ```
#[must_use = "the returned report has not been written"]
#[inline]
pub fn text_report(value: &Value) -> String {
    /// Append scalar lines from `node` under `path` to `out`, preserving array indexes.
    fn flatten(
        path: &str,
        node: &Value,
        out: &mut String,
    ) {
        if let Some(fields) = node.as_object() {
            for (key, child) in fields {
                let child_path = if path.is_empty() {
                    key.clone()
                } else {
                    format!("{path}.{key}")
                };
                flatten(&child_path, child, out);
            }
        } else if let Some(list) = node.as_array().filter(|list| !list.is_empty()) {
            for (index, child) in list.iter().enumerate() {
                flatten(&format!("{path}[{index}]"), child, out);
            }
        } else {
            out.push_str(path);
            out.push_str(": ");
            out.push_str(&node.to_string());
            out.push('\n');
        }
    }
    let mut out = String::from(
        "BLE probe capture: validated offline evidence\nRaw payload and UUID bytes use Bluetooth wire order; peer \
         addresses use display order. Canonical UUID text uses expanded display order.\nHexadecimal byte fields are \
         lowercase. Connection hints require review and live rediscovery.\n\n",
    );
    flatten("", value, &mut out);
    out
}

/// Content-derived artifact labels for a successfully decoded or published capture.
///
/// # Examples
///
/// ```
/// use dashboard_host_validation::probe_captures::PublishedCapture;
/// let publication = PublishedCapture {
///     file_stem: "synthetic-peer".into(),
///     capture_id: "synthetic-id".into(),
/// };
/// let summary = format!("{publication:?}");
/// assert!(
///     !summary.contains(&publication.file_stem),
///     "omit the basename"
/// );
/// assert!(
///     !summary.contains(&publication.capture_id),
///     "omit the capture ID"
/// );
/// assert!(!summary.contains("synthetic"), "omit the shared prefix");
/// ```
pub struct PublishedCapture {
    /// Portable ASCII basename shared by binary, JSON and text artifacts, without an extension.
    pub file_stem: String,
    /// Full SHA256 content identity prefixed by `sha256:`, not a device-authenticity claim.
    pub capture_id: String,
}

impl Debug for PublishedCapture {
    /// Keep filenames, device addresses and stable capture identifiers out of logs.
    ///
    /// A 14-byte stem and 12-byte ID appear only as their lengths.
    /// See [`capture_debug_summaries_expose_lengths_without_private_fields`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/src/probe_captures.rs).
    ///
    /// # Errors
    ///
    /// Returns any error writing the summary to `f`.
    #[inline]
    fn fmt(
        &self,
        f: &mut Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("PublishedCapture")
            .field("file_stem_len", &self.file_stem.len())
            .field("capture_id_len", &self.capture_id.len())
            .finish()
    }
}

/// A fresh directory and `create_new` files prevent overwrites.
///
/// COMPLETE is created
/// only after every artifact is synced; marker write/sync failure still returns an
/// error.
///
/// A marker alone does not prove durability against storage or power failure.
///
/// Slot/generation are either both known and valid, or both absent for offline decode.
/// Publishes validated `bytes` under new `directory`; `slot` is zero-based 0..=3 and `generation` nonzero.
/// Returns content-derived artifact labels, or admission/filesystem errors. Parent directory must exist.
/// Errors after directory creation retain partial output for inspection; no existing files are overwritten.
///
/// # Errors
///
/// Returns errors for envelope, decoding or filesystem failures. Existing directories are never reused.
///
/// # Examples
///
/// ```
/// use std::path::Path;
///
/// use dashboard_host_validation::probe_captures::publish;
/// let rejected = publish(Path::new("."), &[], Some(0), None);
/// assert_eq!(
///     rejected.map(|capture| capture.file_stem),
///     Err(
///         "invalid export envelope: expected slot 0..3 and nonzero generation, or neither"
///             .to_owned()
///     ),
///     "no partial envelope"
/// );
/// ```
#[inline]
pub fn publish(
    directory: &Path,
    bytes: &[u8],
    slot: Option<u8>,
    generation: Option<u64>,
) -> Result<PublishedCapture, String> {
    use std::fs::{DirBuilder, OpenOptions};
    if !matches!((slot, generation), (None, None) | (Some(0..=3), Some(1..))) {
        return Err("invalid export envelope: expected slot 0..3 and nonzero generation, or neither".into());
    }
    let (mut value, publication) = decode_export(bytes)?;
    let binary_name = format!("{}.blecap", publication.file_stem);
    let json_name = format!("{}.json", publication.file_stem);
    let text_name = format!("{}.txt", publication.file_stem);
    value.as_object_mut().ok_or("missing capture export object")?.extend([(
        "export".to_owned(),
        json!({"slot":slot.map(|number|u16::from(number)+1),"generation":generation,
        "artifacts":{"binary":binary_name,"json":json_name,"text":text_name}}),
    )]);
    let json = serde_json::to_vec_pretty(&value).map_err(|error| error.to_string())?;
    let text = text_report(&value);
    DirBuilder::new()
        .recursive(false)
        .create(directory)
        .map_err(|error| format!("create new output directory {}: {error}", directory.display()))?;
    for (name, data) in [
        (binary_name.as_str(), bytes),
        (json_name.as_str(), json.as_slice()),
        (text_name.as_str(), text.as_bytes()),
    ] {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(directory.join(name))
            .map_err(|error| {
                format!(
                    "create {name}; partial output remains in {}: {error}",
                    directory.display()
                )
            })?;
        file.write_all(data).and_then(|()| file.sync_all()).map_err(|error| {
            format!(
                "write/sync {name}; partial output remains in {}: {error}",
                directory.display()
            )
        })?;
    }
    let mut complete = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(directory.join("COMPLETE"))
        .map_err(|error| format!("create COMPLETE in {}: {error}", directory.display()))?;
    complete
        .write_all(b"Validated binary, JSON and text export complete.\n")
        .and_then(|()| complete.sync_all())
        .map_err(|error| format!("write/sync COMPLETE in {}: {error}", directory.display()))?;
    Ok(publication)
}

/// Raspberry Pi USB vendor identifier used by the capture firmware descriptor.
pub const USB_VID: u16 = 0x2E8A;
/// Capture firmware's USB product identifier; VID/PID alone is only a candidate match.
pub const USB_PID: u16 = 0x0009;
/// Standard probe product identity accepted for automatic unique selection.
pub const USB_PRODUCT: &str = "Pico BLE Probe Captures";
/// Separate INFO-only tool product identity accepted for automatic unique selection.
pub const NGM_USB_PRODUCT: &str = "Pico NGM Identity Captures";
/// Separately confirmed fixed-read collector product accepted for automatic unique selection.
pub const COLLECTOR_USB_PRODUCT: &str = "Pico NGM Collector Captures";
/// Returns whether enumerated `port` is USB with the capture VID/PID, without opening it.
///
/// # Examples
///
/// ```
/// use dashboard_host_validation::probe_captures::is_candidate;
/// use serialport::{SerialPortInfo, SerialPortType};
/// let unknown = SerialPortInfo {
///     port_name: "COM1".into(),
///     port_type: SerialPortType::Unknown,
/// };
/// assert!(!is_candidate(&unknown), "USB metadata is required");
/// ```
#[must_use = "only a candidate may be selected"]
#[inline]
pub const fn is_candidate(port: &SerialPortInfo) -> bool {
    matches!(&port.port_type,SerialPortType::UsbPort(usb)if usb.vid==USB_VID&&usb.pid==USB_PID)
}
/// Returns whether `product` is an exact tool name or its Windows friendly name
/// ending in the same enumerated `port_name`. Arbitrary suffixes never qualify.
///
/// serialport's Windows backend obtains this field from `SPDRP_FRIENDLYNAME`.
///
/// For COM7, a collector label ending in `(COM7)` qualifies and one ending in `(COM8)` fails.
/// See [`collector_product_is_automatically_selected_without_accepting_lookalikes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/probe_capture_export.rs).
fn matches_product(
    product: &str,
    port_name: &str,
) -> bool {
    [USB_PRODUCT, NGM_USB_PRODUCT, COLLECTOR_USB_PRODUCT]
        .into_iter()
        .any(|base| {
            product == base
                || product.strip_prefix(base).is_some_and(|suffix| {
                    suffix.strip_prefix(" (").and_then(|rest| rest.strip_suffix(')')) == Some(port_name)
                })
        })
}
/// Returns an enumerated capture port name from `ports` without opening hardware.
/// `explicit` must exactly match a VID/PID candidate; None additionally requires a unique matching product string.
///
/// Accepts exact tool products and Windows friendly names suffixed by the same port name.
/// Returns Err for missing, noncandidate or ambiguous selection; generic OS product labels require explicit choice.
///
/// # Errors
///
/// Fails when no matching device exists or automatic selection would be ambiguous.
///
/// # Examples
///
/// ```
/// use dashboard_host_validation::probe_captures::select_port;
/// assert_eq!(
///     select_port(&[], None),
///     Err(
///         "no uniquely identified capture product; run ports and pass --port COMx explicitly"
///             .to_owned()
///     ),
///     "no fallback port"
/// );
/// ```
#[inline]
pub fn select_port(
    ports: &[SerialPortInfo],
    explicit: Option<&str>,
) -> Result<String, String> {
    if let Some(name) = explicit {
        return ports
            .iter()
            .find(|candidate| candidate.port_name == name && is_candidate(candidate))
            .map(|candidate| candidate.port_name.clone())
            .ok_or_else(|| {
                format!("{name} is not an enumerated {USB_VID:04X}:{USB_PID:04X} capture candidate; run ports")
            });
    }
    let mut matching = ports.iter().filter(|candidate| {
        is_candidate(candidate)
            && matches!(&candidate.port_type,SerialPortType::UsbPort(usb)
        if usb.product.as_deref().is_some_and(|product| matches_product(product, &candidate.port_name)))
    });
    let port = matching
        .next()
        .ok_or("no uniquely identified capture product; run ports and pass --port COMx explicitly")?;
    if matching.next().is_some() {
        return Err("multiple capture devices; choose --port COMx explicitly".into());
    }
    Ok(port.port_name.clone())
}

#[cfg(test)]
mod tests {
    //! Offline formatting checks for the two capture export summaries.
    use dashboard_core::discovery::capture_wire::{FrameHeader, FrameKind, FrameStatus};

    use super::{PublishedCapture, Reply};

    /// Checks that logs expose framing and lengths while retaining the payload and identity only in memory.
    ///
    /// # Errors
    /// Returns a fixture or format mismatch if the bounded header fails or either summary leaks raw fields.
    #[test]
    fn capture_debug_summaries_expose_lengths_without_private_fields() -> Result<(), String> {
        let payload = vec![0xAA, 0xBB, 0xCC];
        let header = FrameHeader::new(FrameKind::Capture, FrameStatus::Ok, Some(0), 1, &payload)
            .map_err(|error| format!("invalid fixture header: {error:?}"))?;
        let expected = format!("Reply {{ header: {header:?}, payload_len: 3 }}");
        let reply = Reply { header, payload };
        if format!("{reply:?}") != expected {
            return Err("reply debug output must contain only framing and payload length".to_owned());
        }
        let publication = PublishedCapture {
            file_stem: "synthetic-peer".into(),
            capture_id: "synthetic-id".into(),
        };
        if format!("{publication:?}") != "PublishedCapture { file_stem_len: 14, capture_id_len: 12 }" {
            return Err("published capture debug output must contain only lengths".to_owned());
        }
        Ok(())
    }
}
