# Studio workflow gallery

[All Studio controls in pictures](visual-guide.md) · [Studio guide](studio.md) ·
[Project overview](../../README.md) ·
[Widget comparisons](../../README.md#widget-gallery) · [Build guide](building.md)

Browser screenshots illustrate Studio controls and their visible state. Preview
readings and shared-renderer fixtures are synthetic. No screenshot establishes
DNUC source support, physical FPS, electrical safety or a successful device flash.
Click any image to open it at full size. The [visual guide](visual-guide.md)
indexes each widget inspector and all six workspaces, including import errors,
draft repair, presets, performance traces and a checked Demo build.

## Action feedback

The [outline comparison](building.md#preview-the-selected-outline) shows how
compiler options affect the synthetic preview and the next simulated frame.

| Project export | Failed build |
| --- | --- |
| [![Project download requested](../images/gallery/studio/export-notice.png)](../images/gallery/studio/export-notice.png) | [![Build error directing the user to the job log](../images/gallery/studio/job-notice.png)](../images/gallery/studio/job-notice.png) |

**Done** confirms the action described in the toast. For an export, check
the browser's downloads to verify the file. **Error** stays visible until
dismissed, cleared or replaced. The [stage list](#follow-a-local-job) keeps
the build outcome after you dismiss its toast.

| Waiting for preset storage | Recovery on a narrow screen |
| --- | --- |
| [![Preset write waiting while export remains available](../images/gallery/studio/preset-wait.png)](../images/gallery/studio/preset-wait.png) | [![Failed project import with the old preview retained](../images/gallery/studio/mobile-import-error.png)](../images/gallery/studio/mobile-import-error.png) |

If a preset lock stays busy, [the timeout notice](../images/gallery/studio/preset-timeout.png)
offers recovery. Export the in-memory list before reloading. The mobile
example rejected an invalid project and preserved the previous dashboard.
The [capture record](visual-guide.md#capture-record) identifies the test conditions.

## Edit and repair

### Arrange a dashboard

[![Studio: arrange a dashboard](../images/gallery/studio/views.jpg)](../images/gallery/studio/views.jpg)

The Views workspace combines the sensor library, preview and inspector. Name
and order views and choose the boot view. Returning from Debug or Logs
preserves the selected view. [Compare the nine inspectors](visual-guide.md#widget-by-widget).

### Repair rejected placement

[![Studio: repair rejected placement](../images/gallery/studio/repair.jpg)](../images/gallery/studio/repair.jpg)

An invalid candidate remains inspectable. Repair overlapping placement or discard the rejected edits before export; accepted configuration remains protected.

### Reach covered widgets

[![Studio: reach covered widgets](../images/gallery/studio/covered.jpg)](../images/gallery/studio/covered.jpg)

The widget menu exposes move/delete actions and selection alternatives when a widget is covered. Resize and placement obey the effective 4×2 landscape or 2×4 portrait grid.

### Review JSON before applying

[![Structural diff before applying a view name change](../images/gallery/studio/diff.jpg)](../images/gallery/studio/diff.jpg)

JSON is a draft until Apply. Syntax/semantic errors and a valid unapplied candidate block project export; Discard returns to accepted state. Diff and resource views help inspect changes.

Complete `.eavp` exports include original artwork when available. Converted-only
exports retain usable pixels but require source reimport for conversion changes.
Dashboard-only `.eav` and JSON omit startup; importing them preserves existing
startup. Undo/Redo covers accepted project changes. Browser saving is local to
this origin and is not a portable backup. See [project storage](projects.md).

## Startup and device controls

### Configure status, animations and artwork

[![Studio: configure status, animations and artwork](../images/gallery/studio/startup.jpg)](../images/gallery/studio/startup.jpg)

Status and splash have separate timing. Splash zero leaves the independent status setting unchanged; Loop off holds the final frame. Retained originals support reconversion; only converted pixels enter firmware. Timing drafts require Apply/Discard, while malformed conversion options block conversion without replacing accepted artwork.

The [native animation gallery](startup-gallery.md) shows every built-in in
landscape and portrait. The [seek guide](startup.md#preview-the-five-animations)
gives one moment to try for each. The Studio screenshots below use the default
600 ms system check and a seek position of 1,800 ms.

| Picker | Studio preview |
| --- | --- |
| 1 · AEZAKMI | [Wanted stars cleared](../images/gallery/studio/startup.jpg) |
| 2 · SUTUTU | [Landscape compressor](../images/gallery/workflows/startup.jpg) · [Portrait compressor](../images/orientation/portrait-startup.jpg) |
| 3 · GOTTA GO FAST | [Runner in flight](../images/gallery/studio/runner.jpg) |
| 4 · HOW MUCH BOOST BRO | [Round boost dial](../images/gallery/studio/seek.jpg) |
| 5 · OOGA BOOGA: SMOL SNAIL | [Floating turbo](../images/gallery/workflows/startup-brainlet.jpg) |

When [an older selection is retired](../images/gallery/studio/retired.jpg),
Studio shows AEZAKMI and keeps the original ID. Choosing a replacement is one
undoable project edit. [Saved theme tags](startup.md#profile-files-and-builds)
are independent of display order.

### Map controls and preserve recovery

[![Studio: map controls and preserve recovery](../images/gallery/studio/buttons.jpg)](../images/gallery/studio/buttons.jpg)

Tap/hold and encoder actions are per screen. A fixed two-second Y hold restores Dashboard and Full brightness, including from Off. Full/Dim are 100%/50%; Off waits for completed feedback and its clearing frame.

### Choose normal and warning indication

[![Studio: synchronized Blink with editable background timing](../images/gallery/studio/indicator-timing.png)](../images/gallery/studio/indicator-timing.png)

Configure normal and warning colours and patterns. A synchronized Blink follows the lit warning popup. You can still edit the timing for startup and background indication. Hidden warnings cannot be acknowledged. Reduced motion holds Breathe solid and preserves explicit Blink.

The [indicator capture](../images/gallery/studio/indicator-timing.json) uses the
production editor in an isolated browser. The prior [full Device view](../images/gallery/studio/indicator.jpg)
predates the timing-control correction.

### Configure qualified warnings

[![Studio outside-window thresholds on a synthetic boost widget](../images/gallery/studio/window.jpg)](../images/gallery/studio/window.jpg)

High/Low/window rules, dwell, priority, latch and snooze use qualified raw samples. Acknowledgment targets a completed warning page, does not force an active rule clear, and is separate from statistics reset. Thresholds shown are configuration examples, not DNUC recommendations.

[Startup guide](startup.md) · [Controls](control-mapping-design.md) · [LED policy](led-policy-design.md) · [Warnings](advanced-controls.md)

## Diagnostics and source evidence

### Check layout and file budgets

[![Mixed-orientation occupancy and resource budgets](../images/gallery/studio/mixed.jpg)](../images/gallery/studio/mixed.jpg)

Open **Diagnostics → Measurements** to see the accepted configuration's encoded
size, saved-envelope overhead, view/widget counts and per-view occupancy. Each
row resolves the device default and view override independently: the example
contains a 4×2 Overview and a 2×4 Portrait view, each using all eight cells.
Drafts cannot supply export sizes; invalid edits remain repairable in the preview.
Source definitions below the table explain their runtime qualification limits.

[![Resource diagnostics at the 760-pixel breakpoint](../images/gallery/studio/narrow.jpg)](../images/gallery/studio/narrow.jpg)

At narrower widths the budget cards wrap and the occupancy table stays readable.
The 760×1110 check had no document-wide horizontal overflow. These are browser
layout and configuration measurements, not Pico memory or vehicle telemetry.

### Configure and exercise the BLE prototype

[![BLE peer settings with CX encryption help](../images/gallery/studio/cx.jpg)](../images/gallery/studio/cx.jpg)

Device keeps the profile, explicit peer, reconnect policy and bounded timing in
the same validated project as views and controls. The address shown is illustrative.
MC+/CX are adapter-identity profiles; no live DNUC source is enabled.

[![Shared BLE fixture after a fragmented reply](../images/gallery/studio/ble-fixture.jpg)](../images/gallery/studio/ble-fixture.jpg)

The direct diagnostics shortcut focuses the protocol fixture. Its synthetic
milliseconds, loss/timeout/old-epoch controls and explicit reconnect exercise the
shared Rust session, without browser Bluetooth or physical connection telemetry.
See the [BLE workflow](ble-prototype.md) for repair and failure paths.

### Inspect events and simulation

[![Timing simulation after completing a Debug frame](../images/gallery/studio/debug.jpg)](../images/gallery/studio/debug.jpg)

Open the [event log](../images/gallery/studio/events.jpg) to filter browser events.
Use Timing simulation for the Dashboard, Debug and Logs screens. Optional warning/error context relay requires a connected helper; bounded drops are reported. Raw messages, configuration and artwork are not relayed.

The Debug preview deliberately shows `--` for hardware measurements unavailable
in the browser. `Static` identifies linked allocations on the actual firmware;
it is not a browser memory reading. [Measurement definitions](../performance/diagnostic-measurements.md)
explain FPS, scoped work percentages and sampled stack depth.

[![Synthetic Logs screen reached through the configured Y button](../images/gallery/studio/logs.jpg)](../images/gallery/studio/logs.jpg)

This second capture shows Logs after the configured Y action and an explicit
simulated frame completion. These are host-generated log rows, not device telemetry.

### Browse ECU definitions and qualification

[![Studio: browse ECU definitions and qualification](../images/gallery/studio/ecu.jpg)](../images/gallery/studio/ecu.jpg)

Search the offline evidence library and inspect requests, decoder/scaling details and sources. Runtime availability, family-level evidence and exact-controller qualification remain distinct.

[Diagnostics guide](workspace-and-diagnostics-design.md) · [ECU workspace](ecu-reference.md) · [Technical library](../vehicle/ecu-reference/README.md)

## Build and flash

### Select wireless firmware

[![BLE firmware mode and resolved clock settings](../images/gallery/studio/profile.jpg)](../images/gallery/studio/profile.jpg)

BLE prototype mode uses the accepted Device settings. Demo remains a separate
build mode; disconnecting BLE never substitutes demo measurements. Stock stays
the default, and the retained 280/70 profile requires Expert mode. This capture
has no connected helper or admitted firmware and performs no device operation.

### Build the accepted project

[![Local Demo image and verified UF2 download with no device inspected](../images/gallery/studio/admission.jpg)](../images/gallery/studio/admission.jpg)

Connect the local helper, check prerequisites, choose options and build an immutable accepted snapshot. Artifact identity includes dashboard, startup and converted artwork. Changed edits make a previous artifact different; logs and retained outcomes explain failures. A ready artifact is not proof of a flashed or running board.

### Follow a local job

These [Edge captures](../images/gallery/studio/job-capture.json) use the
production Studio build with simulated helper replies. No device was connected.
The [progress guide](building.md#reading-progress-and-recovering-from-failure)
explains stage timing, cancellation and reconnection. In this example two
stages passed before a disk error stopped compilation. The helper also
reported lost output, so the log may omit part of the failure.

| Two stages passed, compiler active | Compilation failed, validation skipped |
| --- | --- |
| [![Running build with two completed stages](../images/gallery/studio/job-progress.png)](../images/gallery/studio/job-progress.png) | [![Failed stage, reason and incomplete output](../images/gallery/studio/job-failed.png)](../images/gallery/studio/job-failed.png) |

**Job logs** show the original stream and advisory severity. All three lines
below came from stderr. Use the stage outcome to decide whether the job failed.

[![Job output by event sequence, time, stage and source](../images/gallery/studio/job-log.png)](../images/gallery/studio/job-log.png)

In a second job, the helper returned HTTP 503 while Studio was restoring its
job list. **Last known** marks the earlier observation. Save **Download logs**
in this tab before restarting the helper. Check the same job ID after reconnecting.

[![Disconnected status with a retained job after HTTP 503](../images/gallery/studio/job-reconnect.png)](../images/gallery/studio/job-reconnect.png)

In **Diagnostics → Event log**, search for `helper.request_failed` to separate
failed monitoring requests from failed job-list requests. This example also
shows a later cleanup failure. **Download filtered JSONL** exports browser events.
The optional warning and error relay is off here.

[![Browser event filters, relay controls, HTTP failures and cleanup warning](../images/gallery/studio/job-events.png)](../images/gallery/studio/job-events.png)

### Inspect actual clock results

[![Studio comparing requested and actual SPI with the selected toolchain](../images/gallery/studio/options.jpg)](../images/gallery/studio/options.jpg)

Compare requested and actual CPU/peripheral/SPI frequencies and divisors, toolchain and build options. Experimental choices need explicit admission. Payload throughput estimates and compilation do not qualify electrical margins or panel FPS.

Device transfer, verification and reboot request are separate operations. Genuine
Pico 2 W confirmation and device identity must be current before a write. Interrupted
operations never resume a write automatically. See [build instructions](building.md),
[flash contract](flashing-design.md) and the [hardware runbook](../validation/pico2-dnuc-runbook.md).

Browser editing needs an already served Studio build. Local compilation/helper
operation additionally needs the supported Windows setup and pinned tools; see
[setup requirements](setup-tools.md). No minimum PC RAM has been qualified.

## Shared-renderer widgets

[Sensor defaults and settings](gauges-and-colours.md#sensor-library-and-defaults) ·
[Six scalar styles](#scalar-styles-and-sizes) ·
[Ignition retard](#ignition-retard-previews) ·
[Reproduce the images](#reproduce-the-widget-gallery)

These stills use synthetic data and the shared Rust renderer. Select a crop
to see its full **DEMO / SYNTHETIC** frame, 320×240 in landscape or 240×320
in portrait. The sample values illustrate formatting and layout. They give
no DNUC operating limits or evidence of live source support.

### Scalar channels

Find these eight names in the **Sensor library**. Each example uses a 2×1
landscape tile with **Numeric & history**. The fixture enables the graph,
average, extrema and trend options on every scalar, and disables warnings.
New tiles [start with channel-specific options](../../crates/dashboard-config/src/defaults.rs).

| Sensor | Synthetic reading | Native crop |
| --- | --- | --- |
| **BOOST REL** | 1.20 bar with 17.40 PSI | [![BOOST REL showing 1.20 bar with 17.40 PSI](../images/gallery/widgets/widget-boost.png)](../images/gallery/widgets/full/widget-boost.png) |
| **LAMBDA** | 1.000 with AFR 14.70 | [![LAMBDA showing 1.000 with AFR 14.70](../images/gallery/widgets/widget-lambda-afr.png)](../images/gallery/widgets/full/widget-lambda-afr.png) |
| **ECU V** | 13.8 V at the module | [![ECU V showing 13.8 V at the module](../images/gallery/widgets/widget-ecu-voltage.png)](../images/gallery/widgets/full/widget-ecu-voltage.png) |
| **COOL** | 90 °C coolant | [![COOL showing 90 °C coolant](../images/gallery/widgets/widget-coolant.png)](../images/gallery/widgets/full/widget-coolant.png) |
| **OIL** | 95 °C engine oil | [![OIL showing 95 °C engine oil](../images/gallery/widgets/widget-oil.png)](../images/gallery/widgets/full/widget-oil.png) |
| **DSG OIL** | 80 °C gearbox oil | [![DSG OIL showing 80 °C gearbox oil](../images/gallery/widgets/widget-dsg.png)](../images/gallery/widgets/full/widget-dsg.png) |
| **IAT** | 30 °C intake air | [![IAT showing 30 °C intake air](../images/gallery/widgets/widget-iat.png)](../images/gallery/widgets/full/widget-iat.png) |
| **EGT** | 700 °C exhaust gas | [![EGT showing 700 °C exhaust gas](../images/gallery/widgets/widget-egt.png)](../images/gallery/widgets/full/widget-egt.png) |

**BOOST REL** uses fixed bar with a PSI companion here. The primary number has
no unit suffix. **LAMBDA** shows the gasoline-equivalent calculation
`1.000 × 14.70 = 14.70`. The `EQ` footer gives the assumed scale. The
[readout guide](gauges-and-colours.md#sensor-library-and-defaults) explains
how to change units and fuel assumptions.

### Scalar styles and sizes

The same 1.20 bar sample drives each tile below. The five gauge styles use
a fixed −1 to 3 bar scale. **1×1** gauges show the primary reading and
scale. **2×1** restores the PSI companion and **2×2** adds statistics.
Numeric can show all of these text
fields at every size. [Style and size options](gauges-and-colours.md#choose-a-style-and-size).

| Gauge style | 1×1 · 80×107 | 2×1 · 160×107 | 2×2 · 160×214 |
| --- | --- | --- | --- |
| Numeric & history | [![Synthetic Numeric & history, 1x1](../images/gallery/widgets/gauge-numeric-1x1.png)](../images/gallery/widgets/full/gauge-numeric-1x1.png) | [![Synthetic Numeric & history, 2x1](../images/gallery/widgets/gauge-numeric-2x1.png)](../images/gallery/widgets/full/gauge-numeric-2x1.png) | [![Synthetic Numeric & history, 2x2](../images/gallery/widgets/gauge-numeric-2x2.png)](../images/gallery/widgets/full/gauge-numeric-2x2.png) |
| Circular arc | [![Synthetic Circular arc, 1x1](../images/gallery/widgets/gauge-circular-1x1.png)](../images/gallery/widgets/full/gauge-circular-1x1.png) | [![Synthetic Circular arc, 2x1](../images/gallery/widgets/gauge-circular-2x1.png)](../images/gallery/widgets/full/gauge-circular-2x1.png) | [![Synthetic Circular arc, 2x2](../images/gallery/widgets/gauge-circular-2x2.png)](../images/gallery/widgets/full/gauge-circular-2x2.png) |
| Needle dial | [![Synthetic Needle dial, 1x1](../images/gallery/widgets/gauge-needle-1x1.png)](../images/gallery/widgets/full/gauge-needle-1x1.png) | [![Synthetic Needle dial, 2x1](../images/gallery/widgets/gauge-needle-2x1.png)](../images/gallery/widgets/full/gauge-needle-2x1.png) | [![Synthetic Needle dial, 2x2](../images/gallery/widgets/gauge-needle-2x2.png)](../images/gallery/widgets/full/gauge-needle-2x2.png) |
| Horizontal bar | [![Synthetic Horizontal bar, 1x1](../images/gallery/widgets/gauge-horizontal-1x1.png)](../images/gallery/widgets/full/gauge-horizontal-1x1.png) | [![Synthetic Horizontal bar, 2x1](../images/gallery/widgets/gauge-horizontal-2x1.png)](../images/gallery/widgets/full/gauge-horizontal-2x1.png) | [![Synthetic Horizontal bar, 2x2](../images/gallery/widgets/gauge-horizontal-2x2.png)](../images/gallery/widgets/full/gauge-horizontal-2x2.png) |
| Vertical bar | [![Synthetic Vertical bar, 1x1](../images/gallery/widgets/gauge-vertical-1x1.png)](../images/gallery/widgets/full/gauge-vertical-1x1.png) | [![Synthetic Vertical bar, 2x1](../images/gallery/widgets/gauge-vertical-2x1.png)](../images/gallery/widgets/full/gauge-vertical-2x1.png) | [![Synthetic Vertical bar, 2x2](../images/gallery/widgets/gauge-vertical-2x2.png)](../images/gallery/widgets/full/gauge-vertical-2x2.png) |
| Segmented bar | [![Synthetic Segmented bar, 1x1](../images/gallery/widgets/gauge-segmented-1x1.png)](../images/gallery/widgets/full/gauge-segmented-1x1.png) | [![Synthetic Segmented bar, 2x1](../images/gallery/widgets/gauge-segmented-2x1.png)](../images/gallery/widgets/full/gauge-segmented-2x1.png) | [![Synthetic Segmented bar, 2x2](../images/gallery/widgets/gauge-segmented-2x2.png)](../images/gallery/widgets/full/gauge-segmented-2x2.png) |

### Ignition retard previews

Choose **Views → + View** if the current grid is full. Add **IGN RETARD**,
then open **Readout → Primary readout**. Each mode shows cylinders 1 and 2
above 3 and 4. In combined mode each quadrant keeps the status beside the
cylinder number and the correction below.

[![Studio ignition readout selector and shared Demo rendering](../images/gallery/ignition/studio-combined.jpg)](../images/gallery/ignition/studio-combined.jpg)

The native fixtures below use 0°, −2.5°, 0° and −1.25° for cylinders 1–4.
At one decimal, cylinder 4 displays −1.2°. Both negative readings show RET
when status is enabled.
A missing or stale value has its own quality label. The fixtures turn off
warnings for these 18 comparisons. Portrait crops start in the first row
and measure 120×73, 240×73 or 240×147 pixels.

| Readout and orientation | 1×1 | 2×1 | 2×2 |
| --- | --- | --- | --- |
| Numeric, landscape | [![Synthetic Numeric, landscape, 1x1](../images/gallery/ignition/ignition-numeric-landscape-1x1.png)](../images/gallery/ignition/full/ignition-numeric-landscape-1x1.png) | [![Synthetic Numeric, landscape, 2x1](../images/gallery/ignition/ignition-numeric-landscape-2x1.png)](../images/gallery/ignition/full/ignition-numeric-landscape-2x1.png) | [![Synthetic Numeric, landscape, 2x2](../images/gallery/ignition/ignition-numeric-landscape-2x2.png)](../images/gallery/ignition/full/ignition-numeric-landscape-2x2.png) |
| Status, landscape | [![Synthetic Status, landscape, 1x1](../images/gallery/ignition/ignition-status-landscape-1x1.png)](../images/gallery/ignition/full/ignition-status-landscape-1x1.png) | [![Synthetic Status, landscape, 2x1](../images/gallery/ignition/ignition-status-landscape-2x1.png)](../images/gallery/ignition/full/ignition-status-landscape-2x1.png) | [![Synthetic Status, landscape, 2x2](../images/gallery/ignition/ignition-status-landscape-2x2.png)](../images/gallery/ignition/full/ignition-status-landscape-2x2.png) |
| Status + number, landscape | [![Synthetic Status + number, landscape, 1x1](../images/gallery/ignition/ignition-combined-landscape-1x1.png)](../images/gallery/ignition/full/ignition-combined-landscape-1x1.png) | [![Synthetic Status + number, landscape, 2x1](../images/gallery/ignition/ignition-combined-landscape-2x1.png)](../images/gallery/ignition/full/ignition-combined-landscape-2x1.png) | [![Synthetic Status + number, landscape, 2x2](../images/gallery/ignition/ignition-combined-landscape-2x2.png)](../images/gallery/ignition/full/ignition-combined-landscape-2x2.png) |
| Numeric, portrait | [![Synthetic Numeric, portrait, 1x1](../images/gallery/ignition/ignition-numeric-portrait-1x1.png)](../images/gallery/ignition/full/ignition-numeric-portrait-1x1.png) | [![Synthetic Numeric, portrait, 2x1](../images/gallery/ignition/ignition-numeric-portrait-2x1.png)](../images/gallery/ignition/full/ignition-numeric-portrait-2x1.png) | [![Synthetic Numeric, portrait, 2x2](../images/gallery/ignition/ignition-numeric-portrait-2x2.png)](../images/gallery/ignition/full/ignition-numeric-portrait-2x2.png) |
| Status, portrait | [![Synthetic Status, portrait, 1x1](../images/gallery/ignition/ignition-status-portrait-1x1.png)](../images/gallery/ignition/full/ignition-status-portrait-1x1.png) | [![Synthetic Status, portrait, 2x1](../images/gallery/ignition/ignition-status-portrait-2x1.png)](../images/gallery/ignition/full/ignition-status-portrait-2x1.png) | [![Synthetic Status, portrait, 2x2](../images/gallery/ignition/ignition-status-portrait-2x2.png)](../images/gallery/ignition/full/ignition-status-portrait-2x2.png) |
| Status + number, portrait | [![Synthetic Status + number, portrait, 1x1](../images/gallery/ignition/ignition-combined-portrait-1x1.png)](../images/gallery/ignition/full/ignition-combined-portrait-1x1.png) | [![Synthetic Status + number, portrait, 2x1](../images/gallery/ignition/ignition-combined-portrait-2x1.png)](../images/gallery/ignition/full/ignition-combined-portrait-2x1.png) | [![Synthetic Status + number, portrait, 2x2](../images/gallery/ignition/ignition-combined-portrait-2x2.png)](../images/gallery/ignition/full/ignition-combined-portrait-2x2.png) |

### Ignition warning layouts

Open the tile's **Warnings → Ignition warning popup**. The first choice
shows a shared message. The second gives each affected cylinder a line on
one dedicated page. Both use a single warning rule. The full frames show
the entire popup, which extends beyond the widget.

| Frame | One warning for any cylinder | Separate affected-cylinder lines |
| --- | --- | --- |
| Landscape | [![Synthetic landscape ignition warning, global message](../images/gallery/ignition/full/ignition-warning-global-landscape.png)](../images/gallery/ignition/full/ignition-warning-global-landscape.png)<br>[Widget crop](../images/gallery/ignition/ignition-warning-global-landscape.png) | [![Synthetic landscape ignition warning, separate lines for cylinders 2 and 4](../images/gallery/ignition/full/ignition-warning-cylinders-landscape.png)](../images/gallery/ignition/full/ignition-warning-cylinders-landscape.png)<br>[Widget crop](../images/gallery/ignition/ignition-warning-cylinders-landscape.png) |
| Portrait | [![Synthetic portrait ignition warning, global message](../images/gallery/ignition/full/ignition-warning-global-portrait.png)](../images/gallery/ignition/full/ignition-warning-global-portrait.png)<br>[Widget crop](../images/gallery/ignition/ignition-warning-global-portrait.png) | [![Synthetic portrait ignition warning, separate lines for cylinders 2 and 4](../images/gallery/ignition/full/ignition-warning-cylinders-portrait.png)](../images/gallery/ignition/full/ignition-warning-cylinders-portrait.png)<br>[Widget crop](../images/gallery/ignition/ignition-warning-cylinders-portrait.png) |

The default threshold and dwell flag cylinders 2 and 4 in these fixtures.
The **Studio** captures below use **Test values → Channel minima** instead,
so all four corrections are negative. The preview's **Warnings** button
compresses dwell. Use [Timing simulation](gauges-and-colours.md#check-sample-quality-and-warnings)
to exercise elapsed time, sample quality and completed-page acknowledgment.

| Global message | Separate cylinder lines |
| --- | --- |
| [![Studio global ignition warning](../images/gallery/ignition/studio-global-warning.jpg)](../images/gallery/ignition/studio-global-warning.jpg) | [![Studio four cylinder warning lines](../images/gallery/ignition/studio-cylinder-warning.jpg)](../images/gallery/ignition/studio-cylinder-warning.jpg) |

The ignition browser images come from the optimized 27 October 2026 build
on an isolated loopback origin. [Capture identities](../images/gallery/ignition/capture.json)
record the Wasm, image and selected source hashes. The
[validation record](../validation/ignition-retard-widget-2026-10-27.md)
covers the compact spacing and fit corrections, modes, spans, mountings,
faults, invalid edits, reload and export/reimport.

### Reproduce the widget gallery

Run the [host example](../../host/examples/widget_gallery.rs) and
[Rust packager](../../crates/dashboard-tools/src/gallery/widgets.rs) from the
repository root with the pinned compiler. Choose fresh output directories to
keep previous evidence. Both commands replace matching files.

```text
cargo run --locked --manifest-path host/Cargo.toml --example widget_gallery -- target/widget-gallery
cargo run --locked -p dashboard-tools -- gallery widgets target/widget-gallery target/widget-gallery-png
```

1. Check `coverage.tsv` for the expected 48 cases. There are eight channel
   examples, 18 scalar style/size combinations, 18 ignition mode/size/orientation
   combinations and four ignition warnings. Each row gives the top-left
   coordinates, size and canonical input for one crop.
2. Use `configs/<stem>.eav` to inspect the admitted dashboard configuration.
   The example supplies the samples separately. Scalars use a sawtooth every
   50 ms from 0 through 118,000 ms. Ignition uses 50 ms steps from 116,000
   through 118,000 ms. Its warning cases use the default dwell and shared
   warning pager. FPS is hidden throughout.
3. Review `target/widget-gallery-png/widgets` and `target/widget-gallery-png/ignition`.
   Each contains the native crops and a `full/` directory. The packager checks
   the 48-row inventory, verifies each crop rectangle against its admitted
   configuration and compares the crop to the full-frame pixels. It decodes
   every staged PNG to confirm the original geometry and RGB values.
4. Compare decoded pixels with the [scalar](../images/gallery/widgets/) and
   [ignition](../images/gallery/ignition/) PNGs. Encoded file hashes can differ
   between encoders. Using `docs/images/gallery` as the final argument replaces
   the 96 native PNGs after verification. Review any affected capture records
   separately. This command leaves browser screenshots and their manifests alone.

At `5c1c4caf`, a locked offline run matched **all 48 crops and 48 full
frames** pixel for pixel. This check covers the native stills above. Browser
screenshots have their own capture records. Physical panel readability,
scanout and [performance](../performance/benchmark-coverage.md) require
separate evidence.

## Capture record

The primary workflow screenshots come from the [30 December production
builds](visual-guide.md#capture-record). The [startup capture record](../images/gallery/workflows/startup-capture.json)
covers the five-theme revision. The [editor manifest](../images/gallery/studio/capture.json)
also records the Demo UF2 digest. The stock helper build used the repository's
pinned tools in an isolated copy. The previous captures below remain available
to reproduce the older reports.

### Historical workflow screenshots

| Area | Archived screens |
| --- | --- |
| Editor | [editor](../images/gallery/workflows/editor.jpg) · [invalid overlap](../images/gallery/workflows/invalid-overlap.jpg) · [widget actions](../images/gallery/workflows/widget-actions.jpg) · [JSON editor](../images/gallery/workflows/json-editor.jpg) |
| Device | [controls](../images/gallery/workflows/controls.jpg) · [LED](../images/gallery/workflows/led.jpg) · [warnings](../images/gallery/workflows/warnings.jpg) |
| Storage and layout | [maintenance occupancy](../images/gallery/workflows/maintenance-occupancy.jpg) · [maintenance occupancy narrow](../images/gallery/workflows/maintenance-occupancy-narrow.jpg) |
| Bluetooth and diagnostics | [BLE settings](../images/gallery/workflows/ble-settings.jpg) · [BLE diagnostics](../images/gallery/workflows/ble-diagnostics.jpg) · [diagnostics](../images/gallery/workflows/diagnostics.jpg) · [logs simulator](../images/gallery/workflows/logs-simulator.jpg) |
| Build and reference | [ECU Reference](../images/gallery/workflows/ecu-reference.jpg) · [BLE build](../images/gallery/workflows/ble-build.jpg) · [Build & Flash](../images/gallery/workflows/build-flash.jpg) · [clocks](../images/gallery/workflows/clocks.jpg) |

The Diagnostics capture was refreshed on 19 October 2026 from the production
bundle at `319ba79`, using an isolated origin at 1280×720. The configured Y button
selected Debug, followed by explicit simulated submission/completion. Timing and
file controls were collapsed for a compact view. The
[diagnostics capture manifest](../images/gallery/workflows/diagnostics-capture.json)
records the Wasm/image hashes. No horizontal page overflow or browser warnings
were observed. The temporary server/tab were closed; the user's Studio was preserved.

The two resource/occupancy captures were taken on 18 October 2026 from the normal
production bundle built at `23ef6e6`, at 1440×1000 and 760×1000. A fresh isolated
origin held the duplicated default view and its applied portrait override.
The [maintenance capture manifest](../images/gallery/workflows/maintenance-capture.json)
records exact Wasm/image hashes. The subsequent private Promise cancellation
repair changes no visible controls or pixels. The user's existing project/server
was preserved; the temporary server and tab were closed after capture.

The three BLE workflow captures were taken on 18 October 2026 from the normal
optimized production build at `394ac1f`, in an isolated origin at 1440×1000.
The [BLE capture manifest](../images/gallery/workflows/ble-capture.json) records
the Wasm and image hashes. The real browser checks included accepted peer edits,
CX help, the direct shortcut, a fragmented reply, old-epoch rejection, notification
loss and BLE build selection. The existing user project and server were preserved.

Native startup animations have their own current [capture manifest](../images/gallery/startup/capture.json)
and [reproduction steps](startup-gallery.md#reproduce-the-captures).

Startup screenshots were refreshed on 30 December 2026 in an isolated
Edge profile with production Wasm builds at 1600×1150 CSS pixels.
The [workflow manifest](../images/gallery/workflows/startup-capture.json)
records the Wasm and screenshot hashes. The preview pixels matched the native
exports for all five themes in both orientations at 1,200 ms of splash time.

Build & Flash was refreshed on 17 October 2026 for the Pico 2 W correction,
using the production application code committed as `7e06f28`. It shows a connected
protocol-2 helper after 15 successful installed-tool checks, with no device scan
or admitted firmware in that session. Detailed local tool paths and logs are
collapsed. The [capture manifest](../images/gallery/workflows/build-flash-capture.json)
records the production Wasm and screenshot hashes. No USB access, transfer or
reboot occurred during this capture.

The remaining October workflow images were captured from the actual local Studio release
built at `6b051b1` on 16 October 2026. The invalid-overlap capture uses the preceding
`4d692f8` release; its placement behavior is unchanged. These dated captures
predate the Pico 2 W identity correction and retain their original pixels. They
preserve actual UI states, including the explicit unverified hardware labels.
