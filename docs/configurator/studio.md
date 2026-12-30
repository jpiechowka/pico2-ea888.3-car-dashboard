# EA888 View Studio

The editor is a static Rust/Leptos application compiled to WebAssembly. It runs
the same validator, acquisition simulation, warning pager and pixel renderer as
the firmware. HTML and CSS provide the surrounding workbench; wasm-bindgen and
Trunk generate the browser loader. There is no authored JavaScript, Node/npm
toolchain or account. Editing stays in the browser. Optional Build & Flash uses
an authenticated local Rust helper; accepted build inputs are sent only to that
helper on this computer.

## Start on Windows

In PowerShell 7.2 or newer, run Setup and Check from the repository root.
Resolve any missing prerequisites, then start the editor.

```powershell
./configurator/Studio.ps1 -Setup
./configurator/Studio.ps1 -Check
./configurator/Studio.ps1 -Serve
```

Open `http://127.0.0.1:8080` once Trunk reports a successful build and listener.
Normal builds and serving run offline. Only Setup installs tools. Repeat it
when the pinned versions, runner or helper change.

For **Build & Flash**, add `-IncludeHelper` to the Serve command at startup
or run `./configurator/Studio.ps1 -Helper` in another terminal. Choose
**Connect local helper** in the workspace. The helper listens on
`127.0.0.1:8765` and accepts Studio pages on `http://127.0.0.1:8080` or
`http://localhost:8080`. Use `-Serve -Port 8081` for editing only. Wait for
any write and verification to finish before stopping services with Ctrl+C.
See [console options and recovery](setup-tools.md#studio-console).

For a static release in `configurator/dist`, run `./configurator/Studio.ps1`
without flags. For manual builds see [Linux setup](setup-tools.md#linux-editor-and-development-checks).

Serve the files over HTTP on localhost or HTTPS on a static host. Opening
`index.html` directly as a local file is not supported. Browser saving requires
Web Locks and IndexedDB access. Dashboard-only and converted-only exports
can still work without storage. Complete export of a project that includes an
original image requires Studio to retrieve and verify that image.

## Find a workspace or setting

[Browse the six workspaces in pictures](visual-guide.md) or go directly to
the [widget inspector screenshots](visual-guide.md#widget-by-widget).

| Workspace | Where to start |
| --- | --- |
| **Views** | Add or reorder views, arrange widgets and use the inspector. |
| **Device** | Open **Buttons & encoder** for the default orientation and mappings, **Bluetooth connection** for a peer, **RGB indicator** for patterns or **[Startup](startup.md)** for artwork and timing. |
| **Data & warnings** | Set **Channel history**, **Channel sources**, **Fuel & AFR** and **Combined warnings**. |
| **Diagnostics** | Filter the **Event log**, exercise **Timing simulation**, open **Configuration files** for imports, exports, JSON and browser traces, or inspect **Measurements**. |
| **Build & Flash** | Review firmware options, download a build recipe or connect the Windows helper. |
| **ECU Reference** | Search offline evidence and review source limitations. |

With focus on a workspace tab, use **Left/Right** or **Home/End** to move
focus, then **Enter** or **Space** to open it. Changing workspaces retains drafts.

- Use **Find / Commands** or **Ctrl+K** (**⌘K** on Mac) to search settings
  and actions. **Esc** closes the dialog. A query above 128 UTF-8 bytes leaves
  the last accepted query in place. Use the dedicated Device and Build & Flash
  panels for startup, artwork and build options.
- **Inspect setting** can show another view's fields while the preview keeps
  its current selection. Choose **Return to selected widget** to end inspection.
- Outside editable fields, **Ctrl+Z** undoes an accepted change and
  **Ctrl+Shift+Z** redoes it. Use **⌘** in place of **Ctrl** on Mac.
  Text fields keep their own editing shortcuts. Resolve pending drafts before
  using project history.

## Understand action feedback

| What Studio shows | What you can do |
| --- | --- |
| **Checking browser storage…** | Wait for the saved project to load before saving, exporting or building. If you already edited the dashboard, Studio keeps those edits and reports a conflict when an older project arrives. |
| Spinner and an action label | The operation owns the control. Other workspaces remain available. On a slow preset save you can still export the list. |
| **Done** | Check what finished. A download request needs a separate check in the browser's Downloads list. Hover or focus the toast to keep it open beyond six seconds. |
| **Notice** or **Error** | Follow the displayed guidance. These messages have no timer. A later action can clear or replace the message. Dismissing a toast leaves job and validation state intact. |
| **Reading history** | The helper is returning retained evidence. Check the job ID and recorded write outcome before considering another operation. |

Use your operating system's reduced-motion preference for static activity
indicators and button feedback. The dashboard simulator and artwork previews
have their own playback controls. See [feedback examples](gallery.md#action-feedback).

Studio guards repeated activation of the same download for 400 ms after
the browser accepts the request. The two project formats share a guard.
An immediate setup failure allows another attempt. The delay does not
apply to Undo, Redo, keyboard navigation or manual simulation steps.

## Find the right log

- **Build & Flash → Computer & devices** shows stage results for the selected
  job. Open **Job logs** and use **Download logs** before reloading the page.
  If you see **Last known**, [check the job again](building.md#reading-progress-and-recovering-from-failure)
  before starting another operation.
- **Diagnostics → Event log** records browser activity. **Pause** freezes
  scrolling and **Resume live** returns to the latest rows. Filter and download
  JSONL for editor problems. The optional [terminal relay](ecu-reference.md#diagnostic-context-while-researching)
  sends only approved context for new warnings and errors.
- **Simulation → Logs** shows the simulated dashboard's bounded log.
  [Compare the job and browser screenshots](gallery.md#follow-a-local-job).

## Map and test controls

**Device → Buttons & encoder** edits A/B/X/Y tap and hold bindings independently on
Dashboard, Debug and Logs, plus encoder rotation and click. Menus use the shared
action catalogue and offer only compatible assignments. Ordinary holds accept
400–1500 ms. Y hold remains a fixed two-second recovery to Dashboard, the last
selected view and Full brightness on every screen. The panel lists onboard
navigation routes; an encoder cannot satisfy the screen/view fallback checks.
Invalid mappings remain editable, with linked errors, while save/export stay
blocked. Mapping repairs retain incomplete hold text and its parse blocker until
corrected; they cannot silently clear unrelated raw input.

Choose **Simulation** beside the preview to open **Diagnostics → Timing
simulation**. The simulator uses the firmware's gestures and action dispatcher.
Its readout includes page, view, brightness/PWM, FPS mode, units, popup, log
anchor and ignored events. The browser has no Pico FPS measurement.

1. Choose a scenario to start a new source session. **Play active elapsed time**
   advances automatically. **Next sample (manual +50 ms)** advances virtual
   time by 50 ms. Use **Tap**, **Hold** or the encoder, or combine **Press /
   keep** and **Release** for simultaneous inputs.
2. Use **Render / submit current screen** and **Complete submitted frame**
   to inspect presentation effects. **Dropped display completion** holds a
   frame pending. Off needs completed feedback and its clearing frame.
   **Protected Y recovery (manual 2 s)** restores Dashboard at Full.
3. In **Delayed reset acknowledgment**, request a statistics reset with its
   mapped button. Choose **Acknowledge current reset** or enter the request's
   token and choose **Deliver exact reset acknowledgment**. An unmatched
   token leaves the request pending. **Acknowledge completed warning page**
   is separate and targets the last completed accepted Dashboard warning page.

Changing the accepted dashboard configuration restarts the source session.
Switching pages retains the selected view, units and FPS mode. Under **INVALID
SIMULATION**, controls and presentation are for inspection and acquisition
keeps its accepted settings.

## Preview startup animations

1. Open **Device → Startup → Animation**. [Compare the five built-ins](startup-gallery.md)
   in landscape and portrait. Choose **Splash orientation** to change the artwork
   independently of Boot info and the dashboard.
2. Select **Preview startup → Play**. Drag **Seek startup** to pause. The
   [seek guide](startup.md#preview-the-five-animations) includes a time for each theme.
3. Choose **Replay full startup** to exercise the system check, splash, warning
   LED and controls together. Startup-only edits cancel replay and preserve
   acquisition history.

To keep your choice, export a [complete project](projects.md). A dashboard-only
export omits startup settings.

## Build views

1. Start with Overview or add an empty view. Name it using 1–14 printable ASCII
   characters. Reorder view tabs using the arrows; that is the Pico encoder order.
   Choose the view displayed after reboot with **Set as boot**.
2. Drag a sensor from the library onto a free cell, or use its **+** button.
   Drag existing widgets to move them. Esc cancels. Dropping outside the grid
   leaves the layout unchanged. A collision inside the grid creates an invalid
   draft. Drag again, use the context menu or edit placement fields to repair it.
   Keyboard users can select a widget and use arrows to move it or
   Delete to remove it. Size, column and row fields provide another alternative.
3. Select a widget to rename it, choose 1×1, 2×1 or 2×2, change supported gauge style,
   scale limits, precision, colours, statistics and optional lambda AFR. Scalar
   Numeric widgets also support history graphs and trend. The inspector shows text
   limits. Wider and taller tiles automatically enlarge the primary value,
   shrinking the whole string (sign, digits and unit) when space is needed.
   A wide label must be shortened before shrinking the widget.
4. Configure each instance's warning independently: enablement, high/low limits
   or lambda deviation, clear threshold, lambda load guard, activation/clear dwell,
   message and applicability. Changing high/low swaps the two endpoints to
   preserve strict hysteresis. Warning order buttons move it within its view.
5. **Data & warnings → Combined warnings** chooses all-view/current-view scope and one-message or
   three-message pages. Ignition cylinder-line warnings use their own page with
   up to four lines. Feedback popups take precedence on the Pico. Warnings
   resume afterward. The configured interval uses elapsed time. Ordinary combined
   list pages have their own palette; one-message and dedicated cylinder pages
   use the warning widget's.
6. **Fuel & AFR** selects equivalent 14.7, an explicit stoichiometric ratio, or
   an ethanol estimate with declared mass/volume basis, composition origin,
   component ratios/densities and common reference temperature when required.
   E5 alone does not identify the actual ethanol percentage in the tank.
7. **Data & warnings → Channel sources** shows catalogue evidence, requests, decoding and references.
   A channel has one source shared by all its widgets. Route, polling and
   freshness remain bounded. Changing a source selects its catalogue defaults.
   Unimplemented/candidate sources remain unavailable in vehicle mode.

The [gauge and colour guide](gauges-and-colours.md) describes fixed/expanding
scales, per-style capabilities, RGB565 validation and the shared preview/device
renderer. Historical v1 through v6 documents import through explicit migration; exports
use the current v7 schema. See
[advanced controls](advanced-controls.md) for units, smoothing, history, bands,
markers, priorities/latch/snooze and the RGB indicator panel.

Add **IGN RETARD** from the library for four synthetic cylinder corrections in
one tile. All sizes show cylinders 1/2 above 3/4, separated by a cross. **Readout →
Primary readout** selects signed degrees, OK/RET, or status and number together
(the default). A raw negative value is RET regardless of display rounding;
zero and positive values are OK. Each cylinder can independently show missing,
stale or faulted data. Vehicle mode has no ignition decoder or qualified source.

The group uses Numeric style and has no scalar history, smoothing, statistics,
secondary unit or gauge markers. Its warning shares one signed-degree threshold
pair and message across all cylinders, with **Ignition retarded** as the default.
Choose one global message or separate affected-cylinder lines. The Demo-only
rule triggers strictly below its threshold and clears only with all four fresh
cylinders at or above the clear threshold; zero/zero is allowed. Raw RET status
does not depend on that warning threshold. Imported unsupported settings remain
inspectable and repairable under **INVALID PREVIEW**.

The grid has four columns and two rows in landscape, or two columns and four
rows in portrait. [Screen orientation](orientation.md) explains device defaults,
Boot info/Splash/view overrides, mounting flips and one-Undo repacking. Up to eight
named views and 64 total
widgets are supported. Overlaps, unsupported glyphs, inconsistent limits,
nonfinite numbers and incompatible source fields are rejected. Invalid text
remains visible for correction and blocks saving/export. The canvas automatically
shows **INVALID PREVIEW**, a red border and affected-widget badges. Rejected
labels and overlapping in-bounds placements are drawn for inspection; the exact
attempted inputs and errors appear below it. Overlapping widgets remain draggable;
Size, Column, Row and Remove widget can repair rejected layouts in steps. Right
click (or Shift+F10) opens Move left/right/up/down and Delete. The menu also lists
widgets under that point, including a fully covered widget; select one to raise
its drag target. Movement keys stop at the grid boundary. Save/export remain
blocked until the entire draft validates. Incomplete or otherwise invalid raw
fields keep layout locked; field/options and control-route repairs remain
available and preserve unrelated raw text. Parsed fields awaiting only placement
repair permit layout repair. **Discard invalid edits** restores accepted state.
Undo/redo restores accepted edits after the invalid draft is resolved.

Diagnostics are deliberately approximate: numeric/style errors use bounded
fallbacks, source/fuel calculations use the accepted document, and warnings are
suspended. Unsupported glyphs become `?`; bounded label prefixes are clipped.
Off-screen positions project to the nearest valid grid position, preserving
size/style; the exact attempted position and fallback are described. The invalid watermark
is embedded in the canvas pixels, and badges are browser overlays. No invalid
draft is saved, exported or passed to the firmware configuration parser.

## Preview and save

In **Appearance**, **Play** advances synthetic data using monotonic elapsed time. Scheduling delays
do not slow the simulation. **Next sample** advances one second while paused.
Playback starts paused and CSS respects reduced motion. **bar / PSI** uses the
same canonical boost conversion as the Pico. **Warnings** demonstrates their
appearance with illustrative values and compressed activation dwell. Threshold,
scope, context and enablement still apply; not every rule must activate. This
mode is not an ECU, dwell-timing or physical FPS test.

**Test values** offers channel minima/maxima, extreme digit widths and zero
(including unavailable AFR). These are synthetic inspection tools, not suggested
operating limits. Select **Animated demo** to restore the same elapsed-time
generators used by the firmware, including independent four-cylinder corrections.
The group receives samples during history replay and at the displayed final time;
Diagnostics can instead advance without samples or fault one cylinder to inspect
quality independently. A failed render displays **PREVIEW ERROR** over
the previous frame instead of silently presenting it as current.

Accepted changes and selection are saved locally. Two studio tabs coordinate
with an exclusive Web Lock and compare the last loaded/written saved bytes
before replacing them. An external change stops automatic replacement; export
your work or explicitly use **Save here**. A denied/quota write never says Saved.
Other pages on the same origin that ignore the studio's lock are outside this
coordination contract. Always export a portable backup.

Under **Diagnostics → Configuration files**, choose **Open JSON** to edit the
current dashboard schema. **Apply JSON** commits a valid change in one Undo
step. **Discard JSON** restores the accepted preview. Even valid unapplied
changes block save, export and build. Use file import to migrate older schemas.

The same panel imports and exports complete `.eavp` projects,
dashboard-only JSON and compact `.eav` runtime files. Complete projects retain
startup settings and original artwork by default; an explicit smaller export
keeps only converted animation. See [project storage](projects.md). Imports
are transactional, including async stale-file protection. Limits are 9 MiB for
projects, 128 KiB for JSON and 16 KiB for `.eav`. The shared decoder checks version,
length, checksum, canonical encoding and every field. Decimal input and JSON
use identical single-precision rounding, including midpoint boundaries.

From the repository root, after exporting `dashboard.eav`:

```powershell
./firmware/scripts/Build-Dashboard.ps1 -Name my-views -Profile stock -Mode Demo -Config ./dashboard.eav
```

This captures and checks the image; it does not flash. See [building.md](building.md)
for the complete workflow. The device parses the file once before core 1 starts.
Returning from Debug/Logs restores the selected view in RAM. Reboot uses the
configured boot view. Default encoder click cycles Full / 50% Dim / delayed
Off; accepted per-screen mappings select the actual actions. Protected Y hold
always recovers Dashboard and Full brightness. **Build & Flash** can build the
complete accepted project and explicitly program an inspected Pico 2 W through the
local helper. Exporting, downloading a recipe or running the wrapper above never
flashes a device.

## Verification and limits

Native tests exercise the same transactional reducer, scaled drag geometry,
pixel conversion, actual configured renderer, warning paging and elapsed-time
clock used in the page. CI also compiles/lints Wasm and builds production assets.

Under **Diagnostics → Configuration files**, **Browser performance trace** records up to 512 interactions
and long tasks locally. Warm the desired document, start a trace, perform edits,
stop and export it. Input latency runs from handler entry through the animation
boundary after canvas submission, including an opportunity for browser paint.
It is not optical timing. The Long Tasks API reports browser main-thread tasks
of at least 50 ms; unsupported detection is explicit. These measurements concern
the tested browser/computer, not Pico performance. Stop the trace before
starting a fresh recording. Wait for in-flight measurements to finish before export.

The [browser verification record](browser-verification.md) gives measured
startup, file operations, maximum-document latency, asset sizes and test limits.

Pico hardware, display scanout, electrical timing and 2019 DNUC ECU support need
physical validation. Simos/CANchecked documentary candidates do not qualify an
ECU session. The user's 280/70 profile worked previously; this configurable image
has not been flashed or physically tested.

Implementation references: [Leptos 0.8.23](https://github.com/leptos-rs/leptos/releases/tag/v0.8.23),
[Trunk documentation](https://trunk-rs.github.io/trunk/),
[Pointer Events](https://www.w3.org/TR/pointerevents3/),
[Web Locks](https://www.w3.org/TR/web-locks/), and
[Long Tasks](https://www.w3.org/TR/longtasks-1/).

## ECU Reference

The retained ECU Reference workspace adds offline searchable signal and research cards, section/status filters, and source-detail links without changing configuration or acquisition. See [usage](ecu-reference.md) and the [technical library](../vehicle/ecu-reference/README.md).

## BLE connection prototype

See the [BLE workflow](ble-prototype.md) for explicit peer configuration, rejected-edit repair, synthetic protocol diagnostics and repeatable browser regressions. Physical BLE status is unavailable in Studio; MC+/CX currently identify the adapter only.
