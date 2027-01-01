# 2019 SEAT Leon Cupra DNUC dashboard for Pico 2 W

Design a dashboard in **EA888 View Studio**, try it with synthetic data,
then build the same layout for a Raspberry Pi Pico 2 W and Pimoroni PIM715.
The shared Rust renderer drives both the browser preview and the display.

[![View Studio showing an eight-cell Timing view with four ignition corrections, oil, lambda, intake air and boost](docs/images/gallery/studio/timing-view.jpg)](docs/configurator/visual-guide.md#views)

*Demo data. The four cylinders share one 2×2 tile. The same readout also
fits 1×1 and 2×1. [Compare all sizes](docs/configurator/gallery.md#ignition-retard-previews).*

**Start offline.** The default firmware shows unavailable vehicle channels. Demo generates
readings. The BLE dashboard identifies supported adapter profiles but has no
qualified live DNUC polling. Only the separate NGM collector offers a confirmed
ECU read operation. Actual ECU compatibility, installation and physical display
FPS remain unverified.

| Goal | Start here |
| --- | --- |
| Open the editor | [Windows setup](#windows-setup) · [Linux and browser scope](#linux-scope) |
| Design a screen | [First view](#configure-dashboard-views) · [Illustrated guide to all six workspaces](docs/configurator/visual-guide.md) · [Widget gallery](#widget-gallery) |
| Configure the device | [Orientation](#landscape-and-portrait) · [Startup animations](#startup-animations) · [Buttons and LEDs](#startup-warnings-and-controls) · [Bluetooth](#bluetooth-prototype-in-studio) |
| Test and save | [Simulation and failures](docs/configurator/visual-guide.md#timing-simulation) · [Files and JSON](docs/configurator/visual-guide.md#files-and-json) · [Build & Flash](#build--flash-from-studio) |
| Work with an adapter | [BLE discovery](#standalone-ble-discovery-utility) · [NGM identity](docs/vehicle/ngm-identity.md) · [Confirmed ECU reads](docs/vehicle/ngm-collector.md) · [Offline ECU reference](docs/vehicle/ecu-reference/README.md) |

[Hardware and wiring](#hardware-protection-and-wiring-for-the-dnuc-cupra) ·
[Architecture](#architecture) · [Developer checks](#firmware-build-and-validation) ·
[Why we vendor drivers](docs/dependencies/vendoring.md) ·
[Rust documentation](docs/validation/rust-documentation.md) · [Repository layout](#layout)

## Requirements and first run

| Use | Requirements |
| --- | --- |
| Dashboard hardware | Raspberry Pi **Pico 2 W**, Pimoroni **PIM715** display, USB power/data cable and Adafruit **5880 I2C encoder** on the documented 3.3 V connection. No Longan, Pololu or covered power switch is needed for the selected BLE route. |
| Vehicle connection | A separately qualified BLE OBD adapter. MC+/CX profiles currently identify the adapter only; buying one does not enable DNUC measurements. [Qualification limits](docs/vehicle/ble-runtime.md). |
| Edit an existing Studio build | A modern browser with Wasm, IndexedDB and Web Locks on localhost or a secure origin. No Rust, Node/npm or connected Pico is needed on that browser's computer. |
| Build/serve/flash on Windows | Windows 10/11 x64; current supported **PowerShell 7** (`pwsh`, minimum 7.2); rustup; Visual Studio C++ Build Tools and Windows SDK. Setup installs the repository's pinned compiler and editor/device tools. |
| Build storage | 4 GiB scratch reservation plus 256 MiB free headroom, **in addition** to toolchains, caches and retained attempts. A minimum RAM specification has not been qualified. |

### Windows setup

1. Install the manual prerequisites above. Use **PowerShell 7**. The launcher rejects
   Windows PowerShell 5.1. Reopen the terminal after adding rustup to PATH.
2. From the repository root, run the explicit setup, then its read-only check:

```powershell
./configurator/Studio.ps1 -Setup
./configurator/Studio.ps1 -Check
```

3. Resolve any missing MSVC, SDK or tool requirement. For **Build & Flash**,
   start Studio and the native helper together in one terminal.

```powershell
./configurator/Studio.ps1 -Serve -IncludeHelper
```

4. Wait for Trunk to report a successful build and listener. Open
   `http://127.0.0.1:8080` and choose **Build & Flash → Connect local helper**.
   Connecting reads status. Device discovery, building and flashing each need
   an explicit action. Wait for writes and verification to finish before Ctrl+C.

For **editing only**, use `./configurator/Studio.ps1 -Serve`. If Studio is already
serving on 8080, add `./configurator/Studio.ps1 -Helper` in a second terminal
instead of starting another editor. See [ports and console troubleshooting](docs/configurator/setup-tools.md#studio-console).

After pulling changes to the helper, runner sources or tool pins, repeat
**Setup** and **Check** to refresh the repository-local
Trunk, wasm-bindgen, Binaryen, [dashboard-tools](docs/validation/host-tools.md)
and helper. Setup checks the shell and rustup before installing. The native
tools verify the local source and executable receipt. Concurrent installs are
rejected. Archive downloads are bounded, hash-checked and staged before publication.
Setup, Studio builds, gallery exports and practical image validation run
without Python. For direct use, see the [Rust build and artifact commands](docs/validation/host-tools.md#dashboard-build).
Normal serving does not silently install missing tools. Follow the actionable
error and rerun Setup explicitly. [Installation and recovery details](docs/configurator/setup-tools.md).

### Linux scope

Linux is supported for browser editing and receives portable Rust/Python and
browser CI checks. Manual Studio and firmware compilation are documented for
modern distributions; **the native helper and supported flashing workflow remain
Windows-only**. Full Arch/Fedora and USB qualification is deferred. Use the
[manual Linux setup](docs/configurator/setup-tools.md#linux-editor-and-development-checks)
or edit in a browser and export a complete project for a Windows build.

## Configure dashboard views

### Build the Timing view in the screenshot

1. Open **Views**. The default [Overview](docs/images/gallery/studio/views.jpg)
   uses every cell. Choose **+ View** and name the empty view `Timing`.
2. Add **IGN RETARD** with **+**. Under **Layout**, choose **2 × 2**.
   In **Readout → Primary readout**, keep **Status + number**.
3. Add **OIL**, **LAMBDA**, **IAT** and **BOOST REL** in that order. Each
   starts at 1×1 and takes the next free cell. [See the result](docs/images/gallery/studio/timing-view.jpg).
4. Try **Play** in Appearance. For a warning test, select **Data & warnings →
   Combined warnings → Current view only**, then return to Views and choose
   **Channel minima** and **Warnings**. [Compare both popup modes](docs/configurator/visual-guide.md#warning-rules).
5. Choose **Set as boot** if you want Timing to open first. **Export project**
   saves a portable `.eavp` copy, including startup and available artwork.

Each of up to eight named views has a 4×2 landscape or 2×4 portrait grid.
[Find a sensor](docs/configurator/visual-guide.md#widget-by-widget) or
[compare gauge styles](docs/configurator/gallery.md#scalar-styles-and-sizes).
The [settings guide](docs/configurator/gauges-and-colours.md) lists defaults,
units, available detail by size and behavior when a reading goes stale.

A practical native build and verified download succeeded on Windows 11 Pro with an i9-13900HX and
31.8 GiB RAM; a minimum RAM specification has not been established. The earlier
16.5 GB observation belongs to the separate experimental instruction proof.
[PC requirements and measurement limits](docs/configurator/setup-tools.md#pc-requirements-and-measurement-limits).

After updating from the Python tooling, rerun **Setup** and download a fresh
[build recipe](docs/configurator/building.md#reproducible-powershell-workflow).
Older recipes pass startup files through environment variables that the Rust
builder rejects. For a complete project, use **Build & Flash** or **Download build recipe** so
startup settings and converted artwork are included. The current firmware
gate accepts built-in themes and [two reviewed encodings of the red test frame](docs/performance/memory-layout.md#startup-artwork-and-compiler-boundaries).
Other custom artwork remains available for preview and project export.

For a dashboard-only `.eav`
export, the following optional Expert example uses the 280/70 profile tested by the owner.

```powershell
./firmware/scripts/Build-Dashboard.ps1 -Name my-views -Profile 280-70 -Mode Demo -Config ./dashboard.eav -Expert
```

This builds and validates an artifact without flashing. See the
[configuration build guide](docs/configurator/building.md) for runtime parsing,
fallback and hardware validation. Vehicle source qualification remains required.
The [original configurator validation record](docs/configurator/validation.md)
preserves its dated implementation checks and measurements; later feature
guides describe the current workflows and remaining device checks.


### Edit, inspect and save

1. Add widgets from the library, then place and resize them on the grid. Name,
   reorder and choose the boot view. The widget menu provides explicit move/delete
   actions when overlapping widgets are hard to select.
2. Adjust units, palette, scale, history and warnings. Search settings or use the
   command palette to reach a control. Appearance presets reuse styling; inspect
   their scope before applying them to a view.
3. An **INVALID PREVIEW** keeps rejected edits visible for repair. It does not
   replace the accepted project. Fix the fields or discard invalid edits; pending
   JSON and startup timing need Apply or Discard before save/export/build.
4. Use Undo/Redo for accepted changes. Export a complete project for a portable
   backup; browser storage belongs to this browser and origin and can fail or fill.

Find can inspect a widget in another view without switching the selected preview.
Its position choices and Duplicate action use the inspected widget's own view.
[Actual inspector example](docs/validation/full-firmware-audit-2026-11-02.md#studio-helper-and-python-boundaries).

Storage waits report a timeout after ten seconds of browser event-loop progress;
suspended tabs can delay timers. Close an older tab when a database upgrade is
blocked. If a write reports an **unknown commit outcome**, export the working
project before reloading to inspect the stored copy. A queued request never earns
a false Saved indicator.

### Feedback while you work

Studio disables conflicting actions while a request is pending. A spinner
and text identify the operation. For example, **Saving presets…** keeps
**Export presets** available for a backup. **Cancel job** stays available
while the helper can still accept cancellation.

| A download started | A preset save timed out |
| --- | --- |
| [![Successful browser download request](docs/images/gallery/studio/export-notice.png)](docs/configurator/gallery.md#action-feedback) | [![Preset storage timeout and recovery](docs/images/gallery/studio/preset-timeout.png)](docs/configurator/gallery.md#action-feedback) |

Confirmations normally clear after six seconds. Hover or focus the toast
to keep it open. Errors have no expiry timer. Use **×** to dismiss them.
Check the browser's Downloads list to confirm a file reached disk.
[See the controls](docs/configurator/studio.md#understand-action-feedback)
or [read the design and engineering review](docs/configurator/interaction-audit.md).

### Project exports

| Export | Keeps | Use |
|---|---|---|
| Complete `.eavp` | Views, startup, converted animation and original artwork when available | Portable editing backup |
| Converted-only `.eavp` | Views, startup and converted animation | Smaller copy; source edits require the original again |
| Dashboard-only `.eav` / JSON | Dashboard configuration | Runtime configuration or text editing; no startup/artwork |

Dashboard-only import preserves startup in an existing project. Full project
import replaces the complete accepted project atomically. Original artwork is
retained separately from ordinary history entries and never enters firmware.
See [projects and storage](docs/configurator/projects.md),
[editor state](docs/configurator/editor-state.md) and the
[editing screenshots](docs/configurator/gallery.md#edit-and-repair).

| I need to… | Open this screen |
| --- | --- |
| Repair two overlapping widgets | [Invalid preview](docs/images/gallery/studio/repair.jpg) · [Select a covered tile](docs/images/gallery/studio/covered.jpg) |
| Copy a look to other widgets | [Preview changes](docs/images/gallery/studio/preset-review.jpg) · [Save a preset](docs/images/gallery/studio/named.jpg) |
| Review the exact configuration change | [JSON diff](docs/images/gallery/studio/diff.jpg) · [Export choices](docs/images/gallery/studio/files.jpg) |
| Change a splash after rotation | [Original available](docs/images/gallery/studio/artwork-source.jpg) · [Converted pixels only](docs/images/gallery/studio/artwork-converted.jpg) |

### Landscape and portrait

**Device → Buttons & encoder → Default screen orientation** chooses 320×240 landscape or 240×320
portrait, with an optional 180° mounting flip. Boot info, Splash and each named
view can override it; Debug and Logs follow the device default. Each screen is
rendered at its native dimensions, including warnings and feedback popups.

- Inspect the proposed layout, then **Apply orientation**. Eight cells remain
  available; widget settings and sizes are preserved. One **Undo** restores the
  complete change. A 2×1 widget stays horizontal in both shapes.
- Custom artwork targets the effective Splash shape. Changing shape retains the
  artwork and original, visibly blocks export/build when they mismatch, and offers
  **Reconvert original with recorded fit and timing**. A mounting flip needs no
  reconversion. Converted-only projects need the original reimported to reconvert.
- Physical A/B/X/Y identities and encoder direction stay the same. Brightness
  remains Full / Dim / Off; protected Y hold still returns to Dashboard at Full.
- Both orientations reuse the same two RGB565 framebuffers. An orientation change
  sends a full frame; subsequent matching frames can use partial updates.

[Orientation workflow and format migration](docs/configurator/orientation.md) ·
[Physical mounting and display checks](docs/hardware/display-orientation.md).
Browser previews and host tests do not establish panel scanout, tearing or physical FPS.

[![Portrait 2 by 4 dashboard with shared graph and widget rendering](docs/images/gallery/studio/portrait.jpg)](docs/configurator/orientation.md)

*The portrait editor keeps eight cells, native pixel rendering and the same widget
settings. Orientation changes preview their placement before one undoable Apply.*

[![Independent landscape Boot info and portrait turbo Splash in Studio](docs/images/orientation/portrait-startup.jpg)](docs/configurator/orientation.md#custom-splash-artwork)

*Boot info and Splash can use different shapes. The preview uses the shared Rust
scenes, with synthetic status; physical controls keep their assignments.*

[![Portrait Logs in the all-screen simulator](docs/images/orientation/portrait-logs.jpg)](docs/configurator/orientation.md#rendering-and-hardware-boundaries)

*Debug and Logs inherit the device orientation. The simulator exercises screen
changes, recovery and completion-bound LED/backlight state without a Pico.*

### Bluetooth prototype in Studio

Open **Device → Bluetooth connection** to select an explicit peer address,
MC+/CX/test-peer profile, reconnect policy and bounded connection/response timing.
BLE starts disabled in defaults and pre-version-6 imports; version-6 and later
projects preserve their existing settings. Invalid addresses or
timings remain visible for repair and block export/build. Existing dashboard,
startup, LED and encoder settings stay available.

[![Studio BLE configuration with CX security guidance and an illustrative peer address](docs/images/gallery/studio/cx.jpg)](docs/configurator/ble-prototype.md)

**Open synthetic BLE diagnostics** jumps directly to the shared parser/session
fixture. Exercise fragmented replies, stale epochs, lost notifications, deadlines
and reconnects without an adapter. Its elapsed times are simulated; Studio does
not report a physical BLE connection. CX requires encryption and prototype bonds
are volatile, so a Pico restart requires pairing again.

[![Synthetic BLE diagnostics after a fragmented fixture response](docs/images/gallery/studio/ble-fixture.jpg)](docs/configurator/ble-prototype.md#exercise-the-protocol)

Choose **BLE prototype · wireless adapter** in Build & Flash. The accepted BLE
settings enter the complete project and firmware build identity. MC+/CX currently
initialize and identify the adapter only; **live DNUC polling remains disabled**.
The test peer uses its own service and never publishes synthetic vehicle readings.
The two-second identity loop can prevent adapter sleep, and USB off does not turn
off the dongle. Unplug it for long parking.

[![BLE firmware mode with stock clock settings in Studio](docs/images/gallery/studio/profile.jpg)](docs/configurator/building.md#ble-prototype-mode)

[Setup and failure-simulation workflow](docs/configurator/ble-prototype.md) ·
[Radio ownership and qualification limits](docs/vehicle/ble-runtime.md) ·
[Software validation record](docs/validation/ble-prototype-2026-10-18.md)

## Widget gallery

[Regenerate the widget gallery](docs/configurator/gallery.md#reproduce-the-widget-gallery),
[startup animations](docs/configurator/startup-gallery.md) or
[BLE utility screenshots](docs/vehicle/ble-probe.md#reproduce-the-gallery) with
Rust. Use the [host tool guide](docs/validation/host-tools.md) to check local
images and interpret the structured logs.

These are native shared-renderer crops with synthetic inputs, not live readings
or recommended DNUC thresholds. Click a crop for the full frame in its native orientation. Each
scalar example below uses a 2×1 numeric/history widget. The renderer and reproducible
fixture are described in the [gallery](docs/configurator/gallery.md#shared-renderer-widgets).

| Measurement | Measurement |
|---|---|
| **Relative boost**<br>[![Synthetic Relative boost: 1.20 bar with PSI companion](docs/images/gallery/widgets/widget-boost.png)](docs/images/gallery/widgets/full/widget-boost.png)<br>1.20 bar with PSI companion | **Engine oil**<br>[![Synthetic Engine oil: 95 °C](docs/images/gallery/widgets/widget-oil.png)](docs/images/gallery/widgets/full/widget-oil.png)<br>95 °C |
| **Coolant**<br>[![Synthetic Coolant: 90 °C](docs/images/gallery/widgets/widget-coolant.png)](docs/images/gallery/widgets/full/widget-coolant.png)<br>90 °C | **DSG oil**<br>[![Synthetic DSG oil: 80 °C; vehicle source unqualified](docs/images/gallery/widgets/widget-dsg.png)](docs/images/gallery/widgets/full/widget-dsg.png)<br>80 °C; vehicle source unqualified |
| **Intake air**<br>[![Synthetic Intake air: 30 °C](docs/images/gallery/widgets/widget-iat.png)](docs/images/gallery/widgets/full/widget-iat.png)<br>30 °C | **Exhaust gas**<br>[![Synthetic Exhaust gas: 700 °C; vehicle source unqualified](docs/images/gallery/widgets/widget-egt.png)](docs/images/gallery/widgets/full/widget-egt.png)<br>700 °C; vehicle source unqualified |
| **ECU voltage**<br>[![Synthetic ECU voltage: 13.8 V; not a battery-post measurement](docs/images/gallery/widgets/widget-ecu-voltage.png)](docs/images/gallery/widgets/full/widget-ecu-voltage.png)<br>13.8 V; not a battery-post measurement | **Lambda & AFR**<br>[![Synthetic Lambda & AFR: Lambda 1.000 and gasoline-equivalent AFR 14.70](docs/images/gallery/widgets/widget-lambda-afr.png)](docs/images/gallery/widgets/full/widget-lambda-afr.png)<br>Lambda 1.000 and gasoline-equivalent AFR 14.70 |

### Four-cylinder ignition retard

[![Ignition widget controls and synthetic Studio preview](docs/images/gallery/studio/ignition.jpg)](docs/configurator/gallery.md#ignition-retard-previews)

Add **IGN RETARD** from the sensor library. The cross orders cylinders 1/2
above 3/4, independent of firing order. Each cell shows a signed correction in
degrees, **OK/RET**, or both, such as **RET −2.5°** and **OK 0.0°**. All three
modes support 1×1, 2×1 and 2×2 in landscape or portrait, including mounting flips.
Precision is configurable from zero to three decimals. The compact combined
layout places status beside the cylinder label and the number below it. Each
label/value pair sits together in the center of its quadrant, leaving more space
below the title and less empty space between the label and reading. Small cells
use tighter spacing while retaining complete values and quality labels.

| Mode | Landscape 1×1 | Portrait 1×1 | Landscape 2×2 |
|---|---|---|---|
| Numbers | [![Synthetic ignition numeric 1x1](docs/images/gallery/ignition/ignition-numeric-landscape-1x1.png)](docs/images/gallery/ignition/full/ignition-numeric-landscape-1x1.png) | [![Synthetic portrait ignition numbers](docs/images/gallery/ignition/ignition-numeric-portrait-1x1.png)](docs/images/gallery/ignition/full/ignition-numeric-portrait-1x1.png) | [![Synthetic ignition numbers 2x2](docs/images/gallery/ignition/ignition-numeric-landscape-2x2.png)](docs/images/gallery/ignition/full/ignition-numeric-landscape-2x2.png) |
| OK / RET | [![Synthetic ignition status 1x1](docs/images/gallery/ignition/ignition-status-landscape-1x1.png)](docs/images/gallery/ignition/full/ignition-status-landscape-1x1.png) | [![Synthetic portrait ignition status](docs/images/gallery/ignition/ignition-status-portrait-1x1.png)](docs/images/gallery/ignition/full/ignition-status-portrait-1x1.png) | [![Synthetic ignition status 2x2](docs/images/gallery/ignition/ignition-status-landscape-2x2.png)](docs/images/gallery/ignition/full/ignition-status-landscape-2x2.png) |
| Status + number | [![Synthetic combined ignition 1x1](docs/images/gallery/ignition/ignition-combined-landscape-1x1.png)](docs/images/gallery/ignition/full/ignition-combined-landscape-1x1.png) | [![Synthetic portrait combined ignition](docs/images/gallery/ignition/ignition-combined-portrait-1x1.png)](docs/images/gallery/ignition/full/ignition-combined-portrait-1x1.png) | [![Synthetic combined ignition 2x2](docs/images/gallery/ignition/ignition-combined-landscape-2x2.png)](docs/images/gallery/ignition/full/ignition-combined-landscape-2x2.png) |

The wide **2×1** option keeps all four cylinders in the same compact cross:

[![Synthetic combined ignition 2x1](docs/images/gallery/ignition/ignition-combined-landscape-2x1.png)](docs/images/gallery/ignition/full/ignition-combined-landscape-2x1.png)

**RET means a fresh raw value below zero**, even if rounding displays −0.0°.
OK means no negative correction in that sample; it is not an engine-health claim.
Each cylinder expires independently after 500 ms. Missing, stale and faulty data
show **NO DATA**, **STALE**, **LINK ERR** or **INVALID**, never a fabricated zero.
The current Vehicle client has no ignition producer and shows **N/A**; the owner's
working OBDeleven readings do not yet provide a qualified decoder in this firmware.
The widget has no scalar history, smoothing, gauge, peak hold or AFR companion.

One shared warning threshold, message and timing policy applies to all cylinders.
The default Demo rule uses raw value **< 0°**, 1000 ms activation dwell and 500 ms
clear dwell, with **Ignition retarded** as editable text. Clearing requires fresh
clear values from all four cylinders. Choose a global popup or separate cylinder
lines; for example, **Cylinder 2 Ignition retarded** and **Cylinder 4 Ignition
retarded** appear on different lines. RET/OK readout remains independent of the
warning threshold and dwell. Existing priority, latch, snooze, acknowledgment and
warning LED settings apply; saved samples cannot manufacture a fresh warning.

| Global warning | Separate cylinder lines |
|---|---|
| [![Synthetic global ignition warning](docs/images/gallery/ignition/full/ignition-warning-global-landscape.png)](docs/images/gallery/ignition/full/ignition-warning-global-landscape.png) | [![Synthetic separate cylinder warning lines](docs/images/gallery/ignition/full/ignition-warning-cylinders-landscape.png)](docs/images/gallery/ignition/full/ignition-warning-cylinders-landscape.png) |

These are actual shared-renderer pixels with synthetic values 0, −2.5, 0 and
−1.25°. [All sizes and reproduction](docs/configurator/gallery.md#ignition-retard-previews)
and the [software validation record](docs/validation/ignition-retard-widget-2026-10-27.md)
cover migration, warnings, clipping, browser round trips and linked image bounds.
The [2 November checked traced BLE dashboard](docs/validation/full-firmware-audit-2026-11-02.md#final-linked-images)
has 66,688 bytes of headroom, 1,152 bytes above the unchanged admission floor.
Further static growth requires fresh image admission; this is not measured stack high-water.
The [warning/quality contracts](docs/configurator/advanced-controls.md) describe
the remaining limits. Current exports use schema 7; host import migrates versions 1–6 while
preserving their settings and complete-project artwork.

### Six scalar styles, three sizes

The landscape 4×2 grid supports 1×1 (80×107), 2×1 (160×107) and 2×2 (160×214)
widgets below the 26-pixel header. Portrait uses two 120-pixel columns and four
rows alternating 73/74 pixels, with the same three spans. The landscape examples use the same synthetic boost
sample. Numeric companions work at every size; gauge companions need 2×1 or 2×2.

| Style | 1×1 | 2×1 | 2×2 |
|---|---|---|---|
| Numeric & history | [![Numeric & history, 1x1, synthetic boost](docs/images/gallery/widgets/gauge-numeric-1x1.png)](docs/images/gallery/widgets/full/gauge-numeric-1x1.png) | [![Numeric & history, 2x1, synthetic boost](docs/images/gallery/widgets/gauge-numeric-2x1.png)](docs/images/gallery/widgets/full/gauge-numeric-2x1.png) | [![Numeric & history, 2x2, synthetic boost](docs/images/gallery/widgets/gauge-numeric-2x2.png)](docs/images/gallery/widgets/full/gauge-numeric-2x2.png) |
| Circular arc | [![Circular arc, 1x1, synthetic boost](docs/images/gallery/widgets/gauge-circular-1x1.png)](docs/images/gallery/widgets/full/gauge-circular-1x1.png) | [![Circular arc, 2x1, synthetic boost](docs/images/gallery/widgets/gauge-circular-2x1.png)](docs/images/gallery/widgets/full/gauge-circular-2x1.png) | [![Circular arc, 2x2, synthetic boost](docs/images/gallery/widgets/gauge-circular-2x2.png)](docs/images/gallery/widgets/full/gauge-circular-2x2.png) |
| Needle dial | [![Needle dial, 1x1, synthetic boost](docs/images/gallery/widgets/gauge-needle-1x1.png)](docs/images/gallery/widgets/full/gauge-needle-1x1.png) | [![Needle dial, 2x1, synthetic boost](docs/images/gallery/widgets/gauge-needle-2x1.png)](docs/images/gallery/widgets/full/gauge-needle-2x1.png) | [![Needle dial, 2x2, synthetic boost](docs/images/gallery/widgets/gauge-needle-2x2.png)](docs/images/gallery/widgets/full/gauge-needle-2x2.png) |
| Horizontal bar | [![Horizontal bar, 1x1, synthetic boost](docs/images/gallery/widgets/gauge-horizontal-1x1.png)](docs/images/gallery/widgets/full/gauge-horizontal-1x1.png) | [![Horizontal bar, 2x1, synthetic boost](docs/images/gallery/widgets/gauge-horizontal-2x1.png)](docs/images/gallery/widgets/full/gauge-horizontal-2x1.png) | [![Horizontal bar, 2x2, synthetic boost](docs/images/gallery/widgets/gauge-horizontal-2x2.png)](docs/images/gallery/widgets/full/gauge-horizontal-2x2.png) |
| Vertical bar | [![Vertical bar, 1x1, synthetic boost](docs/images/gallery/widgets/gauge-vertical-1x1.png)](docs/images/gallery/widgets/full/gauge-vertical-1x1.png) | [![Vertical bar, 2x1, synthetic boost](docs/images/gallery/widgets/gauge-vertical-2x1.png)](docs/images/gallery/widgets/full/gauge-vertical-2x1.png) | [![Vertical bar, 2x2, synthetic boost](docs/images/gallery/widgets/gauge-vertical-2x2.png)](docs/images/gallery/widgets/full/gauge-vertical-2x2.png) |
| Segmented bar | [![Segmented bar, 1x1, synthetic boost](docs/images/gallery/widgets/gauge-segmented-1x1.png)](docs/images/gallery/widgets/full/gauge-segmented-1x1.png) | [![Segmented bar, 2x1, synthetic boost](docs/images/gallery/widgets/gauge-segmented-2x1.png)](docs/images/gallery/widgets/full/gauge-segmented-2x1.png) | [![Segmented bar, 2x2, synthetic boost](docs/images/gallery/widgets/gauge-segmented-2x2.png)](docs/images/gallery/widgets/full/gauge-segmented-2x2.png) |

- **Raw versus displayed:** smoothing changes the current number and gauge;
  warnings, extrema, peaks and recorded history use accepted raw measurements.
- **Shared history:** widgets of one channel share its duration and 60 buckets.
  Changing duration clears that history; missing or stale intervals remain gaps.
- **Ranges:** expanding scales keep observed extremes until statistics reset.
  Fixed scales clip the indicator, while the numeric value still reports the sample.
- **Units:** Follow dashboard boost responds to the bar/PSI toggle; fixed units do
  not. Thresholds and ranges remain canonical. AFR is derived from the declared
  fuel basis; `EQ 14.7` and an E5 label do not measure fuel composition.
- **Markers and bands:** peak holds, manual references and up to three bands are
  configurable. A manual reference is your setting, not an ECU-requested target.

[All widget inspectors and settings](docs/configurator/visual-guide.md#widget-by-widget) ·
[Units, history and warning details](docs/configurator/advanced-controls.md) ·
[Gauge colours and scales](docs/configurator/gauges-and-colours.md)

## Build & Flash from Studio

With [both services running](#windows-setup), open **Build & Flash**, connect
the helper and choose **Check prerequisites**. Choose **Demo · synthetic engine values**
or **BLE prototype · wireless adapter**. Select a named profile or validated
custom clocks, and inspect the actual frequencies and
compiler options before building the accepted project. Invalid drafts block a
new build; changes after a build mark its firmware as different. Identity includes
startup and converted artwork as well as dashboard configuration. Requested clocks
may differ from actual PLL/divider results; inspect CPU, peripheral and SPI values.
Payload-only transfer estimates do not measure physical display FPS.

**Computer & devices** shows the job ID prefix, active stage, stages passed,
last measured activity and completed stage durations. Each segment counts
one stage. A long compilation can leave the count unchanged for several minutes.
Use **Job logs** to match a failure to its stage, stream and sequence.

**If monitoring stops**, save **Download logs** in the same tab before
reloading or restarting the helper. **Last known** is a snapshot. The job
may still be running. Use **Connect local helper** to check its outcome
before retrying. [Recovery steps](docs/configurator/building.md#reading-progress-and-recovering-from-failure)
and [screenshots](docs/configurator/gallery.md#follow-a-local-job) cover a failed
build, missing output and an interrupted connection.
**Reading history** can appear while fetching an earlier result. This starts
no new build or transfer.

[![Studio monitoring a simulated build with two of four stages passed](docs/images/gallery/studio/job-progress.png)](docs/configurator/gallery.md#follow-a-local-job)

[![Checked stock Demo UF2 and matching project hashes in Build and Flash](docs/images/gallery/studio/admission.jpg)](docs/configurator/gallery.md#build-and-flash)

*The Windows helper compiled the Demo project and checked the image. No device
was scanned. [Compare the file after changing options](docs/images/gallery/studio/older-build.jpg)
or [walk through the build controls](docs/configurator/visual-guide.md#build-and-flash).*

After a build passes its artifact checks, Studio offers a checked UF2 download
and explicit flashing. The [practical image checks](docs/performance/memory-layout.md#practical-image-checks-and-experimental-proof)
bind source/configuration identities, ELF/UF2 contents, memory limits and
conservative stack bounds. The unfinished instruction-level proof is a separate
research check. Neither establishes physical hardware behavior.
If Windows reports a path too long for MSVC, use a [shorter checkout path](docs/configurator/building.md#accepted-project-upload-and-native-capture) and rebuild.
The [validator allocation repair](docs/performance/memory-layout.md#experimental-validator-allocation-repair-2026-10-17)
records its measured memory/CPU tradeoff and the remaining proof work.

Hold BOOTSEL while connecting the isolated board, scan,
inspect the intended device and confirm it is a genuine Pico 2 W. Its 4 MB capacity
is manufacturer specified and user confirmed, not measured by picotool.
The job shows **transfer → verification → reboot request** separately. A reboot
request does not establish that firmware is running correctly. Interrupted jobs
never resume a write automatically; retained history explains the last known
outcome. The downloadable PowerShell recipe is a build-only fallback.

The helper currently runs on **Windows 10/11 x64**. Setup needs rustup, MSVC Build
Tools with a Windows SDK and Internet access for the pinned Rust/tool
downloads. Check reports missing tools before a build. Browser editing of an
already served Studio build does not require a Rust toolchain on the browser's
computer. No minimum PC RAM specification has been qualified. An experimental
instruction-proof workload previously sampled up to **16.5 GB of process private
memory**. That separate research run does not describe normal practical image
checks, browser editing or Pico RAM.
See [setup details](docs/configurator/setup-tools.md) and the
[flashing contract and clock references](docs/configurator/flashing-design.md).

## Standalone BLE discovery utility

The standard `ble-probe` image retains its standard-read-only policy. A separate
[`ngm-identity` image](docs/vehicle/ngm-identity.md) adds an explicit selected-peer
INFO trial: fresh vendor reads, one configured SPSM 129 channel and only the
four-byte `1F110000` application request. It has no ECU requests, pairing or
automatic retry. The [1 November identity audit](docs/validation/ngm-identity-audit-2026-11-01.md)
traces the complete operation through two senior engineer reviews, checks primary
specifications and corrects stale-handle handling plus four shared Bluetooth
signaling defects. It records that checkpoint's checks and image admission separately
from the [earlier implementation receipts](docs/validation/ngm-identity-2026-10-24.md).
The [2 November full audit](docs/validation/full-firmware-audit-2026-11-02.md)
extends the review to all firmware, retained drivers and tools, including command
ownership, cryptography, buffer views and the current linked-image checks.
The [garage captures and offline OPEN review](docs/validation/ngm-open-2026-12-30.md)
show three complete INFO replies on the owner's adapter using the collector
image. SPSM 129 came from configuration. The Pico did not discover it via GATT.
The confirmed attempt reached adapter voltage and timed out at raw OPEN.
**Zero of 28 ECU reads were attempted.** The Pico recorded no channel handle.
ECU access remains unverified.

The separate [`ngm-collector` image](docs/vehicle/ngm-collector.md) retains
adapter-only Inspect and adds **hold B → confirm ECU reads**. It collects a fixed
28-entry engine manifest once: session/identity information, existing widget
research channels and the twelve owner-observed OBDeleven channels. A fresh, valid INFO reply and enough capture space are required
before opening the diagnostic route. The first ECU read requests `F186`.
Only an exact `62 F1 86 01` reply allows the remaining 27 reads.
No unlock, session-change, ECU write, flashing, fault clearing,
arbitrary command or command replay is available. Reads and their required
flow-control replies are active CAN traffic; private adapter behavior and exact
ECU support remain unverified. Raw results and explicitly unqualified candidate
values export for offline work; they never feed dashboard measurements or alarms.

| Confirmed collector action | Bounded raw evidence |
| --- | --- |
| ![Synthetic ECU collection confirmation](docs/images/ble-probe/ngm-collector-confirm-synthetic.png) | ![Synthetic collector result](docs/images/ble-probe/ngm-collector-result-synthetic.png) |

These use the production renderer with synthetic evidence. A confirmation lasts
15 seconds and accepts only a new gesture after that prompt's completed display
transfer. Y cancels an active collection while retaining its evidence until cleanup;
save useful partial or negative results before recovery or another inspection.
The first results page separates attempted reads and complete replies from the
28 planned entries. It shows the last command, fault and available OPEN timings.
The revised collector prepares BLE receive credit before each post-INFO send.
Only local packet allocation before a grant can retry, after 10 and 30 ms.
OPEN must submit within 2 s and reply within 5 s of the same original permit.
These changes await a new physical observation.
See the [fixed manifest, exact transmitted bytes, limits and visit plan](docs/vehicle/ngm-collector.md).
The [3 November offline validation](docs/validation/ngm-collector-2026-11-03.md)
records the checked stock/280-70 collector artifacts, sibling-image regressions
and remaining hardware qualification. These checks do not send traffic or flash a device.
The standard probe controls below remain unchanged.

Take the Pico 2 W to the car to collect adapter evidence. This separate firmware
lists nearby connectable BLE advertisements and offers **manual GATT inspection
on encoder click or a two-second A hold**. Rotate or use short A/B presses to
select a device or scroll pages. **Four saved capture slots survive power off**;
export them later over normal USB as binary, JSON and text.

| Control | From the device list | From an evidence page |
| --- | --- | --- |
| Encoder click / hold A for 2 seconds | **Inspect GATT:** connect to the selected device, enumerate services/characteristics/descriptors and read allowed standard information, then disconnect | Start a fresh inspection of the same device; replaces the previous live GATT result |
| X short press | **Advert only:** pause scanning and open a fresh advertisement view, without connecting; clears the previous live GATT result | **Inspect GATT:** the same connection action as encoder click |
| Hold X for 2 seconds | Open saved capture slots and pause the selected live view | Open saved capture slots without repeating inspection |
| Y | Pause/resume scanning; keep the device list | Cancel any inspection and return to scanning |
| Hold Y for 2 seconds | Clear the LED error latch, device list and live GATT evidence, then restart scanning; saved slots remain | Same recovery action |

**Why does Inspect show more pages than X?** Advertisement packets
need fewer pages. Inspection adds the device's GATT records. The headings now
say **ADVERTISEMENT** or **ADVERTISEMENT + GATT**, and an advertisement-only view
says **GATT not inspected**, rather than implying that discovery failed. Page
counts depend on the device and received data; three/nine are examples.
For onboard-only inspection, **hold A for two seconds** or use **X → wait for
Paused → X again**. Save or photograph the GATT result before opening a fresh
advertisement view or starting another inspection. A/X/Y holds suppress their short action.
Inspection clicks are ignored while busy; stale advertisements need a rescan
with Y. [Detailed controls, limits and capture sequence](docs/vehicle/ble-probe.md#controls-and-evidence-lifetime).

If inspection fails, the first evidence page shows the failed stage, available
ATT/HCI code, query range, last accepted handles and elapsed stage time. Separate
rows retain any local host-ingress error and controller-confirmed disconnect code,
including a code arriving during cleanup. Photograph that page and the retained
records. **HCIbad** is a global count of scan batches
the HCI parser rejected; it is not an error count for the selected device.
Its detailed breakdown includes total/remaining report bytes and the declared
data length, without identifying the offending device. With no discovered peer,
**X: Scan diagnostics** opens that breakdown directly. A stale selection needs a
fresh advertisement before inspection. [Error meanings and limits](docs/vehicle/ble-probe.md#understanding-failures).

| Scan and select | Inspect services and characteristics |
| --- | --- |
| ![Synthetic BLE scan list](docs/images/ble-probe/scan-synthetic.png) | ![Synthetic GATT detail page](docs/images/ble-probe/details-5-synthetic.png) |

| X: advertisement only | Encoder click / X in details: GATT |
| --- | --- |
| ![Advertisement view explicitly says GATT not inspected](docs/images/ble-probe/not-inspected-synthetic.png) | ![GATT inspection in progress with busy controls](docs/images/ble-probe/inspecting-synthetic.png) |

These are actual shared-renderer captures with synthetic peers. Names, signal
strength, address types, raw advertising bytes, UUIDs, handles, properties and
readable standard information remain available for photographs and saved export. Pausing
keeps the list stable; limits, protected fields and partial results stay explicit.
The standard probe never connects automatically, pairs or sends OBD commands. A successful GATT
inspection does not establish adapter or ECU compatibility.

To save, wait for Paused, **hold X for two seconds**, choose slot 1–4 with A/B or
the encoder, then tap X. Replacing a save requires encoder click or a two-second
A hold to confirm; Y cancels. Click/hold A opens a saved slot. Damaged captures or
unknown journal/payload formats require a distinct confirmed Reset; no slot is erased automatically.
A readable old copy can still load when replacement is blocked.
Confirmation expires after ten seconds without writing or adding a red fault:
press Y, then X to confirm again. A real operation timeout retains ownership until
storage finishes; review the slot afterward. Existing faults still require Y recovery.

On the PC, plug normal USB in **without BOOTSEL**. From `host/`:

```powershell
cargo run --locked --bin ble_probe_captures -- ports
cargo run --locked --bin ble_probe_captures -- list --port COM7
cargo run --locked --bin ble_probe_captures -- export 1 C:\Captures\adapter-01 --port COM7
```

Use your listed COM port and a new output directory with an existing parent.
Automatic selection requires one recognized product; generic Windows serial
names need explicit `--port`. Interrupted transfers require USB unplug/replug
before retry; saved slots remain. Export before installing other firmware.
[Complete capture/export workflow](docs/vehicle/ble-probe-captures.md) ·
[NGM/OBDeleven research limits](docs/vehicle/adapter-research.md).

Exported `.blecap`, `.json` and `.txt` files share a readable name, for example
`blecap-neewer-tl21c-r-c0123456789a-0123456789abcdef.json` (illustrative address/hash). The label includes the
device name (or `unnamed`), observed address/type and a short capture hash. JSON
and text retain the full `sha256:…` capture ID and name provenance. Names are
sanitized for filenames; repeated exports of identical bytes keep the same ID.
The output directory must still be new. Addresses/names are observations, not
permanent or authenticated device identity. Offline `decode` also names old saves.

Exports include a binary SHA256, normalized UUIDs, characteristic capabilities,
CCCD links, duplicate-endpoint flags and an address candidate validated by the
shared dashboard rules. They prepare a [future Studio import and connection draft](docs/vehicle/ble-capture-studio-handoff.md)
without extra Pico storage or BLE traffic. Studio import is not implemented yet;
unknown adapter protocols/authentication stay unresolved and no profile is enabled.
Existing saved binaries gain these fields through offline `decode`.
Exports also add a versioned termination assessment. An old capture can retain
its original `complete: true` while the assessment flags an abnormal disconnect;
the captured bytes and historical LED/error fields are never rewritten.

Every probe page keeps **current/average FPS, C0/C1 work percentages, static RAM
and sampled stack use** visible above the evidence. FPS counts successful display
transfers: current uses the latest window of at least one second; average uses
all elapsed time since UI startup. It is not panel scanout. The UI targets 20
updates/s. `W` means measured task-poll work, excluding suspended waits; `Static`
includes both framebuffers and the reserved core-1 stack. `SP0/SP1` show the
greatest observed poll-boundary depth, not a complete stack high-water mark.
Unavailable or stale work readings show `--`; navigation does not reset FPS.

From the repository root, build a checked CLI artifact using the installed tools:

```powershell
./firmware/scripts/Build-BleProbe.ps1 -Name probe-stock-01
# Explicit experimental owner-requested profile:
./firmware/scripts/Build-BleProbe.ps1 -Name probe-280-01 -Profile 280-70 -Expert
# Separate INFO-only tool; build/check only, no device operation:
./firmware/scripts/Build-NgmIdentity.ps1 -Name ngm-stock-01 -Profile stock
# Separate collector with locally confirmed fixed ECU reads; no device operation:
./firmware/scripts/Build-NgmCollector.ps1 -Name collect-stock-01 -Profile stock
```

All three wrappers write to `firmware/target/ble-probe-captures/<name>/`, using
`ble-probe.elf/.uf2`, `ngm-identity.elf/.uf2` or `ngm-collector.elf/.uf2`. Manifest schema 2 binds the tool
name to its linked discriminator. Normal USB product names are `Pico BLE Probe
Captures`, `Pico NGM Identity Captures` and `Pico NGM Collector Captures`; the same exporter handles all three.
An ordinary `ble-probe` binary remains standard-only even when compiled with the
collector feature. See the [NGM preparation and single-visit capture plan](docs/vehicle/ngm-collector.md#build-and-prepare-one-useful-visit)
before any separately authorized flash or adapter experiment.

The utility stays **outside Studio** and replaces the dashboard until you flash
the dashboard back. It uses both cores, two fixed framebuffers, Cortex-M33
instructions and bounded operation-specific policies. The wrapper builds/checks only;
flashing is a separate explicit operation. The display stays full-brightness
landscape. The LED shows the following states.

| Colour | Probe state |
| --- | --- |
| Blue | Scanning; slow blinking blue means startup/connection/inspection/cleanup |
| Green | Clean live Details for the selected peer, including allowed reads, acknowledged normal termination and any required INFO or collection evidence |
| Amber | Paused outside qualified live Details, including a paused ECU prompt or saved view |
| Purple | A local capture owner is still working, even after leaving the page |
| Slow blinking red | Only malformed scan/advertisement reports recorded since recovery; scanning may continue |
| Steady red | A probe, capacity, storage, USB or other error was recorded; overrides slow red |
| Fast blinking red | Terminal fault awaiting watchdog recovery |

All red states override other colours and survive a successful retry until
**hold Y for two seconds**. The status row explains a latched error when there is
no current radio error, naming a steady-red source such as `Red: encoder I2C`.
Details retain the first recorded source and all fault bits; short X opens these
even without a discovered peer. Historical `HCIbad` counts alone do not relatch it.
Scan/report loss, protected/failed reads and storage/USB errors also count.
Clean termination requires controller reason `0x13` or `0x16`; a missing reason
or a timeout such as `0x22` cannot qualify. The [termination follow-up](docs/validation/probe-termination-followup-2026-10-20.md)
fixes false green after completed inventory and preserves abnormal disconnects
during dashboard maintenance. These are reporting fixes; the first-boot red
observation and intermittent TV discovery remain unqualified hardware questions.
The latest [name/reset follow-up](docs/validation/probe-slot3-discovery-2026-10-20.md)
preserves observed names across nameless packets and retains a successful GAP
Device Name after explicit Inspect. It adds saved device name/address/generation
to the slot directory. Names stay sourced, bounded and untrusted; discovery
never connects automatically. Some peers do not advertise a name.

Both firmware routes now retain checked watchdog stage/time evidence and inspect
raw reset bits with ROM boot type. Probe detail/export pages expose this evidence
even when `HCIbad` is zero. It records the last observed stage, not a proven reset
cause; power removal can erase it. Deadlines and recovery limits are unchanged.
Green means completed and disconnected,
not an open connection or vehicle/adapter qualification. Terminal resets lose
unsaved RAM evidence and relatch red after a watchdog timeout. Saved slots are
separate. The owner confirmed slot 1 reopening after power removal; its binary,
JSON and text were then exported successfully over normal USB on Windows.
Interrupted writes, endurance and broader USB qualification remain separate.
The ten-second overwrite prompt can expire without starting a write. If an
actual operation takes 30 seconds, the LED latches red even after Back.
Holding Y acknowledges the error. Purple can return while the same owner
finishes. Wait for completion and review the generation before retrying.
See [LED precedence and reboot limits](docs/vehicle/ble-probe.md#rgb-status-and-recovery)
and the [event and fault tables](docs/validation/led-state-audit.md).

Characteristic rejection now retains the first rejected declaration handle,
original length and up to 19 raw bytes in live pages and saved exports. Capture
payload v5 keeps explicit identity mode and optional bounded NGM identity evidence.
Ordinary saves and adapter-only Inspect still use v5. Collection adds 28 ordered
raw rows and an optional bounded terminal prefix in v6. With a frozen
[transport trace](docs/vehicle/ble-probe-captures.md#collection-transport-trace-v7),
the collector writes v7. Older firmware may treat v7 as an unknown format.
Export before downgrading and keep the original binaries.
V4's cached-name provenance and boot reset evidence, and v3's global LED fault
snapshot and configured radio GSPI speed, remain. V1–v6 are readable with absent
fields explicitly unavailable; existing slots are not rewritten. Identity
attempts retain partial/failure bytes, directional channel limits and cleanup;
parsed identity strings do not enable the future Studio connection handoff.
The shared ATT client also
validates service/characteristic boundaries for the dashboard's adapter discovery.
[Follow-up findings, regressions and remaining hardware checks](docs/validation/probe-discovery-followup-2026-10-19.md).

Both the probe and dashboard now cap radio GSPI at **2.5 MHz**, independently of
their CPU/LCD profile. This conservative mitigation follows upstream corruption
reports; it is not proof of the TV failure's cause or a verified hardware cure.
Protocol validation remains strict. [Saved evidence, source review and next hardware check](docs/hardware/cyw43-transport-follow-up.md).

[Full controls, capture workflow, bounds, gallery and step-by-step CLI flashing](docs/vehicle/ble-probe.md).

The dashboard Debug screen uses the same completion-rate arithmetic. Its `Waits`
counter records observed backpressure, `Flush` becomes `--` when idle, and UI-work
cycles exclude cooperative yields. Invalid stack readings and unavailable cycle
counters display `--`. [Measurement definitions and audit](docs/performance/diagnostic-measurements.md).

The [detailed 20 October diagnostics re-audit](docs/validation/diagnostics-reaudit-2026-10-20.md)
traces every field through its producer, sampling, handoff and rendering.
UI work and cycles now share one completed observation; invalid SPI metadata
stays unavailable. Probe read durations exclude later publication waits, and
future scan-error timestamps cannot become a valid saved observation or a false
zero age. Synthetic Studio FPS displays `--` because it has no Pico transfer measurement.
The historical October audit's traced BLE dashboard images retain 65,768 bytes of core-0 headroom,
232 bytes above the unchanged admission floor; the probe retains 117,856 bytes.
[Exact images, stack assumptions and verification](docs/validation/full-code-audit-2026-10-20.md#final-linked-images).
See the [November audit](docs/validation/full-firmware-audit-2026-11-02.md#verification-record-and-remaining-gates)
and [December linked-image checks](docs/validation/strict-nightly-2026-12-27.md#windows-results-and-limitations)
for later snapshots. Recheck each image before use.

The [2026-10-19 audit and validation record](docs/validation/probe-offline-audit-2026-10-19.md)
maps fixes to both firmware routes, records tests and linked memory, and separates
remaining hardware checks from software results.

## Firmware build and validation

> **Firmware dependencies.** This repository includes patched copies of four
> Rust crates and pins the CYW43439 Bluetooth firmware to patch `0065`.
> Normal builds select them automatically. Replacing them with stock downloads
> can remove flash and BLE fixes even when version numbers match.
> [What we changed and how to review an upgrade](docs/dependencies/vendoring.md).

**Push checks and release verification are separate.** Pushes, merges to
`master` and pull requests run the quick policy checks alongside native,
Wasm, browser, Python, driver and firmware jobs. Independent jobs start
in parallel as runner capacity permits. A [published release](https://docs.github.com/en/actions/reference/workflows-and-actions/events-that-trigger-workflows#release)
or manual [CI dispatch](.github/workflows/ci.yml) adds the full 49,550-step
plan. Run it manually on the intended revision for a pre-publication decision.
The automatic release event fires after publication.

**Full release verification remains open.** The
[earlier Windows checks](docs/validation/strict-nightly-2026-12-27.md#parallel-ci-and-dependency-recheck)
covered 14 dashboard selections, six utility profiles and a mixed-feature probe.
The [NGM follow-up](docs/validation/ngm-open-2026-12-30.md#linked-images-and-shared-driver-checks)
measured 12,184 of 12,288 bytes for the non-radio frame sum in both standard
and mixed probe builds, leaving 104 bytes. The collector leaves 72 bytes.
These are static admission margins. Physical stack use still needs measurement.
Review the [Rust API migration](docs/validation/strict-nightly-2026-12-27.md#windows-root-and-image-recheck)
before changing external callers. Flashing requires a separate checked image
and explicit authorization.

Studio reports a startup error if it cannot create an editor safely. Saved drafts
remain available. Building the updated PNG converter with an empty Cargo cache
requires access to [its pinned Git source](docs/configurator/startup.md).
Embassy's shared bus and the host serial tool use published crates again.
The [dependency review](docs/dependencies/upgrade-2026-12-30.md) records
the compatible pins and separate checks for newer versions. To refresh existing
Studio installations, use [explicit setup](docs/configurator/setup-tools.md).

The Windows configuration crate now passes strict all-target Clippy with and
without JSON. See [Rust API changes](docs/configurator/configuration-format.md#rust-construction-and-wire-compatibility)
before updating external callers. The [December checks](docs/validation/strict-nightly-2026-12-27.md#native-windows-repair-pass)
cover the image limits, saved data and remaining cross-workspace failures.
The [HAL fingerprint review](docs/validation/strict-nightly-2026-12-27.md#hal-source-review-28-december-2026)
records the archive and Arm comparisons. Studio build flags keep their JSON
booleans. Rust consumers should use the typed variants in the migration table.
Startup inputs must be regular files with single-line paths.
The [cross-platform checks](docs/validation/strict-nightly-2026-12-27.md#cross-platform-image-admission)
cover both build records, the linked benchmark marker and the snapshot
wrapper. The [shared decoder checks](docs/validation/strict-nightly-2026-12-27.md#shared-code-and-linked-image-recheck)
use synthetic data. They grant no additional ECU access. The [documentation
checker review](docs/validation/strict-nightly-2026-12-27.md#checker-review)
covers re-exports, compiled examples and the hosted rustfmt mutation check.
The [sample and probe audit](docs/validation/strict-nightly-2026-12-27.md#sample-and-probe-compatibility)
covers warning eligibility, display timing, captured data and limits on testing.
For offline recovery from a complete journal backup, Rust tools can borrow
a [read-only image](docs/vehicle/ble-probe-captures.md#offline-journal-images).
Individual USB exports still use the existing `.blecap` decoder.

The [Studio and helper checks](docs/validation/strict-nightly-2026-12-27.md#studio-and-helper-integration)
cover the Windows helper, Studio, offline BLE tools and fresh linked images.
An unsupported USB serial cannot select a board. An estimate above 4 MiB
prevents confirmation. Cancel between stages skips unstarted work, while an
active transfer still owns the child process until its command boundary.
See the [job and history contract](docs/configurator/flashing-design.md#job-and-device-boundaries).
The original Rust module imports remain available through documented re-exports.
The [Pico library review](docs/validation/strict-nightly-2026-12-27.md#windows-pico-library-review)
covers clock and stack observations, flash admission and device drivers. The
[example checker](docs/validation/rust-documentation.md#rendered-documentation-and-executable-examples)
uses the dependency versions Cargo actually selected for each feature set.

From the repository root with Git, rustup and the native build
prerequisites, use `cargo run --locked -p dashboard-tools -- verify --quick` for the
push policy check. It includes the locked toolchain, policy, regression
controls, ABI, formatting and shared Clippy. The other CI jobs run separately.
For the entire release plan run `cargo run --locked -p dashboard-tools -- verify`.
The complete local gate
targets Windows x64 with MSVC. Install the additional targets with
`rustup target add thumbv8m.main-none-eabihf thumbv6m-none-eabi wasm32-unknown-unknown`
and `rustup component add llvm-tools-preview` on the repository pin. ARMv6-M
is a separate ABI fixture. Only the Pico 2 W is a supported board.

**What needs review?** The preceding verifier checks the rules that decide
whether code and images pass. Editing the gallery, telemetry reports or
guide prose no longer triggers a policy change by itself. A reviewed source
hash update must preserve the registered lint and its scope. All source
and image checks still apply. See [the review rules](docs/validation/host-tools.md#what-requires-independent-review).

The [lint policy](LINT_POLICY.md) covers all five workspaces, including build scripts,
examples, tests and benchmarks. For reuse, copy all four `[workspace.lints.*]`
tables from the [root manifest](Cargo.toml) and set `workspace = true` under
`[lints]` in each member. For a standalone package, use `[lints.*]` instead.
The comments identify full groups, selected members and explicit rules
already covered by a group. Keep the named rules to preserve their
[priority](https://doc.rust-lang.org/cargo/reference/manifest.html#the-lints-section).
Match the [nightly pin](rust-toolchain.toml), [Clippy options](clippy.toml),
[build warnings](.cargo/config.toml) and [crate-level lint gates](crates/dashboard-core/src/lib.rs).
Check the [per-crate rules](docs/validation/rust-lint-inventory.json) and
[documentation checks](docs/validation/rust-documentation.md) separately.

Use the [native tool guide](docs/validation/host-tools.md#verification) for the
49,550-command plan, scoped replays, browser failures and helper HTTP tests.
The verifier retains the command plan, diagnostics,
test counts and exit codes under `target/rust-verification-*`. A failed prerequisite
leaves later jobs unverified. The commands below are focused development checks.

Run firmware commands from `firmware/`:

```text
cargo build --locked -p dashboard-pico2 --release
cargo build --locked -p dashboard-pico2 --release --features demo
cargo build --locked -p dashboard-pico2 --release --features ble-obd,frame-trace,te-trace
cargo clippy --locked -p dashboard-pico2 -- -D warnings
```

`demo`, `ble-obd` and the historical `longan-rx12` backend are mutually
exclusive. The no-backend build remains available with unknown vehicle channels.
BLE settings default to disabled and require an explicit peer address.
All Rust workspaces pin
`nightly-2026-12-27`, installed after `rustup update`; firmware also requests
`thumbv8m.main-none-eabihf` and `target-cpu=cortex-m33`. The root `rustfmt.toml` applies to the workspaces.
The [December dependency review](docs/dependencies/upgrade-2026-12-30.md)
records compatible releases, the two direct version holds and the PNG fix.

Run shared correctness checks from `host/`:

```text
cargo test --locked
cargo test --locked --no-default-features
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --benches
cargo test --locked --manifest-path ../Cargo.toml -p dashboard-tools bench
cargo test --locked --manifest-path ../Cargo.toml -p dashboard-tools telemetry
```

The [benchmark policy](docs/performance/benchmark-policy.md) describes frozen
sources, raw Rust Criterion samples and controlled comparisons. CI also checks
feature conflicts, UART ownership, nonblocking logging, vendor hashes, linked
RAM/flash boundaries and corrupted artifact rejection. Host checks and target
builds do not execute the hardware.

The [software failure-validation report](docs/validation/software-failure-validation.md)
records actual browser storage/worker/canvas/transport faults, deterministic
format and state tests, native recovery, startup visual checks and final image
limits. CI runs the browser suite in an isolated profile and keeps strict nightly
Clippy. The instruction-level proof remains separate unfinished research.

Python is confined to the [experimental instruction proof](firmware/research/README.md)
and one pinned upstream generator. Normal builds, artifact verification,
galleries, benchmarks and the Rust policy checks require no interpreter.
The research lane keeps Ruff and strict Mypy on all remaining Python.
CI covers Windows/Ubuntu with Python 3.11 and 3.15. The shared checker discovers
the complete inventory and rejects missing or escaping paths. To work on
those files, activate a virtual environment and use the pinned checks below.

```text
python -m pip install --require-hashes -r python-quality-requirements.txt
cargo run --locked -p dashboard-tools -- check-python lint
cargo run --locked -p dashboard-tools -- check-python format
cargo run --locked -p dashboard-tools -- check-python mypy
```

The [maintenance audit](docs/validation/maintenance-2026-10-18.md) records storage,
process, concurrency and failure-path fixes, source coverage and the remaining
physical-validation boundaries. Vendor source/archive verification now uses
the typed, bounded [Rust verifier](crates/dashboard-provenance/README.md).

The [October Rust documentation audit](docs/validation/rust-documentation-audit-2026-10-21.md)
records the original source coverage and tested documentation corrections.
The [20 October full-code audit](docs/validation/full-code-audit-2026-10-20.md)
records shared runtime, vendor, tool and test corrections. The
[copied-input review](docs/dependencies/full-code-audit-2026-10-20.md) retains
Embassy RP 0.10.0 with reviewed fixes and upgrades both `memory.x` text alignments
and upstream scratch-bank names
without changing the settings or probe-capture reservations. Bluetooth firmware
is pinned to the upstream 0065 Data Length Extension fix; Wi-Fi and Pico 2 W NVRAM
bytes are unchanged. Source tests and linked-image checks do not establish
physical radio behavior or diagnose the earlier watchdog resets.

The [slot-4 and full-slot follow-up](docs/validation/probe-slot4-followup-2026-10-21.md)
records a successful saved TV inspection and a separate early-link failure,
explains why the controlled post-flash reboot can report a watchdog timer reset,
and audits replacement/Reset with all four probe slots occupied. Replacement
requires confirmation and affects only the selected slot; healthy slots need no
prior Reset. The generation-exhaustion UI correction preserves readable bytes
and immediately requires Reset at the final generation. Earlier cold-start
reports and physical interrupted-write/endurance behavior remain unqualified.

The [overhaul acceptance record](docs/validation/overhaul-2026-10-11.md) maps
the implemented stages and review corrections to local test/build evidence and
the remaining hardware gates. The [fixed workload matrix](docs/performance/benchmark-coverage.md)
states exactly what each group of host benchmarks measures.

For future authorized device testing, follow the [validation runbook](docs/validation/pico2-dnuc-runbook.md)
and [BLE runtime acceptance checks](docs/vehicle/ble-runtime.md#verification-boundaries).
Compile with `cargo build`; firmware `cargo run` can flash and execute an image.
Radio interoperability and exact ECU support still require physical qualification.

## Hardware protection and wiring for the DNUC Cupra

The selected arrangement is **USB-powered Pico 2 W + PIM715 + Adafruit 5880
encoder + BLE OBD**. The encoder and existing controls remain. The Longan,
Pololu, covered switch and custom power/protection circuit are not part of this
route. Existing plug connections avoid the proposed protection-circuit soldering;
completely solder-free assembly still depends on the headers/connectors fitted
to the owned boards. Keep the encoder lead short, approximately **≤20 cm**.

```mermaid
flowchart LR
    USB["USB supply"] --> PICO["Pico 2 W + PIM715"]
    ENCODER["Adafruit 5880 encoder"] <-->|"3.3 V Qw/ST, I2C"| PICO
    PICO <-. "BLE data" .-> ADAPTER["BLE OBD adapter: separately powered"]
    OBD["Vehicle OBD port"] --- ADAPTER
```

The dashed link is wireless data. USB is the dashboard supply; the OBD dongle
receives its own power from the vehicle. **Turning off USB does not turn off the
dongle.** Unplug the dongle for long parking or physical OBD disconnection.
A car USB outlet may share vehicle ground: this diagram does not certify galvanic
isolation, USB supply quality or vehicle-port fault protection. A faulty dongle
can still disturb the vehicle bus. No adapter model is physically qualified here.

The `ble-obd` prototype uses the W radio pins GP23/24/25/29, PIO0 and DMA1.
PIM715 display/buttons/RGB and encoder GP4/GP5 remain assigned as before.
The application does not sample VSYS through shared GP29 during radio use.
Real adapter profiles are **adapter-only**: no live DNUC queries, vehicle values
or alarms become available simply because BLE connects. The distinct synthetic
peer reports **TEST PEER** and never substitutes synthetic vehicle acquisition.

[Selected hardware and connectors](hardware/README.md) ·
[Board and pin audit](docs/hardware/pico2w-board-audit.md) ·
[BLE protocol](docs/vehicle/ble-protocol.md) ·
[Radio, security and flash ownership](docs/vehicle/ble-runtime.md).

### Historical wired alternative

The [Longan module proposal](hardware/module-build.md),
[protection audit](hardware/protection-plan.md),
[owned-board identification](hardware/longan-v1.4-identification.md),
[capacitor research](hardware/capacitors.md) and
[wiring reference](hardware/wiring-diagram.txt) preserve the earlier isolated
UART/power design and its unresolved measurements. Their conditional parts and
soldering steps are historical, not the selected BLE shopping or assembly list.
The optional `longan-rx12` build remains available for that separate alternative.

## Performance optimizations

The [firmware performance review](docs/performance/firmware-pass.md) covers
the dashboard and all three capture utilities. It lists the measured changes,
the deferred experiments and the limits of the host and linked-image checks.
Rendering retains both framebuffer leases. After an interrupted draw the
next render rebuilds that lease. A new warning episode can require a transfer
even when its pixels look identical to the one already on screen.

In Studio, **Build & Flash → Compiler & options → Rendering and diagnostic
options → Simple outline** controls both the appearance preview and the
next submitted simulation frame. [Compare the two modes](docs/configurator/building.md#preview-the-selected-outline).
Normal simulation now runs ignition and scalar waveforms from the same
elapsed time. Hardware FPS, CPU work windows and stack samples still require
the Pico.

The [measured optimization report](docs/performance/optimization-pass-2026-10-16.md)
records reproducible workloads, raw samples, source identities and limitations.
The pass preserves all gauges, animations, controls and validation gates.

- **Framebuffer fills:** an interleaved host comparison measured about 85% less
  time for full solid fills and 12% less for the complete configured view. A narrow
  one-pixel fill became 15 ns slower per 200-row call; the report records this
  accepted tradeoff and the separate, confounded full-suite comparison.
- **Studio artifact matching:** changing selection or build options reuses small
  display digests instead of repeatedly packaging artwork. A maximum-artwork
  native query measured about 5.5 ms before and 3.6 µs after; this is a host seam
  measurement, not browser latency. Content edits still recompute identity, and
  actual Build/Flash actions perform fresh checks.
- **Custom splash preview:** accepted immutable artwork is validated once and
  borrowed by previews/replays. A matched maximum-asset host workload fell from
  4.22 ms to 0.59–0.60 ms per rendered frame; small-asset timings remained within
  noise. Readiness no longer repeatedly scans the artwork. Raw imports still
  receive complete validation. [Workload and limits](configurator/benches/README.md).
- **Vendor checks:** direct Rust tree verification measured 28 ms versus 88 ms
  for the previous Python HAL check, and 38 ms versus 74 ms for radio trees.
  CI builds the verifier once. These historical timings exclude first
  compilation. The compatibility scripts have since been retired.
- **Local builds:** reuse of the attempt's configuration compiler removed a
  duplicate compilation. One matched admitted build pair took 69.7 s before and
  45.8 s after. Firmware optimization settings remain unchanged; timings vary by
  PC and cache state.
- **Pico 2 W targeting:** every firmware route selects the RP2350's Cortex-M33
  with `-C target-cpu=cortex-m33` and the hard-float ARM target. The two RGB565
  framebuffers, DMA ownership and stack reserves remain unchanged.
- **BLE RAM:** exact compact histograms recover 7,344 bytes. Bluetooth-only HCI
  and unused Wi-Fi payload bounds recover another 8,916 bytes before metadata.
  All HCI queue slots, ATT capacity and dashboard features remain. Traced stock
  and 280/70 BLE images at that delivery passed the unchanged memory gates with
  66,120 bytes before the core 0 stack top. Later images require their own
  measurements. [Bounds and measured tradeoffs](docs/performance/memory-layout.md#ble-prototype-integration-evidence-2026-10-18).
- **Native orientation:** both shapes render directly into the existing buffers,
  with no transpose or additional framebuffer. A
  [matched landscape comparison](docs/performance/orientation-landscape-2026-10-17.md)
  found no repeatable regression in three selected workloads; desktop noise
  prevents a precise speedup claim. Rotation forces one complete transfer before
  partial updates resume. Compact six-byte damage rectangles recovered 264 bytes
  in the [traced firmware images](docs/validation/orientation-2026-10-17.md#traced-vehicle-image-regression),
  preserving the existing headroom checks and region capacity.

Host benchmarks do not establish physical FPS or target CPU-cycle gains.
For target measurements, use the [bounded on-device kernels](docs/performance/target-benchmarks.md)
and [frame timing capture](docs/performance/telemetry-windows.md).

## Architecture

- **Core0:** cooperative rendering, buttons, I2C encoder, PWM backlight, DMA
  display owner, recovery supervisor, optional TE observations and BLE radio/HCI/GATT.
  The BLE prototype publishes link diagnostics only, never vehicle samples.
- **Core1:** acquisition and per-measurement history before publication; optional
  UART parsing, bounded request scheduler, transport recovery and diagnostics.
  Static UART buffers, handles and IRQ remain on this core.
- **Handoff:** coherent typed samples carry source, sequence, timestamp and
  quality. Embassy Watch may coalesce display snapshots; it does not discard
  samples before acquisition statistics. Resets require producer acknowledgement.
- **Display:** two aligned 153600-byte framebuffers move through affine ownership
  and checked transfer tokens. Completion follows HAL return and CS high. A
  timed-out transfer is quarantined without cancelling DMA or reusing its buffer.
  Retained rendering and bounded damage regions preserve exact panel contents;
  `full-frame` and `serial-display` retain diagnostic fallbacks.
- **Persistence:** bounded two-sector settings journal, debounced writes and a
  coordinated display/I2C/acquisition/radio pause (UART for the legacy backend). Reviewed flash-critical code executes in
  SRAM. Physical erase, power-cut and watchdog recovery tests remain pending.
- **Logs:** nonblocking ordinary RTT writes and bounded on-screen history with a
  protected latest fault. Cross-core locks cover bounded copies and updates.

Detailed contracts: [display ownership](docs/performance/display-pipeline.md),
[partial updates](docs/performance/partial-updates.md),
[acquisition](docs/performance/acquisition-handoff.md),
[typed quality](docs/vehicle/sample-quality.md),
[transport and qualification](docs/vehicle/diagnostic-transport.md),
[flash coordination](docs/hardware/flash-persistence.md).

The supplied CANChecked U-DNU profile is opaque evidence. It does not establish
DIDs, scaling or exact ECU compatibility. See the
[DNU evidence record](docs/vehicle/canchecked-dnu-evidence.md). Unsupported boost,
lambda, DSG and EGT remain unavailable in Vehicle mode. Vehicle alarms also
remain disabled until source-specific policies are qualified.

## Controls and startup

### Startup animations

Open **Device → Startup → Animation** in Studio. Pick a theme, then choose
**Preview startup → Play**. The default sequence shows the system check for
600 ms, plays AEZAKMI for 2,500 ms and opens the dashboard.

| Studio picker | Landscape preview | Other views |
| --- | --- | --- |
| 1 · AEZAKMI | [![Five wanted stars clear above a hatch with a 404 plate](docs/images/gallery/startup/aezakmi.gif)](docs/images/gallery/startup/aezakmi.gif) | [Portrait](docs/images/gallery/startup/aezakmi-portrait.gif) · [Still](docs/images/gallery/startup/aezakmi.png) |
| 2 · SUTUTU | [![Six swept compressor blades spin inside a cutaway turbo](docs/images/gallery/startup/turbo.gif)](docs/images/gallery/startup/turbo.gif) | [Portrait](docs/images/gallery/startup/turbo-portrait.gif) · [Still](docs/images/gallery/startup/turbo.png) |
| 3 · GOTTA GO FAST | [![The wide-eyed runner takes a flying stride over the moving road](docs/images/gallery/startup/sanic.gif)](docs/images/gallery/startup/sanic.gif) | [Portrait](docs/images/gallery/startup/sanic-portrait.gif) · [Still](docs/images/gallery/startup/sanic.png) |
| 4 · HOW MUCH BOOST BRO | [![The needle swings from vacuum to boost on a white dial marked in bar](docs/images/gallery/startup/boost-bro.gif)](docs/images/gallery/startup/boost-bro.gif) | [Portrait](docs/images/gallery/startup/boost-bro-portrait.gif) · [Still](docs/images/gallery/startup/boost-bro.png) |
| 5 · OOGA BOOGA: SMOL SNAIL | [![A grinning face watches a floating miniature turbo](docs/images/gallery/startup/turbo-brainlet.gif)](docs/images/gallery/startup/turbo-brainlet.gif) | [Portrait](docs/images/gallery/startup/turbo-brainlet-portrait.gif) · [Still](docs/images/gallery/startup/turbo-brainlet.png) |

[Compare both orientations](docs/configurator/startup-gallery.md) or
[find a specific frame in Studio](docs/configurator/startup.md#preview-the-five-animations).
The GIFs show the shared Rust renderer sampled every 50 ms. The dashboard draws
each scene directly. The dial and captions are illustrations, independent of ECU data.

- **Loop animation** repeats the two-second cycle. Turn it off to hold the
  last frame for any remaining splash time. A **0 ms** splash skips only that phase.
- **Reduced-motion preview** shows the built-in still. With default timing,
  seeking to 1,800 ms shows the same pose. **Replay full startup** also runs the
  simulated controls and display handoff.
- **Custom artwork** accepts a PNG, sprite sheet or GIF. Studio converts imports
  to bounded RGB565 pixels. Retain the original to adjust crop, matte or sampling later.
- [Older projects](docs/configurator/startup.md#profile-files-and-builds) with a
  retired selection show AEZAKMI and keep their original ID until you choose a replacement.

### Startup warnings and controls

Acquisition and warning evaluation continue during startup. By default warning
text waits until Dashboard while the configured LED can indicate attention.
Hidden warnings cannot be acknowledged. Warning interruption and startup LED
indication are configurable; faults and protected Y recovery leave startup.
A fresh button tap or encoder action skips startup without also activating a
Dashboard action. See [startup settings and artwork](docs/configurator/startup.md)
and [startup screenshots](docs/configurator/gallery.md#startup-and-device-controls).

Valid saved preferences restore boost units and FPS mode; every boot starts at
Full brightness. Defaults apply when no valid journal exists. Persistence failures are
visible. See [startup status](docs/vehicle/startup-status.md) and
[settings](docs/performance/settings-journal.md).

[Button mappings](docs/images/gallery/studio/buttons.jpg) ·
[RGB indicator](docs/images/gallery/studio/indicator-timing.png) ·
[Startup and artwork](docs/configurator/visual-guide.md#startup-and-artwork) ·
[All five themes](docs/configurator/startup-gallery.md)

The following tables show defaults. Accepted per-screen tap/hold and encoder
remaps follow [the controls and recovery contract](docs/configurator/control-mapping-design.md).
Ordinary assigned holds default to 800 ms and suppress the release tap. Dashboard
A/B holds select previous/next view; Debug A/B/X holds lower/raise/toggle brightness;
Logs A/B/X holds scroll older/newer/return live. A fixed two-second Y hold always
recovers Dashboard, the selected view and Full brightness, even from Off.
The [historical v4 release](docs/configurator/advanced-v4-release.md) describes advanced
units/history/markers/warnings/RGB. Studio also includes organized workspaces,
the ECU reference, startup artwork and local Build & Flash.

| Button | Default tap action |
|---|---|
| X | Dashboard FPS: Off, Instant, Average, Combined |
| Y | Dashboard, Debug, Logs |
| A | Dashboard FollowBoost unit: bar / PSI; fixed-unit widgets retain their unit |
| B | Request an acknowledged statistics reset on Dashboard |

| Encoder input | Dashboard | Debug | Logs |
|---|---|---|---|
| Clockwise | Next configured view | Increase legacy brightness by 5% | Newer entries |
| Counter-clockwise | Previous configured view | Decrease legacy brightness by 5%, down to off | Older entries |
| Press | Full -> Dim -> Off -> Full | Toggle backlight | No action |

The normalized direction follows the documented preassembled 5880 encoder;
physical direction remains an installation check. Every boot starts at Full
(100% PWM duty); Dim is exactly 50%, Off is 0%. Dashboard popups read `BL: FULL`,
`BL: DIM` and `BL: OFF`. Off remains visible for two seconds after its first
completed transfer, then a frame removing it completes before the backlight
switches off. Another click returns to Full; changing pages or replacing the
pending Off feedback cancels shutdown. The default configuration has one view;
rotation switches configured views and displays their names. Returning from
Debug/Logs preserves the selected view; reboot selects the configured boot view.

The following LED behavior describes the default policy; Device offers separate
normal/warning Off, Solid, Blink and Breathe patterns and off-screen policy.
Reduced motion makes Breathe solid while preserving explicit warning Blink.
With synchronized Blink, a lit warning popup controls the phase. You can
still set the period and on-time for startup and background indications.
See [LED policy](docs/configurator/led-policy-design.md).

Debug keeps its legacy 5% control scale and 1.5-second toggle popup. Button
feedback takes priority over dashboard warnings; warnings resume blinking after
feedback expires and stay off Debug/Logs. The RGB LED blinks red with the last
completed warning frame, suppressing green during both warning phases. Otherwise
the LED stays green; blue remains off. Green means no visible warning, not
verified vehicle health. GP20 PWM aims near 1 kHz from the actual configured clock
(132 MHz gives an integer 1015 Hz diagnostic; legacy 290.4 MHz gives 1001 Hz). Brightness is
runtime-only; unit and FPS choices remain persistent. See
[backlight and indicator controls](docs/hardware/backlight-controls.md).

The default lambda cell also shows derived AFR and an `EQ 14.7` scale label. This is
gasoline-equivalent AFR (`lambda * 14.7`), not a measured fuel composition.
The configurator can hide AFR or select an explicit fuel conversion with declared
assumptions. Lambda remains the primary value and graph; invalid or stale lambda hides both
readings. An E5 label does not establish an exact fuel-specific conversion. See
[measurement source and quality](docs/vehicle/sample-quality.md#lambda-and-derived-afr).

The FPS modes count successful software transfers: Instant is the recent
one-second-or-longer window; Average is since the last page change. An unchanged
scene can send no frames. These counters do not measure panel scanout. Optional
[frame/input/diagnostic windows](docs/performance/telemetry-windows.md) and
[TE observations](docs/hardware/te-observations.md) preserve separate metrics.
The default-off [target benchmark](docs/performance/target-benchmarks.md) records
finite CPU kernels with counter/timebase guards and reproducible ELF identity.

Logs retain 128 entries of up to 40 UTF-8 bytes, with truncation/overwrite
counters and a separately protected latest fault. Scrolled views use stable
sequence anchors. See [logging contracts](docs/performance/logging.md).

Studio has three places to investigate a problem.

| What happened | Where to look |
| --- | --- |
| Setup failed, the page did not load or a rebuild stopped | Check the [launcher and Trunk console](docs/configurator/setup-tools.md#studio-console) for the stage, elapsed time and tool errors. |
| A local build, check or transfer stopped | In **Build & Flash**, open **Job logs**. **Download logs** saves the selected job as `studio-helper.log`. Review tool output and paths before sharing. |
| An edit, import or helper request failed | In **Diagnostics → Event log**, filter by severity, category or text. **Download filtered JSONL** saves browser events as `studio-events.jsonl`. |

For one console use `-Serve -IncludeHelper`, connect in **Build & Flash** and
enable **Forward Warn/Error context to local helper terminal** in Diagnostics.
The [optional relay](docs/configurator/ecu-reference.md#diagnostic-context-while-researching)
forwards approved metadata for new warnings and errors, including the code,
workspace, sequence, timing and accepted revision. It excludes message text,
configuration and artwork. The UI reports drops. Plain `-Serve` starts only the editor.

### Diagnostics, warnings and ECU evidence

The persistent simulator renders Dashboard, Debug and Logs and can inject
missing/stale/faulted samples, delayed reset acknowledgments and dropped frame
completions. Appearance preview uses synthetic reconstructed history; use the
simulator for timing and completion behavior. Resources distinguish encoded file
sizes from artifact-bound target figures; absent measurements remain explicit.

[![Mixed landscape and portrait resource diagnostics beside the synthetic preview](docs/images/gallery/studio/mixed.jpg)](docs/configurator/gallery.md#check-layout-and-file-budgets)

**Diagnostics → Measurements** reports each view's effective grid, occupied cells
and actual serialization budgets. Landscape and portrait overrides are resolved
independently. The panel also distinguishes configured source definitions from
qualified live measurements. [Narrow-layout example](docs/images/gallery/studio/narrow.jpg).

Warning rules support hysteresis, dwell, priority, latching and snooze. Dwell needs
new qualified measurements. Acknowledging an active warning does not clear it;
statistics reset is separate. Acknowledgment refers to the warning page actually
completed. A new episode interrupts snooze.

The offline ECU Reference provides searchable request/decoder definitions, source
links, runtime availability and qualification limits. Family evidence and candidate
signals do not establish exact-controller support or activate a decoder.
[Browse diagnostic and reference screenshots](docs/configurator/visual-guide.md#diagnostics),
[workspace guide](docs/configurator/workspace-and-diagnostics-design.md) and
[warning controls](docs/configurator/advanced-controls.md).

## Experimental clock profiles

Stock configuration is 150 MHz CPU and 37.5 MHz SPI. Optional mutually exclusive
profiles also include 132/66, 140/70 and 150/15 MHz, with their `cpu132-spi66-1v10`,
`cpu140-spi70-1v10`, `cpu150-spi15-1v10` features. Explicit Stock is
`cpu150-spi62-1v10`; absence of a clock selector still means Stock.
Existing profiles request 250/62.5, 280/70, 290/72.5 and 300/75 MHz CPU/SPI. Their feature
names are `cpu250-spi62-1v10`, `cpu280-spi70-1v30`, `cpu290-spi72-1v30` and
`cpu300-spi75-1v30`. These are experimental build settings; compilation proves
neither electrical margins nor reliable display operation. SPI limits depend
on `clk_peri`, divisors and the actual panel. Legacy290's actual 290.4/48.4 MHz
and user-reported failure remain distinct from exact custom 290/72.5 MHz.
See [the shared catalogue and build options](docs/configurator/building.md) and
[clock reporting](docs/performance/clock-reporting.md).

## Layout

```text
crates/dashboard-build-profiles/  Clock catalogue, PLL and SPI validation
crates/dashboard-helper-protocol/  Typed Studio and helper messages
crates/dashboard-provenance/  Host archive and vendor source verification
crates/dashboard-core/  Shared no_std rendering, models and diagnostic contracts
crates/dashboard-config/  Bounded schema, catalogue, fuel model and binary codec
crates/dashboard-config-tools/  Host validation and build snapshot tools
crates/dashboard-startup-tools/ Rust artwork conversion and worker contracts
crates/dashboard-tools/  Rust build, gallery, verification and image checks
crates/dashboard-runner/  Bounded child process and output supervision
configurator/       Rust/Wasm view editor, shared pixel preview and local saving
studio-helper/      Native prerequisites, builds, device inspection and flashing
configs/            Reviewed default JSON and compact runtime configuration
firmware/pico2/src/  Hardware application, tasks, profiling and drivers
firmware/ble-probe/  Standalone BLE, NGM identity and confirmed-read tools
firmware/vendor/    Reviewed HAL/BLE/radio source, radio binaries and provenance
firmware/scripts/   PowerShell build entry points, wrapper tests and fixtures
firmware/research/  Experimental instruction and stack analysis
host/               Same pure Rust modules, replay/pixel tests and Criterion
host/scripts/       Command index retained in frozen input inventories
host/baselines/     Historical raw samples, source archives and metadata
hardware/           Selected USB/BLE hardware and historical wired alternatives
docs/               Architecture, source checks and validation records
```

## License

[MIT](LICENSE).
