# Gauges and colours

## Using the controls

The default **Overview** uses all eight cells. To try a new tile without
changing that view, open [Studio](studio.md) and follow these steps.

1. Choose **Views → + View**. In **Sensor library**, drag a signal onto an
   empty cell or use **+** to fill the first free cell with a 1×1 widget.
   **Find a sensor** matches the short labels below.
2. Select the tile. Under **Layout**, set **Size**, **Column**, **Row** and
   **Label**. Positions start at 1 in Studio. Use nonblank printable ASCII,
   up to 12 characters for 1×1 or 24 for either wider size. A 2×1 stays
   horizontal in [both orientations](orientation.md).
3. Choose **Readout → Primary readout** and **Decimal places** (0–3).
   Scalar widgets also offer **Gauge → Gauge style**. Start with
   **Numeric & history** to see how values change over time.
4. Check **Appearance → Test values** in the preview dock. Try **Channel minima**,
   **Channel maxima**, **Extreme digit widths** and **Zero / unavailable AFR**.
   Use [timing simulation](#check-sample-quality-and-warnings) for faults and
   warning dwell.

## Sensor library and defaults

Each row describes a newly added tile. The first eight also form the default
landscape view, in row order. The gauge limits below are stored even when
Numeric is selected. They are display settings, **never recommended vehicle
limits**. The [gallery](gallery.md#shared-renderer-widgets) uses deliberately
different settings to show more features.

| Find a sensor | What it shows | Initial readout and decimal places | Initial gauge limits | Demo warning on a new tile |
| --- | --- | --- | --- | --- |
| **BOOST REL** | Pressure relative to ambient, including vacuum | Follow dashboard, 2 | −1 to 3 bar | Off |
| **LAMBDA** | Mixture ratio with optional calculated air/fuel ratio | Lambda + AFR estimate, 3 | 0.7 to 1.3 lambda | Deviation from target |
| **ECU V** | ECU module voltage, distinct from battery-terminal voltage | Volts, 1 | 8 to 16 V | Low |
| **COOL** | Engine coolant temperature | Celsius, 0 | 40 to 130 °C | High |
| **OIL** | Engine oil temperature | Celsius, 0 | 0 to 150 °C | High |
| **DSG OIL** | Gearbox oil temperature | Celsius, 0 | 0 to 140 °C | High |
| **IAT** | Intake air temperature | Celsius, 0 | −20 to 80 °C | High |
| **EGT** | Exhaust gas temperature | Celsius, 0 | 0 to 1200 °C | High |
| **IGN RETARD** | Four independent cylinder corrections in one tile | Status + number, 1 | No scale | Below shared ignition threshold |

The temperature tiles start with the graph, average, extrema and trend enabled.
ECU V starts with the graph, extrema and trend. BOOST REL initially shows
extrema only alongside its reading, and LAMBDA shows the graph and AFR.
Each new rule starts as **Demo only**, with 1000 ms on dwell and 500 ms off
dwell. The default **Combined warnings** settings cycle one message every two
seconds across all views.

**BOOST REL** follows the preview **bar / PSI** button or the configured
Dashboard unit action (default A tap). Fixed bar, PSI and kPa ignore that action.
The [renderer](../../crates/dashboard-core/src/configured_scene.rs) omits a
suffix on the primary boost number and its statistics. A fixed-unit label such
as `BOOST kPa` can make a fixed choice explicit. Leave the label unit-neutral
when following the toggle. **Secondary boost unit** adds a labelled reading
unless it matches the current primary unit.

**LAMBDA** offers Lambda, AFR estimate, or both. The companion AFR always uses
two decimals. **Data & warnings → Fuel & AFR** supplies the multiplier for
`AFR = lambda × stoichiometric ratio`. The footer identifies gasoline-equivalent
(`EQ 14.70`), an explicit ratio (`S`), or an ethanol blend estimate (`E… EST`).
An E5 label alone cannot establish fuel composition. Changing this conversion
leaves the warning in lambda units.

All five **temperature** tiles offer Celsius or Fahrenheit. Enter graph and
gauge limits, bands, references and warning thresholds in °C even when reading
°F. The other scalar inputs use relative bar, volts or lambda. The same channel
can appear in different units on different tiles.

**IGN RETARD** orders cylinders 1/2 above 3/4. Choose Numeric for signed
degrees, Status for OK/RET, or Status + number to see both in each quadrant.
RET means a fresh value below zero, even when it rounds to −0.0°. OK describes
only that sample. Each cylinder expires independently after 500 ms. This group
has no scalar history, smoothing, gauge or second unit.
[See all three modes and both warning layouts](gallery.md#ignition-retard-previews).

[Default widgets](../../crates/dashboard-config/src/defaults.rs) ·
[Layout and channel labels](../../crates/dashboard-config/src/model.rs) ·
[Gauge limits and palette](../../crates/dashboard-config/src/appearance.rs)

## Choose a style and size

| Layout | Boost or AFR companion | History and trend | Average and extrema | Gauge markers and bands |
| --- | --- | --- | --- | --- |
| Numeric & history, all sizes | Yes | Optional | Optional | Hidden |
| Gauge, 1×1 | Hidden | Hidden | Hidden | Graphics only |
| Gauge, 2×1 | Yes | Hidden | Hidden | Graphics only |
| Gauge, 2×2 | Yes | Hidden | Optional | Graphics and band labels |
| IGN RETARD, all sizes | Unavailable | Unavailable | Unavailable | Unavailable |

[Compare each style at three sizes](gallery.md#scalar-styles-and-sizes).
**Circular arc** fills a 270° sweep. **Needle dial** points across a 180°
scale. **Horizontal bar** fills left to right, **Vertical bar** fills from the
bottom and **Segmented bar** divides the horizontal range into 12 blocks.
Hidden preferences survive switching styles or sizes.

### Read a graph or gauge

- **History & statistics → Graph range** sets the numeric graph to Automatic
  (bounds of the available history) or Fixed canonical range. Change the
  duration in **Data & warnings → Channel history**. All tiles of that channel
  share 60 buckets across 10–900 seconds, initially 120 seconds. Each bucket
  keeps its last qualified sample. Empty buckets break the line.
- **AVG** uses up to 60 accepted samples at least five seconds apart. **MIN**
  and **MAX** track every accepted value. The trend arrow compares the most
  recent two seconds with the preceding two, requiring data in both windows
  and a change above the channel threshold. See [sensor history](../performance/sensor-history.md).
- **Gauge → Scale minimum** and **Scale maximum** must be at least 0.001
  apart in canonical units. A fixed scale clamps the indicator while the
  number continues to report the reading. **Expand with observed values**
  includes observed minima and maxima until statistics reset. Reset seeds
  the extrema from the retained reading, which can still be outside the
  configured range.
- **Peak marker** holds a recent maximum or minimum. **Reference marker**
  marks zero or a manual value chosen by the user. Out-of-scale markers
  disappear. Up to three non-overlapping **Gauge bands** can touch at
  their endpoints. Optional band labels use up to five printable ASCII
  characters. These decorations neither expand the range nor trigger a warning.
- **Current-value smoothing** affects the number and gauge together. Raw
  measurements still drive history, statistics, peaks and warning rules.
  See [advanced controls](advanced-controls.md) for timing and reset behavior.

## Colours and appearance reuse

Open the inspector's **Appearance → Widget colours**. The colour picker and
`#RRGGBB` field resolve to the panel's RGB565 palette. The 3:1 contrast
check uses those quantized colours. Text and indicators must contrast with
the background. The indicator and bands also need contrast against the
track. Border and track can be subtle. Hidden roles still undergo validation.

Set **Data & warnings → Combined warnings → Combined warning colours** for
**List up to three warnings**, even if only one ordinary message is visible.
**Cycle one warning** and dedicated ignition cylinder pages use the tile's
own warning pair. Each pair needs 3:1 contrast. Popup blinking swaps its
foreground and background.

To reuse styling, open **Copy appearance and presets**. Choose the selected
widget, a copied appearance or a saved snapshot, then preview **Selected
widget**, **This view** or **All widgets**. Check target and omitted-field
counts before **Apply appearance**. One Undo reverses the applied edit.
The [snapshot](../../configurator/src/appearance_presets.rs) covers colours,
gauge style, precision and supported graph, average, extrema and trend
visibility. Each destination keeps its label, units, scale, bands, placement,
source and warning rules. Save or export named presets separately.

While a preset import or save is pending, the panel disables conflicting
mutations, reload and writes. **Export presets** stays available. If another
tab changes the record, or the original could not be read, ordinary saving
requires a fresh baseline. Back up your in-memory list, then reload or choose
**Replace stored record explicitly**. Replacement compares the observed
record again under the lock. A queued write times out after ten seconds
of browser timer progress. [See the waiting and recovery states](gallery.md#action-feedback).

**INVALID PREVIEW** retains rejected values for repair. If a background change
invalidates a hidden text colour, reopen **Widget colours** and repair that
role. Save, export and build wait for valid, applied edits. For startup and
artwork, use a [complete project](projects.md). Dashboard-only JSON and
`.eav` use [schema 7](configuration-format.md) with host migration from v1–v6.

## Check sample quality and warnings

The preview and firmware Demo use synthetic inputs. The BLE dashboard has
no qualified DNUC measurement producer. Selecting a source or a warning's
**Vehicle and demo** applicability cannot enable polling or qualify alarms.
See [source evidence](ecu-reference.md) and [sample quality](../vehicle/sample-quality.md).

| Tile status | Meaning |
| --- | --- |
| NO DATA | No sample yet |
| STALE | The last observation exceeded its freshness limit |
| N/A | Unsupported source |
| LINK ERR | Transport error |
| INVALID | Invalid payload |

Scalar tiles replace a missing current number with `--` and show its status.
Ignition shows the status in the affected quadrant. A latched warning can
remain visible when fresh data is unavailable.

1. In **Views → Warnings**, choose a rule and message. Scalar High and Low
   include equality at the trigger. Window rules use separate entry and
   exit bounds. ECU V needs a running engine signal. EGT needs measured
   manifold provenance. Lambda compares absolute deviation from a qualified
   target with running, warm, load and fuel-cut checks. Ignition triggers
   strictly below the shared threshold and needs all four cylinders fresh
   and at or above the clear value to clear.
2. Use **Appearance → Warnings** for a quick visual check with compressed
   dwell. For configured timing, open **Diagnostics → Timing simulation**.
   A scenario change starts a new synthetic source session. **Warnings**
   exercises rules in turn. **Source fault** injects a link error for COOL and
   cylinder 2 after the first sample. **Missing data** supplies no samples. **Stale
   data** supplies an initial sample and lets it age.
3. While paused, advance **Next sample (manual +50 ms)**, then **Render /
   submit current screen** and **Complete submitted frame**. Repeat as
   needed for dwell. Rendering alone never advances it. The LED state and
   acknowledgment target follow the completed frame. Acknowledging a warning
   cannot clear an active condition. A statistics reset is a separate action.
   See [warning controls](advanced-controls.md) for latch, snooze and the
   required onboard acknowledgment route.

The remaining sections record the October 2026 implementation and measured
builds. Their schema, toolchain and resource figures apply to that checkpoint.

## Implementation plan, 2026-10-12

Goal: six bounded gauge styles and independent widget colours, using the same
Rust renderer and configuration in View Studio and Pico Demo/Vehicle modes.
Automatic range expansion was confirmed by the user: configured bounds are
seeds, accepted observed extrema can expand them, and statistics reset starts
again. Firmware reads existing producer extrema without new cross-core state.
The browser retains accepted run extrema across its bounded history replays,
resetting on a rewind, source change or synthetic value-mode change.

### Design and source checks

- The [PIM715 specification](https://shop.pimoroni.com/products/pico-display-pack-2-8)
  identifies a 320×240 ST7789V IPS panel. The 26-pixel header leaves 80×107,
  160×107 and 160×214 widget rectangles in the landscape 4×2 layout. Native portrait uses the [2×4 layout](orientation.md).
- [Pico 2 W specifications](https://www.raspberrypi.com/products/raspberry-pi-pico-2-w/)
  and the [board datasheet](https://datasheets.raspberrypi.com/picow/pico-2-w-datasheet.pdf)
  establish 520 KiB physical SRAM. Our linker admission policy uses the main
  512 KiB region and reserves the other banks separately. Measure linked RAM
  and stack effects; a file-size cap alone is not a RAM proof.
- [LVGL scale](https://lvgl.io/docs/open/widgets/scale) and
  [bar](https://lvgl.io/docs/open/widgets/bar) documentation demonstrate linear,
  circular, needle and segmented indicators. These are design references;
  implementation remains embedded-graphics 0.8.2 with no additional runtime.
- Read the locked embedded-graphics `arc/styled.rs`, `line/styled.rs` and
  `draw_target/clipped.rs`: arcs scan the enclosing circle, and clipping limits
  output but does not bound the original iterator's work. Use bounded geometry,
  fixed segment counts and integer line drawing for round scales. Do not feed
  unchecked sizes or floating values into drawing iterators.

### Styles and layout

Numeric/history remains the default. Add circular arc (270 degrees), needle
dial (180 degrees), horizontal bar, vertical bar and segmented bar. Every style
retains a fitted numeric value, label, units/AFR and unavailable indication.
Gauge styles replace history graphs; average, extrema and trend preferences
remain stored but are displayed only where the shared capability policy allows
them. Compact gauges prioritize the measurement and scale; wide/tall gauges
use the extra space. All output is clipped to its owned rectangle, including
invalid-draft diagnostic projections. Fixed geometry has no FPS-driven motion.

Ranges are finite canonical units, separated by at least 0.001 in stored f32
precision, and within channel edit domains. Defaults are visual scales, never suggested vehicle alarm thresholds.
Fixed ranges clamp only the indicator, never the numeric measurement or alarms.
Expanded ranges read accepted producer extrema; stale/invalid samples show no
indicator. Reset, source/mode changes, frozen samples, rewinds and bar/PSI are
explicit verification cases. The retained key includes indicator position and
effective range, including changes smaller than numeric rounding.

Colours are stored as RGB565 with JSON hex presentation. Separate roles cover
background, border, label, value, secondary text, graph, gauge, track, ticks,
average, minimum, maximum, trend, peak highlight and warning foreground/background.
Combined/list warnings have a separate foreground/background pair; cycle-one
warnings use their widget pair. The blink phase exchanges the two warning
colours. Validate all stored text/indicator colours on the quantized panel values at a
conservative 3:1 ratio; indicator versus track and each warning pair are checked
separately. Border and track are decorative. All palette controls remain editable,
including currently inactive roles, so changing a style cannot trap a palette.
The bounded Q16 sRGB tables follow the
[W3C luminance formula](https://www.w3.org/WAI/WCAG22/Understanding/contrast-minimum.html).
This is a product visibility guard, not a WCAG conformance claim. Warning widgets
switch directly between readable palette endpoints, replacing the firmware-only
red fade; popup blinking exchanges its foreground and background. No per-frame
colour conversion or extra cross-core ownership is introduced. Invalid edits
remain explicitly marked, inspectable, and blocked from save/export.

### Reviewable stages

1. Capture `^views/` Criterion baseline and existing correctness tests. Add
   configuration v2 and explicit v1 JSON/binary host migration. Firmware rejects
   unsupported old binary versions with its existing fault/default path; the
   build tool upgrades old input before embedding. Preserve saved browser views.
   Keep 16 KiB binary and 128 KiB JSON limits. Prove maximum document and target
   RAM/stack; avoid silently increasing resource budgets.
2. RED/GREEN range, geometry, pixel and retained-buffer tests; implement shared
   gauges and editor controls. Test all channels, spans, min/mid/max/outside,
   nonfinite/stale/unavailable, duplicate-channel independent ranges, reset,
   irregular time and unit toggles. Audit this stage before colour rendering.
3. RED/GREEN colour parsing, contrast, warning page and retained-cache tests;
   implement widget palettes and independent combined warnings. Add Rust colour
   controls and safe diagnostic fallbacks. Audit end-to-end again.
4. Real browser workflow, malformed edits/repair, import/export/reload/undo,
   animation stress and screenshots. Both outline host suites and strict lints;
   Wasm production build; Demo and Vehicle target builds plus ELF RAM gates.
   Repeat numeric benchmarks and add each gauge full/retained workload, record
   actual regressions and gains. Commit often, push master, check exact CI.

Physical readability, panel scanout FPS, device stack high-water, overclock
stability and live DNUC ECU qualification require hardware validation. The
user's working profile remains 280/70; this work does not request a flash.

## Resource audit and stack correction

The linked ARM review found a real acquisition-stack defect that a static RAM
total could not detect: the initial Vehicle acquisition poll alone reserved
38,576 bytes against a 32,768-byte core-1 stack. An older pre-configurator
Longan image also exceeded that stack on its snapshot call chain, so this is
not attributed solely to the new gauges. Merely outlining constructors made
some local frames smaller while making their cumulative call chains worse.
Those experiments were rejected.

The correction constructs the configured acquisition owner directly, instead
of constructing a complete legacy owner and replacing its large alarm state.
A plain-owner firmware helper avoids a large temporary Result in the resident
acquisition poll. Const sensor/histogram templates preserve their initial state.
A thin boot task parses the configuration, queues the runtime dashboard task,
then returns. This separates parser and runtime stack lifetimes. Awaiting the
runtime body instead would retain the parent frame and defeat that boundary.

The locked Embassy executor 0.10.0 Spawner/raw executor source was inspected:
spawn queues a task without eagerly polling it. Cortex-M runtime 0.7.7 enables
the FPU before the entry point, supporting bounded floating-point config
validation before HAL initialization. Parsing now precedes watchdog startup;
it reads only bounded immutable embedded bytes, without peripheral or time
access. Peripheral setup, UART construction on core 1, immutable configuration
publication, framebuffer ownership and DMA lifetimes are preserved.
The exact locked 0.7.7 source and linked Reset instructions both set CPACR and
execute DSB/ISB before calling main. An earlier review named 0.7.5 incorrectly;
the checked version is 0.7.7 and the initialization conclusion is unchanged.

Target Rust [stack metadata](https://doc.rust-lang.org/beta/unstable-book/compiler-flags/emit-stack-sizes.html)
and the [LLVM format](https://llvm.org/docs/CodeGenerator.html#stack-size-section)
were checked against linked instructions. `.stack_sizes` is retained as INFO,
outside every LOAD segment; it adds no runtime RAM or loaded code/data. The
mandatory memory-layout gate rejects missing/malformed metadata, includes
outlined task bodies behind small poll shims, and checks cumulative named
paths with 8 KiB core-0 / 4 KiB core-1 reserves. Ordinary child allowances are
1 KiB for construction/boot helpers, 8 KiB for acquisition runtime and 16 KiB
for dashboard runtime. Source or dependency changes require reviewing these
allowances against disassembly; do not increase budgets just to pass.

### Final frozen builds, nightly 2026-10-11

Both use the 280/70 profile and frame/TE traces. The Demo capture imports the
466-byte v1 default and embeds its canonical 912-byte v2 upgrade. The Vehicle
capture embeds an 8-view, 64-widget, 8,430-byte maximum fixture with long text,
high IDs, all styles and three-byte colour varints. It remains an unqualified
Vehicle transport. Each archive contains 219 unchanged build-source inputs.

| Metric (bytes) | Demo, migrated default | Vehicle, maximum |
| --- | ---: | ---: |
| Static main RAM | 445,656 | 455,640 |
| Core-0 stack headroom | 78,632 | 68,648 |
| Admitted boot path, including child allowance | 50,160 | 50,344 |
| Admitted core-1 construction path | 7,616 | 25,456 |
| Admitted core-1 runtime path | 14,784 | 13,592 |
| Admitted dashboard path | 33,424 | 34,376 |

Independent instruction review measured the normal Vehicle construction chain
at 24,648 bytes, leaving 8,120 bytes on core 1 before exception/indirect-path
qualification. Normal boot success/fallback measured 49,516/49,700 bytes for
Demo/Vehicle respectively. These are reviewed linked call paths, not physical
stack high-water measurements or whole-program proofs. IRQ/exception overlap,
panic paths and indirect waker/format calls still need device qualification.

| Frozen capture | ELF SHA-256 |
| --- | --- |
| gauges-optimized-demo-v1-verified | `5404feeb2c154617f9b86d5446f613321058aa92c4c7bc156c3e0b1106593d56` |
| gauges-optimized-vehicle-maximum-verified | `7f3a6509d5198c66465461503ab1092d7a7f7eb9d0b7323635436c3a3879e2b2` |

These supersede the historical `gauges-final-*` captures after the two minimal
cache/background-fill optimizations. Static objects, core-1 paths and boot
reserves are unchanged; the Vehicle dashboard frame is eight bytes smaller.
All 21 critical metadata frames were compared against final linked instructions.
Timing captures and the limits of performance qualification are recorded in
[the performance report](../performance/gauges-and-colours-2026-10-12.md).

## End-to-end verification

Independent source reviews covered schema migration, gauge bounds, producer
statistics, retained buffer keys, warning ownership/palettes, browser draft
transactions, resource construction and exact final ELF call frames. No source
or linked-resource blocker remained after the corrections above.

- Configuration tests cover old JSON/EAV migration, malformed/truncated files,
  finite limits and maximum documents. Colour tests check every RGB565 value
  against three reference partners (196,608 pairs) with an independent floating
  luminance oracle, plus each palette-role contract.
- Twelve gauge pixel tests cover all eight channels, three spans, five added
  styles, in/out-of-range values, stale/nonfinite/unavailable states, PSI/AFR,
  retained A/B buffers, palette changes and real Vehicle ingestion/error/reset.
  Public draw geometry is bounded before iteration, then clipped to ownership.
- Warning tests cover actual rule identity, off-view cycle colours, list colours
  with one or multiple warnings, blink and overlay removal on both buffers.
- The 80 editor tests cover raw colour/range edits, invalid projections, repair, stale
  callbacks, undo/redo, saved state and serialization. Native and Wasm strict
  lints, production assets, both host outline suites (337 runtime tests plus two
  compile-fail contracts per outline) and ARM strict lints pass. The shared
  workspace's JSON-enabled run passes 48 tests/contracts; the separate device
  configuration run without JSON passes 25.
- Real browser checks exercised compact/wide/large gauges, extreme digits,
  colour pickers and quantization, invalid contrast/range repair, warning modes,
  save/reload, JSON/EAV imports, and a 390×700 viewport without horizontal
  overflow. Browser export and the independent host compiler produced identical
  1,222-byte files for an 11-widget test document. No browser errors were logged.
- Six stack-gate regressions include malformed metadata, original overflow,
  misleading reduced local frames, hidden outlined bodies and reserve edges;
  they pass normally and under Python `-O`. Final ELF flash-lockout corruption
  tests also pass in both modes. Hardware was not flashed during this work.
