# Startup theme gallery

The five built-ins appear in Studio picker order. Select an animation to open
it at native size. Each loop lasts **two seconds**, sampled every **50 ms**.
The stills show the **1,200 ms** reduced-motion pose.

| Theme | Landscape · 320×240 | Portrait · 240×320 |
| --- | --- | --- |
| **1 · AEZAKMI**<br>Five stars go dark from right to left. The hatch keeps its 404 plate.<br>[Landscape still](../images/gallery/startup/aezakmi.png) · [Portrait still](../images/gallery/startup/aezakmi-portrait.png) | [![Five wanted stars over a 404 hatch, landscape](../images/gallery/startup/aezakmi.gif)](../images/gallery/startup/aezakmi.gif) | [![Five wanted stars over a 404 hatch, portrait](../images/gallery/startup/aezakmi-portrait.gif)](../images/gallery/startup/aezakmi-portrait.gif) |
| **2 · SUTUTU**<br>An offset scroll wraps the spinning inlet. Follow the gold vane for a full turn.<br>[Landscape still](../images/gallery/startup/turbo.png) · [Portrait still](../images/gallery/startup/turbo-portrait.png) | [![Cutaway turbo with six rotating vanes, landscape](../images/gallery/startup/turbo.gif)](../images/gallery/startup/turbo.gif) | [![Cutaway turbo with six rotating vanes, portrait](../images/gallery/startup/turbo-portrait.gif)](../images/gallery/startup/turbo-portrait.gif) |
| **3 · GOTTA GO FAST**<br>A deadpan stare, eight running poses and one blink per loop. [See the Studio preview](../images/gallery/studio/runner.jpg).<br>[Landscape still](../images/gallery/startup/sanic.png) · [Portrait still](../images/gallery/startup/sanic-portrait.png) | [![Blue runner with red shoes, landscape](../images/gallery/startup/sanic.gif)](../images/gallery/startup/sanic.gif) | [![Blue runner with red shoes, portrait](../images/gallery/startup/sanic-portrait.gif)](../images/gallery/startup/sanic-portrait.gif) |
| **4 · HOW MUCH BOOST BRO**<br>The question sits above a full −1 to +2 bar dial. The needle dips into vacuum, spools up and settles. [See the Studio preview](../images/gallery/studio/seek.jpg).<br>[Landscape still](../images/gallery/startup/boost-bro.png) · [Portrait still](../images/gallery/startup/boost-bro-portrait.png) | [![Round white boost gauge with blue vacuum ticks and red pointer, landscape](../images/gallery/startup/boost-bro.gif)](../images/gallery/startup/boost-bro.gif) | [![Round white boost gauge with blue vacuum ticks and red pointer, portrait](../images/gallery/startup/boost-bro-portrait.gif)](../images/gallery/startup/boost-bro-portrait.gif) |
| **5 · OOGA BOOGA · SMOL SNAIL**<br>Eyes track a bouncing turbo. Watch for the blink and the falling droplet.<br>[Landscape still](../images/gallery/startup/turbo-brainlet.png) · [Portrait still](../images/gallery/startup/turbo-brainlet-portrait.png) | [![Uneven grin watching a tiny floating turbo, landscape](../images/gallery/startup/turbo-brainlet.gif)](../images/gallery/startup/turbo-brainlet.gif) | [![Uneven grin watching a tiny floating turbo, portrait](../images/gallery/startup/turbo-brainlet-portrait.gif)](../images/gallery/startup/turbo-brainlet-portrait.gif) |

Both orientations use the same [drawing code](../../crates/dashboard-core/src/boot_sequence/scene/art.rs).
Portrait has its own composition, including a two-line recovery hint. The timing,
messages and illustrated gauge are independent of vehicle state. Custom imports
are separate from the five scenes. [Preserved profile IDs](startup.md#profile-files-and-builds)
include the former tenth choice, now fifth in the picker.

### Timing and references

- **GOTTA GO FAST** keeps the project's [parody](https://knowyourmeme.com/memes/gotta-go-fast)
  drawing and shadowed title. A 400 ms stride repeats five times per loop.
  The legs trade roles every 200 ms. The [run cycle guide](https://www.animationmentor.com/blog/animating-dynamic-run-cycles/)
  illustrates the contact, passing and airborne poses. At 1,200 ms both shoes are off the road.
- **HOW MUCH BOOST BRO** uses the −1 to +2 bar range of a
  [Stack boost gauge](https://www.stackltd.com/instruments.html). The 270° scale
  uses 0.1 bar ticks and blue for vacuum. At 600 ms of splash time the needle
  crosses zero on the way up. The motion is scripted and independent of ECU data.

These captures come from the native renderer with synthetic inputs.
GIF playback depends on the viewer and does not measure target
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
all five themes in both orientations. It checks that each 1,200 ms still matches
the corresponding animation sample. The native exporter expands RGB565 through
`Color::rgb888()`. The packager preserves those pixels without resizing and rejects
an animation with more than 256 distinct colours. It decodes each PNG and looping
GIF to check every RGB value and all 40 intervals across 2,000 ms. Identical
successive samples share one longer GIF frame.

The [capture manifest](../images/gallery/startup/capture.json) records the Rust
tool version, pinned encoder dependencies, timings, LF-normalized SHA-256 hashes
of the four source files and SHA-256 hashes of all 10 PNGs and 10 GIFs.
Decoded RGB values, sample timing and looping are the comparison criteria.
Generate the PPMs and package them from the same checkout. The source hashes
identify the files present during packaging and cannot establish the origin of
an old PPM directory. The separate `timings.csv` measures host rendering only.

To refresh the published gallery, rerun the second command with
`docs/images/gallery/startup` as its final argument. The tool rereads every staged
file before replacing any image. Replacements are per file, with `capture.json`
last. If publication is interrupted, rerun the complete export and review the
images and manifest together.
