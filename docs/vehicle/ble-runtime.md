# USB-powered BLE prototype

Implementation contract, updated 2026-10-19. The supported board remains Raspberry Pi
Pico 2 W / RP2350 Cortex-M33 with PIM715 and the retained Adafruit 5880 encoder.
The selected [hardware arrangement](../../hardware/README.md) powers the dashboard
from USB and removes the proposed Longan/Pololu/protection-board assembly.

**No live DNUC measurements are enabled.** MC+ and CX profiles initialize and
identify an adapter only. They send no diagnostic ECU requests, capability scans,
security unlocks, writes or actuator commands. Adapter initialization is not an
electrical listen-only certification. No physical radio, vehicle, power, pairing,
sleep or display-timing test is established by this software prototype.

## Entry and profiles

`ble-obd` selects the firmware transport. Studio's Vehicle build route uses it;
`demo`, `ble-obd` and historical `longan-rx12` cannot be combined. A no-backend
build remains valid and displays unavailable vehicle channels. BLE is disabled
in new configurations and imports from dashboard schemas 1–5. The
[schema 6 migration](../../crates/dashboard-config/src/legacy_v6.rs) preserves
the BLE settings, including the enable flag. Enabling requires an explicit
public or static-random peer address; rotating private peer addresses are not
supported. Matching a name is insufficient.

The shared schema bounds connect/discovery timeout to 5–30 s, response timeout
to 250–5000 ms and the inter-command gap to 10–200 ms. Defaults are 10 s, 1500 ms and 20 ms.
These are software budgets, not measurements of adapter or ECU latency.

| Profile | Service | Notify / write | Admitted traffic |
| --- | --- | --- | --- |
| vLinker MC+ | `18F0` | `2AF0` / `2AF1` | Allowlisted initialization and `ATI` |
| OBDLink CX | `FFF0` | `FFF1` / `FFF2` | Same adapter-only traffic, with encryption required |
| Test peer | Private 128-bit service below | Private RX / TX | Initialization, identity and synthetic coolant fixture |

The test service bytes in HCI little-endian order are
`01 00 C8 0E 88 EA 52 A8 2F 43 C2 AE 00 00 88 EA`.
The RX/TX characteristic UUIDs replace byte index 12 with 1/2. The firmware must
discover this service before any synthetic request; selecting MC+ or CX never
selects synthetic operation. A spoofed peer is not ECU qualification.

The shared [ELM session](ble-protocol.md) admits a fixed initialization sequence:
`ATE0 ATL0 ATS1 ATH1 ATD1 ATM0 ATSP6 ATCEA ATCAF0 ATCFC1 ATSH7E0 ATCRA7E8`.
Each command must complete with the expected response and prompt before the next.
There is no free-text AT or diagnostic command entry point. `ATI` identifies the
adapter; an `OK` or model string does not prove command fidelity or ECU support.

After initialization, real profiles repeat identity after a 2 s gap. TestPeer uses
synthetic coolant requests after at least 100 ms, also respecting the configured
gap. The separate shared fair scheduler supports future qualified channels, but
is not a live DNUC polling plan. Neither path publishes `VehicleData`: firmware
acquisition remains unknown, and the header reports **BLE ONLY** or **TEST PEER**.
The Studio transport simulator is synthetic diagnostics, separate from its
synthetic dashboard sample controls. No connection failure switches to demo data.

## Resources and ownership

| Resource | Owner and bound |
| --- | --- |
| CYW power/data/CS/clock | Core 0 radio task, GP23/24/25/29 |
| Radio SPI engine | PIO0 SM0 / PIO IRQ0, DMA1; display remains SPI0/DMA0 |
| Trouble host, GATT and ELM session | Core 0; one connection, one transaction in flight |
| Default ATT packet pool | Eight 251-byte packet buffers |
| Client notifications | Four 244-byte values; observable overflow/loss |
| CYW HCI staging | Four 272-byte RX and four 272-byte TX buffers in Bluetooth-only mode |
| ELM parsing | 64-byte line, 64-byte diagnostic/identity result, 1024-byte transaction input |
| Cross-core diagnostics | Compact mutex-protected snapshot; no credentials or payload log |
| Display | Existing two 153600-byte RGB565 framebuffers; no third buffer |

Sizes in this table are payload bounds, not complete allocation totals. Task
futures, packet metadata, security state and call stacks must be included in
[linked image admission](../performance/memory-layout.md). Host `size_of` and
Criterion results in [protocol evidence](ble-protocol.md) do not establish ARM
stack high-water, radio throughput or panel FPS. Stock and 280 MHz images require
their own exact source/configuration-bound checks.

The shared integer PIO divider is `ceil(clk_sys / 5 MHz)` because the GSPI clock
uses two PIO cycles. This conservatively caps radio GSPI at **2.5 MHz** without
fractional short cycles: divider 30 at CPU150 MHz and 56 at CPU280 MHz. Both the
dashboard and probe use actual clock-tree values; LCD SPI is independent.
This is a [receive-corruption mitigation](../hardware/cyw43-transport-follow-up.md),
not measured electrical margin or a proved fix. Initialization and liveness
deadlines remain unchanged and require physical qualification at the new speed.
No ADC task samples shared GP29 during radio use. The onboard W LED and SMPS/VBUS
WL_GPIO functions remain separate from PIM715's GP26/27/28 RGB LED.

The [vendored BLE stack](../dependencies/vendoring.md) includes local changes
to CYW43 0.7.0, bt-hci 0.10.1 and Trouble 0.8.0. The controller's
[Bluetooth patch 0065](../dependencies/vendoring.md#the-bluetooth-fix-that-reached-develop)
has a separate history. The firmware lockfile, vendor provenance manifests and
radio-binary manifest identify exact inputs. Helper and target-capture source
identity include the complete `firmware/vendor/` subtree, including radio binaries
and nested files. This does not rely on an untracked local firmware download.
The [radio dependency review](../dependencies/radio-review-2026-10-18.md) records
the retained buffer bounds, compatibility constraints and reviewed repairs.
The [2 November full audit](../validation/full-firmware-audit-2026-11-02.md)
records the subsequent shared host/HCI lifetime repairs, cryptography migration,
radio-buffer review and fresh linked-image admission. Older image measurements
remain dated evidence, not current allocation guarantees.

## Stream, deadlines and connection lifetime

The shared ATT client validates nonzero, ordered, nonoverlapping service ranges
and characteristic declaration/value bounds before the dashboard selects adapter
endpoints. Mixed 16/128-bit service UUID responses advance from the last group's
inclusive end; legal gaps do not trigger backward queries. A characteristic's
descriptor range stops before the next declaration, including sparse handles.
Terminal handle `FFFF` cannot wrap a descriptor query to zero. Capacity exhaustion
is an explicit failure; incomplete service discovery does not publish new cached
services. Both security-enabled dashboard and no-pairing probe feature graphs
have wire-level regression coverage in the
[discovery follow-up](../validation/probe-discovery-followup-2026-10-19.md).
These checks do not qualify an adapter or add permitted vehicle traffic.

GATT writes use at most 20 bytes, covering the minimum ATT MTU 23. Discovery
requires Notify and prefers Write with response. Only MC+ may use Write without
response when that is its advertised write capability; CX and TestPeer require
acknowledged writes. A failed write never triggers a write-type fallback. Both
modes still require the expected ELM reply and prompt within the same deadline.
Notifications can arrive before the write response; they remain in a
bounded queue until `sent(token)` acknowledges the complete command. A notification
is an arbitrary fragment, never an assumed complete reply. CR/LF, echo, CAN header,
DLC, ISO-TP length/sequence and final prompt are parsed explicitly.

The session checks connection epoch, notification sequence and command generation.
Overflow, lost bytes, malformed/foreign replies, timeout or clock regression
invalidate the session. It cannot time out a command then accept a late reply as
that command's success. NRC pending never extends the original deadline. Idle
notifications are consumed; unsolicited non-CR/LF bytes fail the stream. A bounded
queue drain precedes each new command. Loss before the ELM parser must also fail
closed at the HCI/ACL/GATT boundary.

The shared Trouble receive path now returns malformed known HCI events as a
bounded decode fault, ignores unknown LE subevents, and preserves the raw
controller Hardware Error byte. The dashboard log retains that compact cause
before existing fault recovery. Failed connection-complete events retain their
status even when the event's other, undefined fields contain invalid values;
success still requires full decoding. These repairs also serve the standalone
probe. Actual receive-loop and ring fixtures cover both feature graphs; this
does not identify the source of the probe's photographed short scan reports.

Each connection attempt has a checked new epoch. Reconnection requires a fresh
GATT client, subscription and initialization. The lifecycle contract requires
actual controller disconnection and settled create/cancel procedures before a
new attempt. A request to disconnect is not completion. Canceled create attempts
must quarantine any late successful connection, and the host runner must remain
alive to process cancellation while terminal status is reported. Cleanup has a 5 s
bound; a stalled host/controller must request watchdog recovery even when the
radio bus still makes progress. Runtime and vendor regression gates must cover
these races together before physical acceptance.

Automatic reconnect starts at 1 s and doubles to a 10 s cap; successful adapter
readiness resets it. Disabled automatic reconnect ends in Fault after cleanup.
Link state is bounded: Disabled, Starting, Connecting, Securing, Discovering,
Identifying, AdapterReady, SyntheticReady, Backoff, Maintenance or Fault. Snapshot
counts, epoch and last software transaction latency describe transport activity,
not vehicle freshness. The ELM wire has no transaction identifier: local tokens
cannot prove that an identical response is new or flush an adapter's hidden FIFO.

## Security and bonds

CX requires an encrypted link before GATT adapter traffic. Encryption is checked
again before each write chunk and received notification. The linked stack uses
LE Secure Connections; legacy pairing is not enabled as a fallback. Controller
`LeRand` seeds the host security RNG during startup. Pairing failure, lost bond,
unsupported interactive pairing or encryption loss terminates the session.

Deferred security work carries a checked connection lifetime in addition to its
reusable controller handle. Stale queued key/encryption requests are discarded;
stale bond notifications cannot change a replacement link or restore a removed
identity/IRK to controller privacy state. Lifetimes never wrap: exhausted lifetime
space rejects further connection admission. If a link closes after its security
HCI command has been polled, the host terminates conservatively because the
controller interface cannot establish whether submission occurred. The dashboard
latches the runner failure and uses its existing watchdog recovery. Even an
ordinary pairing disconnect can therefore reset the dashboard in this narrow
race; neither canceling the future nor restarting the same host is safe recovery.
This policy is absent from the no-pairing discovery utilities.

The host has NoInputNoOutput capabilities and one volatile bond slot. Just Works
encryption does not authenticate against an active MITM. Bond secrets are absent
from portable projects and logs and are not persisted in settings flash. Pico
restart loses them, so CX rebonding may require its power-on pairing window.
Physical CX compatibility, current firmware pairing behavior and repeated restart
remain test gates. The MC+ profile does not require encryption; its current-unit
access control is unqualified. A Classic Bluetooth PIN is not evidence of BLE
security.

## Flash, cancellation and watchdog

The radio task retains the bus owner rather than canceling a DMA operation.
Its maintenance hook runs between completed CYW bus operations. Park requires
CS high, DMA1 idle, a self chain target and the required interrupt context. The
shared [flash guard](../../firmware/pico2/src/flash_guard.rs) independently checks radio idle and all DMA channels before a
synchronous flash operation. Radio is an additional participant in the existing
acquisition/input/display flash coordination; both framebuffers retain their
ownership rules.

Park changes a checked generation so connections and sessions spanning the pause
are invalidated, including a rejected save. The bus stays parked through the
maintenance command and acknowledges resume before new bus work. This is a bus
barrier, not a claim that the dongle or controller FIFO was flushed. Tests must
cover pending connects, writes, notifications, security and teardown at the pause.

After acknowledged disconnect, maintenance suppresses admission cancellation's
generic `Transport` only with controller reason `0x13`/`0x16` and no retained
local receive fault. Specific operation faults survive, as do missing/abnormal
reasons and ingress failures. An active session's unexpected disconnect remains
a fault even with a normal reason. A once-per-connection log records
`BLE <epoch> END <hex-or-??> RX<0-or-1>`; `RX1` means a retained local receive
fault. Unknown reason is distinct from zero. The bounded log ring can evict old
records; this is not a persistent event trace. See the
[shared termination review](../validation/probe-termination-followup-2026-10-20.md).

Even disabled BLE retains power/CS ownership and participates in the barrier.
Enabled startup gets a 10 s software progress budget; after startup, 500 ms without
a completed radio boundary latches failure. The existing maintenance watchdog
grant bounds the pause and withholds ordinary feeds. A stalled DMA owner is
recovered by hardware reset, not by canceling the future and reusing its channel.
Warm-reset electrical states, actual flash pauses and watchdog reset behavior
remain physical checks.

Both images use the same checked watchdog reset classifier and retained record.
It snapshots raw reason/ROM boot type, preserves the first explicit supervisor
failure before logging, and records the last Booting/Supervised stage otherwise.
The existing 15-second hardware startup and two-second supervised periods stay
unchanged. The dashboard's boot log uses the classifier; detailed raw/stage
evidence is exposed by the probe and capture v4. A zero watchdog reason is `OTHER`,
not a guaranteed power-on reset. Missing/corrupt scratch or unknown ROM metadata
remains unavailable/conservative. A controlled NORMAL ROM reboot can use the
watchdog timer and overwrite the retained record, so `WD TIMEOUT` identifies
the reset mechanism without proving that the application missed a feed. This
ambiguity is shared by dashboard and probe; the dashboard warning LED policy
remains separate. See the [exact post-flash source trace](../validation/probe-slot4-followup-2026-10-21.md#post-flash-watchdog-evidence)
and the
[shared reset source and ownership audit](../validation/probe-slot3-discovery-2026-10-20.md).

## Verification boundaries

- Shared host tests cover fragmented replies, every frame split, loss, overflow,
  echo/prompt ordering, negative replies, epochs, time reversal, exhaustion,
  request lengths/units and bounded scheduling. These are synthetic fixtures.
- Vendor and runtime gates must cover create cancellation on both sides of the
  controller event, disconnected-state semantics, full ingress queues, notification
  arrival before CCCD/write responses, security transitions and terminal cleanup.
  Source inspection alone does not prove the composed async execution.
- Native/Wasm Studio checks and actual browser interactions establish editor and
  simulator behavior. ARM compile/link/image checks establish software/resource
  admission for the exact artifact. Neither executes a radio or ECU.
- Future authorized no-car bench tests need a real synthetic BLE peer, USB-powered
  Pico/display/encoder, observed negotiated MTU/interval/security, forced loss,
  reconnect, flash pause and reset cases. Do not substitute host timings for them.
- No adapter purchase, physical flashing or vehicle communication was performed.
  DNUC request/address/decoder and
  alarm qualification remains governed by [sample quality](sample-quality.md).

Automatic adapter sleep and vehicle-off behavior remain unqualified. The current
2 s identity loop is ongoing adapter traffic and may prevent inactivity sleep.
Turning off dashboard USB does not remove dongle power. Read-only commands do
not certify vehicle-port fault safety. Retain explicit physical disconnection for
long parking. Actual MC+ characteristic properties and either adapter's timing
remain physical qualification gates; the referenced MC+ integration uses Write
without response, while CX explicitly documents both write types.

## Source record

External references reviewed on 18 October 2026 and the corresponding
repository sources follow. See the [December review](../dependencies/vendoring.md)
for subsequent changes to the drivers and radio files.

- [Pico 2 W datasheet](https://datasheets.raspberrypi.com/picow/pico-2-w-datasheet.pdf)
  and [board audit](../hardware/pico2w-board-audit.md): W pins and power boundaries.
- [OBDLink CX developer notes](https://support.obdlink.com/support/solutions/articles/43000746707-obdlink-cx-adapter-notes):
  UUIDs, encryption, bonding window, MTU 247, write responses and no QueuedWrites.
- [MC+ embedded configuration](https://raw.githubusercontent.com/eigger/espcomponents/master/packages/display/colorado/colorado-ble-elm327.yaml)
  and [component source](https://raw.githubusercontent.com/eigger/espcomponents/master/components/ble_elm327/ble_elm327.cpp):
  profile UUID evidence, not DNUC or exact adapter revision qualification.
- [Firmware owner](../../firmware/pico2/src/tasks/ble.rs),
  [maintenance gate](../../firmware/pico2/src/tasks/maintenance.rs),
  [recovery supervisor](../../firmware/pico2/src/tasks/recovery.rs),
  [shared session](../../crates/dashboard-core/src/ble/session.rs) and
  [configuration bounds](../../crates/dashboard-config/src/ble.rs): executable contracts.
- [CYW source provenance](../../firmware/vendor/cyw43-provenance.json),
  [HCI source provenance](../../firmware/vendor/bt-hci-provenance.json) and
  [Trouble source provenance](../../firmware/vendor/trouble-host-provenance.json):
  upstream archive identity and reviewed local changes.


### Interrupted connection parameter replies

The dashboard may cancel a parameter reply when service work ends, a deadline expires
or an operation is canceled. If the reply has already been polled, the reviewed
BLE host stops permanently because it cannot prove that no controller write
was submitted. The existing fatal/watchdog path then recovers the device; this
can occur during an ordinary disconnect race. A stale reply rejected before its
first command poll causes no I/O. Recreating a runner does not clear the failure,
and neither cancellation nor reset is reported as clean live completion. See
[the vendor lifetime contract](../../firmware/vendor/trouble-host/LOCAL_PATCHES.md#public-connection-command-and-reply-lifetimes-2026-11-02).
