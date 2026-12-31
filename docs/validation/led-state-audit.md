# RGB transitions and fault recovery

The collector, identity utility and BLE probe share an operation indicator.
The configurable dashboard and Studio simulator share a separate presentation
indicator. Neither colour scheme certifies vehicle health. This is a source and
software-test audit. It does not measure optical colour, reset transients,
carrier frequency, LCD scanout, supervision under power loss or adapter behavior.

## Probe decision order

Core1 [routes controls and events](../../firmware/ble-probe/src/ui.rs) and
[computes activity](../../crates/dashboard-core/src/discovery/indicator.rs).
The [atomic adapter](../../firmware/ble-probe/src/status.rs) publishes the activity
byte without erasing concurrently recorded faults. Core0's
[supervisor](../../firmware/ble-probe/src/tasks.rs) samples one word after checking
progress and any pending maintenance request. It inverts logical R/G/B once for
the PIM715. A later fault can arrive between sampling and the next update.
The three GPIO writes are sequential. A short-lived intermediate state need not
be visible. The 50 ms delay is a scheduling request, not a hard update bound.

| First matching condition | Emission | What changes it |
| --- | --- | --- |
| Radio Fault or supervisor failure | Fast red, 125 ms half-period | Real supervisor failure stops feeds and remains terminal until reset |
| Any non-scan fault | Steady red | Acknowledge with a two-second Y hold, or a terminal fault takes priority |
| Scan and/or advertisement fault only | Slow red, 500 ms half-period | Y recovery or any higher-priority fault |
| Storage request outstanding | Purple | Admitted matching reply, deadline or higher-priority fault |
| Scanning | Blue | A radio transition, storage or a fault |
| Starting, stopping, connecting, discovering, disconnecting | Blue, 500 ms half-period | A radio transition, storage or a fault |
| Paused, live Details with qualified success | Green | Leaving details, another action or any new fault |
| All other paused states | Red and green together, nominally amber | A new operation, a fault or return to qualified live details |

Blinking uses boot-relative milliseconds modulo 250 or 1,000. The first half
emits light. The second half is dark, including when a fault starts in that
half. No frame counter, per-transition timer or catch-up loop is involved.
A reset, loss of power or a stalled executor may prevent a visible indication.

### Radio and controls

| Event | Model and LED consequence |
| --- | --- |
| Boot | Working blue until scan acknowledgment. An ambiguous watchdog timer boot or failed flash qualification can already latch steady red. `HCIbad:0` says nothing about either fault. |
| Scan reports, peer selection | Scan remains blue unless a fault wins. Current-generation AD errors latch even if the next report replaces the bad payload. Selection alone cannot create a clean result. |
| Short Y in list | Toggle requested scanning. Stopping is working blue. Scan acknowledgment gives steady blue or paused amber. |
| Short X in list | Open evidence and request pause when a peer or diagnostics exist. No selected peer and no diagnostics is a no-op. No Inspect success follows from this route. |
| Inspect or repeat | A fresh accepted peer creates a new generation and clears the old inspection. Work stays blinking blue through teardown. No peer or a busy phase cannot start Inspect. A rejected stale peer latches a probe fault. |
| Hold B on collector | A prompt and its expired version retain the radio phase. Scanning stays blue. A paused prompt and the dismissed list are amber, even after a clean INFO. Only a new click after completed presentation and within the admission window can start collection. |
| Back during ordinary inspection | Supersedes the generation and requests scan. Stale rows and completions cannot revive green or latch a new operation failure. Fatal radio ownership failures remain global. |
| Back during active collection | Retain the operation generation, mark canceled, wait in disconnecting and retain partial evidence. A failed or canceled terminal collection latches red. A later Back after Paused can resume scan. |
| Hold Y | Clear the live catalogue, inspection and volatile fault word. Publish working blue pending a scan, or purple if storage is still outstanding. Preserve stored bytes, ownership and historical counters. A new fault can immediately relatch. A terminal supervisor failure cannot be acknowledged away. |
| Exhausted generation | Radio Fault takes precedence. Recovery cannot wrap to an earlier generation. |

Only the current selected peer on live Details can qualify. Inventory requires
all four completed stages, no rejected or omitted evidence, valid allowed reads,
an observed ATT MTU in the capture range (23 through 517 bytes), connection
inside the inspection interval, coherent termination context, actual acknowledged
cleanup and reason `0x13` or `0x16`. A partial link may have no MTU. Invalid
MTU observations are malformed. A success flag alone cannot invent a link,
a successful read or cleanup.

Identity also requires the four vendor reads, qualified channel evidence,
a fully retained and valid INFO response and clean completion within the inspection.
Collection additionally checks the active mode, all 28 complete positive replies,
the exact default session response, a locally completed CLOSE after the final row,
the closed trace, the exact retained `1F B1 00 01 handle` for this OPEN, and the
separate cleanup observations. A failed or incomplete ended extension latches red.
The archive still admits partial and legacy evidence for diagnosis. Loading it
cannot satisfy these live requirements.

### Capture and storage transitions

The [capture model](../../crates/dashboard-core/src/discovery/capture_ui.rs) owns
one request identity, operation, original slot, start time, visibility and
deadline state. The [storage owner](../../firmware/ble-probe/src/storage.rs) retains
the byte lease independently. There is no automatic flash retry.

| Edge | Effect |
| --- | --- |
| Hold X, load a readable slot, save to empty, confirm overwrite or Reset | Purple while Refresh, Load, Save or Reset is pending, unless a fault takes priority. Refresh from a populated live list can request an advertisement-only pause. Opening slots without a peer can leave the radio scanning. |
| Confirmation waiting, Back, ten-second expiry | No I/O until confirmed. Back cancels intent. Ordinary expiry is neutral. Reversed time or changed slot/revision is a storage fault. |
| Empty, no peer or busy | Neutral. An existing red indication survives. Another request cannot take ownership. |
| Back or Y during I/O | Hide navigation effects only. The original slot and request remain fenced. Background work can stay purple. |
| Thirty seconds outstanding, or reversed operation time | Invalidate uncertain labels, keep the fence and record storage red once, even off-page. A visible operation shows Timeout. Check before accepting the next queued reply, including at the boundary. Acknowledging an already reported timeout can expose purple again until the owner returns. |
| Stale or duplicate reply | Ignore it. Never release a different request. The transport must still return its byte lease. |
| Matching ID but invalid payload or wrong operation | Immediate storage red. Keep the fence. No second mutation. |
| Admitted late reply | Release the request, update the original slot as appropriate and keep the newer screen. Failure or damaged directory entries latch even if the old screen was dismissed. Success does not acknowledge prior errors. |
| Saved evidence or slots | No borrowed success. Paused is amber. A still-active radio retains its own blue indication. Returning to live Details can redisplay its independent clean result. |
| Broken park/resume/finish or health ticket | Recoverable drain or operation errors report storage failure. Terminal barrier failures retain ownership and request reset. The supervisor uses the failed result on that same sample. |

### Fault producers

| Source | Admission and lifetime |
| --- | --- |
| Scan, Advertisement | Malformed HCI batch or malformed current AD payload. Scan-only red can coexist with continuing radio work. A historical count alone is neutral. |
| Probe | Current request error, failure context, failed cleanup, incomplete enumeration, malformed inventory, failed or invalid read, failed ended identity or collection. A later clean retry cannot erase the latch. |
| Capacity | Report queue overflow, catalogue loss, omitted records, truncated values or missing retained INFO bytes. The counter can saturate without masking later events. |
| Storage | Qualification, invalid request completion, blocked or damaged slot, unsupported format, exhausted ID, changed input, clock fault, deadline, failed decode or I/O. Empty media is normal. |
| USB | Invalid command or failed current-session transfer. Idle read timeout and stale epoch after USB reset or unplug are neutral. Export has no dedicated busy colour. |
| Encoder | Loss after connection. An optional encoder absent from startup is neutral. Reconnection does not acknowledge loss. |
| Timing | Invalid display completion timeline. Restarting measurement preserves the fault. |
| Watchdog | Retained reset evidence, including ambiguous timer resets. The indication alone cannot identify a missed feed. |

The first source means first atomic recording order. Every later bit survives
activity updates. A non-scan source overrides a scan-only header. A current
radio error can take text priority. The snapshot copied into a saved capture
is historical. Diagnostic presentation and the live GPIO sampler can observe
different instants. Relaxed atomic ordering protects this **single word** only.
It does not publish unrelated payloads or transfer buffer ownership.

## Dashboard and Studio

The [shared controller](../../crates/dashboard-core/src/status_led.rs) and
[pattern settings](../../crates/dashboard-config/src/led.rs) are independent
of the probe latch.

| Edge | Effect |
| --- | --- |
| Boot | Apply normal before completed presentation. Startup can enable eligible warnings with independent timing, without granting popup acknowledgment. |
| Submit, reject, retry, retire | A newer token can become pending only when idle. A wrong buffer, stale sequence, duplicate, retired transfer or changed metadata on the unchanged path cannot replace visible evidence. |
| Exact completion | Commit the captured scene and complete startup/backlight work before applying duty. A metadata change with identical pixels still requires a transfer in firmware. |
| Dashboard | Lit synchronized warning Blink follows the completed popup, including its dark half. User feedback uses the normal pattern unless the feedback override permits eligible warnings. |
| Debug and Logs | Only the page-specific opt-in permits an eligible background warning. A stray Dashboard popup cannot supply phase, qualification or acknowledgment. |
| Dim and Off | Dim is lit. Off additionally requires the off-screen setting and any page or feedback permission. The two-stage backlight transition uses actual output. |
| Missing, stale, latched or snoozed sample | Eligibility follows the common warning state and view scope. A retained episode is distinct from fresh sensor data. A snoozed active rule can retain indication without a popup. |
| Pattern or time change | Selection changes restart the epoch. Clock reversal holds last duty. Repaints do not restart timing. Off, zero brightness or black suppress the selected output. Reduced motion makes Breathe solid. Blink keeps its timing. |

The Studio editor and field registry keep Blink period and on-time editable
with synchronization enabled. Breathe uses period only. Invalid timing remains
repairable. The simulator reports logical duty from completed scenes. Only the
[firmware PWM adapter](../../firmware/pico2/src/drivers/rgb_led.rs) owns the pads.
Dashboard hardware failure does not switch to the probe's terminal colour scheme.

## References and checks

- [Pimoroni schematic](https://cdn.shopify.com/s/files/1/0174/1800/files/pico_display_2_8_schematic.pdf?v=1728314048),
  [RP2350 GPIO table and §§12.5.2.2–3](https://datasheets.raspberrypi.com/rp2350/rp2350-datasheet.pdf),
  [Pico SDK PWM](https://www.raspberrypi.com/documentation/pico-sdk/hardware.html#pwm_set_both_levels),
  [Embassy GPIO](https://github.com/embassy-rs/embassy/blob/84444a19eb57d978e3c09fcdc8e60cdd7278eb03/embassy-rp/src/gpio.rs#L350-L358)
  and [PWM](https://github.com/embassy-rs/embassy/blob/84444a19eb57d978e3c09fcdc8e60cdd7278eb03/embassy-rp/src/pwm.rs#L530-L532).
  Compare the locked [GPIO](../../firmware/vendor/embassy-rp/src/gpio.rs) and
  [PWM](../../firmware/vendor/embassy-rp/src/pwm.rs) before changing any driver.
  PIM715 GP26/27/28 are distinct from the W onboard LED. GPIO initializes high.
  Inverted PWM uses 5A/5B/6A, TOP 9,999, compare 0 to 10,000. Running compare
  changes latch at wrap, without a promise of simultaneous cross-slice switching.
- [Embassy delay](https://github.com/embassy-rs/embassy/blob/5b9fb268e6ca989ca1698063a970134f4b7a9a4c/embassy-time/src/timer.rs#L239-L240),
  [bounded channel](https://github.com/embassy-rs/embassy/blob/5b9fb268e6ca989ca1698063a970134f4b7a9a4c/embassy-sync/src/channel.rs#L718-L731)
  and [CDC endpoints](https://github.com/embassy-rs/embassy/blob/50c6aac5b9b3b0af18f5a7d61725cc8e4d1f7acb/embassy-usb/src/class/cdc_acm.rs#L317-L320).
  Host port opening and radio connection are distinct from endpoint enablement.
- [GATT §5.2.1](https://www.bluetooth.com/wp-content/uploads/Files/Specification/HTML/Core_v6.3/out/en/host/generic-attribute-profile--gatt-.html),
  [controller reasons](https://www.bluetooth.com/wp-content/uploads/Files/Specification/HTML/Core-60/out/en/architecture%2C-change-history%2C-and-conventions/controller-error-codes.html),
  [Trouble base](https://github.com/embassy-rs/trouble/blob/42e3e04de00db3951b126741e1f3602bfdf5df47/host/src/connection_manager.rs#L695-L706)
  and the [locally patched MTU code](../../firmware/vendor/trouble-host/src/connection_manager.rs).
  The LE default is 23 bytes. The 517-byte admission bound and clean-reason
  allowlist are project policy.
- [CANyonero response](https://github.com/Automotive-Swift/Swift-CANyonero/blob/78091bb5599c4f5e3002fbd5700b826a625e8b04/Sources/libCANyonero/include/Protocol.hpp#L186-L187),
  [flow](../../firmware/ble-probe/src/collection_flow.rs) and
  [application codec](../../crates/dashboard-core/src/ble/canyonero/collection.rs).
  The host can verify a matching protocol reply, not the adapter's internal behavior.

[Probe regressions](../../host/tests/probe_status.rs) exercise every nine-bit
mask against each radio phase, storage, clean completion, supervisor override
and blink boundaries. Also run [capture](../../host/tests/probe_capture_ui.rs),
[maintenance](../../host/tests/maintenance.rs), [health](../../host/tests/progress_health.rs),
[collector flow](../../host/tests/probe_collection_flow.rs), [dashboard](../../host/tests/status_led.rs),
[Studio registry](../../configurator/tests/field_registry.rs) and the
[mounted browser cases](../../configurator/src/ui/browser_tests.rs).

## Device checks still needed

1. Compare the colour and status row after normal power-on and a ROM reboot.
   Record the reset evidence before Y. Recheck scanning and a clean Inspect.
2. With the radio paused, open the collection prompt, let it expire and
   dismiss it. The LED should remain amber. No diagnostic click is needed.
3. Use a disposable test slot on the bench to check Back during storage,
   any timeout message and the final generation. Keep power connected while
   the owner is pending. A red LED can hide purple.
4. On the dashboard, compare both blink phases, button feedback, Debug,
   Logs and Off against the [runbook](pico2-dnuc-runbook.md). Measure
   GP26/27/28 duty and start-up levels independently if validating the board.
