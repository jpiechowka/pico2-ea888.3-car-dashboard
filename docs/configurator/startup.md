# Startup

## Preview the five animations

1. Open **Device → Startup**. Under **Playback and timing**, choose **Animation**.
2. Select **Preview startup**, then **Play**. Drag **Seek startup** to pause at a
   particular pose. **Restart** returns to the start of the preview.
3. To compare layouts, change **Splash orientation** and select **Apply orientation**.
   Boot info has its own orientation. [View both native layouts side by side](startup-gallery.md).

These positions use the default 600 ms system check and 2,500 ms splash with
motion enabled. Select the theme name to play its landscape GIF. The Studio
links show the controls and a representative frame.

| Picker order | Seek startup | What to watch for | Previews |
| --- | ---: | --- | --- |
| 1 · [AEZAKMI](../images/gallery/startup/aezakmi.gif) | 1,700 ms | The last star goes dark and WANTED LEVEL ZERO appears. | [Studio](../images/gallery/studio/startup.jpg) · [Portrait](../images/gallery/startup/aezakmi-portrait.gif) |
| 2 · [SUTUTU](../images/gallery/startup/turbo.gif) | 1,600 ms | The gold vane returns to the top after one revolution. | [Studio](../images/gallery/workflows/startup.jpg) · [Portrait](../images/gallery/startup/turbo-portrait.gif) |
| 3 · [GOTTA GO FAST](../images/gallery/startup/sanic.gif) | 1,800 ms | Both shoes leave the road under the shadowed title. | [Studio](../images/gallery/studio/runner.jpg) · [Portrait](../images/gallery/startup/sanic-portrait.gif) |
| 4 · [HOW MUCH BOOST BRO](../images/gallery/startup/boost-bro.gif) | 1,200 ms | The needle crosses zero on its way out of vacuum. | [Studio](../images/gallery/studio/seek.jpg) · [Portrait](../images/gallery/startup/boost-bro-portrait.gif) |
| 5 · [OOGA BOOGA: SMOL SNAIL](../images/gallery/startup/turbo-brainlet.gif) | 2,100 ms | The face blinks as the turbo reaches the top of its bounce. | [Studio](../images/gallery/workflows/startup-brainlet.jpg) · [Portrait](../images/gallery/startup/turbo-brainlet-portrait.gif) |

**Seek startup** includes the system check. The [gallery](startup-gallery.md)
starts at the first splash frame. If **System check** is Off, subtract 600 ms
from the table. For a different system check duration, subtract 600 ms and
add your duration. A shorter splash can end before the selected moment.

**Replay full startup** runs the shared controller with simulated acquisition,
controls, warning LED and frame completions. Use it to test skips, recovery and
the transition to Dashboard. Startup-only edits cancel replay and preserve
acquisition history. The preview uses synthetic status and vehicle-independent
artwork. It cannot measure display timing or confirm ECU support.

## Timing and behavior

Timing text remains a draft until **Apply timing** or **Discard timing**. Invalid
text stays inspectable and marks the preview INVALID; accepted pixels/configuration
remain unchanged. Valid unapplied timing also blocks save, export, build and other
project changes. Apply creates one Undo entry for both fields; Discard creates none.

By default, the **Brief** system check runs for **600 ms**, followed by
**AEZAKMI for 2,500 ms** with looping enabled. System check can be Off, Brief
or Detailed. Its duration ranges from 0 to 2,000 ms. Splash duration ranges
from 0 to 10,000 ms. Setting it to zero skips only the splash.

Each built-in cycle lasts 2,000 ms. With the defaults, the first cycle ends
at 2,600 ms on the seek bar. The next 500 ms replay the start of the animation.
Clear **Loop animation** to hold the 1,999 ms frame instead. Dashboard starts
at 3,100 ms on the preview timeline.

**Reduced-motion preview** holds the built-in 1,200 ms pose throughout the
splash. This checkbox affects only the preview. If the project already uses
reduced motion, clearing the preview checkbox leaves that setting in effect.

On hardware, each phase's visible timer starts with its first matching completed
transfer. An additional entry deadline bounds delayed startup presentation.
Neither timer bypasses transfer ownership or the existing display watchdog.
Acquisition continues, and status reports completed configuration/preferences
loading plus the current derived OBD status. A source selected in configuration
does not prove connection, response or qualification.

By default, the splash continues when a warning arrives. The configured
warning LED can still indicate attention while warning text waits for Dashboard. Hidden warning text
is never marked presented and cannot be acknowledged. Both warning interruption
and startup warning LED indication are configurable. Configuration fallback,
transport reset-required faults and protected Y recovery exit startup. A fresh
button tap or encoder rotation/click skips startup and consumes that transaction.
Boot-held buttons require stable release first; delayed startup events do not
also invoke ordinary dashboard actions. Y recovery remains a two-second hold.
Normal Dashboard encoder rotation and Full/Dim/Off clicks resume afterward.

Boot info and Splash each have an independent orientation override, or inherit
the device default. See [screen orientation](orientation.md) for mounting, native
grids and custom-artwork repair. Debug and Logs always inherit the device default.

## Profile files and builds

Startup settings now belong to the accepted Studio project and share Undo/Redo. Export a [complete `.eavp` project](projects.md) to keep dashboard, startup, converted pixels and original artwork together. The explicit smaller export omits only the original; dashboard-only `.eav` and JSON omit startup. A standalone `startup.easp` remains useful for profile-only transfer and does not contain custom pixels.

For [checked builds](building.md#reproducible-powershell-workflow), use the
downloaded recipe or pass `-StartupProfile` and optional `-StartupAsset` to
the PowerShell wrapper. The Rust equivalents are `--startup-profile` and
`--startup-asset`. The checked builder rejects ambient startup overrides.
The [linked image check](../performance/memory-layout.md#startup-artwork-and-compiler-boundaries)
currently accepts only the two reviewed red landscape test encodings for
custom artwork on the split dashboard path. Other converted artwork can
still be previewed and saved in a project.

For a direct developer Cargo build, set `DASHBOARD_STARTUP_PROFILE` to the absolute path
of the exported `.easp` alongside the normal `DASHBOARD_CONFIG` selection. Omit
the startup variable to build the defaults. The build rejects invalid selected
profiles, copies the canonical 16-byte profile into `startup_profile.bin` in
`OUT_DIR`, and exposes `DASHBOARD_STARTUP_SHA256`. Existing config hashes alone
do not identify a changed startup profile. Helper upload and complete artifact
identity binding use the converted-only accepted project; the helper verifies linked
profile/asset bytes before admitting an artifact.

EASP v2 is exactly 16 bytes: `EASP` magic at 0..4, version 2 at byte 4, theme
0..10 at byte 5, status Off/Brief/Detailed as 0..2 at byte 6, flags at byte 7
(bit 0 loop, bit 1 warning LED, bit 2 attention interruption), little-endian
u16 status/splash milliseconds at 8..10 and 10..12, Boot info/Splash orientation
overrides at bytes 12/13, and zero reserved bytes 14/15. Each override is 0 for
inherit, 1 Landscape, 2 Portrait, 3 LandscapeInverted or 4 PortraitInverted. Legacy
v1 profiles retain their frozen theme vocabulary 0..5, are accepted only with all
four former reserved bytes zero, and migrate to inherited orientations. New
encodings always use v2. The stable theme tags are independent of picker order:

| Tag | Theme |
| --- | --- |
| 0 | AEZAKMI |
| 1 | SUTUTU |
| 2 | GOTTA GO FAST |
| 3 | HOW MUCH BOOST BRO |
| 4 | Retired, preserved for compatibility |
| 5 | Custom artwork |
| 6–9 | Retired, preserved for compatibility |
| 10 | OOGA BOOGA: SMOL SNAIL |

**Older projects and profiles.** Studio opens a [retired selection](../images/gallery/studio/retired.jpg)
with a disabled label and an explanation. The preview and dashboard show AEZAKMI.
Saving without changing the selection preserves the original theme ID. Choose
a built-in animation or load custom artwork to replace it. Undo restores the
previous project. A fresh picker lists only the five built-ins. Custom appears
with admitted artwork.

Picker position and stored ID are different. The fifth built-in writes **10**.
Tag **5** always means a separate custom asset. Older IDs 4 and 6–9 remain
reserved for saved selections and cannot be selected as new animations.

Unknown versions, flags, enums, reserved bytes and out-of-range durations fail
validation. Reduced motion uses the dashboard's existing setting; the extra
Studio checkbox is a preview-only override. The implemented format does not expose
the earlier proposed separate cycle-duration, background or accent fields. Procedural
cycles are fixed at two seconds; custom frame timing comes from the converted asset.
A corrupt optional embedded profile skips startup with a fault rather than panicking;
explicit invalid build inputs still fail the build.

## Validation

Complete project packaging, original retention, converted-only export and shared project history are implemented. Artwork conversion/rendering and helper binding have their own focused integration checks; no browser or physical success is implied by the package codec.

Shared state/render, bounded configuration/asset, controls/LED and failure/recovery
tests run with Wasm/ARM checks in CI. The firmware profile matrix also runs
practical whole-image checks for RAM, stack assumptions, flash and linked inputs.
Actual Studio checks covered timing drafts, conversion, retained-original
reconversion, project restore and repeated startup replay; see the
[workflow gallery](gallery.md). These checks do not establish physical timing,
device stack high-water or every browser failure interleaving. Hardware
qualification remains in the [runbook](../validation/pico2-dnuc-runbook.md).
Resource limits have not been increased.

## Custom artwork conversion

Rust `dashboard-startup-tools` converts PNG, row-major PNG sprite sheets and
animated GIF into EASA v2 RGB565 animations at the effective Splash geometry.
Conversion controls select contain,
crop-to-fill or stretch, an opaque matte, 1–20 fps sampling, and a clip up to ten
seconds. PNG alpha is composited over the matte; sRGB is assumed. GIF frames are
composited before disposal (keep, background or previous), with selectable logical
or transparent background. Zero delays become 100 ms. GIF loop counts do not
replace the startup Loop option. Unsupported controls and animated PNG fail.
The [pinned PNG decoder](https://github.com/image-rs/image-png/commit/b2f10c6a7e3127d4aaf231f3eae731a33e6eb0bc)
rejects a partial [RGB palette entry](https://www.w3.org/TR/png-3/#11PLTE)
before expansion. The converter returns `Decode` and leaves the previous
project intact. Building Studio or the conversion tools from an empty
Cargo cache requires access to the upstream Git repository.

Sources are limited to 8 MiB, 4096 pixels per side, 1,048,576 canvas pixels,
300 source frames, 32 million total decoded frame pixels and 60 seconds. Decoder
buffers are explicitly limited; accounted conversion buffers fit within 32 MiB
(this is not a measured browser process RSS claim). Output is exactly 320×240 or
240×320, at most 300 frames and 512 KiB, with at least 34 ms per output frame. Identical sampled
frames coalesce; short final intervals merge. Incompressible animation can exceed
the output limit and is rejected with advice to shorten or reduce sampling.

The dedicated same-origin Rust Worker is cancellable. The ten-second worker
deadline starts after the initial file read. While busy, Studio disables a
second conversion and keeps **Cancel conversion** available. Changing inputs
invalidates pending results. Cancellation retires the request even if a browser
file read still has to finish. Conversion failure
retains accepted artwork. Trunk emits `startup-worker_loader.js` and its associated
JavaScript/Wasm assets; packaged Studio must serve these with `worker-src 'self'`.
The retained-original callback lets the project UI restore options and reconvert
without selecting the original again. A converted-only project needs reimport
for source edits.

Malformed conversion numbers stay visible with **INVALID CONVERSION OPTIONS**.
Both file import and retained-original conversion are blocked until corrected or
the original recipe is restored. These are settings for a future conversion;
accepted artwork and valid project export/build remain available.

EASA v2 accepts only the two native geometries; legacy v1 remains 320×240.
EASA validates header/table/payload bounds, reserved fields, frame times and CRC32.
Frames use raw big-endian RGB565 or row-bounded RLE. Seeking uses the elapsed time;
firmware decodes rows into the existing rendering buffer without a GIF decoder or
another framebuffer. Boot validation is incremental, yielding between bounded
chunks, with a separate 250 ms readiness deadline. Invalid assets exit startup.
Per-frame CRC is also checked during rendering before submission.

The converter resizes once per sampled source interval and coalesces identical
neighboring frames. Compressed payloads request release of spare capacity before retention.
The serialization limit covers the file. Decoded source pixels, a previous
native frame, encoder scratch and the output buffer also use host or browser memory.

For direct Cargo builds, set `DASHBOARD_STARTUP_ASSET` to the EASA file when the EASP selects Custom.
Both startup inputs must name regular files. Requested and resolved paths must
be nonempty Unicode without control characters because Cargo tracks them as
single-line directives. Keep those files and their paths stable during builds.
Custom without an asset, procedural profiles with an asset, and assets whose
geometry differs from the effective Splash orientation fail the build. The build
resolves inheritance from the prepared dashboard configuration before embedding.
The asset is embedded as `startup_asset.bin`, with digest
`DASHBOARD_STARTUP_ASSET_SHA256`; the profile digest remains
`DASHBOARD_STARTUP_SHA256`. Runtime assets do not contain original images.
