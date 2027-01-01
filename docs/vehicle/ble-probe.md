# Standalone BLE discovery utility

`dashboard-ble-probe` is a separate, maintained firmware image for the Pico 2 W,
Pimoroni PIM715 and Adafruit 5880 encoder. It replaces the dashboard while installed
and runs without Studio, a phone or a computer. Its purpose is to collect
adapter evidence before attempting protocol integration. Four explicitly saved
captures survive power removal and can be viewed on the display or exported later
over normal USB. Photographs remain useful; the saved binary is the lossless record.

This guide's connection/read policy describes the **`ble-probe` binary**. The same
package also has a separate [NGM INFO-only image](ngm-identity.md), with distinct
entrypoint, title, USB product and linked tool marker. Enabling its Cargo feature
does not change the ordinary probe's standard-read allowlist or send INFO. Both
share controls, capture storage/export and diagnostics. A third
[NGM collector image](ngm-collector.md) retains adapter-only Inspect and separately
confirms a fixed ECU read manifest; its active CAN policy does not apply to this
standard image. Feature unification cannot change the linked tool policy.
Core 1 checks live evidence against the same linked image and revision before
accepting updates. Even if the collector feature is enabled, this image rejects
live identity and ECU evidence and cannot confirm the collector reservation.
Default firmware builds still select the dashboard.

All three tools can read [saved v1–v7 captures](ble-probe-captures.md#collection-transport-trace-v7).
The standard probe and adapter-only Inspect still write v5. A saved collector
result starts with attempted DIDs, complete replies, adapter supply and the
last command or failure. V7 also shows OPEN timing and local resource retries.
Those are historical observations only. Viewing them never sends an adapter
command. See the [offline OPEN investigation](../validation/ngm-open-2026-12-30.md).

The [2 November full audit](../validation/full-firmware-audit-2026-11-02.md)
records the shared scan/connection/HCI fixes, memory checks and offline validation.
It does not qualify physical radio behavior or resolve the observed watchdog
indication after reboot.

## Use it in the car

1. Power the Pico through USB. The display starts at full brightness and scans.
2. Close the phone app's adapter connection if the adapter stops advertising while
   connected. The utility cannot list a device that is not advertising.
3. Rotate the encoder to select a peer. The list keeps first-seen order so changing
   signal strength cannot move the selection. Four rows fit on each screen.
4. Press **X** for **Advert only**: pause and read a fresh snapshot of the selected
   advertisement without connecting. The heading is **ADVERTISEMENT**.
5. **Click the encoder**, or **hold A for two seconds**, to connect to that selected address and inspect GATT.
   During inspection, rotate to read pages as records arrive. No peer is connected
   automatically. X on a detail page provides the same **Inspect GATT** action.
   The heading changes to **ADVERTISEMENT + GATT**. Without an encoder, press
   **X → wait for Paused → X again**.
6. Wait for **Paused**. Hold **X for two seconds** to open the four capture slots.
   Select with the encoder or A/B, then tap X to save the current evidence.
   Replacing an occupied slot requires encoder click or a two-second A hold to
   confirm. A partial/error result is useful too; retain its failure context.
7. Open a saved slot with encoder click or a two-second A hold. Read its pages or
   take photographs. Y returns; holding Y for two seconds recovers scanning and
   clears live observations, while saved slots remain.
8. Later, plug normal USB into the PC, without BOOTSEL, and use the
   [capture exporter](ble-probe-captures.md#recover-captures-on-a-pc). No laptop or
   phone is required during capture in the car. Export before installing other firmware.

An advertisement older than 30 seconds cannot start an inspection: return with Y
and let scanning refresh it. Private addresses can change; an address/name is not
authenticated device identity. RSSI is signal strength, not measured distance.
Names and firmware/serial strings are untrusted peer claims. Redact unrelated
devices and private identifiers before sharing photographs publicly.

## Controls and evidence lifetime

The footer describes the action available **on the current screen**. `Click`
means pressing the encoder knob; `Turn` means rotating it. `Advert` means the
advertisement and scan-response packets already collected during scanning.
`GATT` is the additional service/characteristic inventory obtained by connecting.
The footer occupies three fixed rows below the evidence; telemetry has its own
two rows at the top. Longer explanations are here so evidence stays readable.

| Control | Device list | Evidence pages |
| --- | --- | --- |
| Encoder rotation | Select the previous/next device, clamped at the ends; does not connect | Scroll previous/next evidence page, clamped at the ends; never changes the selected device |
| Encoder click / hold A, 2 seconds | **Inspect GATT:** clear the old live inspection, stop scanning, connect to the selected device, discover GATT and allowed standard information, then disconnect | **Inspect GATT / Repeat GATT:** start the same fresh inspection for this device, reset to the first page and replace previous live GATT records |
| A / B short press | Select previous/next device; the onboard alternative to turning the encoder | Previous/next evidence page |
| X short press | **Advert only (fresh):** freeze the selected advertisement/scan response, open its first page and clear the old live GATT result; no connection is requested | **Inspect GATT / Repeat GATT:** identical to encoder click, including replacing old live GATT records |
| Hold X, 2 seconds | Open capture slots and pause the selected peer's live view | Open capture slots; does not repeat inspection |
| Y tap | Pause/resume scanning without clearing the device list | Cancel a pending inspection, finish radio cleanup and return to scanning; keeps the device list |
| Hold Y, 2 seconds | Clear the LED error latch, device list and live GATT result, then restart scanning; a terminal fault requests reset; saved slots remain | Same recovery action |

A, X and Y distinguish short presses from holds; a hold does not also perform its
short action. A two-second A hold is the onboard equivalent of encoder click,
including opening saved slots and confirming overwrite/reset. Slot selection and saved
pages wrap; live device selection and pages stop at the ends. See
[slot controls and confirmations](ble-probe-captures.md#save-open-replace-and-reset).
Both journal copies are checked before saving. An unknown journal/payload format
or malformed capture header requires explicit Reset; a supported sibling remains
openable with replacement blocked. USB and CLI recovery limits are documented
with the slot controls.

### Why the number of pages changes

**ADVERTISEMENT** contains the captured packets and decoded fields, followed by
**GATT not inspected** and a connection hint. This is an unrequested inspection,
not a failed one and not evidence that the device has zero services.
**ADVERTISEMENT + GATT** includes those packets plus the inspection's services,
characteristics and allowed Device Information values. Its status distinguishes
waiting for cleanup, connecting, discovery in progress, enumeration ended and
partial results. A timeout can leave zero or some records; it remains a partial
inspection with the error visible.

The owner's TV example used three advertisement pages and nine after finding
three services and twelve characteristics. Those counts are examples, not fixed
limits or adapter qualification. More records produce more pages as they arrive.

There is **one live GATT result plus four explicitly saved captures**. Save or
photograph needed evidence before replacing the live result. Opening a fresh advertisement view with X from
the list, starting another inspection, holding Y or restarting clears/replaces
that live result. These actions do not erase saved slots. After **Y → X**, fewer pages are therefore expected: X has opened a
new advertisement-only view. X never restores a previous inspection or connects
from the list. Use another X after Paused, or click the encoder, to inspect again.

Inspection clicks during stopping, connecting, discovering or disconnecting are
ignored; the footer says **GATT busy; please wait** and Y remains available.
Inspection is also unavailable during a terminal fault or with no selected peer.
If the selected advertisement is older than 30 seconds, the footer says the advertisement is old:
return to the list with Y, resume scanning if paused, and wait for a fresh report
before inspecting. Old advertising prevents a new connection; it does not
invalidate retained GATT evidence or prevent saving a paused result.
Y performs its short Back action on release; a long hold goes directly to recovery. Ordinary recovery
clears the catalogue/GATT evidence, including `full` and per-device report counts.
It does not reset uptime FPS or the global `lost`/`HCIbad` counters; reboot clears
all RAM-only state.
Turning in details never changes the peer being inspected. A missing encoder is
shown explicitly; onboard controls remain usable. The utility has a fixed
**320×240 landscape layout**, full backlight and its own controls, independent of
dashboard configuration and brightness preferences.

## RGB status and recovery

ATT Database Out Of Sync (`0x12`) now stops both utilities' allowed-read sequence
and retains the original failed-read evidence. It cannot be treated as an
optional unavailable value followed by more reads through invalidated handles.
No automatic rediscovery, pairing or retry was added. The dashboard already
propagates these ATT failures into disconnect; all three images also share the
[2026-11-01 L2CAP signaling corrections](../validation/ngm-identity-audit-2026-11-01.md#confirmed-corrections).

The three utilities share a [portable RGB policy](../../crates/dashboard-core/src/discovery/indicator.rs)
for the PIM715. The dashboard has separate configurable patterns. The first
matching state below wins. See the [transition and fault audit](../validation/led-state-audit.md).

| LED | Meaning |
| --- | --- |
| Fast blinking red | Terminal radio/display/progress fault; watchdog recovery is pending |
| Steady red | A probe, capacity, storage, USB, encoder, timing or watchdog error was recorded since recovery; overrides scan-only blinking |
| Slow blinking red | Only malformed HCI scan or advertisement-data reports were recorded since recovery; scanning can continue |
| Purple | A local capture directory/load/save/reset operation is pending, including one still finishing after leaving its page |
| Steady blue | Scanning for advertisements |
| Slow blinking blue | Starting, stopping scanning, connecting, inspecting, or disconnecting |
| Steady green | Paused on current live Details after all four inventory stages, valid link and timing, acknowledged normal disconnect (`0x13`/`0x16`), clean reads, no local error or loss and any required INFO and collection checks |
| Amber | Paused outside qualified live Details, including the list, collection confirmation and saved screens |

**Green means the probe finished cleanly and disconnected.** It does not mean a
connection remains open, every possible field was present, proprietary access
works, or the adapter/vehicle is healthy. An absent optional readable field is
not a read failure. Opening an old successful capture never creates live green.
An active scan remains blue under a prompt or while browsing unless a higher
priority applies. The connection must fall inside the inspection interval.
The capture format admits an observed ATT MTU of 23 through 517 bytes.
A missing MTU can be retained as partial evidence but cannot qualify green.

Cleanup acknowledgment establishes that the connection ended. Its terminal
reason is checked separately: only remote-user `0x13` or local-host `0x16` may
qualify with otherwise complete work. A timeout such as `0x22`, another reason,
or missing reason on a connected attempt cannot qualify. A receive failure
retained by the host also prevents green, even if inventory finished before it
arrived. Live/saved link pages show the code and label; an older capture keeps
its original completion flag and gains a separate termination warning.
See the [hardware evidence and shared fix](../validation/probe-termination-followup-2026-10-20.md).

**Hold Y for two seconds to acknowledge red and recover scanning.** This clears
live peers/GATT and the volatile LED latch, preserving saved captures. A later
error sets red again, including an outstanding storage operation that fails after
recovery. A short Y press, successful retry, or saving the result does not clear
red. Historical `lost`/`HCIbad` counters remain until reboot; old counter values
alone do not relatch the LED. With no current radio error, the status row says
`Slow red: scan errors` or a steady-red source such as `Red: encoder I2C`.
An actual current radio error takes precedence in that row. Scan errors are
global; the selected device is not automatically their source. A later probe or
other error changes slow red to steady red until recovery.

Detail pages include the global first recorded fault, mask and every latched
source. This is atomic recording order, not a proven root cause. If scan errors
were first, a later non-scan source is used in the steady-red header, while the
detail list preserves the original first source. With no peer, **short X opens
fault details** and pauses scanning; click/hold A cannot connect without a peer.
Y returns to scanning. Saving still requires a selected peer. New captures freeze
these global causes and the configured radio rate; legacy v1/v2 show unavailable.

Recorded errors include rejected HCI/AD reports, report/catalogue capacity loss,
GATT and allowed-read failures (including protected/unavailable values), invalid
fixed-length standard values, storage errors/unsupported captures, malformed USB
commands or a failed transfer on its current USB session, loss of an established
encoder, and invalid FPS timing. A protected read reports an access restriction,
not a defective device. Global scan errors are not attributed to the selected
peer. Empty slots, cancellation before I/O, ordinary inspection navigation,
ordinary overwrite/Reset confirmation
expiry before I/O, an encoder absent at startup, idle USB
timeouts and USB reset/unplug cancellation do not themselves latch red.
Confirmation expiry does not clear an existing fault. Actual capture-operation
timeout or clock regression still latches red, including hidden work. Canceling
an active ECU collection preserves its generation and records a failed attempt.
See the [slot workflow](ble-probe-captures.md#save-open-replace-and-reset).

Blinking uses elapsed monotonic time: working blue and scan-only red have a 500 ms half-period;
terminal red has a 125 ms half-period, sampled by the 50 ms supervisor. No display
frame count controls it. A stalled supervisor cannot promise a visible blink.
A terminal transport, display or stalled-owner fault stops watchdog feeding:
both cores/peripherals restart after approximately two seconds. A watchdog timer
reset sets red again on boot. Both images now inspect raw watchdog reason and
ROM boot type; documented nonnormal intentional ROM reboot types are distinguished
from a watchdog fault. A deliberate **NORMAL** ROM reboot, including the checked
picotool post-flash reboot, also uses the watchdog timer. It can therefore show
`Red: watchdog reset` with no valid retained stage record. The raw timer indication
alone does not prove that firmware stalled. Unknown/unavailable or ambiguous
NORMAL metadata keeps the warning conservative. `HCIbad:0` does not contradict
that warning: these are separate observations. Power removal clears the ordinary
RAM latch, but a startup stall can produce a new watchdog reset after power
returns. Only an explicit capture persists a snapshot, which does not restore
the live latch after reboot. The reset loses unsaved evidence; valid committed
slots remain. Ordinary connection/discovery timeouts
retain partial records and wait for input.

Live details (short X, even without a peer) include `BOOT RESET`: raw reason,
ROM boot type and a checked previous stage/time when available. Both firmware
routes retain Booting, Supervised or the first explicit supervisor failure in
watchdog scratch, with a checksum and commit marker. This is the last observation,
not a proven root cause, exact reset time or image identity. Power removal can
erase it. Y recovery acknowledges red while keeping the immutable boot evidence
inspectable; v4 and newer captures freeze it. No timeout or watchdog deadline was relaxed.
[Source review, limits and next physical checks](../validation/probe-slot3-discovery-2026-10-20.md).
The [slot-4 follow-up](../validation/probe-slot4-followup-2026-10-21.md)
checks the exact A2 boot ROM/picotool path and separates a successful saved TV
inspection from a different attempt's early-link `0x3E` failure. An operation
stage says where the host was waiting; it does not identify the underlying cause.

See the [LED source review and validation](../validation/probe-led-status-2026-10-19.md)
and [scan-only LED and discovery follow-up](../validation/probe-discovery-followup-2026-10-19.md),
and [pending physical checks](../validation/pico2-dnuc-runbook.md#standalone-probe-captures-and-diagnostics).

### Device names

The scanner retains a nonempty observed name when a later packet omits it.
Complete packet names take priority; otherwise a complete, untruncated cached name precedes
shortened packet names. Empty shortened fields cannot hide a usable name. After
explicit selected-peer Inspect, a successful, nonempty, non-truncated GAP Device
Name read can label that exact address/type when no complete packet name exists.
Returning to scanning retains it; Y recovery clears the live catalogue/cache.
Details and exports identify the source, cached status and boot-relative time.
Raw advertisement/response bytes always remain the latest admitted packets.

For each current scan report the catalogue checks framing and looks for names
in one pass. A complete name wins over a shortened one, and the first nonempty
field of each kind wins within a packet. Scan response wins ties between packets.
A valid name before a damaged suffix remains usable. The suffix still triggers
the advertisement fault. A zero length ends the packet, so padding cannot create
a name or fault. An old timestamp cannot replace a newer packet or its cache.

Local Name is optional advertising data. Active scanning cannot force a device
to advertise, answer with a name or accept a connection. There are no automatic
connections, manufacturer-name guesses or cross-address identity matching.
An unnamed peer may remain unnamed after Inspect. The missing TV's cause remains
unknown; the clean NEEWER capture verifies only that separate attempt.

### Rejected characteristic evidence

When the probe's application guard rejects a returned characteristic declaration, its failure pages retain
the first rejected handle, original byte length and at most 19 bytes in wire
order, alongside the query range and last accepted declaration/value handles.
A five-byte declaration contains a 16-bit UUID; a nineteen-byte declaration
contains a 128-bit UUID. Longer malformed values retain a labelled prefix.
The displayed rejected value field is explicitly **unvalidated**, and is
unavailable when fewer than three bytes arrived. No later descriptor or standard
read is attempted after this rejection. Earlier valid records remain inspectable
and saveable, including the rejection context introduced in payload v2 and
retained in current payload v5.
Lower-layer decoding can fail before a tuple reaches that guard; those failures
retain their available error context and leave rejected bytes absent.

The earlier photograph lacked the rejected tuple. The later slot-1 USB capture
contains a value handle outside the received service range. Strict rejection is
correct; the evidence does not identify where the inconsistency originated.
See the [transport follow-up](../hardware/cyw43-transport-follow-up.md).
HCI `0x16` describes local-host
termination during cleanup, not the original declaration problem.

## Always-visible telemetry

Two fixed rows beneath the title remain visible while scanning, paused,
connecting, inspecting or showing faults. They do not replace device evidence or
change the controls. `K` means KiB, rounded up for these compact labels.

| Field | Meaning |
| --- | --- |
| FPS | Successful HAL display transfers divided by actual elapsed seconds in the latest window of at least one second; not an inverse render-time estimate |
| AVG | Total successful transfers divided by total elapsed time since probe UI startup; weighted by time, including pauses and idle windows |
| W C0 / C1 | Application task-poll work as a percentage of each core's actual wall-time window, to 0.1%; `W` means work, not whole-core utilization |
| Static | Linked static allocation / 512 KiB linker arena, including both framebuffers and the reserved 32 KiB core-1 stack |
| SP0 / SP1 | Greatest stack depth observed at task-poll boundaries / respective stack region; not a scan of stack memory or a physical high-water measurement |

FPS is **software completion, not LCD scanout**. Both rates initially show `--`
until the first complete window. Navigating, pausing scanning or clearing peers
does not reset the meter; reboot does. A paused radio still allows screen updates.
The existing 50 ms render cadence targets 20 updates/s; load can reduce that rate.
Failed transfers never add a frame, and their buffers remain quarantined.

Saved pages keep the current Pico's live header. Only the immutable
[saved evidence](ble-probe-captures.md#save-open-replace-and-reset) is reused
between frames. Missing CPU work, RAM and stack observations remain distinct
from valid zero measurements. Saving, reopening or paging does not reset
their observation windows.

Work uses the locked HAL's 1 MHz monotonic TIMER0 clock. Each top-level task is
wrapped once, including all radio child futures, and only time inside `poll` is
counted. Waiting on DMA, timers or another task is excluded. IRQ time inside a
poll is included; scheduler/IRQ work outside polls and the observer's recording
overhead are excluded. One-microsecond resolution limits tiny-poll accuracy.
Before a full window, after invalid timing, or more than two seconds after the
latest observation, work displays `--`, never an invented idle value.

The two cores publish bounded observations under one short critical section;
snapshot time and the completion counter are captured together. The lock covers
bounded timer reads and value copies/calculations, with no rendering or awaited
peripheral transactions. The current UI poll is
visible only after it returns. Stack samples can miss deeper calls between poll
boundaries. Static memory is not total live usage: do not add the framebuffers or
core-1 stack again. The RP2350 has 520 KiB physically; this linker leaves its two
4 KiB scratch banks outside the displayed 512 KiB arena.

See the [measurement contract](../performance/diagnostic-measurements.md) and
[detailed diagnostics re-audit](../validation/diagnostics-reaudit-2026-10-20.md)
for both firmware paths, numeric validity, tests and remaining device checks.

## What it collects and sends

| Item | Bound / behavior |
| --- | --- |
| Catalogue | 48 address/type identities; no eviction; excess **reports** counted as `full` |
| Scan | Legacy 1M active scan, 100 ms interval / 50 ms window; duplicate reports enabled |
| Raw advertising | Latest 31-byte advertisement and separate 31-byte scan response per peer, each with its own observation time, report kind and RSSI |
| Decoded advertising | Name, flags, advertised UUIDs, TX power, manufacturer ID; all other AD bytes remain in hex |
| Primary services | Up to 24; UUID and handle range |
| Characteristics | Up to 64 total; UUID, service, declaration/value handles, raw and decoded property flags |
| Descriptors | Up to 128 handle/UUID identities, with service and parent characteristic; only known characteristic ranges |
| Standard information | Eight Device Information fields under `180A`; GAP Device Name, Appearance and preferred connection parameters under `1800`; GATT Database Hash under `1801` |
| Values | Up to 16 read outcomes, 64 bytes each; readable-property required; raw bytes, service/handle, exact available error code and elapsed time; full buffer marked truncated conservatively |
| Link and completion | Observed connection interval, latency and supervision timeout; ATT MTU when negotiated; four stage flags, start/end timing and disconnect/cleanup outcome |
| Saved evidence | Four numbered slots; one selected peer per capture; maximum 8192 encoded bytes; binary/JSON/text USB export |
| Deadlines | Scan start 3 s; stop/terminal disconnect 5 s; connect 8 s; each ATT operation 3 s; entire GATT inspection 30 s |

[GATT](https://www.bluetooth.com/wp-content/uploads/Files/Specification/HTML/Core-61/out/en/host/generic-attribute-profile--gatt-.html)
assigns descriptors to the preceding characteristic. The selected and following
declaration/value pairs must fit the service. Enumeration excludes the next
declaration handle and skips a partial final range. A late declaration that
would reassign an admitted descriptor increments the malformed counter.
Saved evidence with a contradictory relationship is rejected.

Active scanning sends BLE scan requests to obtain scan responses. Manual inspection
sends connection, MTU, primary-service/characteristic/descriptor discovery and allowlisted
read requests, then disconnects. It **does not send OBD commands, characteristic
writes, subscription/CCCD writes, pairing, bonding or vendor authentication**.
Protected fields remain marked `Protected`; the tool does not try to unlock them.
The local `discovery-no-security` feature prevents accidental Cargo feature
unification from enabling pairing.

This is not an exhaustive Bluetooth inventory: Classic, extended-only advertising,
hidden/nonadvertising, already-connected and out-of-range devices can be absent.
Directed advertisements may target another central and fail to connect here.
Secondary services, included-service relationships, descriptor values and arbitrary
proprietary values are not read. Database Hash uses Read Using Characteristic UUID;
other allowed fields use their discovered readable handles. Appearance, preferred
parameters, System ID, PnP ID and Database Hash have fixed-length checks; malformed
lengths retain raw bytes with an explicit marker. Preferred parameters are not
the actual link parameters. ATT MTU is not L2CAP CoC MTU.
Some adapters expose their useful protocol only after authentication, so a successful
inspection does not establish NGM/OBDeleven interoperability or DNUC measurements.
See [adapter research and remaining evidence](adapter-research.md).

`lost` counts dropped host report-queue entries; `full` counts reports for new
identities when the catalogue is full, not unique omitted devices. `HCIbad` counts
scan report batches rejected by framing admission, once at the first failure.
Legacy report counts must be 1–25, data lengths at most 31 bytes, and the
declared reports must consume the complete batch. Reserved counts/lengths and
surplus bytes (including zero) are failures; valid earlier records remain.
Malformed AD fields are separately identified on their detail pages.
Limits and malformed discovery are never labelled complete.
If the underlying client's 24-service capacity is exceeded, it returns a capacity
error before publishing its service list. Valid characteristic rows already
published before a later error remain available. UUIDs use conventional displayed
order; packet hex retains wire order. Non-ASCII/control bytes display as `?` with
their original bytes retained in hex.

## Understanding failures

An inspection failure moves to the first evidence page and retains the first
cause through disconnect/cleanup. The header may show a later terminal cleanup
fault while the detailed first cause stays intact. A fresh inspection replaces
the old result; there is no automatic retry. Available fields are:

| Field | Meaning and limitation |
| --- | --- |
| GATT FAILURE / stage | Connect, MTU, services, characteristics, descriptors, standard information, receive task, connection events or whole inspection |
| Reason and `0xNN` | Exact ATT/HCI/controller hardware code when supplied by the library; absent codes are not invented |
| Stage elapsed | Monotonic operation duration when measured; excludes later publication of retained rows; absent for events without a measured start |
| Query range | The application's requested service/read range, not the remote ATT Error Response handle or internal pagination cursor |
| Last accepted decl/value | Last validated characteristic in that service, not a guess at the failed handle |
| Host ingress | First local ACL receive error that requested disconnect, when available; separate from the original operation failure |
| HCI disconnect | Raw reason from a successful controller terminal event, retained even if its event queue was full; otherwise explicitly unavailable |

Standard-read durations are frozen before publishing retained rows, including
failed reads. Reliable-queue waits can lengthen the overall inspection but cannot
inflate only the read's failure duration.

Each 3-second ATT deadline covers the **whole operation**, including all pages of
one service's characteristic query. The 30-second deadline covers the entire
inspection after connection. A timeout may follow some successful responses.
Disconnecting can originate locally or remotely; a code-less disconnect does not
identify which side caused it. Some malformed ingress is rejected by the lower
host and closes the connection before the app can see the original decode error.
The retained ingress row can explain this path. The terminal reason may arrive
during cleanup. With an existing failure it enriches evidence without replacing
the original stage or moving the selected page. Otherwise an abnormal terminal
or local receive failure opens the first failure page, even after inventory ended.
A reason caused by deliberate cleanup does not establish
the original remote cause. Failed controller disconnect status faults the host
instead of falsely admitting terminal cleanup.

Connection events are serviced during MTU startup as well as inventory. Startup
consumes early valid-shaped notifications/indications while awaiting its reply;
there are no subscribers yet. No pairing, subscription or retry is introduced.
MTU replies advertise local receive capacity separately from the negotiated
minimum; below-default capabilities retain 23. Only a matching RequestNotSupported
refusal completes the default-MTU fallback. Other errors retain their actual code.

`HCIbad` and the **GLOBAL HCI SCAN ERRORS / since boot** pages describe all scanned
devices. They retain invalid-size/value counts and the latest failed batch's scan
revision, entry position and age. Admission stops at its first bad header,
record or trailing bytes: later entries are not individually counted. Valid preceding
entries remain available. These counters do not diagnose RF quality and cannot
be attributed to the selected TV/adapter. Raw AD-field decoding and rejected GATT
records are separate checks. With no accepted peer, X opens **SCAN DIAGNOSTICS**;
rotation/A/B scroll, Y returns to scanning, and click/X cannot connect without a
peer. Otherwise the global block follows the peer evidence pages.

A global observation newer than the UI's frame snapshot displays `age unavailable`
instead of a fabricated zero age. Equal-time observations legitimately show zero.
Saved evidence displays the original boot-relative time; capture admission rejects
an observation after its capture timestamp.

The final global lines show report bytes after the count field, bytes remaining
from the failure cursor, and its declared Data_Length when a record header is
available. Invalid batch counts use position zero; surplus bytes use position
equal to the declared count. Both batch-level failures have no Data_Length.
One legacy record requires `10 + Data_Length` bytes, including RSSI.
This separates short fixed headers, missing data and missing RSSI on the next
capture. For a multi-report batch, remaining bytes also include subsequent
records. These are numeric shape diagnostics, not raw packet capture or proof of
where bytes became inconsistent. These bounds follow Bluetooth Core Vol 4 Part E
[§§5.4.4 and 7.7.65.2](https://www.bluetooth.com/wp-content/uploads/Files/Specification/HTML/Core-62/out/en/host-controller-interface/host-controller-interface-functional-specification.html).
Physical GSPI alignment bytes are removed below this boundary; they are not
optional report padding. RSSI bytes remain raw evidence, including reserved
encodings, and do not establish measurement validity.

`InvalidPeer` after reading paused evidence usually means the advertisement is
over 30 seconds old. Y returns to scanning; wait for a new report before clicking.
This rejection sends no connection request. The header does not assume staleness
for every InvalidPeer case: an unexpected connected address is also rejected.

The owner's LG TV photographs include a successful inventory, a partial result
and a later MTU disconnect after 215 ms with no available code. They do not
establish one common cause. That last elapsed time is below the 3-second ATT
deadline. Low RSSI does not establish why a host parser rejected a report.
Tests reproduced separate ATT, MTU and disconnect-state defects. Legal report
fixtures passed; the new length/connection context still needs a physical capture
to identify the particular failure path. See the [source and validation record](../validation/ble-probe-mtu-2026-10-19.md).

## Build from the command line

Use the pinned Rust compiler, MSVC/SDK and PowerShell 7.2+ on Windows.
Explicit [Setup](../configurator/setup-tools.md) installs the local Rust
`dashboard-tools` command and picotool **2.3.1** under
`target/configurator-tools/bin/`. The standalone build needs no Python,
Studio server or attached board. The wrappers verify the installed executable
and source receipt. Rerun Setup explicitly after changing the command sources.

From the repository root:

```powershell
# Fresh name for each attempt. Stock CPU150 MHz / SPI37.5 MHz is the default.
./firmware/scripts/Build-BleProbe.ps1 -Name probe-stock-01

# Owner-requested experimental profile: CPU280 MHz / SPI70 MHz / 1.30 V.
./firmware/scripts/Build-BleProbe.ps1 -Name probe-280-01 -Profile 280-70 -Expert
```

For a manual build using the current Rust sources and the same installed
converter, run `cargo run --locked -p dashboard-tools -- probe-build probe-stock-02`
at the repository root. See [all three build commands](../validation/host-tools.md#probe-identity-and-collector).

`280-70` is the owner's reported working overclock, not a safe electrical rating.
See [clock limitations](../../README.md#experimental-clock-profiles). The radio
uses its own shared integer PIO divider, now capped at **2.5 MHz GSPI** at stock
and 280 MHz CPU, independent of display SPI. This is a conservative mitigation
pending hardware retest; it does not establish a corruption root cause.

The wrapper prints the dated compiler and options, uses two Cargo jobs, clears
ambient compiler/profile/dashboard/source-identity overrides in the child process, retains stack
symbols and explicitly passes **`-C target-cpu=cortex-m33`** for
**`thumbv8m.main-none-eabihf`**. It stores commands, sources, resolved clocks, ELF,
UF2 and a separate utility image receipt under
`firmware/target/ble-probe-captures/<name>/`. To keep MSVC object paths short,
Cargo compiles in a fresh `firmware/target/bp-*` directory. After the compiler
returns, the wrapper retains this directory as `build/` inside the attempt.
A failed move leaves the original staging directory for diagnosis.
The wrapper checks source drift, radio/HAL
provenance, capture/settings boundaries, reviewed flash-lockout code, fixed buffers,
conservative stack reserves and exact UF2 payload equality. It embeds a digest of
the source inventory and checks the linked bytes against the manifest; that digest
does not mean firmware has verified its own image. It never accesses or flashes a device. Failed
attempts remain for diagnosis; use a new name after repairing the cause.

The current utility manifest is **schema 2**. Its `tool: "ble-probe"` must match
the one-byte `BLE_PROBE_TOOL_KIND` symbol in `.probe_tool` (0 for standard probe,
1 for the separate identity tool, 2 for the confirmed ECU collector). Filenames
alone do not select policy. The 32-byte source marker remains separately checked. Older schema-1 receipts require
their historical checker and do not establish admission of newly built images.
Current v5 identity and v6/v7 collection support and shared binary changes
require fresh linked receipts. See the [December linked images](../validation/strict-nightly-2026-12-27.md#linked-image-checks)
for the current checks. The historical figures below apply to earlier binaries.

For a developer compile only, from `firmware/`:

```text
cargo ble-probe
cargo ble-probe-280-70-1v30
cargo clippy --locked -p dashboard-ble-probe -- -D warnings
```

These aliases are unchecked developer builds with the default compiler options;
the checked wrapper and CI additionally use a measured binary-only inlining
option described in the [dependency review](../dependencies/probe-captures-2026-10-19.md).
The aliases build without the capture/admission wrapper and normally mark the
source identity unavailable. They inherit the
firmware Cargo debug logging filter. Build the probe separately from the
pairing-enabled dashboard; a combined all-features workspace build is deliberately
rejected. Existing `cargo pico2` and default workspace builds still target the
dashboard. Linux compilation is covered by CI; the checked capture wrapper and
physical flashing instructions here target Windows.

The checked wrapper hashes watched files relative to the checkout. Only
output and cache directories inside the watched roots are skipped. A parent
directory named `target`, `.git` or `__pycache__` cannot remove source files
from the inventory. Missing digest metadata remains distinct from malformed
input. An explicitly supplied digest must contain 64 ASCII hex digits.
After a source change, rebuild and verify the source-bound image.

## Explicit BOOTSEL flashing

1. Connect the confirmed genuine **Pico 2 W** while holding BOOTSEL. Capacity is
   owner-confirmed from the board specification; picotool's content-derived flash
   estimate does not independently measure it. The image retains the 2 MiB layout
   and excludes the four capture slots and final two settings sectors from its
   checked program/erase ranges. Export captures before replacing firmware: a
   dashboard, older image or erase-all operation may use or erase that region.
2. Select the exact USB serial (Windows Device Manager hardware instance path,
   `USB\VID_2E8A&PID_000F\<serial>`). Check `picotool info -d --debug` and
   `picotool partition info` with that selector: RP2350 A2/A3/A4, ARM available,
   secure boot off, both debug enables on, no partition table and secure ARM UF2
   allowed. Stop on ambiguous devices, unexpected state or failed commands.
3. Recheck the frozen image against current source before programming:

```powershell
$capture = './firmware/target/ble-probe-captures/probe-280-01'
cargo run --locked -p dashboard-tools -- probe-image "$capture/ble-probe.elf" "$capture/ble-probe.uf2" "$capture/manifest.json" --result "$capture/preflash.json"
if ($LASTEXITCODE -ne 0) { throw 'Image checks failed' }
$tool = './target/configurator-tools/bin/picotool.exe'
$manifest = Get-Content "$capture/manifest.json" -Raw | ConvertFrom-Json
if ((Get-FileHash $tool -Algorithm SHA256).Hash.ToLowerInvariant() -ne $manifest.converter_sha256) {
    throw 'Picotool changed since the checked build'
}
$selector = @('--vid', '0x2e8a', '--pid', '0x000f', '--ser', '<your-serial>')
& $tool info -d --debug @selector
if ($LASTEXITCODE -ne 0) { throw 'Device inspection failed' }
& $tool partition info @selector
if ($LASTEXITCODE -ne 0) { throw 'Partition inspection failed' }
```

4. After the device checks above, execute these **separate stages**. The
   `--ignore-partitions` load option is appropriate only after confirming the
   supported unpartitioned device state. Recheck identity before verification
   and reboot if the USB device was disconnected or changed.

```powershell
& $tool load -u --ignore-partitions "$capture/ble-probe.elf" -t elf @selector
if ($LASTEXITCODE -ne 0) { throw 'Transfer failed; do not reboot or retry automatically' }
& $tool verify "$capture/ble-probe.elf" -t elf @selector
if ($LASTEXITCODE -ne 0) { throw 'Verification failed; do not reboot' }
& $tool reboot -a -c arm @selector
if ($LASTEXITCODE -ne 0) { throw 'Reboot outcome needs inspection' }
```

Check the command output as well as exit codes: transfer and every verification
range must complete. Interruption leaves an unknown write outcome and must not
automatically resume. BOOTSEL can restore the normal dashboard later using its
own checked firmware artifact. A successful flash/readback is separate from
physical radio, encoder, display and overclock qualification.

## Rendering gallery

Actual shared RGB565 renderer output, with **synthetic peers and values**.
The header represents current synthetic running diagnostics; saved-page bodies
contain frozen boot-relative evidence. None of these values are hardware
measurements or observations of an actual adapter:

| Scan-only error latch | Rejected declaration | Continued failure context |
| --- | --- | --- |
| ![Synthetic slow-red scan-error hint](../images/ble-probe/scan-latched-synthetic.png) | ![Synthetic rejected tuple, not a TV diagnosis](../images/ble-probe/rejected-declaration-synthetic.png) | ![Synthetic paginated failure context](../images/ble-probe/rejected-context-synthetic.png) |

| Latched encoder fault and configured radio clock |
| --- |
| ![Synthetic encoder I2C error with a configured 2.5 MHz radio clock](../images/ble-probe/fault-ledger-synthetic.png) |

| Raw reset / ROM boot type | Retained previous stage and limits |
| --- | --- |
| ![Synthetic watchdog metadata, not a physical reset diagnosis](../images/ble-probe/reset-evidence-0-synthetic.png) | ![Synthetic prior stage and boot-relative observation time](../images/ble-probe/reset-evidence-1-synthetic.png) |

| Scanning | Paused photo view | Peer and name source |
| --- | --- | --- |
| ![Synthetic scan list](../images/ble-probe/scan-synthetic.png) | ![Synthetic paused list](../images/ble-probe/paused-synthetic.png) | ![Synthetic peer address, name source and observation times](../images/ble-probe/details-0-synthetic.png) |

| Fresh advertisement view | No GATT inspection requested | Explicit inspection running |
| --- | --- | --- |
| ![X opens advertisement-only evidence](../images/ble-probe/advertisement-synthetic.png) | ![Not-inspected status and connection hint](../images/ble-probe/not-inspected-synthetic.png) | ![GATT discovery with busy hints and cancellation](../images/ble-probe/inspecting-synthetic.png) |

| Raw advertisement / service UUID | Name / scan response | GATT summary / connection timing |
| --- | --- | --- |
| ![Synthetic advertisement bytes and Device Information UUID](../images/ble-probe/details-1-synthetic.png) | ![Synthetic scan response and manufacturer ID](../images/ble-probe/details-2-synthetic.png) | ![Synthetic inventory counts and connection time](../images/ble-probe/details-3-synthetic.png) |

| Link / stages / cleanup | Services / characteristics | Characteristic properties |
| --- | --- | --- |
| ![Synthetic MTU, inventory stages and disconnect reason](../images/ble-probe/details-4-synthetic.png) | ![Synthetic service and characteristic inventory](../images/ble-probe/details-5-synthetic.png) | ![Synthetic characteristic handles and read properties](../images/ble-probe/details-6-synthetic.png) |

| Descriptor / standard read | Raw bytes / ATT 05 | Database hash / fault mask |
| --- | --- | --- |
| ![Synthetic descriptor and manufacturer read](../images/ble-probe/details-7-synthetic.png) | ![Synthetic manufacturer bytes and protected System ID read](../images/ble-probe/details-8-synthetic.png) | ![Synthetic database hash bytes and empty LED fault mask](../images/ble-probe/details-9-synthetic.png) |

| Four slots | Confirm replacement | Confirm destructive Reset |
| --- | --- | --- |
| ![Synthetic capture slots](../images/ble-probe/slots-synthetic.png) | ![Synthetic overwrite confirmation](../images/ble-probe/overwrite-synthetic.png) | ![Synthetic slot reset confirmation](../images/ble-probe/erase-confirm-synthetic.png) |

| Saving | Storage failure | Readable copy / replacement blocked |
| --- | --- | --- |
| ![Synthetic save in progress](../images/ble-probe/saving-synthetic.png) | ![Synthetic storage error](../images/ble-probe/storage-error-synthetic.png) | ![Synthetic supported copy with explicit reset required](../images/ble-probe/blocked-save-synthetic.png) |

| Confirmation expired before I/O | Timed-out operation still pending | Owner finished after timeout |
| --- | --- | --- |
| ![Synthetic confirmation expiry with no mutation](../images/ble-probe/confirmation-expired-synthetic.png) | ![Synthetic timeout retaining storage ownership](../images/ble-probe/slot-timeout-pending-synthetic.png) | ![Synthetic late completion with review guidance](../images/ble-probe/slot-timeout-finished-synthetic.png) |

Reset confirmation has the [same no-I/O expiry feedback](../images/ble-probe/reset-expired-synthetic.png).
These scenes use fabricated peers and timing; they do not measure a physical save.

| Saved identity | Saved link / stages | Saved characteristic / descriptor |
| --- | --- | --- |
| ![Frozen synthetic selected identity and provenance](../images/ble-probe/saved-0-synthetic.png) | ![Frozen synthetic link and stage evidence](../images/ble-probe/saved-5-synthetic.png) | ![Frozen synthetic characteristic and descriptor](../images/ble-probe/saved-8-synthetic.png) |

| Saved raw bytes / ATT 05 | Saved configured clocks / source digest |
| --- | --- |
| ![Frozen synthetic raw bytes and exact ATT failure](../images/ble-probe/saved-9-synthetic.png) | ![Frozen synthetic producer identity](../images/ble-probe/saved-11-synthetic.png) |

| Failure stage and retained context | Global faults without a peer |
| --- | --- |
| ![Synthetic ATT failure, not a TV diagnosis](../images/ble-probe/failure-synthetic.png) | ![Synthetic first fault, latched sources and radio clock without a selected peer](../images/ble-probe/scan-errors-synthetic.png) |

| Separate local/terminal evidence | Numeric report-length evidence |
| --- | --- |
| ![Synthetic MTU failure with independent host and HCI reasons](../images/ble-probe/mtu-failure-synthetic.png) | ![Synthetic HCI report lengths](../images/ble-probe/scan-errors-lengths-synthetic.png) |

| Live terminal failure | Historical saved completion with abnormal termination |
| --- | --- |
| ![Synthetic LL timeout retained as a failure](../images/ble-probe/termination-failure-synthetic.png) | ![Synthetic saved cleanup acknowledgment with separate timeout warning](../images/ble-probe/saved-abnormal-termination-synthetic.png) |

### More probe states and saved pages

These fixtures let you compare recovery states without provoking a fault or
overwriting a real slot. The header reports the current Pico. The body of a
saved page retains the capture's observations.

| State | Synthetic screens |
| --- | --- |
| Scan and recovery | [Paused with no peers](../images/ble-probe/empty-paused-synthetic.png) · [Latched error during scanning](../images/ble-probe/error-latched-synthetic.png) · [Fault with peers](../images/ble-probe/fault-synthetic.png) · [Fault with no peers](../images/ble-probe/empty-fault-synthetic.png) · [Scan diagnostics](../images/ble-probe/reset-evidence-2-synthetic.png) |
| Browse slots | [Loading directory](../images/ble-probe/slots-loading-synthetic.png) · [Saved entry](../images/ble-probe/saved-slot-synthetic.png) · [Reading capture](../images/ble-probe/capture-loading-synthetic.png) · [Back to slots](../images/ble-probe/slots-back-synthetic.png) |
| Protect existing bytes | [Damaged or unsupported record](../images/ble-probe/slots-damaged-synthetic.png) · [Explicit protected-slot reset confirmation](../images/ble-probe/blocked-erase-confirm-synthetic.png) · [Reset pending](../images/ble-probe/resetting-synthetic.png) |
| Saved advertising data | [Reset and observation context](../images/ble-probe/saved-1-synthetic.png) · [Advertisement bytes](../images/ble-probe/saved-2-synthetic.png) · [Name and scan response](../images/ble-probe/saved-3-synthetic.png) |
| Saved inspection data | [Inventory totals](../images/ble-probe/saved-4-synthetic.png) · [Cleanup and services](../images/ble-probe/saved-6-synthetic.png) · [Characteristic properties](../images/ble-probe/saved-7-synthetic.png) · [Read result and global scan evidence](../images/ble-probe/saved-10-synthetic.png) |

### Reproduce the gallery

Run both commands from the repository root. Start with a fresh PPM directory.

```text
cargo run --locked --manifest-path host/Cargo.toml --example ble_probe_gallery -- target/ble-probe-gallery
cargo run --locked -p dashboard-tools -- gallery probe target/ble-probe-gallery target/ble-probe-png
```

The generator writes 229 synthetic PPM scenes, including identity and legacy
boundary cases. The [Rust packager](../../crates/dashboard-tools/src/gallery.rs)
uses the existing `*-synthetic.png` names in `docs/images/ble-probe/` to select
the 66 published scenes. It checks each decoded PNG against the original
320×240 RGB frame. Two [identity pages](ngm-identity.md#synthetic-renderer-gallery)
use shorter public names.

| Published file | Renderer input |
| --- | --- |
| `ngm-identity-success-synthetic.png` | `ngm-success-live-05-synthetic.ppm` |
| `ngm-identity-failure-synthetic.png` | `ngm-refused-live-01-synthetic.ppm` |

Review the PNGs in `target/ble-probe-png`. To refresh the published subset,
rerun the second command with `docs/images/ble-probe` as its final argument.
All scenes are verified before the first replacement. A publication error
can leave a partial update, so rerun the command after resolving the error.

## Implementation and verification

The probe, NGM tools and dashboard share [patched drivers and radio firmware](../dependencies/vendoring.md).
The [Bluetooth patch history](../dependencies/vendoring.md#the-bluetooth-fix-that-reached-develop)
explains why this build embeds patch `0065`.

Core 0 owns CYW43439/PIO0 SM0/DMA1, SPI0/DMA0, I2C0, four buttons, backlight,
RGB and watchdog. Core 1 owns the bounded catalogue, inspection state and renderer.
Core 0 also owns USB CDC and the capture journal. Only owned messages and exclusive
framebuffer/capture-buffer/reply references cross cores through critical-section channels.
The sole storage owner waits for the reply reference to return before processing
another request. UI/supervisor startup messages are filled once before spawning;
the argument-free measured task futures avoid duplicate stack construction.
Explicit local saves/reset use bounded flash maintenance; USB list/export is
read-only. There are no ADC/VSYS reads or extra framebuffers. Rendering targets 20 software updates/s; this is
neither measured device FPS nor panel scanout.

Connection and journal mutation now share an exclusive operation gate. Save and
Reset cannot race a selected-peer connection; mutation retains its lease through
all page restoration, and inspection retains ownership through acknowledged link
cleanup. Returning from a page does not release an unfinished storage operation.
The same rule covers the separate identity tool's CoC lifetime.

The two 153600-byte buffers circulate through FREE/render/READY/transfer/FREE.
Transfer failure retains the buffer until watchdog reset; SPI/PIO/I2C futures
owning hardware are not timeout-cancelled. Separate input/status/report queues
and bounded drain counts prevent an advertising flood from starving controls.
Core 1 drains up to eight reliable updates before handling up to 16 control
edges. It then drains up to 32 lossy scan reports in FIFO order. Each report
contains only the scan revision and raw advertisement. A pause or recovery
can revoke an earlier revision before these reports reach the catalogue.
A full report queue retains the existing FIFO, saturates the drop counter
and latches a capacity fault even when that counter has already saturated.

The renderer counts evidence rows independently of the visible ten-row window.
It expands addresses, hex, UUIDs, property labels and formatted values only
for rows in that window. Page zero always exists. At later pages each input
edge still clamps before the next edge, so reversing at the end works immediately.
Live and saved lists start with a full screen clear, then paint the highlighted
row and stripe once. Every submitted frame still transfers the complete image.
RGB qualification runs on each UI update. Unchanged activity avoids an atomic
write while fault recording and recovery retain their own atomic operations.

Request generations reject late results; scan stop and terminal connection
cleanup precede any new operation. ATT timeout abandons the entire connection.
Cleanup snapshots retained local receive and controller reason evidence after
the wait, publishes it before the end event, and keeps the first operation
failure. An acknowledged abnormal termination stays saveable and latches red;
it does not falsely report an unacknowledged cleanup or discard the inventory.
Host-runner failure retains the CYW owner while recovery resets the device.

The shared progress monitor checks input/encoder/render/transfer work; radio
liveness observes actual bus boundaries, with a separate host-start deadline.
The checked build retains nonblocking RTT stage/revision/timing logs and filters
upstream info/debug traffic. RTT needs a debug probe to collect. USB CDC exports
saved captures, not a continuous log; the journal stores selected evidence, not
an RF trace or complete event history. Flash maintenance parks participating owners
for each bounded erase/program operation and resumes them between operations.

Tests cover malformed advertisement/GATT bytes, handle/offset overflow, standard
UUID aliases, capacities, stable selection, cancellation, stale results, missing
encoder progress, radio stalls, time-based animation, clipping and pagination.
Telemetry tests also cover suspended/cancelled polls, propagated errors, irregular
windows, counter wrap, clock regression, idle frames, stale work, invalid values
and pixel isolation from list/details/footer regions.
Failure regressions cover first-cause retention, late completion/cancellation,
repeat/recovery, valid partial rows, terminal handles, exact error-code mapping
and protected/unavailable values. Tests use the production report adapter with
the locked HCI decoder, including all 256 RSSI byte patterns, mixed valid/bad
batches and both parse-error kinds. Vendor wire tests exercise valid multi-page
discovery, normal end-of-list responses, malformed tuples and response matching.
Report tests cover every legal data length, payload/RSSI truncations, maximum
event-size batches, the 25-report boundary, reserved counts/lengths, surplus
bytes, valid prefixes and missing length versus declared zero.
MTU tests cover both directions, crossed/early exchanges, all ATT error codes,
unsolicited values, one indication confirmation, local resource errors and remote
termination. Decoded HCI completion tests cover every status/reason byte; queue
overflow/drain and slot reuse check independent retained evidence. The production
session supervisor is tested with pending startup/inventory, simultaneous errors,
external cancellation, event completion and successful completion, including
dropping losing futures before cleanup. Stale context cannot cross generations.
Termination-policy tests cover all 256 reason bytes plus missing evidence,
receive faults arriving after completed inventory, first-cause retention,
inconsistent context, normal completion and recovery. The shared dashboard
policy preserves abnormal and specific operation faults during maintenance.
A deterministic 66,560-input ATT decoder sweep checks every opcode at lengths
0 through 64 with four seeded byte patterns and exhausts accepted iterators.
Explicit valid request families, empty values and 16/128-bit UUID cases check
that short-packet guards preserve valid traffic. This is bounded regression
coverage, not exhaustive enumeration of every possible packet or handler.
Maximum diagnostic values and every failure label are checked for text bounds;
pixel tests keep evidence separate from telemetry and the control footer.
CI checks stock/280 builds, strict nightly Clippy, Rust image checks and security-feature
exclusion. Software tests and conservative stack estimates do not qualify RF
interoperability, physical stack high-water, electrical margins or car data.

### Historical image measurements before persistent capture

The earlier checked 2026-10-19 build (`nightly-2026-10-18`, CPU280/SPI70, bounded info
logging) used **374632 bytes of static RAM** and left **149656 bytes for the
main stack and headroom**. Static RAM includes both 153600-byte framebuffers and
the 32768-byte core-1 stack. The largest emitted function frame was 5432 bytes;
the aggregate emitted frames totalled 19344 bytes against the unchanged 20480-byte
limit. The aggregate is a regression check, not simultaneous stack use;
the conservative named-path budgets include additional child and interrupt
reserves. These are linked-image/source-review results, not physical stack
high-water measurements. The frozen ELF, UF2, compiler options and source hashes
are recorded together by the checked wrapper.

The permanent telemetry added 440 static bytes against its preceding utility
image; the initial failure diagnostics added another 136 bytes. Retained
connection/scan context and startup supervision add 1336 bytes to that image.
A concrete pinned poll wrapper keeps each task future in one allocation;
bounded integer formatting avoids adding general float-formatting stack frames.
Synchronous ATT packet preparation keeps its temporary encoder out of the request
future. That preceding 280/70 image passed the practical image checks. These
historical figures do not describe the new capture/USB image. Its own linked
receipt must pass the unchanged memory/stack limits; host tests alone do not
establish this. CI also checks the stock profile. See the
[capture contract](ble-probe-captures.md) and
[dependency/source audit](../dependencies/probe-captures-2026-10-19.md).

References checked against actual locked sources:
[Pico 2 W datasheet](https://datasheets.raspberrypi.com/picow/pico-2-w-datasheet.pdf),
[PIM715](https://shop.pimoroni.com/products/pico-display-pack-2-8),
[Adafruit encoder pins](https://learn.adafruit.com/adafruit-i2c-qt-rotary-encoder/pinouts),
[board audit](../hardware/pico2w-board-audit.md),
[Trouble local corrections](../../firmware/vendor/trouble-host/LOCAL_PATCHES.md),
[utility ownership](../../firmware/ble-probe/src/tasks.rs),
[radio lifecycle](../../firmware/ble-probe/src/radio.rs),
[standard inventory](../../firmware/ble-probe/src/standard_radio.rs) and
[terminal cleanup](../../firmware/ble-probe/src/standard_cleanup.rs).
The [NGM modules](../../firmware/ble-probe/src/ngm_modules.rs) are included
only by the NGM entrypoints. The standard image retains its own inspection
path even in the mixed-feature build. The frame checker conservatively
charges the separate standard inspector to the nonradio total.


### Interrupted connection parameter replies

The standard probe and NGM utility may cancel a parameter reply when service work ends, a deadline expires
or an operation is canceled. If the reply has already been polled, the reviewed
BLE host stops permanently because it cannot prove that no controller write
was submitted. The existing fatal/watchdog path then recovers the device; this
can occur during an ordinary disconnect race. A stale reply rejected before its
first command poll causes no I/O. Recreating a runner does not clear the failure,
and neither cancellation nor reset is reported as clean live completion. See
[the vendor lifetime contract](../../firmware/vendor/trouble-host/LOCAL_PATCHES.md#public-connection-command-and-reply-lifetimes-2026-11-02).
