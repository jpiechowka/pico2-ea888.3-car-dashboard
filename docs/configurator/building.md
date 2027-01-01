# Configuration files and firmware builds

Complete Studio projects use `.eavp` to keep dashboard views, startup settings
and artwork together. Dashboard-only editing also supports strict JSON and the
bounded `.eav` format described in [configuration-format.md](configuration-format.md).
All dashboard imports use the same Rust validator. Files cannot qualify an
adapter, invent a decoder, or bypass ECU capability discovery.

The [Rust field migration](configuration-format.md#rust-construction-and-wire-compatibility)
preserves JSON flags and CLI values. The generated Rust clock file now groups
frequency digits in threes. Fresh captures regenerate and compare the complete clock source and metadata,
including the grouped frequencies, and check both hashes.
A recipe must keep its own original source identity when replayed.

Setup result admission checks the plan before comparing outcomes. A cold plan
has only continuation slot 0. A native plan has bootstrap slot 0 and continuation
slot 1. An empty step list cannot create a peer absent from the plan.

From the repository root in PowerShell:

```powershell
cargo run --locked -p dashboard-config-tools -- default my-dashboard.json
cargo run --locked -p dashboard-config-tools -- compile my-dashboard.json my-dashboard.eav
cargo run --locked -p dashboard-config-tools -- inspect my-dashboard.eav
```

Compiler errors leave an existing output unchanged. Keep the JSON for editing;
the firmware build accepts a binary `.eav` file. The reviewed default is also
available in `configs/default.json` and `configs/default.eav`.

The editor supports numeric/history, circular, needle, horizontal, vertical and
segmented gauges, with independent RGB565 palettes. See [gauges and colours](gauges-and-colours.md)
for layout capabilities, automatic scale expansion and colour validation.
Historical dashboard files are explicitly upgraded by the editor or build
compiler; exported and embedded files use the [current bounded schema](configuration-format.md). The capture keeps both
the original selected file and the canonical upgraded bytes.

## Build & Flash workspace

After [Setup and Check](setup-tools.md), run
`./configurator/Studio.ps1 -Serve -IncludeHelper` from the repository root.
If Studio is already serving on port 8080, run
`./configurator/Studio.ps1 -Helper` separately. Use
`http://127.0.0.1:8080` or `http://localhost:8080` and choose
**Computer & devices → Connect local helper**. The helper listens only on
`127.0.0.1:8765`. The browser keeps connection credentials in memory and
excludes them from URLs, exported logs and saved projects.

**Check prerequisites** and **Find BOOTSEL devices** start real native jobs with
stage status, bounded timestamped logs, cancellation and log download. Reconnect
after a page reload to monitor a retained job. Reloading does not cancel it.
Cancellation completes only after native cleanup. A descriptor scan cannot prove
flash capacity, exact board identity or readiness to flash. No programming command
is issued by connection, tool checks or descriptor discovery.

Under **Firmware & profile**, choose **Demo · synthetic engine values** or
**BLE prototype · wireless adapter**. The PowerShell wrapper calls the latter
`-Mode Vehicle`. Select one of the eight shared clock profiles or enter a
custom CPU frequency, maximum SPI frequency and supported voltage setpoint.
Expert mode is explicit
and resets on reload. The workspace shows requested and resolved clocks, SPI
divisors and neighboring rates, repository toolchain, compiler target and exact
normalized options. Installed tools are reported separately by the native check.

Use **Build accepted project** for a native build. Check **Admitted firmware
files** for the project and UF2 hashes. **Download verified UF2** downloads
that specific file, including an older file marked **DIFFERENT PROJECT /
OPTIONS**. For the current setup, look for **MATCHES ACCEPTED PROJECT**.
Flashing additionally requires inspection and genuine-board confirmation.

The transfer estimate covers a full 153,600-byte RGB565 payload only. It excludes
rendering, synchronization, command overhead and panel scanout, so it is not
physical FPS. A smaller SPI request can select a larger divisor and substantially
slow transfers; equal SPI rates still leave different CPU rendering budgets.

**Download build recipe** creates a PowerShell 7.2+ script containing the current
accepted dashboard, startup profile, converted artwork and build options. Invalid/pending edits or
an active drag block export. Run the downloaded file with `-Repository` pointing
to this checkout. It checks each embedded input's SHA-256 and creates fresh
`.eav`/`.easp` inputs and optional `.easa` artwork under `target/studio-exports`.
It checks the pinned toolchain and invokes the build wrapper below. Original
PNG/GIF artwork stays out of firmware. Existing capture names are never overwritten. The recipe builds and
validates without flashing. Re-export after changing the toolchain or updating
from an older recipe that sets startup environment variables. New recipes pass
paths explicitly, clear those two variables during the build and restore the
caller's values on success and failure.

## Preview the selected outline

Open **Build & Flash → Compiler & options → Rendering and diagnostic options**.
Checked **Simple outline** uses two shadow offsets. Clear it for eight.
The same choice drives the appearance preview, next fresh simulator
submission and normalized build options. It does not change the EAV.
An in-flight or failed upload keeps its original pixels until completion
or retirement. On a black background the difference can be invisible.

![Studio rendering options and synthetic preview](../images/gallery/studio/outline-options.png)

The following Studio preview uses the same synthetic frame and a dark gray
widget background for both builds. The images are enlarged 2× without smoothing.

| Simple | Detailed |
| --- | --- |
| ![Two-offset preview](../images/gallery/studio/outline-simple.png) | ![Eight-offset preview](../images/gallery/studio/outline-detailed.png) |

## Reproducible PowerShell workflow

Run [Setup](setup-tools.md) once and repeat after any host tool change.
The wrapper's `-Config` parameter takes dashboard-only `.eav`. For a built-in
theme, add `-StartupProfile .\startup.easp`. For custom startup also supply
`-StartupAsset .\startup.easa` with the matching converted pixels. Paths resolve
relative to the caller. The exported recipe supplies these inputs automatically.
Check the [current custom artwork and optimization limits](../performance/memory-layout.md#startup-artwork-and-compiler-boundaries)
before building. A valid project can still fail linked image admission.
The wrapper sends the normalized recipe to the Rust builder as a single JSON
argument. It accounts for [PowerShell's legacy quote handling](https://learn.microsoft.com/en-us/powershell/module/microsoft.powershell.core/about/about_parsing#passing-arguments-to-native-commands)
on 7.2 and in Legacy mode. Pass profile names and custom clock values directly.
Embedded quotes and NUL in option values are rejected before invoking Rust.

```powershell
.\firmware\scripts\Build-Dashboard.ps1 -Name custom-demo-01 -Mode Demo -Profile 280-70 -Expert -Config .\my-dashboard.eav
```

Each name must be new. Outputs go into
`firmware/target/bench-captures/<name>/`: `pico2.elf`, `dashboard.eav`,
`manifest.json`, and `source.zip`. The manifest identifies the compiler, features,
source files, selected configuration and ELF with SHA-256 hashes. The capture
builds against the working checkout, archives the source bytes read before the
build, verifies the build script's embedded bytes, and rejects observed source
or selected-file changes afterward. The selected configuration is frozen before
compilation. This is change detection, not an isolated source-tree build; avoid
concurrent source edits. It also runs the
linked RAM, cumulative stack-frame, flash helper and corrupted-artifact checks.

If [linked input validation](../../crates/dashboard-tools/src/image/linked.rs)
fails, match the section in the error to the build input.

| Section | Check against the same accepted project |
| --- | --- |
| `.dashboard_config` | Dashboard configuration bytes (`.eav`) |
| `.startup_profile` | 16-byte startup profile (`.easp`) |
| `.startup_asset` | Converted artwork (`.easa`, up to 524,288 bytes) plus one zero byte added by the build, even for empty artwork |

Keep the failed attempt for diagnosis. Rebuild under a fresh name after
checking the inputs. A symbol, mapping or boundary error also requires
checking the build and linker layout. Do not edit the artifact or manifest
to make it pass.

Profiles come from the shared Rust catalogue: `stock` (default), `132-66`,
`140-70`, `150-15`, `250-62.5`, `280-70`, `290-72.5` and `300-75`.
Stock requests 150/62.5 MHz and resolves 150/37.5 MHz; legacy `290-72.5` requests
290/72.5 MHz and resolves 290.4/48.4 MHz, retaining the user's failed observation.
The established explicit `-Profile 280-70` invocation retains its Expert intent.
All other experimental profiles and custom clocks require `-Expert`; Stock and
the 150-15 timing reference do not. This is build admission, not electrical qualification.
`-CpuHz`, `-SpiHz`, `-VselMv` accept an all-present strict decimal tuple and
conflict with an explicitly supplied Profile. For example:

```powershell
.\firmware\scripts\Build-Dashboard.ps1 -Name low-clock-01 -CpuHz 50000000 -SpiHz 25000000 -VselMv 1100 -Expert -Optimization 2
```

`-Optimization` accepts 3/2/s/z. Traces default true; `-FrameTrace $false` and
`-TeTrace $false` really omit their features. `-FullFrame`, `-SerialDisplay` and
`-FullOutline` select the existing display paths. Commands explicitly suppress
Cargo defaults and pass the complete shared effective feature set.
`-Mode Vehicle` selects `ble-obd`, the **unqualified** BLE adapter prototype.
The accepted configuration controls whether BLE is enabled and identifies its
explicit adapter profile and peer. Real adapter mode may initialize and identify
the adapter but sends no ECU requests. A separately selected synthetic test peer
remains diagnostic test traffic and never supplies vehicle measurements.
The script builds and verifies files;
it does not flash or reboot a device. The older scripts under ignored `target`
directories remain frozen records of earlier builds.

Capture adds `build-options.json`, `clock_profile.rs`, `clock_profile.json` and
Cargo message evidence. It matches the firmware package's generated output to
the exact requested/resolved clocks, actual optimization, complete features and
source/config/compiler identity; absent or mismatched generation fails admission.
From the repository root, use [`dashboard-tools dashboard-build NAME --features ...`](../validation/host-tools.md#dashboard-build).
Experimental or custom clocks require the explicit local `--expert` switch. `target-bench` is a separate finite capture mode, outside ordinary
BuildOptions. Ambient custom-clock and compiler/profile overrides are rejected.
Raw requests omitting demo, ble-obd and longan-rx12 retain the old unavailable
acquisition path, recorded as `legacy_unavailable_backend=true`; the capture
never silently adds vehicle transport. Typed Vehicle requests always include
ble-obd and cannot use that compatibility adapter. An explicit raw
`--features longan-rx12` request preserves the legacy UART backend and records
`legacy_longan_backend=true` in the version2 capture-options envelope. Selecting
more than one of Demo, BLE or Longan is rejected. `Mode::Vehicle` and the helper
API identifiers are retained; its normalized feature string is now `ble-obd`.
Restart the helper and reload Studio together after updating the checkout.

From `firmware/`, `cargo pico2-ble` builds an explicit stock BLE image and
`cargo pico2-ble-280-70-1v30` builds the owner's reported 280/70 profile. Their
`-run` counterparts invoke the existing flashing runner and require separate
device/image authorization. Every route retains `thumbv8m.main-none-eabihf` and
`-C target-cpu=cortex-m33`. Existing aliases and the no-backend compilation route
remain available.

Both standalone capture and the native helper hash the complete `firmware/vendor`
subtree, including CYW43 and Trouble sources, radio firmware binaries, nested
non-source include files and provenance manifests. The native helper freezes
those bytes under its existing size/type bounds and holds them against mutation
through compilation and verification. Changing a firmware blob is therefore a
source-identity change, even when the Rust application text is identical.

The snapshot and capture identity also include both firmware workspace members,
`pico2` and `ble-probe`. Cargo needs the sibling manifest when loading the workspace;
the dashboard command still selects only `dashboard-pico2`, and `pico2` remains
the default member. Copying the probe source does not enable its features in the
dashboard. See Cargo's [workspace package selection](https://doc.rust-lang.org/cargo/reference/workspaces.html#package-selection).

280/70 is the user's observed working overclock on this device. It is outside
the manufacturer's stock operating specification. Do not use 290/72.5 on this
device; the user observed display corruption. See the existing
[hardware validation runbook](../validation/pico2-dnuc-runbook.md) for flashing
and physical checks. No new configuration firmware has been physically validated.

## Configuration-specific device checks

These checks require the physical Pico and display. They have not been executed
for this configurable build. Follow the power/wiring and flashing procedure in
the linked runbook, then use a **Demo** image for layout and controls:

1. Export a test document with a compact view, a pair of large widgets and a
   wide-widget view. Include the longest accepted labels and a lambda/AFR cell.
   Build with the wrapper above and retain the capture's `.eav`, ELF and manifest.
2. After flashing, verify Full brightness and the configured boot-view name.
   Rotate through every view in both directions, including wraparound. Check
   borders, empty cells, text, graphs and popup removal for stale pixels.
3. With default bindings, click Full → Dim (50% PWM) → Off. Confirm the Off popup remains visible for
   two seconds before disappearing and the backlight switching off. The next
   click returns to Full. Repeat with a click or page change during the delay.
4. Visit Debug and Logs and exercise the exact configured encoder/onboard actions.
   Return to Dashboard and confirm the last view is restored. Reboot and confirm
   the configured boot view is restored instead. Statistics reset must preserve
   the view configuration. Test FollowBoost and fixed bar/PSI/kPa widgets together:
   the unit toggle changes only FollowBoost, and an equal secondary unit is omitted.
   Exercise tap/hold suppression and the fixed two-second Y recovery from Off.
5. In a Demo-only test configuration, enable multiple warnings with deliberately
   reachable illustrative thresholds. Check CycleOne and ListThree, all-view and
   current-view scope, message clipping, and elapsed-time page rotation. Exercise
   FPS/unit/reset feedback during a warning: feedback wins, then warnings resume.
   Debug/Logs must stay clear of warning popups. Exercise window hysteresis,
   priority paging, latch/qualified clear, completed-page acknowledgment and snooze
   expiry, including stale data and a new episode. Verify default red warning blink
   and green normal indication, then the selected RGB/background/reduced-motion
   policy. A queued frame must not change LED or acknowledgment identity.
6. Compare configured current AFR against the same prepared canonical lambda
   times the declared stoichiometry, including enabled smoothing and reduced
   motion. Raw warnings/history/extrema/peaks remain unsmoothed.
   E5 alone is not an exact ethanol measurement. Confirm disabling AFR removes
   its secondary row, and stale/unavailable lambda hides derived values.
7. Record the exact ELF hash, profile, configuration, controls and observations.
   Software transfer FPS, panel scanout, input latency and electrical/thermal
   stability are different measurements. Perform the runbook's physical timing
   and extended soak checks before treating the configuration as qualified.

Vehicle validation is a separate step. Candidate source selection does not
enable an unimplemented decoder or qualify a BLE adapter, legacy Longan transport
or ECU. Obtain ECU identity and timestamped captures before establishing DNUC support; use the
runbook's parked-vehicle procedure. Do not substitute demo warnings or catalogue
documentation for vehicle evidence.

## Direct Cargo selection

`DASHBOARD_CONFIG` selects a binary file. Relative paths are resolved against
`firmware/pico2`; prefer an absolute path. An unset variable selects the reviewed
default. An explicitly empty variable, missing file, invalid payload, bad checksum
or unsupported schema causes the build to fail. Both the environment selector
and selected file are Cargo rebuild dependencies. Build scripts copy the exact
validated bytes into `OUT_DIR` and the firmware includes that copy in flash.

```powershell
$previousConfig = $env:DASHBOARD_CONFIG
$previousStrip = $env:CARGO_PROFILE_RELEASE_STRIP
$selectedConfig = (Resolve-Path -LiteralPath .\my-dashboard.eav).Path
Push-Location -LiteralPath .\firmware
try {
    $env:DASHBOARD_CONFIG = $selectedConfig
    $env:CARGO_PROFILE_RELEASE_STRIP = 'none'
    cargo build --locked -p dashboard-pico2 --target thumbv8m.main-none-eabihf --release --features demo,cpu280-spi70-1v30,frame-trace,te-trace
    if ($LASTEXITCODE -ne 0) { throw 'Firmware build failed' }
} finally {
    $env:DASHBOARD_CONFIG = $previousConfig
    $env:CARGO_PROFILE_RELEASE_STRIP = $previousStrip
    Pop-Location
}
```

Use the PowerShell wrapper for a captured, gated image. The direct example enters
`firmware` so Cargo uses its checked-in linker flags, and restores the environment
and working directory afterward.

## Startup and ownership

Core 0 parses once into a statically allocated `BootConfig` before spawning core
1. Only immutable references reach the acquisition owner, diagnostic session and
renderer. Runtime corruption falls back atomically to the complete reviewed
default and retains a configuration fault. No partial fields are applied.
Statistics resets, reconnects and settings maintenance do not replace the
configuration. The settings journal format is unchanged.

Selected source routes, poll periods and tighter freshness limits apply before
sample publication and alarm expiry. Unsupported or unresolved catalogue entries
remain unavailable. Eight scalar channel histories remain shared across scalar
widgets. The ignition widget uses a separate four-cylinder group with independent
quality and timestamps; only explicit Demo supplies values, with no vehicle
decoder, poll route or history allocation.

The runtime crate is `no_std` and allocation-free. JSON and file I/O are host-only
build dependencies; Cargo's resolver separates their features from the ARM crate.
The linked image must leave at least 64 KiB for core 0 stack space. This is a
software acceptance bound; it is not a measured hardware stack high-water mark.

Relevant upstream contracts: [StaticCell initialization](https://docs.rs/static_cell/2.1.1/static_cell/struct.StaticCell.html),
[Embassy multicore](https://docs.embassy.dev/embassy-rp/git/rp235xa/multicore/fn.spawn_core1.html),
and [RP2350 specifications](https://www.raspberrypi.com/products/rp2350/).
The audit also checks the exact installed/vendored source and linked instructions;
the `init_with` API alone does not prove that LLVM eliminated stack temporaries.

### Embedding-stage measurements

Pinned nightly-2026-10-11 release artifacts, before the variable-view renderer:

| Image | Static RAM | Core 0 headroom |
|---|---:|---:|
| Stock, default config | 388,032 B | 136,256 B |
| Serial/full-frame, default config | 388,032 B | 136,256 B |
| Demo 280/70 with traces, default or maximum config | 435,504 B | 88,784 B |

The default file is 466 B. A capacity fixture with 8 views, 64 widgets, maximum
text lengths, fixed graph ranges and a volume-blend model is 5,287 B. Linked
disassembly gives a conservative non-panic boot call-chain sum of 48,072 B for
the default and 48,200 B for that fixture, before interrupt/startup residuals.
`init_with` still produces a stack temporary and copy in these artifacts.
Recheck the linked call chain when later renderer or task-frame changes grow the
stack. These numbers do not measure a physical stack peak.

Actual Cargo rebuild checks cover default selection, explicit default equality,
missing/empty/corrupt rejection, replacement of the selected file, and returning
to default after unsetting the selector. The file helper and CLI tests cover
bounded reads, same-byte snapshot copying, fingerprints and failed-import output
preservation. Host owner tests cover tighter freshness and dwell gaps, configured
poll/retry intervals, transport epochs, maintenance, reset and unqualified fallback.

## Native prerequisite checks and explicit setup

Run from the repository root in PowerShell 7.2+ (`pwsh`):

```powershell
.\configurator\Studio.ps1 -Setup
.\configurator\Studio.ps1 -Check
```

Use `-Check -Json` for machine-readable results. This read-only check never
compiles the checker, installs or downloads tools,
starts a build, or enumerates USB. If the checker is absent it exits 4 with an
explicit setup instruction. `-Setup` explicitly installs the repository's dated
Rust nightly, ARM/Wasm targets and LLVM component, installs Trunk 0.22.3 and
wasm-bindgen CLI 0.2.131 into `target/configurator-tools/bin`, compiles the checker
into `target/studio-helper/debug`, and fetches the editor's locked dependencies.
Setup may download and compile. It also verifies and installs Binaryen 134.a and
official USB-enabled picotool 2.3.1 under `target/configurator-tools/bin` from
pinned release archives. It ends with Check; exit 4 means a listed manual
prerequisite remains. Install Visual Studio Build Tools and Windows SDK
manually. The helper uses the ignored local tool directory. Setup builds
`dashboard-tools` there and checks a source and executable receipt. See
[explicit tool setup](setup-tools.md) for release hashes and installation checks.

`Studio.ps1` (build) and `Studio.ps1 -Serve -Port 8080` (editor only) use
offline mode. Missing tools require explicit Setup. Setup preserves the
repository pin. The launcher restores its changes to `PATH`, `NO_COLOR`,
`TRUNK_COLOR` and the Rust environment. See [console troubleshooting](setup-tools.md#studio-console).

To run the installed checker directly, use the same executable as the launcher.

```powershell
.\target\studio-helper\debug\studio-helper.exe check --repo "$PWD" --json
```

The JSON schema is version 1 with `selected_toolchain`, `checks`, `ready`, and
`readiness_scope: installed_tool_versions_only`. Each check includes its stage,
status, evidence, whether it is required, and an actionable setup instruction.
Exit codes: 0 installed prerequisites pass; 2 invalid CLI usage; 4 missing,
incompatible or failed requirements; 70 process cleanup failed (no more probes
are started). Actual compiler/cargo versions and the selected sysroot's LLVM
executable are reported. LLVM registered ARM/Thumb targets are checked; the exact
Cortex-M33/FPU fixture remains the existing build validation adapter's check.
MSVC registration and SDK libraries are detected, while actual host linking,
Wasm pipeline validation and device access are explicitly `not_checked`.
`ready` therefore does not admit firmware, prove USB access, or enable flashing.
This command checks prerequisites only; the separate `serve` command provides
the HTTP/build/flash adapters.

The prerequisite checker and both build consumers verify the pinned local
`dashboard-tools.exe` before launch. The helper holds the runner and receipt
through the frozen project lease. The older Python identifiers in the
version-1 transcript schema remain wire compatibility data only.

Native checks require Windows 10/11 x64. Each fixed probe is assigned to a
non-inheritable Windows Job Object at process creation, with no breakaway flag,
a 15-second deadline and 64 KiB raw output limit per stream. Both pipes are
polled and drained through the existing log sanitizer; errors terminate the
owned tree, wait for zero active processes (up to five seconds), and reap the
child. These bounds apply to native check probes. Explicit PowerShell Setup uses
the separate shared supervisor, 30-minute installation limits and 8 MiB streams;
its release downloads and staging have their own bounds. Static Trunk build/serve
remains foreground user-owned work. The native probe runner does not
claim an explicit Windows HANDLE_LIST policy for std's inherited standard IO.
No device operation is run by any check.

Using an already built static editor needs no local compiler or connected Pico.
PC CPU/RAM/disk minimums have not been qualified. Firmware validation is separate
from browser editing and can be part of a firmware build: a previous workload
sampled approximately 16.5 GB of private memory before optimization work. That
observation is not a minimum RAM requirement or a browser memory measurement.

### Connect the existing Studio to native prerequisite jobs

Use [combined serving](setup-tools.md#studio-console) or run
`./configurator/Studio.ps1 -Helper` in a separate terminal after explicit Setup.
The standalone executable takes `studio-helper.exe serve --repo <absolute repository>`.
The helper binds only `127.0.0.1:8765`. An occupied port fails without terminating
any listener. Keep the static Studio at port 8080 and use **Connect local helper**.
The helper starts no work on connect.

Only `http://127.0.0.1:8080` and `http://localhost:8080` are trusted browser
origins. They are a deliberate local trust boundary: a page served by another
program at either origin has the same access. All requests require the exact
helper Host and an approved Origin. `POST /api/v1/connect` additionally requires
`X-Studio-Connect: 1` and an empty body; its no-store response contains one random
in-memory session/capability pair. The browser retains the capability only in
memory and sends `X-Studio-Capability` on later requests. No token is placed in a
URL, log, file, cookie or process environment. A restart replaces it. CORS is
limited to those two origins, GET/POST, and the three explicit request headers;
there is no wildcard or credential grant.

The helper exposes `GET /api/v1/session`, `GET /api/v1/prerequisites` (cached,
never runs a check), `POST /api/v1/prerequisites/check`, `GET /api/v1/jobs`,
`GET /api/v1/jobs/{id}/events?after=0&limit=128`, and
`POST /api/v1/jobs/{id}/cancel`. POST bodies are empty. A check returns 202 with
the shared `JobSummary`; event polling returns the shared `EventBatch`. Advance
`after` to the last received record's `sequence`, not the batch's `next` value.
Keep u64 values in Rust serde rather than parsing through JavaScript Number.
Only one job runs at once; a concurrent request gets 409. Cancellation interrupts
the current read-only probe, joins its owned processes, and then closes the job.
The latest check report includes detailed prerequisites and setup actions; job
logs contain the start marker and sanitized report records on completion.

### Reading progress and recovering from failure

**Computer & devices** shows a [segment per stage](gallery.md#follow-a-local-job)
in protocol order. Each segment has equal width. The count includes only
successful stages. **Last activity** is the latest observed stage or event
timestamp relative to the job start. A quiet compiler can leave that value
unchanged. Completed stages show elapsed milliseconds when both endpoints
are available and the helper clock is reliable. Skipped stages retain reasons.
**Receiving final logs** means the worker closed the stream and Studio still
needs the last records to confirm the outcome.

The [progress bar](gallery.md#follow-a-local-job) exposes the count of
successful stages. The text beside each stage distinguishes pending,
running, failed, cancelled and skipped work. During upload, build and
polling, conflicting job controls stay disabled. A completed job restored
from the helper shows **Reading history** while Studio retrieves its logs.
It does not produce a new completion toast.

Studio schedules a poll after 800 ms. Browser scheduling can delay it.
An HTTP failure or a 15-second request timeout can stop monitoring and clear
pending selections while the native job continues.

1. If the panel says **Last known**, use **Download logs** before reloading
   the tab or restarting the helper. Record the job ID and any write outcome.
2. Keep the helper running. Choose **Connect local helper** when disconnected
   or **Reconnect** while connected. Studio checks the session and retained
   jobs, then selects the open job or, if none is open, the last listed job.
   Connecting starts no work.
3. Check that the job ID matches. In the same tab, the same session and job
   retain events, omitted counts and the last consumed sequence across failed
   list requests and polls. A new helper session clears the old feed even if
   its job list fails. Another selected job or a valid empty list replaces it.
4. If **Cleanup unconfirmed** appears, Studio reads the last available events
   and stops polling. Inspect the helper terminal and device before restarting
   the helper. With an unknown or unverified write, follow the
   [physical runbook](../validation/pico2-dnuc-runbook.md) before any retry.

**Cancel job** requests cooperative cancellation. A click queued during a poll
expires if the job closes first. It cannot cancel a later job. **Cancelling**
means the worker received the request. Wait for the final outcome and review
the write evidence. A cancellation receipt alone cannot establish cleanup.

**Download logs** saves `studio-helper.log` with the selected summary, stage reasons, retained
events, severity, stream, sequence, relative milliseconds and available
progress units. It also works when there are no events. Inspect known
output losses separately from omitted history. A zero count of known losses
cannot establish completeness after a pipe failure. Event colours reflect
explicit tool prefixes or structured levels. Stderr alone can contain normal
progress. Use job outcome and write evidence to decide what happened.
Local job exports can include paths and process text. Review before sharing.
For the browser side of a failed request, use **Diagnostics → Event log**,
filter for `helper.request_failed` and choose **Download filtered JSONL**.

There are at most 32 HTTP connection tasks, each with 10-second header/body and
30-second total connection deadlines, 16 KiB headers, 64 header fields, no HTTP
upgrades and no keepalive. Probe workers remain owned independently of client
disconnect. Ctrl+C stops accepts, cancels the check, and joins owned work.
Setup remains an explicit PowerShell command. Build, device inspection, Flash
and local-record cleanup routes share the authenticated job lifecycle below.

The [native HTTP regression](../validation/host-tools.md#browser-and-helper-tests)
uses a separate Cargo build in `studio-helper/target/debug`. Run it from
the repository root with port 8765 free. It owns only its temporary helper.

```powershell
cargo build --locked --manifest-path studio-helper/Cargo.toml
cargo run --locked -p dashboard-tools -- helper-http
```

### Read-only BOOTSEL descriptor discovery

`POST /api/v1/devices/refresh` (empty body, same authentication) starts a
`DeviceScan` job. `GET /api/v1/devices` returns the cached, bounded
`DeviceScanReport`; GET never enumerates USB. The report contains at most 16
candidates with BOOTSEL VID/PID `2e8a:000f`, fresh per-scan opaque IDs, optional
serial/product strings, descriptor status, reason, and explicit capacity state.
Missing/unsupported serials and duplicates stay unqualified. No candidate is
automatically selected. Refresh replaces the snapshot and all IDs.

Discovery uses nusb 0.2.8 Windows descriptors in a fixed helper child,
under the existing 15-second deadline/64 KiB output/owned-Job cleanup boundary.
It does not call picotool, claim/reset the PICOBOOT interface, read program or
OTP memory, or program anything. Every returned entry has `flash_ready:false`
and `capacity:{state:"unverified",bytes:null,provenance:null}`. The separate Flash
confirmation uses the shared `user_confirmed` state with manufacturer 4 MiB
provenance; this scanner never fabricates that assertion or presents it as a
measurement.

`complete:true` means the bounded descriptor producer finished. nusb can omit
inaccessible Windows descriptors and allocates its device list before returning;
this flag does not establish exhaustive USB absence, continuous attachment,
physical model, chip revision, security, partition state, capacity, driver
access or future flash eligibility. More than 16 candidates returns an
incomplete empty result rather than a misleading truncated selection list.
The descriptor child lifetime and returned data are bounded; upstream nusb/OS
allocation is not claimed to have the same 16-device bound.

The optional focused smoke check
`cargo run --locked -p dashboard-tools -- helper-http --devices` explicitly enumerates
read-only descriptors. Without `--devices`, the HTTP test does not enumerate USB.

### Accepted project upload and native capture

See the [build screenshots](visual-guide.md#build-and-flash) for the accepted
snapshot, matching download, stale options and storage protection.

**Windows path limit.** A passing prerequisites check cannot guarantee an
MSVC build. The [build directory check](../../crates/dashboard-tools/src/dashboard/inputs.rs)
reserves 145 UTF-16 code units for Cargo and MSVC suffixes. Each absolute
firmware scratch path, including `b/f`, must be shorter than
115 units before that allowance. If the log reports `MSVC target path too long`, put the checkout in a shorter directory and start a fresh build.
The same input failed with 123 units and passed with 113 during the December
Studio check. This guard concerns host paths only.

`POST /api/v1/projects` takes `application/octet-stream` converted-only EAVP,
maximum 589824 bytes. It returns 201 `ProjectUploadResponse` with session ID,
fresh project ID and project/configuration/startup profile/startup asset SHA256s.
Original artwork is rejected. One immutable upload is retained per session;
replacement is refused while a worker runs, and every replacement gets a fresh
ID. A job takes its own accepted bytes, so replacement cannot change its input.

`POST /api/v1/builds` takes `application/json` `ProjectBuildRequest`, maximum
65536 bytes: editor revision, project ID/digest, typed options and optional retry
job ID. The caller must recheck its accepted EditorStamp and build selection
after upload before sending this request. The helper checks the session token,
digest, codec and options independently. Browser-supplied paths or commands are
not accepted. The shared job/event/cancel routes apply.

The native job copies bounded repository sources and EAV/EASP/EASA/project/options
into a fresh attempt, records hashes and runs the verified Rust `dashboard-build` command
from that source copy. Source and accepted input hashes are checked before and after
capture. This is an exact-byte snapshot with change detection, not a guarantee
against a malicious process running as the same Windows user. Capture uses the
owned Job process supervisor, a 30-minute deadline, 8 MiB per output stream and
offline Cargo resolution. It performs the practical image checks when the
user explicitly requests a build. Offline validation uses separate fixtures.

After capture, Validation checks the final linked EAV/EASP/EASA arrays, practical
image evidence and ELF program/boot metadata. The exact
picotool 2.3.1 converter runs with the fixed RP2350 secure ARM family/platform
and no absolute block. A separate consumer verifies every UF2 block against the
ELF physical payload map before publishing an ArtifactId. Frozen source/input
files deny writes/deletes during the attempt; retained ancestor handles prevent
path replacement. Capture files remain locked during conversion/validation.

`GET /api/v1/artifacts` lists at most two admitted artifacts. Metadata is available
at `/api/v1/artifacts/{id}`; authenticated `/api/v1/artifacts/{id}/uf2` downloads
immutable retained bytes (at most 8,160 blocks of 512 bytes, or 4,177,920 bytes). Older artifacts can be evicted;
restart discards the cache. Every summary binds the complete project, startup
inputs, normalized options, source, converter, ELF and UF2 identities. All have
`hardware_qualified:false` and `flash_ready:false`. These conditional software
artifacts do not qualify arbitrary boards, partition/security states, or A2/E10
mass-storage fallback. Explicit Flash admission requires a matching artifact,
fresh device inspection and the user's genuine-Pico-2-W confirmation; artifact
metadata alone grants no write authority.

Compilation uses [practical image checks](../performance/memory-layout.md#practical-image-checks-and-experimental-proof): exact ELF/config/startup identities, memory limits, conservative stack bounds and reviewed flash contracts, followed by strict ELF-to-UF2 comparison. The separate complete instruction-level proof remains experimental and unfinished. Practical admission makes no hardware qualification claim.
Cargo's structured compiler diagnostics and sanitized stdout/stderr are streamed
into bounded job logs while the child runs. Compiler messages have explicit
line and total limits; failure cleanup retains a bounded `cargo-diagnostics.log`
beside the attempt summary, so errors remain available after scratch removal.
The raw Cargo message file remains subject to its separate capture limit.
Contended log ingress is dropped with explicit loss accounting, never blocking
pipe draining or cancellation. Terminal transition/error
diagnostics use a bounded best-effort queue and honor NO_COLOR/non-TTY output.
They contain no capabilities or raw project data.

### Explicit BOOTSEL information inspection

`POST /api/v1/devices/{id}/inspect` (empty body) inspects one explicitly selected
cached descriptor ID; the browser cannot supply a serial or tool arguments.
`GET /api/v1/devices/{id}/inspection` returns cached `DeviceInspection` only.
Refresh invalidates all inspection reports. The job shares the existing
operation permit and cancellation path. A single 30-second inspection budget
covers the fixed subprocess sequence; owned cleanup has its separate watchdog.

The fixed commands are `info -d --debug` and `partition info`, with exact
VID/PID and the stored literal serial. They perform no persistent flash/OTP
programming or reboot. They do cause transient PICOBOOT interface reset,
exclusive access and XIP changes. Missing, duplicate or unsupported fields,
security/CPU policy, partition presence and permission failures reject the
inspection. Capacity remains unverified; reported flash size is a content-based
estimate and never a measured capacity or genuine-board assertion.

A bounded hash of native descriptor identity is compared before and after the
information pair. Matching snapshots do not prove continuous attachment or
prevent a device spoofing descriptors. Every inspection still has
`flash_ready:false`. No physical inspection was performed in feature tests.

### Explicit Flash and recovery

**Flash selected Pico 2 W** submits the accepted artifact, inspected device and
session-bound confirmation to `POST /api/v1/flashes`. The native worker repeats
identity and policy checks before fixed picotool commands. Transfer,
verification and reboot request are separate stages with bounded logs.
Verification compares device contents; a successful reboot request does not
establish application startup, electrical stability or ECU support.

Cancellation, disconnect or a helper restart never resumes a write. **Flash
history** shows retained outcomes, including incomplete attempts that need
inspection. Device selection and inspection are invalidated after an attempt.
Retry is explicit and needs current evidence again. See the
[flashing contract](flashing-design.md) for stage and recovery details.

### Local build storage

**Build storage** reports retained successful and failed attempts separately.
Cleanup requires an explicit selected record and confirmation. Active attempts,
retained artifacts and unknown or incomplete ownership records are protected;
cleanup does not affect a device or project stored in the browser.

Successful attempts are bounded to 16 records / 8 GiB, failed attempts to four
records / 1 GiB, and active scratch space to 4 GiB. Admission reserves space
before building; these caps are not a measured minimum disk requirement. The
[storage policy](../../studio-helper/BUILD_STORAGE.md) explains quarantine,
ownership and cleanup behavior. Flash history has its own cleanup controls.

## BLE prototype mode

Build & Flash offers Demo or BLE prototype. Select the explicit peer and profile
under Device → Bluetooth connection; those accepted settings are part of the
complete project identity sent to the helper and exported recipe. Disabled BLE
settings are retained and keep the radio idle. MC+/CX real-adapter profiles
initialize and identify only; they do not qualify or poll the vehicle ECU.
The TestPeer profile uses a dedicated synthetic service. Studio never reports a
physical connection from a browser fixture, successful build or reboot request.
USB powers the dashboard and encoder; USB power-off does not turn off the OBD
adapter. Hardware connection/encryption validation remains a separate device step.
