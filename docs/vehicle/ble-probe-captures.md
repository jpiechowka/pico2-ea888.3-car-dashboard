# Saved BLE probe captures

The [standalone probe](ble-probe.md), [NGM identity tool](ngm-identity.md) and
[confirmed ECU collector](ngm-collector.md) save one selected peer's evidence into one
of four numbered slots. A committed save survives USB power removal. The saved
record can be opened on the Pico or exported later as binary, JSON and text.
Saving, viewing and exporting do not inspect the adapter again.

This is a bounded evidence snapshot, not a Bluetooth sniffer, pairing transcript,
complete application log or complete ECU/CAN trace. Collector v6 adds bounded
fixed-read replies. V7 adds a 16-byte transport trace to that summary.
The [adapter research note](adapter-research.md)
explains what can be started offline and what remains unproved.

## Save, open, replace and reset

1. Select the adapter, then inspect using encoder click or a two-second A hold.
   For advertising only, use a short X press from the device list. In the separate
   collector image, hold B to open the ECU-read confirmation; ordinary Inspect
   stays adapter-only. See its [lifecycle](ngm-collector.md#confirmation-and-lifecycle).
2. Wait for Paused, including disconnect cleanup. Partial inspections and old
   advertisements remain useful; save them with their visible failure context.
3. Hold X for two seconds to open the slots. Opening slots from a selected live
   list opens its advertisement view and requests pause; wait if saving is busy.
4. Select slot 1–4 with encoder rotation or short A/B presses. X saves into an
   empty slot. An occupied supported slot asks for confirmation before replacement.
5. Confirm with encoder click or a two-second A hold. Y cancels. Confirmation
   expires after ten seconds, and changed evidence invalidates an overwrite prompt.
   Expiry starts no write or erase, preserves all slots, and adds no red fault.
   Press Y to return to slots, then X to request a fresh confirmation. A click
   reaching the ten-second boundary is too late; a reversed clock remains a fault.
6. Wait for the slot to show its new generation. Click/hold A to load the saved
   pages; rotate or use A/B to read them. X or Y returns to slots, then Y returns
   to the live view. Hold X to refresh the slot directory.

**All four slots may be occupied.** Select the one you intend to replace and
confirm its replacement; no fifth slot or prior Reset is needed. The other
three captures stay unchanged. There is no automatic eviction. Export the old
capture first if you want to keep it. Healthy saved slots offer replacement;
Reset is the recovery action for damaged, unsupported or replacement-blocked slots.

A, X and Y holds do not also perform their short-press action. Slot selection and
saved pages wrap; live selections/pages stop at their ends. Holding Y for two
seconds recovers live scanning without erasing saves. The telemetry above saved
pages describes the running Pico; the evidence below contains frozen capture
timestamps. It is not a replay of historical CPU or stack measurements.

Readable slots show the saved device name, observed address/type (`P` public or
`R` random) and generation. Names are sanitized to at most 31 display bytes;
`Unnamed` means no usable name was captured. Directory labels come from fully
validated saved bytes, including older supported captures, rather than the live
selection. Refresh is read-only. A read/validation failure removes the uncertain
label. A protected readable copy retains its identity and Reset requirement.

| Slot state | Open | X action |
| --- | --- | --- |
| Empty | Explains that no save exists | Save the current paused evidence |
| Saved capture | Open supported saved bytes | Confirm replacement |
| Saved / replacement blocked | Open the readable supported copy | Confirm destructive Reset before this slot can be reused |
| Damaged capture / Unsupported format | Reports the problem | Confirm destructive Reset |
| Not loaded / Storage unavailable | No load | Refresh with hold X; no automatic erase |

**Reset erases both physical copies of the selected slot and all its saved data.**
It does not save the current evidence; save separately after Reset completes.
No other slot is reset. Unknown journal or capture payload formats are never
silently migrated, replaced or discarded. Both physical copies are checked,
including the inactive copy that replacement would erase. A supported copy
alongside an unknown format or malformed capture header remains openable on the
Pico, but replacement is blocked until explicit Reset. Storage read failures also
block saving. Generation exhaustion requires Reset rather than counter wrap,
including immediately after a save reaches the final generation; the saved
capture stays readable. An interrupted Reset can erase either or both copies
of that selected slot. It is not atomic, is never automatically resumed, and
does not promise to retain the old capture. Refresh after a failed operation
before deciding on another explicit action.

The UI checks all four entries before applying a refresh. A readable slot
must have a nonzero generation and a name that fits the saved label, if
present. Generation `u64::MAX` is readable only in the blocked state. An
inconsistent reply leaves the prior listing and pending operation in place.
It cannot grant permission to replace a capture or start another operation.

Export before Reset when the current exporter can decode the selected generation.
USB LIST/GET intentionally use journal integrity and select the newest committed
copy; they do not select an older supported payload as the on-device viewer does.
Thus a future payload can be returned unchanged over raw USB GET, while the
current CLI refuses to publish it as a valid export. The CLI has no forensic/raw
bypass or physical-copy selector. Unknown journal formats cannot be loaded by
this firmware. Leave the slot intact if unavailable data matters, even when an
older copy is still viewable on the Pico. An interrupted first-ever save can
leave a damaged slot that needs explicit Reset. An interrupted replacement keeps
the prior valid generation where one exists, or the newly committed generation.
These are the journal's tested software rules; physical power-cut qualification
remains separate. The [full-slot audit](../validation/probe-slot4-followup-2026-10-21.md#full-slots-replacement-and-reset)
records the confirmation, generation, failure-injection and ownership checks.

An outstanding operation latches a storage timeout after thirty seconds or
on clock reversal, including after Back or recovery. The deadline runs from
dispatch to UI observation, so a reply first consumed at the deadline is late.
The active operation page reports Timeout. A newer page stays in place. The
separate ten-second confirmation expiry happens before I/O and is neutral.
Back/recovery and an operation timeout do not cancel an in-progress flash operation.
The storage owner finishes and returns its buffer before another operation is
admitted. Do not interpret leaving the page as undoing a save or reset.
Once a matching late completion releases ownership, timeout feedback directs you
back to review the slots instead of claiming the owner is still running. This
does not imply that the operation succeeded, and does not clear its red latch.

A broken internal maintenance grant, release, finish or reply stops the
storage owner, retains its outstanding lease and requests watchdog recovery.
A failed resume leaves the ticket outstanding so the watchdog cannot be fed.
The red indication alone cannot establish whether a page reached flash.
After recovery, reopen the directory and verify the saved generation and
export before deciding on a new save. Recovery never repeats a write.

The [confirmation-expiry follow-up](../validation/probe-confirmation-expiry-2026-10-22.md)
records the reproduced UI fault, read-only generation-2 export and verification limits.

The storage task owns one fixed UI reply record. It transfers an exclusive reference
to core 1 and waits for its return before servicing another request. Core 1 takes
the returned byte lease even for a hidden or stale completion, then returns the
record synchronously before rendering. Flash maintenance has already resumed
both cores before this handoff. This avoids copying the directory through task
stacks; it adds no payload buffer or framebuffer. USB requests can wait behind
that serial owner, and a stalled UI remains subject to the progress watchdog.

Opening a slot validates the full capture at storage and again when the UI
receives a matching, visible Load. The [saved lease](../../crates/dashboard-core/src/discovery/archive.rs)
keeps its existing decoder and exclusive byte buffer together. It remembers
only record bounds, counts and pagination. Each subsequent frame borrows those
unchanged bytes and takes fresh telemetry. Exiting, recovery, returning bytes,
encoding or lending out either resource revokes the index. A stale reply
without bytes leaves the current saved view intact. Failed transfers,
late replies after timeout, hidden loads and malformed replies cannot make a
saved view available. A same-length replacement requires a fresh decode.
Missing bytes, invalid captures or mismatched page counts in a claimed
successful visible Load latch a storage fault and leave that request pending.
An ordinary reported storage failure still returns the byte lease and releases
its matching request.

USB listing lends a separate fixed four-slot metadata snapshot to storage. Storage
refreshes every entry and returns its exclusive reference before endpoint output.
The sole USB requester reacquires it before checking the USB session; reset does
not cancel this storage exchange. Storage does not wait for the host to consume
the snapshot. No capture payload or framebuffer allocation is added by listing.

The [RGB status LED](ble-probe.md#rgb-status-and-recovery) is purple while a local
capture operation is pending, unless an error takes priority. After acknowledging
a timeout, purple can return until the same owner finishes. A later failed
reply or damaged directory latches red again. A malformed matching reply
latches red immediately and cannot release the owner. Stale IDs are ignored.
Paused browsing is amber. A continuing scan stays blue. A saved result cannot turn the live status green. Storage
failures and unknown/corrupt slots latch red. Empty slots are normal. Y recovery
acknowledges the latch without erasing slots; a pending operation can still finish
with a new error after that acknowledgment. USB export is read-only and has no
separate busy colour; a current-session protocol/transfer failure latches red.

## Offline journal images

In Rust, `Probe::state()` borrows the live model. Identity evidence exposes
`metadata()` and collection evidence exposes `summary()`. Keep the capture
decoder's bounds and lifecycle checks when reading the associated raw bytes.
Editing offline observations cannot authorize an inspection, confirm a
collection or change the journal. The v7 extension preserves the v5/v6 wire
formats, legacy decoding and slot layout.

Use the [Rust journal reader](../../crates/dashboard-core/src/discovery/capture_store.rs)
for an existing **98,304-byte backup** covering physical flash offsets
`0x001E6000..0x001FE000`, end exclusive. `JournalImage::new` checks the length
and borrows the bytes. `inspect_slot` checks both journal copies and
`load_slot` returns the selected opaque payload. Validate the capture schema
separately before using the data. A length check alone proves no integrity.

The reader accepts a single page or part of it inside the range. Reads that
cross a page or start outside the backup fail before copying. Erase and
program requests always fail. No adapter, USB or flash I/O is involved.
The [host tests](../../host/tests/probe_capture_recovery_ui.rs) exercise
older copies, unsupported siblings, maximum payloads and rejected writes.

For the local directory, `inspect_slot_with_prefixes` retains up to 24 bytes
from each payload during its CRC check. The directory uses only the declared
prefix of a copy with a valid journal header, commit and complete payload CRC.
This keeps unknown-format protection on either copy without rereading both
payloads to identify their schemas. A readable older copy can still open.
The [admission tests](../../host/tests/probe_capture_admission.rs) cover a
damaged final page, short payloads, read failures and a future-format sibling.
Public prefix reads, selected-copy loads, mutations and USB recovery still
perform fresh checks at their own boundaries.

A PC export from USB contains a single capture. Use the existing decode
command below for that file. Keep full journal backups private because they
can also contain earlier generations and identifiers for other peers.

## Recover captures on a PC

The [USB exchange](../../firmware/ble-probe/src/usb_storage.rs) returns the same
exclusive buffer together with the journal outcome. A failed read exposes no
prefix. A successful read must identify the requested slot with a nonzero
generation and a nonempty length within the buffer. USB waits for ownership
to return before checking session changes. An interrupted export cannot erase
or replace a slot.

Keep the capturing utility installed and plug the Pico into the PC with a USB data
cable. **Do not hold BOOTSEL.** Normal firmware exposes USB CDC serial with
VID `2E8A`, PID `0009`, product `Pico BLE Probe Captures` for the ordinary probe or
`Pico NGM Identity Captures` for the identity image, or
`Pico NGM Collector Captures` for the collector. BOOTSEL is a different device
and is not the export interface. Boot can start active scanning, which sends BLE
scan requests; USB recovery never starts an inspection, connection, INFO or ECU request.
The USB descriptor requests up to 500 mA when configured. That is a host power
budget request, not measured consumption or qualification of a cable or supply.

From the repository's `host/` directory:

```powershell
# List matching USB serial candidates; does not open their ports.
cargo run --locked --bin ble_probe_captures -- ports

# List slot states. With an unambiguous recognized product, --port can be omitted.
cargo run --locked --bin ble_probe_captures -- list --port COM7

# Export slot 1 to a NEW directory whose parent already exists.
cargo run --locked --bin ble_probe_captures -- export 1 C:\Captures\ngm-attempt-01 --port COM7

# Decode an already exported binary without connecting any device.
# Substitute the exact .blecap filename printed by export; old capture.blecap files also work.
cargo run --locked --bin ble_probe_captures -- decode C:\Captures\ngm-attempt-01\YOUR-EXPORTED-FILE.blecap C:\Captures\ngm-decoded-01
```

Use the COM port shown on your PC; `COM7` is an example. Existing Rust/MSVC host
prerequisites are described in [setup](../configurator/setup-tools.md). After
building, `host/target/debug/ble_probe_captures.exe` can be used directly. No
Python serial package, extra debug probe or phone is required for this recovery
route. Normal Windows CDC enumeration and slot-1 export were verified on the
owner's connected Pico on 2026-10-19, after their power-off/reopen check.
This does not qualify every USB host/driver or interrupted-transfer scenario.

Automatic selection is deliberately conservative: it requires exactly one
matching VID/PID and one of those three exact product names, optionally followed by
the exact ` (COMx)` suffix for that enumerated port. Other prefixes or mismatched
suffixes are rejected. Windows may expose its generic
friendly name, such as `USB Serial Device (COM7)`, instead of the firmware's USB
product string. In that case, or with multiple utilities,
pass `--port` explicitly.
The selected port must still be an enumerated VID/PID candidate. The tool does
not open unrelated ports to search for the protocol.

Every successful export directory contains:

| File | Meaning |
| --- | --- |
| `<stem>.blecap` | Exact versioned capture payload, at most 8192 bytes |
| `<stem>.json` | Every metadata/record field, raw bytes, unknowns, binary SHA256, naming identity and derived connection hints |
| `<stem>.txt` | Readable report containing the same evidence |
| `COMPLETE` | Written after the three artifacts have been written and synced |

The CLI prints all filenames and the full capture ID. The common stem is
`blecap-<name>-<p-or-r>-<12-hex-address>-<16-hex-hash>`, for example
`blecap-neewer-tl21c-r-c0123456789a-0123456789abcdef` (illustrative address/hash). `p`/`r` distinguish public
and random observed addresses; address bytes use display order. The suffix is
the first 16 lowercase hex digits of the complete binary's SHA256. Use the full
`identity.capture_id` (`sha256:` plus all 64 digits), or compare actual bytes,
when correlating evidence. The short suffix is not a collision-free identifier.
Slot/generation, output directory and export time do not change that content ID.
An address or name is not permanent or authenticated physical device identity.

Name selection is deterministic: first nonempty complete Local Name from scan
response, then advertisement; otherwise the first successful, non-truncated
captured GAP Device Name read (`2A00`); otherwise the first nonempty shortened
Local Name from response, then advertisement. In v4 and newer, a complete, non-truncated
cached name follows the current complete packet/GAP read candidates and precedes
shortened packet names; another cached observation is the final fallback.
Duplicate names use the first
field in that source. A malformed AD length stops parsing that packet; valid
earlier fields remain usable. Original packets/read records remain untouched.
An empty name is skipped. The selected name's raw bytes, UTF-8 when valid, source,
complete/shortened status and truncation flag are retained in `identity.device_name`.
For advertising, `complete` describes the AD type and `truncated` describes the
containing captured packet; they can both be true. GAP reads include their
zero-based `records` index. `cached` and `observed_at_boot_ms` distinguish a retained
observation from the current packet/read; absent legacy timestamps remain null.
Cached names never alter raw packets or create read records. Missing selected
names are null. Names and addresses are observations, not authenticated identity.

Filename slugs allow only lowercase ASCII letters, digits and collapsed hyphens,
with at most 32 characters and no leading/trailing hyphen. Other characters become
separators; an empty result or invalid UTF-8 becomes `unnamed`. Valid Unicode stays
in JSON/text even when absent from the slug. The fixed `blecap-` prefix avoids
Windows reserved basenames. This bounds each generated filename to 78 ASCII
characters; the chosen parent path still has operating-system limits. Names with
path syntax, controls, reserved characters or identical sanitized slugs cannot
select a path outside the new export directory. Full hash/raw evidence remains
available to distinguish captures. Filename derivation runs on the PC and needs
no new radio operation. Legacy generic filenames remain accepted as offline decode inputs.

The directory and files must be new; nothing is overwritten. A failed/interrupted
host export can leave partial files; artifact write/sync failures happen before
`COMPLETE` is created. Failure while writing/syncing the marker itself still
returns an error and may leave the marker. A marker alone does not prove storage
durability through power failure. Keep or remove partial output yourself, then
choose a new directory. The saved device slot is unchanged.
Detached `.blecap` files contain acquisition evidence, while slot/generation are
export-envelope metadata: offline decoding without that envelope marks them
unknown. Preserve the complete original export directory.

The [Studio handoff contract](ble-capture-studio-handoff.md) documents the
`export_schema: 1` JSON projection: normalized UUIDs, property flags, exact
endpoint/CCCD record links, duplicate detection and shared-validated address
candidates. These PC-derived fields require no Pico storage or radio work.
The actual binary `schema` stays separate. Studio capture import is future work;
hints leave the connection disabled and profile unknown. Old binaries gain
these hints through offline `decode`, without modifying a slot.

`inspection.termination_assessment` is an additive, versioned PC assessment.
It includes a hexadecimal reason and label, with distinct statuses for normal,
abnormal, unavailable, conflicting, unacknowledged or locally failed termination
and for an unobserved connection. Its `acceptable_for_clean_probe` field only
qualifies termination; it does not replace inventory/read/failure checks or
prove adapter access. Original completion, reason, error and LED fields remain
unchanged even if older firmware reported success with a timeout reason.
Decode into a new directory to reassess old bytes; preserve the original export.
The [termination evidence note](../validation/probe-termination-followup-2026-10-20.md)
records the hardware observation that exposed this distinction.

An interrupted transfer, timeout or protocol error requires **unplugging and
replugging normal USB before retrying**. Firmware abandons that USB session so a
pending endpoint packet cannot become the prefix of another reply. Reopening the
COM port alone is not guaranteed to reset USB endpoint state. No flash or adapter
inspection is needed. Incomplete framing, wrong slot, bad CRC, unsupported schema
or missing End marker fails; the tool does not publish those as valid captures.

The host has a five-second transaction deadline and finite serial I/O timeouts.
There is no erase/save/inspect/pair/reboot command over USB. USB is an evidence
export channel, not a continuously streamed logger or mass-storage drive.

## Evidence and its limits

Each record includes only the selected peer, not every nearby device. Global
scan diagnostics remain labelled global and cannot be blamed on that peer.

| Retained information | Interpretation |
| --- | --- |
| Address/type, first/last seen, reports and RSSI | Observation identity; private addresses may change; RSSI is not distance |
| Separate raw advertisement and scan response | Up to 31 bytes each, own timestamp/kind/RSSI/truncation; not necessarily the same event |
| Cached device name (v4) | Up to 64 raw bytes, source/completeness/truncation and observation time; exact observed peer only, not resolved across private address changes |
| Primary services, characteristics and descriptors | Up to 24 / 64 / 128; exact UUIDs, handles, properties and parent relationships |
| Standard reads | Up to 16 outcomes of 64 bytes; service/handle, result, raw error code when available, duration and bytes |
| Link, ATT MTU, timings and cleanup | Observed connection parameters and negotiated ATT limit when available; ATT MTU is separate from identity-tool CoC limits |
| Collection evidence (v6 and v7) | Exactly 28 compiled read rows, raw response prefixes up to 67 bytes each, attempt/local-submission/result times, pending NRC count, adapter supply/setup/cleanup and optional terminal prefix up to 245 bytes. V7 also stores transport timing and counters. No qualified live measurements. |
| Identity tool mode and evidence (v5) | Explicit producer mode plus optional selected-peer INFO trial; candidate/source policy, four bounded vendor reads, directional CoC limits, raw INFO, first fault and cleanup; see below |
| Four stage flags and omissions/rejections | Partial, unrequested or limited work stays explicit; no invented missing records |
| First failure and local/terminal context | Exact available reason, range and elapsed time; absent raw status remains absent |
| First rejected characteristic declaration | Handle, original byte length and up to 19 raw bytes; its value-handle field is unvalidated and can be absent |
| Global LED fault snapshot | First recorded source and all latched bits at save; atomic recording order, not a causal trace or selected-peer attribution |
| Boot reset evidence (v4) | Raw watchdog bits, ROM boot type when available and checked previous stage/time; last observation, not proven reset cause or exact reset time |
| Producer identity | Full source digest when supplied, profile, CPU/LCD SPI and configured radio GSPI rates; not a firmware self-check or physical clock measurement |

All capture times are device boot-relative monotonic milliseconds. No RTC date
or UTC is fabricated. Raw packet/value/UUID fields preserve their byte order;
peer addresses use conventional display order (`address_display_hex` in JSON).
Non-UTF8 bytes remain lossless hexadecimal. Fixed-length standard fields with a
wrong length retain their bytes and an invalid-length marker. A successful read
does not imply permission to write, subscribe or authenticate.

DIS reads are the eight manufacturer/model/serial/hardware/firmware/software/
System-ID/PnP-ID fields. GAP adds Device Name `2A00`, Appearance `2A01` and Preferred
Connection Parameters `2A04`; GATT adds Database Hash `2B2A`. Each requires its
corresponding standard service and readable property. Descriptors are discovered
by identity only. The ordinary probe reads no vendor characteristic or descriptor
value and writes no CCCD. The separate identity image adds only the four scoped
vendor reads and INFO request described in its [contract](ngm-identity.md).
The standard and identity utilities do not request ECU data. The separate
collector adds only its confirmed fixed-read policy; none pairs or performs
authentication. Saved data never changes any image's command authority.

### Identity trial evidence

An explicit identity Inspect creates evidence before connecting, so connection
failure can be saved even with no GATT rows or received INFO bytes. Its v5 extension
retains four optional reads for `0081`, `0082`, `FFF2`, `FFF3` under uniquely
inventoried `FFF1`: service/value handles, raw bytes (at most 64 each), result,
available ATT/local reason, elapsed time and truncation. Values remain opaque;
they are not interpreted as a discovered SPSM. Admission checks their relationship
to the fresh readable declarations again when loading a capture.

`ngm_identity` in JSON/text contains the configured candidate 129 and source pin,
with `discovered_spsm: null`. Offered local MTU/MPS/initial credits are separate
from observed local/peer receive limits. The runtime currently leaves dynamic
CIDs and remaining-credit snapshots null because its adapter does not expose
them. A refused open retains the offer and available raw L2CAP `u16` result.

The raw INFO stream prefix is at most 245 bytes. Total owner-observed bytes, SDU
count and maximum delivered SDU length make omitted bytes explicit; lower-layer
rejected ingress may never reach these counters. Stage, first fault with original
time/domain/code, whole-request submission and final cleanup remain separate.
An absent numeric status stays null. Local submission is not a peer acknowledgment.
Incomplete/malformed/negative replies and failed cleanup remain useful evidence.
Five UTF-8 fields are derived only from a complete locally admitted frame with
all observed bytes retained; they are untrusted claims, not authentication.

`identity_tool_mode` is true for INFO/collector producers, false for the standard
probe, and null for v1–v4. The name is retained for compatibility; true does not
distinguish an INFO-only image from the collector. Evidence is
null when no identity attempt exists; true mode alone does not mean a request was
sent. Existing `identity` naming/hash fields keep their original meaning: INFO
model/serial text never changes filenames. `connection_handoff.enabled` stays
false. Saving/exporting this evidence adds no BLE traffic.

The identity extension's `successful` flag and the outer inspection's termination
assessment have separate scopes. Both records are validated, but every inner/outer
end-time and cleanup combination is not cross-correlated. Externally supplied
captures can therefore contain contradictory observations without creating live
success or reusable handles. The [pre-flash audit](../validation/ngm-identity-audit-2026-11-01.md)
records this boundary and additional first-save interruption, slow-read and
retryable-write regressions. These are host tests, not physical power-cut results.

### Collection evidence (v6)

An explicit collector attempt retains exactly one row per compiled manifest
entry, including unattempted reads. Each row records the stable index and DID,
attempt/local-submission/response timestamps, protocol result, accepted NRC78
count, announced response length and exact retained bytes. Complete UDS replies
are at most 67 bytes: three header bytes plus at most 64 data bytes. A shorter
retained prefix is explicitly incomplete. Unknown submission is not "not sent";
a locally completed SDU is not a CAN acknowledgment.
The pending NRC count is published only with a completed reply's row header;
timeout/incomplete exchanges can retain zero without preserving earlier pending
responses. It is not an intermediate-response history.

V6 appends a small collection summary to the v5 metadata and adds ordered tag-5
borrowed read records plus an optional tag-6 terminal prefix. The original four
GATT counters remain unchanged; `collection_row_count` is separately 28. The
terminal record is the latest bounded envelope or diagnostic prefix, at most
245 bytes, not a full command/CAN transcript. Matching CLOSE, all-row coverage,
positive/negative result and actual link cleanup remain separate facts. In
particular, an early F186 denial/nondefault response can retain a matching CLOSE
with 27 unattempted rows, without becoming a successful collection.

The decoder checks canonical manifest order/uniqueness and DID correspondence,
lengths, optional timestamps, sequential publication, default-session gating,
full-raw/result consistency and terminal provenance/length. Frozen v1–v5 fixtures
ensure reusable decoding clears collection fields. Unknown future versions still
protect both journal copies. There is no migration or implicit rewrite on load.

An untraced collection uses v6. V5 exports do not gain invented collection
observations. JSON adds a separate
`collection` object and `record_counts.collection_rows`; its top-level policy and
`tool_mode` explicitly identify collection. Raw GATT `records` and naming indexes
remain separate. Optional numeric `candidate` objects are marked unqualified;
unknown schemas, negatives, incomplete replies and width mismatches produce no
number. Adapter supply is labelled separately from ECU/module voltage.

### Collection transport trace (v7)

The collector writes v7 when the summary includes a frozen
[trace](../../crates/dashboard-core/src/ble/canyonero/trace.rs). It adds
16 bytes after the terminal length in the summary. Tags 5 and 6 keep their
v6 layout. The application version, journal version, USB framing and linked tool
byte are independent of this payload version.

| Byte offsets | Meaning |
| --- | --- |
| 0 | Last step before cleanup. Codes 0–8 in order are Admission, Publish, Queue, Credit, Backoff, Submit, Receive, Decode and Closed. |
| 1–3 | Local pre-grant resource retries, inbound OPEN SDUs and prepared commands, respectively. Each unsigned counter saturates at 255. |
| 4–13 | Five little-endian `u16` offsets from the OPEN permit, in milliseconds. In order they record credit readiness, local submission, first delivered SDU, accepted handle and stop without a handle. |
| 14–15 | Elapsed milliseconds from the last command permit to its final observation before cleanup. This need not be OPEN. |

Each timing uses `0xFFFF` for unavailable or unrepresentable offsets. A measured
zero is valid. Unknown stage codes, out-of-order milestones and conflicting
OPEN exits are rejected. The decoder clears the trace when returning to v6.
The trace describes local observations. A complete inbound SDU can still contain
an incomplete or invalid protocol reply. `Closed` records a matching adapter
CLOSE, independent of physical link cleanup.

The first live and saved result page separates DID attempts and complete replies
from the manifest. The [JSON and text fields](ble-capture-studio-handoff.md#what-the-exporter-adds-now)
preserve the same counts, transport stage and timing. For v6,
`collection.trace` is null and `Cancelled` can include a transport failure.
V7 distinguishes `Transport` from explicit cancellation. A zero-byte terminal
prefix now reports `prefix_complete: false`, even when the declared size is zero.
An intact nonempty prefix still does not establish a complete protocol reply.

Before the first collection command, the actual serializer measures existing
frozen GATT/INFO and reserves 3,276 maximal collection bytes plus 512 bytes for
bounded final metadata growth. If the result exceeds 8,192 bytes, collection is
refused before Voltage/OPEN/ECU traffic. No inventory or raw row is silently
removed. See the [collector contract](ngm-collector.md#deadlines-failure-and-evidence-capacity)
for exact state, timing, command and interpretation limits. This is bounded
software admission, not physical adapter or vehicle qualification.

## Storage, source identity and verification

Captures without collection evidence use **payload schema v5**, including
adapter-only Inspect on the collector. Collection uses **v6** without a trace
and **v7** with one. Current utilities and the exporter read v1–v7.
Export before downgrading. Older binaries may protect a v7 slot as unknown,
even when its other copy is readable. V1 has no
rejected-declaration field; v1/v2 have no LED
fault mask/first source or radio GSPI rate. Those fields remain explicitly
unavailable instead of being reconstructed from current firmware. JSON reports
the actual input schema. V3 adds seven metadata bytes: fault mask `u16`, first
source code `u8`, and radio Hz `u32` (zero denotes unavailable). The first source
must belong to the mask; an empty mask has first code zero. Undefined bits/codes
and implausible clock values are rejected. The live latch is sampled immediately
before encoding, including faults recorded since the preceding UI frame.
V4 appends two optional fields after those seven v3 bytes:

- Cached name: presence flag; source `u8` (1 advertisement, 2 scan response,
  3 GAP), complete flag, boot-relative `u64` milliseconds, `u8` byte count,
  1–64 raw bytes and truncation flag. AD-derived cache bytes are at most 29;
  GAP cache requires a complete, non-truncated successful read. Observation
  times must lie inside the captured peer/time context.
- Boot evidence: presence flag; raw watchdog reason `u32`; optional ROM boot
  byte (presence flag plus `u8`); optional previous record (presence flag,
  stage `u8`, saturated previous-boot observation milliseconds `u32`). Previous
  stages are 1 Booting, 2 Supervised and 17–28 first supervisor failure codes.
  A previous record is admitted only for a watchdog-fault classification.

Integers are little-endian, booleans are only 0/1, and unknown source/stage codes,
invalid lengths or inconsistent timestamps fail admission. Legacy decodes clear
these fields to unavailable. JSON exposes them as `cached_name` and `boot`, with
the same evidence in text. Power removal can erase the scratch record; the record
does not identify which firmware image produced it. See the
[reset/name source review](../validation/probe-slot3-discovery-2026-10-20.md).

V5 appends a producer identity-mode boolean and optional version-1 identity
extension after the v4 fields. The extension has explicit stable codes, fixed
policy/source pin, four bounded vendor slots and one bounded raw prefix; it does
not add standard-read record types or change their allowlist. Identity evidence
requires identity producer mode and an explicit requested inspection. Invalid
relationships, unknown extension/policy/source codes or inconsistent timing are
rejected. A TimeReversed first fault retains its actual earlier observation time.
Frozen legacy v1–v4 fixtures ensure decoder reuse clears the new fields rather
than carrying evidence from a previously decoded capture.

Global scan-error observation time must not exceed the capture time. It may
precede the selected peer's discovery because scanning covers all peers.
This check applies to encoder and decoder without changing the payload version.
The [diagnostics re-audit](../validation/diagnostics-reaudit-2026-10-20.md)
also verifies operation durations and the separation of current header metrics
from frozen capture evidence.

The journal and USB protocol versions are unchanged, as is the 8192-byte payload
limit. Existing slots are not rewritten during load/export. Older
firmware/exporters cannot decode newer payload versions; export with the current tool before
downgrading, and retain the original binary. Unknown-format protections still
apply across both journal copies.

Each decode checks the total length and first 20 bytes of the 24-byte envelope
once before using the version, record count, metadata length and body checksum.
The full body CRC, record bounds, ordering and cross-record relationships are
still checked independently. A valid header alone grants no browsing access.

Four logical slots each have two 12 KiB copies: 96 KiB total at flash offsets
`0x1E6000..0x1FE000`, below the existing settings sectors. Each copy has explicit
256-byte metadata and commit pages, a bounded payload and CRC32 checks. Save
erases/writes the inactive copy, verifies it, then writes/verifies the final
commit. CRC detects corruption; it is not a signature or authenticity proof.
No automatic rotation, eviction, retry or erase is used.

The checked build wrapper hashes the sorted, compact JSON source inventory,
embeds that digest and binds it to the ELF/UF2 receipt. Full image admission checks
the linked digest bytes and every physical LOAD/erase/UF2 range against the capture
reservation, plus the existing reviewed flash-lockout and memory/stack gates.
Developer builds may report source identity unavailable. A source digest is not a
complete compiler-input closure, and firmware never asserts that it passed a
post-link check. Keep the build receipt for later correlation.

Utility manifest schema 2 also binds `tool` to the ELF `.probe_tool` discriminator:
0 `ble-probe`, 1 `ngm-identity`, 2 `ngm-collector`. Capture schemas 5/6/7, utility
manifest schema 2 and unchanged journal/USB framing versions are separate contracts. Fresh integrated
image receipts and source-provenance checks remain required; previous probe
receipts do not admit newly changed shared-source binaries or the collector image.

**Export before loading other firmware.** A dashboard or old probe image may use
the capture region; erase-all destroys it. A linker reservation does not prove
that every loader/update preserves saved data. The two fixed 153600-byte display
buffers and 32 KiB core-1 stack remain; new capture buffers and task futures must
pass their own linked image gates.

Host tests cover power-loss simulations, corruption, interrupted reset, selected
slot isolation, schema/bounds/relationships, framing, timeouts and no-overwrite
exports. Those establish software behavior, not physical flash endurance/power
loss, USB driver behavior, RF compatibility, true stack high-water or DNUC data.
See [dependency review](../dependencies/probe-captures-2026-10-19.md).

Export naming regressions cover legacy v1/v2 and current payloads, name-source
precedence, every individual byte value, Unicode/invalid UTF-8, malformed/empty/
duplicate/truncated fields, bounded slugs, identical-byte IDs across envelopes,
distinct captures with equal slugs, actual offline CLI output and invalid input/
destination failures. Naming follows the [Bluetooth Local Name format](https://www.bluetooth.com/wp-content/uploads/Files/Specification/HTML/CSS_v11/out/en/supplement-to-the-bluetooth-core-specification/data-types-specification.html)
(CSS Part A §1.2), [Windows file naming rules](https://learn.microsoft.com/en-us/windows/win32/fileio/naming-a-file)
and Rust's atomic [create_new](https://doc.rust-lang.org/std/fs/struct.OpenOptions.html#method.create_new)
no-overwrite operation. These sources define format/API rules, not physical device
identity or filesystem power-loss guarantees.

The [earlier delivery record](../validation/probe-offline-audit-2026-10-19.md)
records its software checks and images. The [slot-1 follow-up](../hardware/cyw43-transport-follow-up.md)
separately records owner-observed retention and a successful read-only USB export.
Physical interrupted-write/reset and endurance checks remain pending. Saving
still requires a selected peer; global fault details can be viewed without one.
