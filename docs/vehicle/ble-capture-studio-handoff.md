# BLE capture to Studio connection handoff

Updated 2026-12-30. The exporter adds connection evidence to device-labelled
`.json` and `.txt` files, derived from the validated `.blecap`. **Studio does not yet
import captures or create arbitrary adapter profiles.** This is the data
contract and planned admission path for that later feature.

The Pico already saves bounded observations: peer identity, raw advertisements,
primary services, characteristics, descriptor identities, allowlisted standard
reads, link parameters, completion and failures. The separate
[NGM identity tool](ngm-identity.md) adds bounded raw vendor/CoC/INFO evidence in
payload v5. The separately confirmed [NGM collector](ngm-collector.md) adds
fixed engine-read evidence in payload v6 and a frozen transport trace in v7.
Tool discriminator 2 remains distinct
from the INFO-only image's 1 and standard probe's 0. The connection-hint projection
runs on the PC and adds no Pico storage or BLE traffic; captured identity and
collection evidence have their own bounded storage.
The exporter reads v1–v7 binaries without inventing missing fields. Collection
absence preserves existing v5 projection behavior.

## What the exporter adds now

The existing binary `schema` reports the actual capture payload version. The
separate **`export_schema: 1`** identifies this JSON projection. An older JSON
without it remains an old report; regenerate it from its binary with offline
`decode`. Never edit the original binary.

| Field | Meaning and consumer rule |
| --- | --- |
| `binary.byte_length`, `binary.sha256` | Length and lowercase SHA256 of the exact complete binary, including its header. Bind reports/notes to those bytes; the hash is not a signature or authenticity proof. |
| `identity.version`, `capture_id`, `short_id` | Naming projection version 1. Full `sha256:<64 lowercase hex>` of the exact binary and its first 16 hash digits. Use the full ID to correlate evidence; the short label can collide. Independent of slot/generation, export time and output directory. |
| `identity.device_key`, `file_stem` | Observed address label (`p-`/`r-` plus 12 display-order hex digits) and safe common artifact stem. Never a permanent physical ID, connection selector or trusted input path. |
| `identity.device_name` | Selected label or null. Raw hex, valid UTF-8 or null, source (`scan_response`, `advertisement`, `gap_device_name`), complete/truncated flags, cached status, boot-relative observation time and GAP read record index or null. See [name selection and filename rules](ble-probe-captures.md#recover-captures-on-a-pc); original packets and read records remain authoritative. |
| `cached_name`, `boot` | Optional v4 raw naming/reset observations, unavailable for legacy payloads. Cached labels do not establish stable identity; previous watchdog stage/time does not establish cause. These fields do not enable connection or authentication. |
| `identity_tool_mode` | Explicit v5–v7 producer mode. True for INFO and collector images, false for ordinary probe, null for v1–v4. True alone does not imply an INFO request or successful connection. |
| `ngm_identity` | Optional v5 trial evidence, null for legacy/no attempt. Policy/source pin, configured SPSM129 versus discovered null, four raw vendor read slots, offered/observed directional channel fields, request submission, raw reply/length counters, derived five fields and lifecycle/fault/cleanup. It never changes naming `identity` or enables a profile. |
| `tool_mode`, top-level `policy` for v6/v7 collection | `ngm-collector` and the explicit fixed-engine raw-collection policy. The scoped `ngm_identity` subsection still describes adapter INFO only. A collector image's adapter-only v5 capture does not invent this field. |
| `collection` | Separate summary, fixed route/manifest, 28 rows, raw bytes, attempt/submission/response times, pending NRC count and latest terminal prefix. Adapter supply and ECU module voltage remain distinct. Unknown/mismatched/incomplete schemas never produce a numeric candidate. |
| `collection.plan_scope`, `collection.rows[].attempted`, `collection.did_counts` | The route and `request_hex` fields describe the compiled plan. An attempt timestamp sets `attempted` even if submission is uncertain. Counts distinguish `attempted`, fully retained `complete_replies` including negatives, and `positive`. Setup and CTS are excluded. |
| `collection.trace` | Null on v6. V7 exports `step`, `last_ms`, `prepared` command count and local allocation `retries`. These retries do not replay requests. |
| `collection.trace.open` | `ready_ms`, `sent_ms`, `first_ms`, `opened_ms` and `stopped_ms` are offsets from one OPEN permit. Null means missing and zero means same millisecond. `packets` counts delivered SDUs including malformed input. See [field interpretation](../validation/ngm-open-2026-12-30.md#interpret-the-next-capture). |
| `collection.fault_scope`, `collection.terminal_prefix.prefix_complete` | Legacy `Cancelled` can also mean transport failure. V7 has a separate `Transport` fault. Only a nonempty prefix retained in full counts as complete here. This flag cannot establish that the reply was complete. |
| `record_counts.collection_rows` | Exactly 28 when collection exists. These rows are in `collection.rows`, not mixed into the original GATT `records` array or endpoint indexes. |
| `collection.rows[].candidate` | Optional explicitly unqualified family conversion from a complete exact-width reply, with units and `live_measurement: false`; null for unknown schemas, negatives, mismatch or incomplete bytes. Never a dashboard sample or alarm input. |
| `export.artifacts` | Exact `binary`, `json` and `text` basenames written to the new output directory. Derived from the safe stem, not raw BLE names. A future importer must not treat supplied JSON filenames as trusted paths. |
| Each `uuid.canonical` | Lowercase expanded 128-bit UUID text. `wire_hex`, `width_bytes` and `assigned_u16` remain, preserving original encoding. |
| Each characteristic's `property_flags` | Eight booleans: broadcast, read, write without response, write request, notify, indicate, authenticated signed writes and extended properties. Raw `properties` remains. These describe declared procedures, not verified access permissions. |
| `inspection.termination_assessment` | Version 1 derived classification: `not_observed`, `local_ingress_error`, `cleanup_unconfirmed`, `conflicting_reason`, `reason_unavailable`, `normal_reason`, or `abnormal_reason`. Includes `reason_hex` and `reason_label`, null when unavailable. `acceptable_for_clean_probe` qualifies only acknowledged, consistent normal termination with observed link/end and no local ingress fault; all other inspection checks remain separate. |
| `connection_handoff.version` | Version 1 of the derived hint structure. |
| `observation_scope`, `independent_identity_evidence_path` | `standard_advertisement_and_gatt_hints_only` and `ngm_identity`. The generic gap list applies to those standard hints; separate identity observations retain their own policy and limits. |
| `status`, `enabled`, `profile` | Always `evidence_only`, `false`, `null`. No name/UUID match selects a protocol or enables a connection. |
| `address_candidate` | Shared `BlePeer` shape: six display-order numeric bytes plus `Public` or `RandomStatic`, only when shared dashboard validation accepts it as an enabled address. Otherwise null. |
| `address_blocker` | Null, `random_address_not_supported`, or `invalid_dashboard_address`. Private/reserved random types and invalid placeholders cannot become settings. |
| `inventory_complete` | GATT was requested, the services/characteristics/descriptors stages finished, and no omitted or rejected records of any kind were counted. Read completion and overall outcome remain separate in `inspection`. |
| `endpoints[]` | Every captured characteristic, including standard ones. Canonical service/characteristic UUIDs and zero-based indexes into the original `records` array retain parent relationships. Application RX/TX roles remain unknown. |
| `uuid_pair_unique_in_capture` | Exactly one captured instance of the service UUID and one instance of the characteristic UUID in that service. Base-UUID aliases compare equal. True in partial data does not prove uniqueness on the device. |
| `cccd_record_indices` | All `2902` descriptors of that exact characteristic, never a sibling with the same UUID. Their handles remain in the referenced records. |
| `subscription_evidence` | `not_advertised`, `cccd_not_observed`, `cccd_observed`, or `multiple_cccd_observed`. Missing in partial data is unknown; duplicates remain visible. No value proves that the endpoint was subscribed to or is writable. |
| `database_hash_read_record_indices` | Successful, non-truncated, exactly 16-byte standard GATT Database Hash reads. Failed/invalid reads remain in `records` but are excluded here. |
| `saved_handles_reusable` | Always false for this handoff. Handles are historical evidence; rediscover live endpoints. |
| `unobserved`, `review_required` | Conservative generic inventory gaps; this projection does not consume separate `ngm_identity` evidence or qualify a protocol from it. |

Indexes refer to this report's original record array, not a future rediscovery.
The raw `.blecap` is authoritative for rebuilding the projection. A future
importer must bound inputs, decode/validate the binary, recompute hints and
compare any supplied digest. A matching self-supplied hash does not establish
trusted hardware provenance. Unknown versions, damaged bytes or edited hints
must never become active settings.

For identity captures, evaluate `ngm_identity` separately from generic inventory
hints. Its parsed vendor/model/hardware/serial/firmware text is derived from raw
bytes, not authenticated identity. Complete local request submission, valid INFO,
and normal cleanup are different observations. Partial send, protected reads,
remote negative message type, raw L2CAP/HCI/ATT status, omitted bytes and cleanup
failure remain inspectable even when parsed fields are unavailable. Null channel
CIDs/remaining credits are unavailable observations, not zero. The configured
candidate SPSM remains 129 even after acceptance; no dynamic-discovery claim is
created. The generic handoff remains `evidence_only`, disabled, with no profile
and no reusable saved handles, including after a successful INFO trial or fixed-read collection.

For collection captures, evaluate `collection` independently as raw research.
A positive response, matching CLOSE, complete manifest and clean BLE teardown are
different observations. An early session denial can have a CLOSE acknowledgment
without later reads. A raw-schema match is not exact-ECU qualification, and saved
responses never authorize replay or live CAN traffic. The generic handoff consumes
neither collection candidates nor saved channel handles; Studio import and any
vehicle-profile integration remain unavailable.
The pending NRC count accompanies completed-reply row publication. Zero in a
timeout/incomplete row does not prove that no pending reply arrived; intermediate
pending history is not retained.

Original timestamps, raw bytes, failures, build identity and global error scope
remain intact. No host date replaces boot-relative observation time. Slot and
generation are known together for USB export and both unknown for a detached
offline binary. Invalid/incomplete export envelopes fail before creating files.

An older firmware's `inspection.complete: true` can coexist with an abnormal
termination assessment. Likewise `inventory_complete` can remain true when all
discovery stages finished but the connection ended abnormally.
Consumers must show these distinct facts and preserve the original reason/error
and LED fields. Regenerate assessments from the binary rather than trusting
edited hints. `0x13`/`0x16` alone never establish a successful whole probe.

## Proposed end-to-end flow

Steps 1–2 are implemented. The Studio importer/review flow and new profiles below
are future work, not an available one-click feature.

1. **Probe and save.** Inspect an explicitly selected adapter, retain partial
   results too, and save the attempt in one of four slots.
2. **Recover on the PC.** Connect normal USB and export. Preserve the complete
   directory. Old binaries can be enriched offline without another probe.
3. **Import evidence in Studio.** Reuse the shared Rust capture decoder in Wasm.
   Show identity, completeness, failures, duplicates and unknowns. Keep evidence
   separate from the accepted dashboard project; create only a disabled draft.
4. **Select a qualified protocol.** Review physical identity and a supported
   profile; shared validation admits its peer/settings. An unknown adapter
   remains research evidence until its transport, framing and security have an
   implemented, tested profile. Do not copy free-text command scripts, historical
   handles, keys or credentials into dashboard settings.
5. **Build and explicitly flash.** Use the Studio/helper checked-image workflow
   and explicit device confirmation. Import alone cannot trigger a build, flash,
   connection or ECU command.
6. **Reconnect with live discovery.** Resolve the current peer, rediscover the
   profile's service/characteristics/CCCD, reject ambiguity and validate required
   properties/security. Renegotiate link/ATT constraints; observed timings are
   not guaranteed future deadlines. Only the admitted adapter protocol may run.
   ECU qualification remains independent.

Today [Studio](../configurator/ble-prototype.md) accepts MC+, CX and the synthetic
test peer with explicit public/static addresses. The [runtime](ble-runtime.md)
discovers profile UUIDs on each session. NGM and OBDeleven cannot become supported
merely by importing UUIDs. The generic hints do not duplicate the fixed firmware
profile table or guess an ELM-compatible transport.

## Useful evidence that is still missing

| Gap | How to obtain it when needed |
| --- | --- |
| Physical model/revision, app version, ignition/power state, connected phone, exact action | Record operator notes alongside the export, keyed by `binary.sha256`. A future import form should collect these with a manual-source label. Pico cannot infer them. |
| Vendor framing and notification bytes | Compare public implementation evidence first; collect a separately scoped app-side trace or explicit safe protocol experiment for a concrete gap. |
| Security requirements or proprietary authentication | Standard protected-read errors are clues, not a complete handshake. Do not store passwords, keys or PINs in portable projects. |
| NGM/ECUconnect transport and dynamic SPSM | Ordinary probe remains standard-only. [Collector observations](../validation/ngm-open-2026-12-30.md) show INFO on configured SPSM 129 for one adapter. Dynamic SPSM discovery, raw OPEN and exact ECU support remain unverified. |
| Secondary/included services and descriptor values | Current inventory covers primary services and descriptor identities. Extend bounded discovery/read policy only if a qualified protocol needs these fields. |
| Exact fixed-read response schemas and DNUC support | A separately authorized collector attempt can retain the closed manifest's raw replies. Owner-confirmed OBDeleven labels and family-source formulas remain distinct from independently verified widths/scaling and live qualification. |
| Reconnect, cold-start and adapter/ECU compatibility | Repeated device observations and profile-specific tests; a clean inventory is insufficient. |

See [NGM/OBDeleven evidence boundaries](adapter-research.md) for pinned research.
Further protocol work must follow a concrete evidence gap. The ordinary probe's
no-pairing and standard-read-only contract remains intact; the separate identity
tool does not enable arbitrary commands, automotive requests or Studio import.
The collector's separately confirmed fixed reads do not enable arbitrary commands
or establish a qualified Studio/vehicle profile.

## Specification cross-checks

- [Bluetooth GATT](https://www.bluetooth.com/wp-content/uploads/Files/Specification/HTML/Core-61/out/en/host/generic-attribute-profile--gatt-.html), sections 2.5.2, 3.1, 3.3.1 and 3.3.3.3: duplicate UUIDs, property bits, CCCD semantics and cache validity inform the projection. Discovery does not reveal all access permissions.
- [Bluetooth Link Layer](https://www.bluetooth.com/wp-content/uploads/Files/Specification/HTML/Core-61/out/en/low-energy-controller/link-layer-specification.html), section 1.3.2: random-address categories; static addresses can change after power cycles. A saved address is not permanent identity proof.
- [Bluetooth L2CAP](https://www.bluetooth.com/wp-content/uploads/Files/Specification/HTML/Core-61/out/en/host/logical-link-control-and-adaptation-protocol-specification.html), Table 4.15: dynamic SPSM discovery rules. A public example's PSM is not observed transport evidence.

Regressions cover UUID widths/base aliases, every property bit, address types and
invalid limits, duplicate services/characteristics, missing/multiple CCCDs,
advertisement-only and partial/omitted inventory, unusable hashes, a frozen legacy
fingerprint, malformed binary rejection and no-overwrite publication. These are
software checks; they do not qualify a Studio importer or adapter connection.
Termination regressions also preserve legacy raw success flags alongside an
abnormal assessment, distinguish missing/contradictory/late local evidence and
keep advertisement-only or failed-connect attempts separate from live links.
