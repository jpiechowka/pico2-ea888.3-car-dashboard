# Studio controls in pictures

[Quick start](../../README.md#requirements-and-first-run) · [Studio guide](studio.md) · [Native pixels for every size](gallery.md#shared-renderer-widgets) · [Capture records](#capture-record)

These are screenshots of the production Studio build. Click a link for the full
screen or scrollable panel. All readings, peers and simulated actions are
synthetic. The [admitted image](../images/gallery/studio/admission.jpg) comes
from an actual local Demo build. The [job examples](gallery.md#follow-a-local-job)
use simulated replies. Neither involved a device scan, flash or vehicle connection.

| Workspace | Start here |
| --- | --- |
| [Views](#views) | [Sensor library](#widget-by-widget), [gauge shapes](#gauge-styles), [layout and recovery](#placement-and-repair), [warnings](#warning-rules) |
| [Device](#device) | [Physical controls](#controls-and-led), [Bluetooth](#bluetooth), [startup and artwork](#startup-and-artwork) |
| [Data & warnings](#data-and-warnings) | Shared history, sources, fuel assumptions and combined messages |
| [Diagnostics](#diagnostics) | [Time and quality](#timing-simulation), [files and JSON](#files-and-json), [traces and budgets](#events-and-measurements) |
| [Build & Flash](#build-and-flash) | Profiles, helper, compiler, artifact matching, download, storage and flash gates |
| [ECU Reference](#ecu-reference) | Search by signal, request or evidence status |

## Views

The default **Overview** fills all eight cells. Choose **+ View** to keep it intact.
Name the new view, add a tile with **+** or drag it to a free cell. The arrows
change encoder order. **Set as boot** changes the initial selection. Duplicate
copies a view, while the inspector's duplicate action copies one tile.

[![Views showing Overview, all nine library entries and the boost inspector](../images/gallery/studio/views.jpg)](../images/gallery/studio/views.jpg)

| Task | What to look for |
| --- | --- |
| [Filter sensors](../images/gallery/studio/search.jpg) | Search `oil` to see engine and gearbox oil side by side. |
| [Find / Commands](../images/gallery/studio/find.jpg) | Press **Ctrl+K** or **⌘K**. Search `boost` for matching controls and commands. Unavailable actions explain the blocker. |
| [Inspect a specific field](../images/gallery/studio/inspect-field.jpg) | Search `dwell`, choose **Inspect setting**, and check the widget index and JSON path. [Inspect across views](../images/gallery/workflows/inspected-widget-view.png) without changing the displayed view. |
| [Build a second view](../images/gallery/studio/timing-view.jpg) | A 2×2 ignition tile plus four 1×1 scalar tiles occupies eight cells. Name, boot, order and Undo/Redo controls remain above the preview. |

### Widget by widget

Use **Readout → Primary readout**. The first eight tiles have one sample each.
Ignition packs four samples in one tile. For defaults, precision, units, initial
scale and warning rules, use the [sensor table](gauges-and-colours.md#sensor-library-and-defaults).
[Native scalar images](gallery.md#scalar-channels) show only the rendered tiles.

| Library entry | Studio inspector | Reading and limitation |
| --- | --- | --- |
| BOOST REL | [Readout](../images/gallery/studio/channel-boost.jpg) · [Fixed bar, PSI and smoothing](../images/gallery/studio/dual.jpg) | Pressure relative to ambient. Only **Follow dashboard** tracks the bar/PSI control. The primary value omits the unit suffix. Label a fixed unit explicitly. |
| OIL | [Engine oil](../images/gallery/studio/channel-oil.jpg) | Engine oil temperature with independent display precision and °C/°F selection. |
| COOL | [Coolant](../images/gallery/studio/channel-coolant.jpg) | Engine coolant. A [simulated link error](../images/gallery/studio/fault.jpg) removes the fresh reading. |
| DSG OIL | [Gearbox oil](../images/gallery/studio/channel-dsg.jpg) | Gearbox temperature has its own channel. The current vehicle source is unqualified. |
| IAT | [Intake air](../images/gallery/studio/channel-iat.jpg) | Intake air temperature. Use [digit-width stress](../images/gallery/studio/widths.jpg) to inspect a tight layout. |
| EGT | [Exhaust gas](../images/gallery/studio/channel-egt.jpg) | A Demo value cannot establish a measured exhaust source. Check provenance before interpreting a rule. |
| ECU V | [Module voltage](../images/gallery/studio/channel-ecu-voltage.jpg) | Module supply voltage in volts. A battery-terminal reading would require a separate measurement. |
| LAMBDA | [Lambda and AFR](../images/gallery/studio/channel-lambda.jpg) · [AFR alone](../images/gallery/studio/afr.jpg) | AFR uses the selected fuel assumption. Compare the [zero / unavailable AFR case](../images/gallery/studio/zero.jpg). |
| IGN RETARD | [Signed degrees](../images/gallery/studio/ignition-degrees.jpg) · [OK / RET](../images/gallery/studio/ignition-status.jpg) · [Both](../images/gallery/studio/ignition.jpg) | Cylinders 1/2 above 3/4. RET uses the fresh negative sample before rounding. Each cylinder expires independently. Vehicle decoding is unavailable. |

### Gauge styles

Choose **Gauge → Gauge style** for scalar tiles. [Compare the six styles at
1×1, 2×1 and 2×2](gallery.md#scalar-styles-and-sizes). [Ignition has separate
layouts](gallery.md#ignition-retard-previews) for all three sizes in both shapes.

| Style | What changes |
| --- | --- |
| [Numeric & history](../images/gallery/studio/gauge.jpg) | Keeps optional graph, statistics and trend. Marker settings are inactive. |
| [Circular arc](../images/gallery/studio/style-arc.jpg) | A partial ring fills across the configured scale. |
| [Needle dial](../images/gallery/studio/dial.jpg) | The example includes a maximum marker, zero reference and one editable band. Marker hold is in milliseconds. |
| [Horizontal bar](../images/gallery/studio/style-horizontal.jpg) | Fills left to right. Compare the [wide 2×1 layout](../images/gallery/studio/wide.jpg). |
| [Vertical bar](../images/gallery/studio/style-vertical.jpg) | Fills from the bottom. Keep the current number visible when the bar reaches its end. |
| [Segmented bar](../images/gallery/studio/style-segmented.jpg) | Twelve blocks show position across the range. Fixed scales clamp the indicator. |

- [History & statistics](../images/gallery/studio/history.jpg) toggles the graph,
  average, extrema and trend. [Fixed graph bounds](../images/gallery/studio/graph.jpg)
  use canonical units. Gauges use a separate scale and support statistics at 2×2.
- [Widget colours](../images/gallery/studio/colors.jpg) includes inactive colour
  roles. Check foreground contrast after RGB565 conversion. A scale can have up
  to three ordered bands. Labels appear on 2×2 gauges.
- [Copy appearance and presets](../images/gallery/studio/presets.jpg) can target
  a selection, view or all widgets. [Review the proposed changes](../images/gallery/studio/preset-review.jpg)
  before Apply. Ranges, units, bands and warnings stay with their destination.
  A [named preset](../images/gallery/studio/named.jpg) starts in memory. Save or
  export it before reloading. The separate preset file holds up to 16 entries.
  [Busy controls and errors](gallery.md#action-feedback) show how to recover
  while another tab holds the storage lock.
- **Test values** includes animated Demo, [channel maxima](../images/gallery/studio/maxima.jpg),
  [minima](../images/gallery/studio/global-popup.jpg), digit stress and zero.
  **Play** and **Next sample** in Appearance exercise the look. Use
  [Timing simulation](#timing-simulation) to test elapsed warning dwell.

### Placement and repair

| Step | Action |
| --- | --- |
| [Drag a tile](../images/gallery/studio/drag.jpg) | Inspect the drop outline. Escape cancels. Keyboard users can move a focused tile with arrows, or use Delete. |
| [Use the menu](../images/gallery/studio/menu.jpg) | Right-click or press Shift+F10. Choose an explicit move or delete action. |
| [Repair overlap](../images/gallery/studio/repair.jpg) | The rejected tile stays visible. Open [configuration issues](../images/gallery/studio/issues.jpg) or [select a covered widget](../images/gallery/studio/covered.jpg). Move, resize, remove or discard the invalid edit. |
| [Review a repack](../images/gallery/studio/repack.jpg) | Check the proposed cell positions before **Apply orientation**. [Portrait](../images/gallery/studio/portrait.jpg) keeps eight cells and a horizontal 2×1. One Undo reverses the applied edit. |

### Warning rules

[Single-threshold controls](../images/gallery/studio/warning.jpg) expose trigger,
clear, dwell, priority, message, order, latch and acknowledgment snooze. A
[window rule](../images/gallery/studio/window.jpg) also needs the upper bounds.
[Lambda deviation](../images/gallery/studio/lambda-rule.jpg) includes a minimum
load. Use the [rule-specific conditions](gauges-and-colours.md#check-sample-quality-and-warnings)
when evaluating availability.

For ignition, all four cylinders share one threshold, message and timing policy.
The popup mode changes presentation only. These two examples use **Current view only**, **Channel minima** and the synthetic **Warnings** preview.

| [One warning for any cylinder](../images/gallery/studio/ignition-alert.jpg) | [Separate affected-cylinder lines](../images/gallery/studio/ignition-lines.jpg) |
| --- | --- |
| [![One Ignition retarded warning](../images/gallery/studio/global-popup.jpg)](../images/gallery/studio/global-popup.jpg) | [![Four separate cylinder warnings](../images/gallery/studio/lines-popup.jpg)](../images/gallery/studio/lines-popup.jpg) |

## Device

### Controls and LED

| Panel | Action |
| --- | --- |
| [Buttons & encoder](../images/gallery/studio/buttons.jpg) | Set the default shape, flip, tap, ordinary hold, rotation and click on Dashboard, Debug and Logs. Check onboard routes after editing. |
| [Map acknowledgment](../images/gallery/studio/mapping.jpg) | Configure an onboard Dashboard route before enabling latch or snooze. The two-second Y recovery always returns to Dashboard at Full. |
| [RGB indicator](../images/gallery/studio/indicator-timing.png) | Configure normal and warning patterns, colour, brightness, period, duty, popup synchronization and off-screen behavior. Blink timing remains editable for use whenever a lit popup is absent. |

### Bluetooth

Start with [BLE disabled](../images/gallery/studio/ble.jpg). Enter a real peer's
address and kind before enabling it. An [invalid address](../images/gallery/studio/ble-repair.jpg)
leaves a repairable draft. The [CX example](../images/gallery/studio/cx.jpg)
uses an illustrative address. Check the security requirements, reconnect option,
timeouts and command gap. MC+ and CX only initialize and identify the adapter.
**Open synthetic BLE diagnostics** jumps to the [offline fixture](#timing-simulation).
The [connection guide](ble-prototype.md) covers the test peer and unsupported addresses.

### Startup and artwork

[Play all five animations](startup-gallery.md) · [Find a frame in Studio](startup.md#preview-the-five-animations) · [Compare Studio screenshots for all five](gallery.md#configure-status-animations-and-artwork)

| Task | Check |
| --- | --- |
| [Configure playback](../images/gallery/studio/startup.jpg) | Set Boot info and Splash orientations independently. Choose the animation, duration, looping, interruption and warning LED policy. |
| [Open a retired selection](../images/gallery/studio/retired.jpg) | The disabled entry identifies the fallback. The original ID stays in the project until you choose a replacement. Undo restores that ID. |
| [Apply or discard timing](../images/gallery/studio/timing-draft.jpg) | An out-of-range 10,001 ms splash keeps the last accepted preview and blocks saving. A zero splash duration still allows the independent system check. |
| [Runner in flight](../images/gallery/studio/runner.jpg) · [Boost dial](../images/gallery/studio/seek.jpg) · [Replay startup](../images/gallery/studio/replay.jpg) | Compare a paused position with the simulated startup sequence. Inspect Loop and reduced motion separately. |
| [PNG still](../images/gallery/studio/custom.jpg) · [GIF](../images/gallery/studio/gif.jpg) · [Sprite sheet](../images/gallery/studio/sheet.jpg) | Under **Custom artwork**, choose fit, matte, sampling rate, clip and any format-specific settings. Only the bounded converted pixels enter firmware. |
| [Original backing available](../images/gallery/studio/artwork-source.jpg) | Changing Splash shape retains the existing pixels. Try **Reconvert original with recorded fit and timing**. A stored reference still needs a successful read. |
| [Converted-only import](../images/gallery/studio/artwork-converted.jpg) | Reimport the source, restore the previous shape or Undo. A mounting flip alone needs no reconversion. |

## Data and warnings

- [Channel history and Fuel & AFR](../images/gallery/studio/data.jpg) shows
  durations for eight scalar channels and the gasoline-equivalent basis.
  Each channel has 60 shared timed buckets. Changing its duration clears those
  buckets. Smoothing affects display only.
- [Ethanol blend](../images/gallery/studio/blend.jpg) adds percentage basis,
  composition source, density and component ratios. The fuel setting describes
  an assumption unless the operator supplied a measurement.
- [Channel sources](../images/gallery/studio/sources.jpg) shows the request,
  decoder, references, route, requested polling and freshness cap. **Why this
  source?** opens [ECU Reference](#ecu-reference). A catalogue entry cannot
  qualify a vehicle signal.
- [Combined warnings](../images/gallery/studio/combined.jpg) controls the view
  scope, page interval and rule order. Use **Inspect rule** to edit the owner.
  Compare a [single warning](../images/gallery/studio/quality.jpg) with the
  [three-message list](../images/gallery/studio/list.jpg). Cylinder lines use
  their own page and the ignition widget's colours.

## Diagnostics

### Timing simulation

Choose a scenario, advance time and select **Render / submit current screen**.
**Complete submitted frame** commits the pending presentation. A new scenario
starts a new source session. A tab change preserves the current simulation.

| Exercise | What the screenshot demonstrates |
| --- | --- |
| [Dashboard](../images/gallery/studio/playback.jpg) · [Debug](../images/gallery/studio/debug.jpg) · [Logs](../images/gallery/studio/logs.jpg) | Tap Y under the default mapping, submit and complete each screen. Hardware-only statistics stay unavailable. |
| [Brightness feedback](../images/gallery/studio/button.jpg) | Encoder click moves Full to Dim. Test multi-button presses and cancellation separately. Protected Y recovery restores Full. |
| [Dropped completion](../images/gallery/studio/pending.jpg) | One submitted buffer is pending. Complete or retry its exact pixels before treating it as presented. |
| [Delayed reset](../images/gallery/studio/ack.jpg) | Default B requests statistics reset. Deliver the matching token or acknowledge the current reset. Warning-page acknowledgment is independent. |
| [Sample controls](../images/gallery/studio/samples.jpg) | Send a manual value, diagnostic value, non-finite value, backdated timestamp or fault. Inspect last good sample, source and shared history. |
| [Missing](../images/gallery/studio/missing.jpg) · [Stale](../images/gallery/studio/stale.jpg) · [Fault](../images/gallery/studio/fault.jpg) | Compare absence, expiry and link failure. The [warning scenario](../images/gallery/studio/warning-sim.jpg) uses configured timing. |
| [Fragmented BLE reply](../images/gallery/studio/ble-fixture.jpg) · [Notification loss](../images/gallery/studio/ble-loss.jpg) | Connect the synthetic peer and begin a reply. Deliver fragments, expire the deadline, inject an old epoch or drop a notification. The fixture never opens Bluetooth. |

### Files and JSON

[Configuration files](../images/gallery/studio/files.jpg) offers a complete
project, a converted-only copy, and dashboard-only binary or JSON. **Save here**
uses the current browser and origin. Keep a portable backup before moving
computers or clearing browser storage. A [rejected project](../images/gallery/studio/import-error.jpg)
preserves the current project.

[Open JSON](../images/gallery/studio/json.jpg), edit a view name and open the
[structural diff](../images/gallery/studio/diff.jpg). The example changes
`/views/0/name` from Overview to Gauges. Apply commits a valid draft. Discard
restores the accepted state. [Incomplete JSON](../images/gallery/studio/json-invalid.jpg)
shows an error and disables Apply. See [project limits](projects.md).

### Events and measurements

- [Event log](../images/gallery/studio/events.jpg) filters by severity, category
  and text. Pause, resume, clear, copy or download the filtered JSONL.
  [Browser errors and console options](../images/gallery/studio/job-events.png)
  show how to isolate failed requests. The [terminal relay](ecu-reference.md#diagnostic-context-while-researching)
  and browser console have separate switches.
- [Browser performance trace](../images/gallery/studio/perf.jpg) records local
  edits. Start, interact with the preview, stop and export. The timing measures
  browser work and scheduling. It cannot measure Pico rendering or scanout.
- [Measurements](../images/gallery/studio/measure.jpg) reports encoded sizes,
  saved overhead, sources, units and widget capabilities. Compare
  [partly filled](../images/gallery/studio/occupancy.jpg), [mixed orientation](../images/gallery/studio/mixed.jpg)
  and [narrow](../images/gallery/studio/narrow.jpg) layouts. Use Build & Flash
  for firmware artifacts.

## Build and flash

Use the [Windows setup](setup-tools.md) and [build guide](building.md).
Run `./configurator/Studio.ps1 -Serve -IncludeHelper` for one console.
The editor runs on loopback port 8080. The helper listens on
`127.0.0.1:8765`. Building, downloading and flashing are separate actions.

| Step | What to check |
| --- | --- |
| [Review the build panel](../images/gallery/studio/build.jpg) | Choose Demo or [BLE prototype](../images/gallery/studio/profile.jpg). Review job logs, cancel or download a PowerShell build recipe. |
| [Resolve the hardware settings](../images/gallery/studio/options.jpg) | Compare requested and actual SPI, CPU and voltage setpoint. Expand the clock divisors, optimization, outline, display path, tracing and normalized inputs. |
| [Preview outline selection](../images/gallery/studio/outline-options.png) | Change **Simple outline** under rendering options. Check [both outlines](building.md#preview-the-selected-outline) on a contrasting background. |
| [Expert custom clocks](../images/gallery/studio/custom-clocks.jpg) | Check PLL and divider results. Software admission cannot establish hardware safety. |
| [Connect](../images/gallery/studio/connected.jpg) · [Check prerequisites](../images/gallery/studio/ready.jpg) | Connection reads status. Check tools explicitly. The screenshot keeps the local tool paths collapsed and the BOOTSEL device list unscanned. |
| [Follow a job](../images/gallery/studio/job-progress.png) | Match the job ID and stage. Two passed stages out of four can still leave most of the work ahead. |
| [Failed compilation](../images/gallery/studio/job-failed.png) · [Job logs](../images/gallery/studio/job-log.png) | Review the failed stage, skipped validation and lost output. Save the selected job with **Download logs**. |
| [Interrupted connection](../images/gallery/studio/job-reconnect.png) | **Last known** marks a snapshot. [Check the same job](building.md#reading-progress-and-recovering-from-failure) before retrying. |
| [Admitted Demo file](../images/gallery/studio/admission.jpg) | Build the accepted snapshot, review image checks and hashes, then download the verified UF2. An uninspected device cannot be flashed. |
| [Different project or options](../images/gallery/studio/older-build.jpg) | Switching to BLE keeps the older Demo download available. Rebuild to obtain a matching image. |
| [Build storage](../images/gallery/studio/storage.jpg) | Refresh to inspect retained attempts, quotas and cleanup eligibility. An in-use file stays protected. |

The connected screenshots show the controls for discovery, inspection, flash
history and programming in their **unavailable or idle states**. The [device
runbook](../validation/pico2-dnuc-runbook.md) covers board confirmation,
transfer, verification and reboot. No live device state or successful flash is
depicted.

## ECU Reference

[Search for boost](../images/gallery/studio/ecu.jpg). Filter by section or
evidence status and compare the selected definition with its cited sources.
The MAP/BARO route shows an unresolved conflict, while the Simos pair remains
a candidate. This workspace is read-only. See the [signal catalogue](../vehicle/ecu-reference/signals.md).

## Capture record

The outline panel was captured in an isolated Edge session at 1600×1150 on
1 January 2027 with the release Wasm browser-test build. The adjacent
synthetic comparison uses output from the shared Studio renderer.
The following sets use isolated Edge profiles and production Wasm builds captured on
30 December 2026. The manifests record image dimensions and SHA-256 digests.

- [Startup, timing and retired selections](../images/gallery/workflows/startup-capture.json)
  use `940a6803` for the runner, boost dial and timing draft. The other startup
  screenshots use `ffaa843a`. The manifest identifies the build for each image.
- [Feedback, job panels and event log](../images/gallery/studio/job-capture.json) at
  [`69149d91`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/commit/69149d91767c2a9562a880b9e30b7a8255a0b340)
  use browser storage and simulated helper replies. See the [interaction review](interaction-audit.md)
  and [job walkthrough](gallery.md#follow-a-local-job).
- [Editor and checked Demo download](../images/gallery/studio/capture.json) at
  [`a4bb345a`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/commit/a4bb345a1152800d8d5a8703ab4b214fc3d45a2f)
  show earlier helper instructions. The download came from the Windows helper.
  Times, hashes and storage use describe that run. Browser readings and ECU
  examples are synthetic.
