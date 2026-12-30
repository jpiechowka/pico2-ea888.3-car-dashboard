# Startup theme gallery

All ten procedural themes use a white background and the shared Rust renderer.
The animations below show native **320×240** landscape pixels. Each repeats a
**two-second cycle**, sampled at **50 ms** intervals. Every theme also has a native
**240×320** portrait animation and PNG stills at **1,200 ms**.

| Theme | Landscape animation | Scene and other captures |
| --- | --- | --- |
| AEZAKMI | [![AEZAKMI lettering, racing stripe and five animated wanted stars](../images/gallery/startup/aezakmi.gif)](../images/gallery/startup/aezakmi.gif) | Cheat-code lettering, red/black stripe and filling gold stars. [Portrait animation](../images/gallery/startup/aezakmi-portrait.gif) · [Landscape still](../images/gallery/startup/aezakmi.png) · [Portrait still](../images/gallery/startup/aezakmi-portrait.png) |
| SUTUTU | [![Illustrated turbo compressor with rotating blades](../images/gallery/startup/turbo.gif)](../images/gallery/startup/turbo.gif) | Shaded compressor housing, rotating blades and air marks. SUTUTU is visual text; there is no implied audio. [Portrait animation](../images/gallery/startup/turbo-portrait.gif) · [Landscape still](../images/gallery/startup/turbo.png) · [Portrait still](../images/gallery/startup/turbo-portrait.png) |
| GOTTA GO FAST | [![Sanic running with oversized red shoes](../images/gallery/startup/sanic.gif)](../images/gallery/startup/sanic.gif) | Blue caricature, crooked eyes, moving legs and speed lines. [Portrait animation](../images/gallery/startup/sanic-portrait.gif) · [Landscape still](../images/gallery/startup/sanic.png) · [Portrait still](../images/gallery/startup/sanic-portrait.png) |
| HOW MUCH BOOST BRO | [![Large BOOST lettering above a moving pressure dial](../images/gallery/startup/boost-bro.gif)](../images/gallery/startup/boost-bro.gif) | Large lettering and an unnumbered animated dial; its needle is artwork, not a pressure reading. [Portrait animation](../images/gallery/startup/boost-bro-portrait.gif) · [Landscape still](../images/gallery/startup/boost-bro.png) · [Portrait still](../images/gallery/startup/boost-bro-portrait.png) |
| WHERE LAMBO | [![Battered hatchback with a mismatched door](../images/gallery/startup/where-lambo.gif)](../images/gallery/startup/where-lambo.gif) | Bouncing hatchback, dented panels, rusty exhaust and a budget spent on the turbo. [Portrait animation](../images/gallery/startup/where-lambo-portrait.gif) · [Landscape still](../images/gallery/startup/where-lambo.png) · [Portrait still](../images/gallery/startup/where-lambo-portrait.png) |
| BLESS THIS MACHINE SPIRIT | [![Swinging skull-decorated incense censer](../images/gallery/startup/machine-spirit.gif)](../images/gallery/startup/machine-spirit.gif) | Mechanicus-inspired chains, swinging gold censer and drifting incense. [Portrait animation](../images/gallery/startup/machine-spirit-portrait.gif) · [Landscape still](../images/gallery/startup/machine-spirit.png) · [Portrait still](../images/gallery/startup/machine-spirit-portrait.png) |
| ERROR 404: APPLY INCENSE | [![Robed machine priest beside a diagnostic terminal and incense burner](../images/gallery/startup/ritual-diagnostics.gif)](../images/gallery/startup/ritual-diagnostics.gif) | Red-robed priest, optical implant, NO START / PRAY? terminal and blinking lamps. [Portrait animation](../images/gallery/startup/ritual-diagnostics-portrait.gif) · [Landscape still](../images/gallery/startup/ritual-diagnostics.png) · [Portrait still](../images/gallery/startup/ritual-diagnostics-portrait.png) |
| RED GOES FASTA | [![Green tusked driver in a riveted red hot rod](../images/gallery/startup/red-goes-fasta.gif)](../images/gallery/startup/red-goes-fasta.gif) | Ork-inspired driver, exposed engine, exhaust flames and bouncing red hot rod. [Portrait animation](../images/gallery/startup/red-goes-fasta-portrait.gif) · [Landscape still](../images/gallery/startup/red-goes-fasta.png) · [Portrait still](../images/gallery/startup/red-goes-fasta-portrait.png) |
| MORE BOOST, YOU NEED | [![Long-eared green mentor levitating a turbo compressor](../images/gallery/startup/boost-padawan.gif)](../images/gallery/startup/boost-padawan.gif) | Yoda-inspired mechanic with robe, cane and hovering turbo: YOU NEED, YOUNG PADAWAN. [Portrait animation](../images/gallery/startup/boost-padawan-portrait.gif) · [Landscape still](../images/gallery/startup/boost-padawan.png) · [Portrait still](../images/gallery/startup/boost-padawan-portrait.png) |
| OOGA BOOGA: SMOL SNAIL | [![Uneven grinning face beside a tiny spinning turbo](../images/gallery/startup/turbo-brainlet.gif)](../images/gallery/startup/turbo-brainlet.gif) | Low forehead, uneven eyes, grin and drool beside a spinning compressor: SMOL SNAIL GO WOOSH. The "snail" is the turbo. [Portrait animation](../images/gallery/startup/turbo-brainlet-portrait.gif) · [Landscape still](../images/gallery/startup/turbo-brainlet.png) · [Portrait still](../images/gallery/startup/turbo-brainlet-portrait.png) |

These are synthetic native-renderer captures, not photographs or measurements of
the Pico display. GIF playback depends on the viewer and does not measure target
FPS, scanout or input response. Firmware draws these procedural scenes directly;
the GIF files are documentation exports. The [startup guide](startup.md) explains
profile timing, reduced motion, custom artwork and recovery. The exporter draws
the recovery hint but does not simulate button handling.

## Reproduce the captures

Run both commands from the repository root with the pinned Rust toolchain.
Use a fresh input directory so stale frames cannot fill gaps in a new run.
The second command stages and verifies the gallery under `target/` for review.

```text
cargo run --locked --release --manifest-path host/Cargo.toml --example startup_gallery -- target/startup-gallery --animation
cargo run --locked -p dashboard-tools -- gallery startup target/startup-gallery target/startup-gallery-export
```

The [native exporter](../../host/examples/startup_gallery.rs) calls
`dashboard_core::startup::draw` with `St7789Renderer` for both geometries. It writes
PPM stills at 0, 350, 1,200 and 1,999 ms, plus 40 animation samples at 0 through
1,950 ms. Each profile uses the default timings and loop setting with its theme
changed; reduced motion is disabled. It draws `Phase::Splash` directly, so sample
times are splash elapsed time, excluding the preceding status screen. Its status
facts are Demo, configuration valid, saved preferences loaded and eight configured
sources; they are synthetic inputs.

The [Rust packager](../../crates/dashboard-tools/src/gallery/startup.rs) requires
all ten themes in both orientations. It checks that each 1,200 ms still matches
the corresponding animation sample. The native exporter expands RGB565 through
`Color::rgb888()`. The packager preserves those pixels without resizing and rejects
an animation with more than 256 distinct colours. It decodes each PNG and looping
GIF to check every RGB value and all 40 intervals across 2,000 ms. Identical
successive samples share one longer GIF frame.

The [capture manifest](../images/gallery/startup/capture.json) records the Rust
tool version, pinned encoder dependencies, timings, LF-normalized SHA-256 hashes
of the three source files and SHA-256 hashes of all 20 PNGs and 20 GIFs.
The Rust encoders produce different compressed bytes from the earlier exports.
Decoded RGB values, sample timing and looping are the comparison criteria.
Generate the PPMs and package them from the same checkout. The source hashes
identify the files present during packaging and cannot establish the origin of
an old PPM directory. The separate `timings.csv` measures host rendering only.

To refresh the published gallery, rerun the second command with
`docs/images/gallery/startup` as its final argument. The tool rereads every staged
file before replacing any image. Replacements are per file, with `capture.json`
last. If publication is interrupted, rerun the complete export and review the
images and manifest together.
