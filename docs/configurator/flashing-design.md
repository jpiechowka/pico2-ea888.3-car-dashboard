# Build and flash from View Studio

This is the design and acceptance contract for the Build & Flash workspace. The native helper and Studio workflow are implemented; final browser/image qualification and physical validation are tracked separately. The current entry points are documented in [setup](setup-tools.md) and the [README](../../README.md#build--flash-from-studio). A successful host check does not establish hardware operation.

## Board identity and helper compatibility

The supported board is **Raspberry Pi Pico 2 W**. USB descriptors and chip
inspection do not distinguish it reliably from every other RP2350 board or
measure flash capacity. The owner must confirm this model and its manufacturer
specified 4 MB flash for the selected inspection. The conservative 2 MiB firmware
layout and runtime JEDEC checks remain in force.

Helper protocol **2** uses `genuine_pico2_w` board consent. Protocol 1 and its
`genuine_pico2` consent are rejected; refresh Studio and restart the updated helper
after upgrading. No saved confirmation is migrated. The `/api/v1/` route namespace,
project/configuration formats and `pico2` Cargo/script identifiers stay compatible.
Existing flash journals remain readable through a separate historical decoder;
legacy records cannot create current consent or resume an operation.
History admits at most eight published generations per attempt, named `0.json`
through `7.json`, plus their bounded `.pending` files. Every published record must
match its filename generation, attempt identity, schema and historical request;
unknown files or malformed older records fail the read instead of exposing an
older success. Pending contents may be incomplete and never advance the observed
result. An empty or pending-only attempt remains unpublished. Explicit cleanup
uses the same filename and byte bounds, preflights all members and never removes
unknown files recursively.
Read and cleanup check every visible generation in filename order, independent
of directory enumeration order. Sparse history is valid. A later row cannot
undo a completed transfer or verification, or follow a terminal row.
Interrupted records cannot be in progress. Transferred or verified results
need the preceding exit evidence, including a nonzero exit if reboot failed.
The unsigned and signed exit fields must agree bit for bit or both be null.
A malformed generation blocks that attempt's cleanup. A partially completed
cleanup can leave earlier attempts already removed.

The serial selector must be nonempty printable ASCII without a leading hyphen.
Descriptors that cannot be used remain evidence only. A complete inspection
with a flash estimate above 4 MiB cannot be confirmed. A missing or smaller
estimate never establishes capacity. Both Studio and the helper check the
relevant selection and consent boundaries independently.

## Workflow

Open **Build & Flash** from the workspace tabs or **Open Build & Flash** in
Device. Choose **Demo · synthetic engine values** or **BLE prototype · wireless
adapter**, then a named clock profile or **Custom**. Build and flash require
an accepted project. Repair invalid edits, resolve pending JSON or startup
timing and finish any active placement first.

**Compiler & options** shows the expected repository toolchain, target,
optimization and rendering/trace switches. Expand **Exact normalized build
options** to inspect the resolved JSON. Use **Check prerequisites** for the
installed tools and **Admitted firmware files** for project and UF2 digests.
The options panel does not display a full command line or environment.

The project's dated nightly is required. Resolve it and report the installed compiler used by the build. A toolchain update is a separate visible operation: an in-flight build keeps its resolved compiler. Missing components, unavailable nightly, build failures and unsupported options are reported without silently selecting another compiler or profile.

Custom firmware embeds the selected configuration, so it requires a local build. Studio's static server runs on loopback port 8080; the native Rust helper exposes its typed API separately on 127.0.0.1:8765. It launches fixed Cargo/build-validation/picotool operations with argument arrays. It never accepts arbitrary shell text, arbitrary executable paths or unrestricted environment variables. The PowerShell entry point starts each service explicitly. The static editor remains usable for configuration export and command inspection without the helper.

Flash requires an explicit action after a successful build, device inspection,
confirmation of the selected board and review of the matching artifact. The
Windows helper owns BOOTSEL and picotool access. Browser WebUSB support is
unnecessary. If native USB access fails, offer a validated UF2 download and
a specific driver/access diagnostic. Never silently choose another connected
device. Physical USB compatibility remains a separate validation step.

## Prerequisite setup

The launcher checks the computer running the helper, not the browser user agent. Check rustup, the selected dated nightly, rustc/Cargo identity, the appropriate host linker, the ARM and Wasm targets, rustfmt/Clippy where required by validation, Rust source and LLVM tools, the pinned Trunk build tool, the source-bound Rust dashboard-tools runner, and picotool with its supported command capabilities. Check the repository/workspace and lockfiles too. Report missing, incompatible, inaccessible and unsupported separately. An installed executable alone does not prove that a build or USB operation will work.

Provide an explicit setup/update action using official upstream distributions, recorded versions and integrity verification where upstream publishes it. The bootstrap must run before compiling the native helper; a missing Rust installation cannot be diagnosed only by an unavailable Rust application. Keep compiler installation separate from firmware jobs. A setup error leaves a readable, retryable report and cannot enable a stale artifact. Driver changes and privileged host dependencies need clear instructions or an explicit user action, never a silent system modification.

The native helper repeats relevant checks before a job. Resolve tool paths at startup, validate versions/capabilities and capture them in the manifest. Use the resolved executable and arguments throughout that job. Show actual toolchain/target availability, rather than reporting an expected pin as installed. Test missing PATH entries, incompatible versions, failed downloads/installs, offline operation with valid cached tools, directories with spaces, permission errors, interrupted setup and a working tool installation. Never report flashing readiness until the selected device is accessible; distinguish that from build readiness.

## Profile catalogue and validation

Use one Rust profile catalogue and clock resolver for the editor, native helper and firmware build. Every named profile also has a Cargo feature and build/run alias in `firmware/.cargo/config.toml`; the PowerShell wrapper selects the same catalogue entry. Keep existing names compatible. Reject multiple profile features and a profile combined with custom clock overrides.

Preserve these existing profiles, showing requested and achievable clocks separately:

| Profile | Requested CPU / SPI, MHz | Achievable CPU / SPI, MHz | VSEL | Status |
| --- | --- | --- | --- | --- |
| stock | 150 / 62.5 | 150 / 37.5 | 1.10 V | Existing default; panel clock exceeds generic ST7789 timing specification |
| 250-62.5 | 250 / 62.5 | 250 / 62.5 | 1.10 V | Experimental CPU and panel clocks |
| 280-70 | 280 / 70 | 280 / 70 | 1.30 V | User reports working; retain in Expert mode; voltage exceeds absolute maximum |
| legacy 290-72.5 | 290 / 72.5 | 290.4 / 48.4 | 1.30 V | User reports failure; PLL rounding changes SPI divisor; never recommend automatically |
| 300-75 | 300 / 75 | 300 / 75 | 1.30 V | Experimental and unverified; voltage exceeds absolute maximum |

The catalogue also includes candidate profiles 132/66/1.10 V and 140/70/1.10 V, plus a 150/15/1.10 V timing reference. The first two use SPI divisor two and nominal core voltage. Their panel clock remains outside the generic controller specification. The timing reference is for comparison and does not claim whole-device electrical qualification.

Custom settings are bounded integer values, with checked parsing and arithmetic. Resolve the 12 MHz crystal, legal PLL feedback/post dividers, peripheral clock, SPI prescaler and serial clock rate before building. New custom CPU requests must be exactly representable: do not silently use Embassy's nearest-frequency fallback. Show attainable SPI alternatives and the selected actual rate when a requested maximum rounds down. Do not permit zero, non-finite, overflowing or out-of-range inputs. Keep independent USB/ADC clock sources and flash timing assumptions unchanged unless separately reviewed.

The standard path selects stock settings. Expert mode explicitly exposes out-of-spec clocks and regulator selections. Preserve 280/70/1.30 V as requested. Do not disable the RP2350 voltage limiter or offer a value above the existing 1.30 V ceiling. Voltage encodings are discrete; arbitrary decimal values are invalid. A 1.30 V encoding being supported by the HAL is not evidence that it is safe. The UI distinguishes nominal operation, out-of-spec operation, the absolute maximum and device-specific observations.

## Divisors, performance and measurement

SPI is derived from `clk_peri / (CPSDVSR * (SCR + 1))`, with an even prescaler 2 through 254 and a second divisor 1 through 256. CPU divided by four is one current choice. At 280 MHz, requesting 69 MHz yields about 46.7 MHz, while requesting 70 MHz yields 70 MHz. Current Embassy resolves the legacy 290 MHz request to 290.4 MHz, so its requested 72.5 MHz SPI falls to 48.4 MHz. The resolver and profile descriptions must expose these discontinuities.

Show transfer cost as a labelled estimate. A complete 320 x 240 RGB565 payload is 153,600 bytes: at 70 MHz it requires at least 17.55 ms, before command bytes, serial frame gaps, DMA/executor overhead and rendering. The ideal complete-payload ceiling is about 56.97 transfers/s. Partial updates can complete faster; neither number measures panel scanout or visible FPS.

Compare profiles using the same firmware source, configuration, sample sequence and screen. Cover full-frame and retained rendering, Dashboard, Debug and Logs, warnings, input activity and acquisition load. Record actual clocks, payload bytes, completion-rate windows, render/flush timings, CPU cycles, input latency, missed/drop counters and watchdog behavior. Compare overlapped and diagnostic serial display modes. Lower CPU clocks can leave wire time unchanged while slowing rendering and other tasks; host timings cannot predict that tradeoff reliably. Keep new recommendations provisional until target results and display integrity support them.

## Job and device boundaries

`UploadedProject::response()` lends the receipt for serialization. The
helper keeps an independent admission record and checks the session, project
and four digests before using the bounded bytes. A copied response grants no
new build or device permission. The HTTP fields are unchanged.

The helper accepts one Host authority, `127.0.0.1:8765`, and the two
Studio origins `http://127.0.0.1:8080` and `http://localhost:8080`.
Connect requires its explicit marker. Other actions require the current
64-character lowercase hexadecimal capability. Repeated or conflicting
framing, trailers and a mismatch between declared and collected bytes fail
before dispatch. The HTTP boundary uses a ten-second body deadline and a
30-second connection deadline. See [HTTP message framing](https://www.rfc-editor.org/rfc/rfc9112.html#section-6.3)
and [CORS](https://fetch.spec.whatwg.org/#http-cors-protocol).

Started [blocking workers](https://docs.rs/tokio/latest/tokio/task/fn.spawn_blocking.html)
keep their activity permit through cleanup or fault reporting even after
the browser disconnects. Cancellation records the job and signals its worker
under one lock. A request between stages leaves unstarted stages skipped and
retains completed transfer evidence. It cannot convert a genuine command
failure or timeout into a successful verification. An unjoined or poisoned
owner disables operations. A sealed summary is immutable across event pages,
including timestamps, loss counts and write evidence. A contradictory page
cannot advance the cursor.

### Visible status and stage logs

The [Computer & devices panel](gallery.md#follow-a-local-job) shows the
connection, operation, job ID prefix, phase, passed stage count and last
activity. Equal-width segments correspond to typed stages. Each row has a
text status, available reason and duration when the timestamps are reliable.
**Job logs** shows retained and omitted counts. **Download logs** includes
the summary, stages, output loss and retained events even after disconnect.
The filtering, pause and JSONL controls in **Diagnostics → Event log** apply
to browser events only.

The [shared button](../../configurator/src/ui/feedback.rs) checks availability
at activation. The [helper](../../configurator/src/ui/helper.rs) reserves
the scheduled phase even between HTTP requests. A cancellation can interrupt
a pending poll delay or wait for an in-flight poll. Native operations still
require independent admission. Project-dependent controls also wait for the
initial browser restore. A closed record from the job list has historical
status and cannot generate a new live completion.

Studio schedules its next poll after 800 ms. Browser scheduling can delay it.
Only accepted pages advance the event cursor. Completion needs a closed
stream and the exact final cursor. A cancellation receipt can acknowledge
an open job only. A queued click expires with its poll if the job closes.
An unrecoverable cleanup fault stops observation after the available pages,
even when the worker cannot close the stream.

On failure the browser drops the connection capability and pending device
selection. [Reconnect](building.md#reading-progress-and-recovering-from-failure)
validates the retained job list before showing a connection. It selects the
only open stream or the last listed job. The same session and job preserve
the log and cursor. A fresh session clears the previous evidence, reports,
devices and artifacts. A retained snapshot cannot authorize another write.

Artifact matching uses the accepted build inputs and options. A selection
change alone does not require a rebuild. A blocked draft or changed inputs
can show **DIFFERENT PROJECT / OPTIONS**. Resolve the draft or restore the
matching inputs to check again. Downloading an admitted file does not require
it to match the current project. **Flash selected Pico 2 W** does.

### Stage and log design requirements

The following requirements include planned UI details. The current helper
panel lacks per-stage log filtering, a job picker, adaptive polling for hidden
tabs, auto-scroll and pause controls, and a live elapsed-time counter. The
design below does not establish that these features have shipped.

Always show the current operation, a textual status, elapsed time, and a stage timeline. The stages are prerequisite checks, configuration snapshot, compilation, artifact validation, device detection and selection, transfer, verification, and reboot request. Setup/toolchain installation runs through the explicit PowerShell bootstrap with terminal progress; no browser Setup endpoint is exposed. Each job stage is Pending, Running, Succeeded, Failed, Cancelled, or Skipped with a reason. Do not rely on colour alone. Flash success requires successful verification; reboot requested and observed running firmware are separate facts.

Each operation has a fixed typed stage layout. Build shows Prerequisites, Snapshot, Compilation and Validation. Flash shows Prerequisites, Validation, Device selection, Transfer, Verification and Reboot. The retained typed Setup model defines Check, Download, Verify, Install and Validate with bounded per-tool substeps, but is not a deployed HTTP operation. A prerequisite check or device scan has its own single stage. Only stages belonging to that operation appear; interrupted pending stages show Skipped with a reason.

Every stage emits timestamped start, meaningful progress, and terminal records with a job ID and stage ID. Stream bounded stdout/stderr and structured tool results into the stage's expandable log, with filtering, copy and export. Show a truncation/dropped-record count when bounds are reached. Preserve failed and completed jobs through navigation and browser reconnection while the helper remains alive; an expired or restarted helper session is explicitly unavailable, not a successful job. Redact session capabilities and avoid dumping unrelated environment variables.

Build and Flash are distinct explicit operations linked by the immutable artifact
ID. A successful build admits a file without authorizing a device write. A flash
job checks that artifact and the selected device again, then runs separate
transfer, verification and reboot commands. Failed verification skips reboot.
A reboot-command failure preserves the verified-byte result. The application
still needs a physical startup check.

Keep at most 16 job summaries and 1,024 log records per retained job, each with at most 1,024 UTF-8 bytes. Retain the latest terminal summary separately from the rolling log. Events carry a monotonically increasing sequence, UTC timestamp and monotonic elapsed time. Poll batches contain at most 128 records and explicit oldest/next cursors and dropped counts. Splitting long output lines and carriage-return progress must remain bounded; do not wait for an unlimited newline or collect the complete process output before publishing it. Render all tool output as text. Redact the session capability before records reach either the rolling buffer or console.

Poll while the helper is connected and a job is active. Finalization closes
the event stream and publishes its immutable final cursor after accounting
for pending output. Drain remaining batches before stopping automatic polling.
Deduplicate records by session, job and sequence. A network error cannot
complete a stage. Keep old jobs unavailable after a session change.

Further design targets include slower hidden-tab polling, explicit refresh of
completed history, pinned summaries, level and stage filters, copy, auto-scroll
and a new-record count while paused. Announce stage transitions in a polite
live region and keep the high-volume log stream out of it.

Parse protocol responses as text through Rust serde so 64-bit sequence, revision and elapsed counters stay exact. UTC is optional when the host clock cannot produce a valid timestamp. Browser date formatting uses checked conversion and retains exact integer text outside its supported range; unavailable time is never displayed as a fabricated epoch timestamp. Ordering follows sequence and monotonic elapsed time.

Only display percentages when the underlying operation supplies a meaningful total. Use an indeterminate indicator for Cargo compilation and device waiting; never invent an overall percentage from unrelated stages. Keep the log pane responsive through bounded batching and optional auto-scroll, with a visible new-record indicator when the user scrolls back. Failure identifies the failed stage, actionable cause, command exit status when available, and retry prerequisites. A retry creates a new job linked to the previous attempt; it cannot hide a failed verification or silently reuse stale firmware.

Each build snapshots the configuration bytes, compiler identity, profile
resolution and option list. Its ID identifies an immutable artifact plus source,
configuration, ELF and UF2 hashes and validation results. Changes during
compilation cannot replace the pending request. Build again if no admitted
artifact matches the current project and options.

Use the existing ELF, flash-helper, static RAM and stack gates. No failed, incomplete or mismatched artifact becomes flashable. Reject wrong chip/family, unexpected flash ranges, reserved settings/partition/OTP writes, ambiguous devices and changed device identity. Firmware selection and configuration data cannot supply paths or shell arguments. Do not expose erase-all, OTP, boot security changes or a generic memory-writing interface.

Only one write job owns a device. Disconnects, permission failures, timeouts, cancellation and application restart lead to explicit states. Cancellation is cooperative at command and stage boundaries. A dispatched write defers ordinary cancellation until its owned command ends. A completed transport is distinct from verified bytes, requested reboot and observed firmware operation. Never infer running firmware merely from the BOOTSEL device disappearing.

During transfer, Cancel becomes Cancel requested and explains that the current device write must finish before the job can stop. Keep the child process owned by the helper even if the browser disconnects. A forced termination, timeout or lost device leaves the write outcome unverified; it cannot enable reboot or show success. Graceful helper shutdown waits for a critical transfer boundary and records any skipped verification/reboot. A retry always receives a new job ID and repeats the applicable prerequisites and identity checks.

Bind the helper to loopback, enforce the expected Host/Origin and a per-session capability, limit body sizes and job history, reject path traversal and cross-origin state changes, and serialize build/flash resources. Include bounded progress and logs in Diagnostics without leaking session tokens or arbitrary environment contents. The copyable commands are informational and reflect the exact typed request.

## Acceptance

- Shared resolver tests cover all catalogue entries, legal/exact PLL combinations, rounding boundaries, integer extremes, invalid voltage encodings and feature conflicts.
- Cargo features, aliases, wrapper and web catalogue must resolve identically. Build the new candidates and preserve the legacy profile names with truthful metadata.
- Exercise build snapshots, changed drafts, missing toolchains, process failures, cancellation, stale results, malformed requests, device ambiguity/disconnect and verify failures using deterministic adapters; no unit test writes a real device.
- Browser checks cover native-helper presence/absence, read-only command details, profile/custom validation, invalid-draft blocking, progress/failure recovery and keyboard access.
- Exercise each stage's start/progress/success/failure/cancellation/skip records, monotonic ordering, bounded log overflow, reconnect/resume, helper restart, tool stdout/stderr errors, honest indeterminate progress, and keyboard/screen-reader status announcements. No flashing success state may appear before verified bytes.
- Hardware flashing and profile comparison require an explicit user operation. Record exact image and device identity; keep physical performance and DNUC support unverified until measured.

## Primary references and exact source

- [RP2350 datasheet](https://datasheets.raspberrypi.com/rp2350/rp2350-datasheet.pdf), sections 12.3.3.3 and 12.3.4.6.1 for SPI; section 14.9.1 for 1.21 V absolute maximum and section 14.9.5 for the nominal supply range.
- [Raspberry Pi SPI source](https://github.com/raspberrypi/pico-sdk/blob/master/src/rp2_common/hardware_spi/spi.c) and [clock source](https://github.com/raspberrypi/pico-sdk/blob/master/src/rp2_common/hardware_clocks/clocks.c); exact local `firmware/vendor/embassy-rp/src/{spi,clocks}.rs` is the build authority.
- [ST7789V v1.2](https://files.seeedstudio.com/wiki/Grove-1.2inch-ips-display/ST7789V_SPEC_V1.2.pdf), page 43: 66 ns minimum serial write cycle under the listed conditions.
- [Pico BOOTSEL documentation](https://www.raspberrypi.com/documentation/microcontrollers/pico-series.html), [picotool load/verify](https://github.com/raspberrypi/picotool#load), [WebUSB requirements](https://developer.chrome.com/docs/capabilities/usb).
- [Rustup Windows host prerequisites](https://rust-lang.github.io/rustup/installation/windows-msvc.html), [Axum request-body limits](https://docs.rs/axum/latest/axum/extract/struct.DefaultBodyLimit.html), and [Tokio subprocess ownership](https://docs.rs/tokio/latest/tokio/process/struct.Command.html). Select and pin releases after checking the registry, release notes and exact source; a framework default is not the helper's security policy.
