# NGM and OBDeleven evidence boundaries

Updated 2026-12-30 against captured evidence and the pinned sources below.
This is a research guide for [saved probe evidence](ble-probe-captures.md), not an
enabled adapter profile or a claim of working autonomous access. The standard probe sends
no proprietary commands, pairing/authentication sequence or ECU request.
The separate [NGM identity utility](ngm-identity.md) implements an explicit
INFO-only trial. The [collector OPEN review](../validation/ngm-open-2026-12-30.md)
records what one physical adapter returned and where the confirmed attempt stopped.

## What a capture lets us start offline

A selected-peer capture preserves raw advertisements, the public GATT structure,
descriptor identities, allowed standard reads, exact available failures and link
context. That supports comparison with public implementations, bounded codec and
parser work, simulated session tests, and identification of the next missing
evidence. It does not guarantee enough information to implement a working client.

| Evidence | Useful conclusion | Still unknown |
| --- | --- | --- |
| Advertised names/UUIDs and standard strings | Candidate product/family and claimed versions | Authenticated hardware/firmware identity |
| Service/characteristic/descriptor map | Candidate endpoint structure and advertised properties | Payload semantics and security permissions |
| Successful or protected standard reads | Outcome of those specific operations, including raw ATT status when available | Whether vendor reads/writes/notifications are permitted |
| Connection parameters and ATT MTU | Observed link settings and ATT receive constraint | CoC PSM, MTU/MPS/credits or application throughput |
| Partial result, timeout or disconnect code | Reproducible failure context for this attempt | A universal root cause or proof the adapter is incompatible |
| Source digest and full exported bytes | Reproducible comparison against the producer receipt | Proof of physical safety or exact ECU support |

Bluetooth characteristic properties do not encode access permissions. ATT
permissions are not generally discoverable; descriptor discovery returns
handle/UUID identities. A complete table is not a proprietary protocol trace.
See the Bluetooth SIG [GATT specification](https://www.bluetooth.com/wp-content/uploads/Files/Specification/HTML/Core-61/out/en/host/generic-attribute-profile--gatt-.html)
and [ATT specification](https://www.bluetooth.com/wp-content/uploads/Files/Specification/HTML/Core-61/out/en/host/attribute-protocol--att-.html).
These specification references explain the distinction; they do not qualify the
controller as a Core 6.1 implementation.

## NGM / ECUconnect family

The owner identified slot 2 of the earlier standard-probe session as their NGM adapter. The
standard capture independently contains Device Information strings `Vanille-Media`,
`ECUconnect`, `S3/V2` and `0.8.0.422`, a `nimble` GAP name and FFF1 with readable
0081/0082/FFF2/FFF3 characteristics. This matches the owner's prior app observation
and public family layout. The capture has no vendor-value reads or CoC exchange;
its ATT MTU 247 is not an observed CoC MTU. Raw addresses and captures stay private.

The later collector session reached INFO in all three captures. The two
Inspect captures used v5. Slot 3 was a v6 collection with an adapter supply of
13,712 mV and a locally completed OPEN. The Pico recorded no handle before
timeout and attempted zero of the 28 planned reads. These observations apply
to the reported S3/V2 0.8.0.422 device and the retained build only.

[NGM's product documentation](https://ngmapp.com/products/ngm-obd2-adapter)
describes the adapter as intended for its own app and excludes general
third-party diagnostics from the advertised use. It does not document how
this boundary is enforced on the wire.

The public ECUconnect family implementation was reviewed at immutable
Swift-CANyonero revision `78091bb5599c4f5e3002fbd5700b826a625e8b04`:

- [CLI source](https://github.com/Automotive-Swift/Swift-CANyonero/blob/78091bb5599c4f5e3002fbd5700b826a625e8b04/Sources/ecuconnect-tool/ECUconnect.swift)
  uses the default URL `ecuconnect-l2cap://FFF1:129`.
- [Linux L2CAP source](https://github.com/Automotive-Swift/Swift-CANyonero/blob/78091bb5599c4f5e3002fbd5700b826a625e8b04/python/ecuconnect_tool/ecuconnect_tool/linux_l2cap.py)
  uses a supplied PSM and low Bluetooth security. That path does not derive its
  PSM from this probe's descriptor table.
- [Protocol header](https://github.com/Automotive-Swift/Swift-CANyonero/blob/78091bb5599c4f5e3002fbd5700b826a625e8b04/Sources/libCANyonero/include/Protocol.hpp)
  provides the framing and command definitions. The collector's own Rust
  implementation observed INFO and voltage. OPEN acceptance remains unknown.

Decimal 129 is `0x0081`, in the dynamic SPSM range. The SIG specifies discovery of
dynamic SPSM through GATT on reconnection. The public default is a family-specific
lead. Configured 129 carried INFO in the collector captures. It was neither
discovered from GATT nor established as a universal ECUconnect port.
[L2CAP specification, Table 4.15](https://www.bluetooth.com/wp-content/uploads/Files/Specification/HTML/Core-61/out/en/host/logical-link-control-and-adaptation-protocol-specification.html).
Finding `FFF1` does not establish that PSM 129 works. The standard probe does not
open CoC channels. The explicit identity utility tries this one source-configured
candidate after fresh discovery, retaining the offered/observed limits and exact
refusal separately. It never labels the candidate as discovered. The characteristic
UUID 0081 is not evidence that its value encodes the same numeric SPSM.

The INFO-only session implements one INFO request, a bounded response and
terminal cleanup. The vendored CoC fixes cover per-frame progress,
backed receive credits, segmentation and canceled/closed ownership. See the
[implementation and verification record](../validation/ngm-identity-2026-10-24.md).
No upstream CLI command was run against the adapter: upstream `info` workflows
can include additional voltage/configuration work beyond this utility's scope.

The [separate collector](ngm-collector.md) adds a confirmed finite command
sequence. The next open question is whether raw OPEN returns a matching
handle under the revised receive-credit and timing policy. A timeout alone
cannot establish a firmware restriction or ECU refusal. Reconnect behavior,
access controls and any autonomous traffic remain unqualified. Exact DNUC
request definitions and scaling require [separate evidence](ecu-reference/README.md).

## OBDeleven 3

The owner confirmed that the twelve hexadecimal channel identifiers shown in
their OBDeleven screenshots produce live data on their ECU through OBDeleven.
That is accepted operational evidence for those OBDeleven channels. An independent
client still needs the transport, diagnostic request bytes, response layout,
units and scaling; the visible identifier alone is not a CAN arbitration address.

Keep Gen3 distinct from FirstGen and NextGen. The official Gen3 manual describes
an app/account setup flow, a six-digit PIN and BLE. It does not identify that PIN
as an SMP passkey or specify the proprietary authentication exchange.
[OBDeleven 3 manual, pages 4 and 6](https://obdeleven.com/sylius_user_manual/obdeleven3_manual/OBDeleven%203%20manual.pdf).
The instruction to select Gen3 inside the app does not establish the absence of
link security or application authentication.
[Official connection support](https://support.obdeleven.com/en/articles/5605970-why-can-t-my-phone-tablet-find-the-obdeleven-device-via-bluetooth).

Do not import legacy `0000`/`1234` assumptions, ELM framing or an older generation's
service/characteristic pair. A Gen3 inventory can identify candidate surfaces;
it cannot reveal login/cloud dependencies, keys, encrypted payload semantics,
notification framing, accepted commands or exact ECU definitions.

## Connection draft preparation

The exporter adds a [versioned Studio handoff](ble-capture-studio-handoff.md)
with a binary fingerprint, canonical UUIDs, properties, parent/CCCD links,
duplicate warnings and a shared-validated address candidate. These are derived
observations; neither NGM nor OBDeleven is assigned a profile. Future import must
preserve unknown protocol/security state, obtain a qualified implementation and
rediscover live endpoints. Current Studio has no capture importer or arbitrary
adapter profile editor.

## Next evidence, only when a concrete gap requires it

Keep separate captures for each adapter and repeat/failure attempt, with manually
recorded physical label, app/device version, ignition state, whether a phone app
was connected, and what action was taken. The firmware cannot infer that context.
Keep originals private; addresses, serial strings and standard IDs may identify
devices. Redact a sharing copy rather than altering the original evidence.

If public sources and these captures leave a specific protocol gap, a separately
scoped app-side HCI trace may help. Android documents supported HCI logging and
debugging routes; actual phone availability and redaction need checking then.
[AOSP Bluetooth debugging](https://source.android.com/docs/core/connect/bluetooth/verifying_debugging).
No phone setup, root access, new hardware purchase or RF sniffer is a prerequisite
for the current probe workflow. A future traffic capture still needs analysis;
it does not itself prove cold-start operation, cloud independence or ECU safety.
