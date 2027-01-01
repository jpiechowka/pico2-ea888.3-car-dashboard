# Native dashboard tools

Use the repository root with its pinned Rust toolchain. The [command](../../crates/dashboard-tools/src/main.rs)
and [process supervisor](../../crates/dashboard-runner/src/lib.rs) are host-only.
Never invoke a device runner to inspect an image. The commands below work
with local files or the compiler and require no Pico.

## Gallery generation

| Command after `cargo run --locked -p dashboard-tools --` | Inputs and outputs |
| --- | --- |
| [`gallery startup SOURCE DEST`](../configurator/startup-gallery.md#reproduce-the-captures) | Five built-ins × two orientations. Reopen each PNG and [GIF](https://www.w3.org/Graphics/GIF/spec-gif89a.txt), verify every 50 ms interval, publish the manifest last. |
| [`gallery widgets SOURCE DEST`](../configurator/gallery.md#reproduce-the-widget-gallery) | Check coverage, admitted placements and the native crops against 48 full frames. |
| [`gallery probe SOURCE DEST`](../vehicle/ble-probe.md#reproduce-the-gallery) | Convert the curated probe and NGM scenes. Preserve the two identity aliases. |

Use fresh output directories for review. A failed conversion before publication
leaves earlier files untouched. An interrupted group of final replacements can
leave a mixture of generations. Regenerate and verify the whole set together.

## Controlled benchmarks

Follow the [benchmark policy](../performance/benchmark-policy.md) for paired
`bench capture` and `bench compare` runs. Capture records compiler, source and
runner identity before starting Criterion. The strict comparison checks the
source ZIP and reconstructs medians from the raw observations. Use `--gate`
only on a quiet, controlled runner. To run the deterministic contracts without
taking new measurements, use `cargo test --locked -p dashboard-tools bench`.

## Firmware contracts

Run these checks at the repository root. They never invoke the hardware runner.

```text
cargo run --locked -p dashboard-tools -- contracts profiles
cargo run --locked -p dashboard-tools -- contracts clock-aliases
cargo run --locked -p dashboard-tools -- contracts uart
cargo run --locked -p dashboard-tools -- contracts logging
cargo run --locked -p dashboard-tools -- contracts linker
cargo run --locked -p dashboard-tools -- contracts probe-security --target x86_64-pc-windows-msvc
```

Use the host triple for the last command. The [contract checks](../../crates/dashboard-tools/src/contracts.rs)
verify the profile catalogue, option rejections, UART ownership, logging
policy, linker boundaries and the standalone build’s pairing guard.

## Telemetry

```text
cargo run --locked -p dashboard-tools -- telemetry capture.txt --output capture.json
cargo test --locked -p dashboard-tools telemetry
```

Use one UTF-8 RTT capture per boot. The [collector](../performance/telemetry-windows.md#versioned-export-and-collector)
checks interleaved frame and diagnostic groups, retains unavailable cycles as
JSON null and reports sequence gaps separately. A malformed record produces
a nonzero exit with a JSON report containing usable groups and errors. Keep
the original capture for review. These are software timing observations.

## Dashboard build

Run the binary from the repository root. Build it first or use the pinned
`target/configurator-tools/bin/dashboard-tools.exe` installed by Studio Setup.
Start with a clean compiler environment, including no `CARGO_TARGET_DIR`,
`CARGO_INCREMENTAL`, rustflags, DEFMT or clock overrides. Choose a new name
for every attempt. These examples use PowerShell on Windows.

```powershell
cargo build --locked -p dashboard-tools
$tools = './target/debug/dashboard-tools.exe'
& $tools dashboard-build demo-01 --firmware --features demo,frame-trace,te-trace
& $tools dashboard-build bench-01 --features target-bench,ble-obd,frame-trace,te-trace
```

With no feature argument the default is the traced BLE benchmark. Ordinary
images require `--firmware`. The [PowerShell adapter](../../firmware/scripts/Build-Dashboard.ps1)
defaults to Demo. It obtains a typed recipe from `dashboard-options` and passes
`--options-json` instead of raw overrides. The parser rejects mixed forms.
`--dashboard-config` takes binary EAV. Use an absolute path, as relative
configuration paths resolve under `firmware/pico2`. Supply `--startup-profile`
for an EASP file and optionally `--startup-asset` for its converted artwork.
The private native scratch layout is reserved for the helper.

The [builder](../../crates/dashboard-tools/src/dashboard.rs) saves exact
[Cargo messages](https://doc.rust-lang.org/cargo/reference/external-tools.html),
separate diagnostics, selected and normalized inputs, clocks, an ELF and
source evidence in `firmware/target/bench-captures/NAME/`. Option and
configuration normalization use shared Rust functions in process. Their
manifest commands describe equivalent replays. The only image gate here is
`practical`. A separate process checks the frozen files and the parent
recomputes the result, tests lockout mutations, rereads the source ZIP and
checks for drift before writing `manifest.json`. Partial directories survive
failure. Keep the stderr record and private logs, then retry with a new name.
The measured stack charges and archived sources cannot certify hardware.

## Program bytes

```text
cargo run --locked -p dashboard-tools -- image PATH.elf --uf2 PATH.uf2 --flash-lockout
cargo run --locked -p dashboard-tools -- image PATH.elf --config dashboard.eav --profile startup.easp --asset startup.easa
cargo run --locked -p dashboard-tools -- image --test-flash-lockout PATH.elf
```

[Image inspection](../../crates/dashboard-tools/src/image.rs) takes a bounded
little-endian executable ARM ELF32. Inspect the physical load ranges and boot
metadata first. Use `--uf2` to check the pinned converter's canonical family,
page addresses, order, bytes and padding. Use `--flash-lockout` for additional
RAM layout, [reviewed helper bodies and IRQ vector](../hardware/flash-persistence.md)
checks. Supply the profile and asset together, including an empty asset file
for procedural startup. [Match the exact sections](../configurator/building.md#reproducible-powershell-workflow)
to their accepted inputs. The lockout mutation command changes only in-memory
copies. A passing subset cannot authorize a flash or replace the [complete
image checks](../performance/memory-layout.md).

### Dashboard stack and download verification

Use a saved dashboard capture and the accepted input directory from the same
build. Choose a new result filename. Each line is a separate offline check.

```text
cargo run --locked -p dashboard-tools -- dashboard-image CAPTURE/pico2.elf --source-context CAPTURE/source-context.json --result checked.json --config INPUTS/dashboard.eav
cargo run --locked -p dashboard-tools -- artifact CAPTURE INPUTS program.uf2
```

[Practical admission](../../crates/dashboard-tools/src/practical.rs) reads the
original captured source pair and matches its boot declarations, build options,
digest and executable. It checks linked configuration, memory boundaries,
[conservative stack paths](../../crates/dashboard-tools/src/dashboard_stack.rs)
and lockout code. The optional EAV adds exact equality with the accepted bytes.
The [source contract](../../crates/dashboard-tools/src/source_context.rs) covers
two files. It cannot prove which inputs the compiler consumed.

The second command recomputes those checks, compares the complete saved receipt,
attempt name, manifest and startup inputs, and verifies all UF2 bytes. Keep the
original attempt directory name. Redirect stdout for the machine JSON. Any
nonzero exit invalidates the result. A successful report still has
`hardware_qualified=false`, `complete_instruction_proof=false` and
`flash_ready=false`. Retain the original evidence for replay.

### Probe, identity and collector

Run from the root on Windows with the [installed picotool 2.3.1](../configurator/setup-tools.md).
Supply a fresh attempt name, using 1–64 ASCII letters, digits, underscores or
hyphens. Start with a letter or digit and avoid reserved Windows device names.

```text
cargo run --locked -p dashboard-tools -- probe-build probe-stock-01
cargo run --locked -p dashboard-tools -- probe-build identity-stock-01 --tool ngm-identity
cargo run --locked -p dashboard-tools -- probe-build collector-stock-01 --tool ngm-collector
```

The [builder](../../crates/dashboard-tools/src/probe/build.rs) defaults to
`--tool ble-probe --profile stock`. The experimental profile requires both
`--profile 280-70` and `--expert`. Two Cargo jobs compile the selected binary
with Cortex-M33 flags and an isolated target directory. The builder checks
the exact generated clock files and the converter's executable hash, version
and capabilities before issuing a full source-bound image receipt.
Look in `firmware/target/ble-probe-captures/<name>/` for `commands.log`,
the manifest, ELF, UF2 and `image-result.json`. A failed attempt can leave
partial files. Use a new name after correcting the failure.

To recheck an existing image, use a new result filename on each invocation.

```text
cargo run --locked -p dashboard-tools -- probe-image PATH.elf --elf-only --expected-tool ble-probe --result layout.json
cargo run --locked -p dashboard-tools -- probe-image PATH.elf PATH.uf2 manifest.json --result checked.json
```

The [utility gate](../../crates/dashboard-tools/src/probe.rs) verifies the
linked tool marker, two 153,600-byte framebuffers, 32 KiB render stack,
named task polls, aggregate frame bounds, reviewed flash helpers and the
capture reservation. It checks every physical payload, erase and verification
range and UF2 page below `0x101E6000`. Use the exact `--expected-tool` in CI,
including `ngm-identity` or `ngm-collector` for their binaries. An ELF layout
report allows a zero source marker for developer builds and explicitly
records `source_bound=false` and `uf2_checked=false`.

The complete check binds the linked marker to a newly read source inventory,
compares the ELF and UF2 to the manifest and rechecks every converted page.
A different working tree, changed line endings, conflicting marker or stale file
is grounds to rebuild. Never copy a receipt between attempts. Software checks
cannot establish RF behavior, physical stack usage or device identity.

## Processes and diagnostics

See [why we vendor the drivers](../dependencies/vendoring.md) for the patch
history, binary comparison and criteria for retiring an override. The two
provenance commands below check the local inputs against the reviewed records.

```text
cargo run --locked -p dashboard-tools -- provenance radio firmware/vendor
cargo run --locked -p dashboard-tools -- provenance hal firmware/vendor
cargo run --locked -p dashboard-tools -- exec --timeout 20 --json -- rustc --version
```

The optional argument after the HAL vendor directory is the original crate
archive. The [provenance library](../../crates/dashboard-provenance/src/lib.rs)
compares bytes without extracting or running archive members.

Use `exec` only with trusted commands. It executes the supplied program.
Use `--cwd DIR`, `--timeout SECONDS`, `--stdout-limit BYTES` and
`--stderr-limit BYTES` before `--`. The defaults are 120 seconds and 8 MiB
per output stream. `--json` delays UTF-8 stdout publication until a successful
child exit and cleanup. The caller must parse any expected JSON. Child failure,
unreadable output, quota exhaustion, cancellation and timeout are errors.
The Windows runner uses a [Job Object](https://learn.microsoft.com/en-us/windows/desktop/ProcThread/job-objects)
at creation. Unix supervision covers the new process group. A descendant that
deliberately leaves it is outside this guarantee.

The CLI reports phase, level, PID, elapsed milliseconds and bounded details to
stderr. Terminal events use colour unless `NO_COLOR` is set or `TERM=dumb`.
Redirected events use JSON Lines. A forwarded child can also write diagnostics,
so only parse stdout as the requested command's result. Check exit status before
consuming any file or stream. An I/O error after publication does not roll back
an earlier completed rename.

## Source audit

Run `cargo run --locked -p dashboard-tools -- suppressions` from the repository
root. The [scanner](../../crates/dashboard-tools/src/suppressions.rs) checks
the Git inventory, inherited settings, generated fragments, trusted vendor
identities and registered exceptions. It parses Python source with Ruff's
Rust parser without executing the files. To investigate a single file, use
`suppressions --source PATH`. That mode lacks whole-repository approval
context and cannot stand in for the repository gate.

## Browser and helper tests

Build the test site from `configurator/` using
`trunk build --release --locked --features browser-tests --dist target/browser-tests`.
Return to the repository root before running the [browser suite](../../crates/dashboard-tools/src/browser.rs).
Use an absolute path for a local Chromium-based browser. The process owns a
temporary profile and a loopback server. A timeout, malformed result, failed
browser case or unsuccessful cleanup fails the command.

```text
cargo run --locked -p dashboard-tools -- browser-tests --browser BROWSER --window-size 1440,1000
cargo run --locked -p dashboard-tools -- browser-tests --browser BROWSER --window-size 760,1000
```

For the [native HTTP test](../../crates/dashboard-tools/src/browser/helper.rs)
on Windows, leave port 8765 free and use the standard helper target directory.

```text
cargo build --locked --manifest-path studio-helper/Cargo.toml
cargo run --locked -p dashboard-tools -- helper-http
```

The test starts a new helper, checks authorization, jobs and error handling,
then stops the owned process. Descriptor enumeration requires the separate
`--devices` flag. Neither mode flashes a device.

## Verification

Run the [ordinary push gate](../../crates/dashboard-tools/src/policy/verify.rs) on
Windows x64 with MSVC, Git and the pinned nightly. Install the required
targets and components in the repository root.

```text
rustup target add thumbv8m.main-none-eabihf thumbv6m-none-eabi wasm32-unknown-unknown
rustup component add clippy rustfmt llvm-tools-preview
cargo run --locked -p dashboard-tools -- verify --quick
```

The verifier snapshots tracked and visible untracked files, checks trusted
policy continuity, compares live compiler registries and resolves all five
Cargo workspaces. It then runs the host tool tests, ABI and lint controls,
five formatting checks and shared workspace Clippy. Avoid changing sources
during verification. Inspect `verification.json` and `prerequisites/results.jsonl`
in the new `target/rust-verification-*` directory. A successful quick run
records `selected_passed=true` and `complete=false`.

Local policy comparison uses `origin/master` where available, falling back
to `HEAD` in a checkout without that reference. CI names the preceding
revision explicitly and builds its verifier in an isolated worktree.
For a push, the [event's before SHA](https://docs.github.com/en/webhooks/webhook-events-and-payloads#push)
identifies the previous tip. A pull request uses its base SHA. The workflow
handles a new branch, dispatch or release separately. See [what requires
independent review](#what-requires-independent-review) before changing controls.

| Command after `cargo run --locked -p dashboard-tools --` | Scope |
| --- | --- |
| `matrix plan` | Resolve the complete job list and write `plan.json` without executing the jobs. |
| `matrix strict --only LABEL` | Replay selected commands. Quote glob patterns and inspect the resulting partial plan. |
| `verify --preflight` | Check release prerequisites before partitioning. |
| `verify` | Run the complete local release check, including expanded Rust examples and the final Markdown harness. |
| `release --list` | Print the 128 shard indices. Shard execution and receipt merging require the matching workflow context. |
| `check-python lint`, `check-python format`, `check-python mypy` | Check all retained research and vendor Python sources with the [hash-locked tools](../../python-quality-requirements.txt). |

The [matrix](../../crates/dashboard-tools/src/matrix.rs) rebuilds commands from
metadata. It never executes a supplied plan. A [release receipt](../../crates/dashboard-tools/src/release.rs)
is tied to its checkout, workflow attempt, toolchain and planned jobs. Partial
runs cannot certify release coverage. See [the experimental proof](../../firmware/research/README.md)
for its remaining interpreter requirements.

Run the two native packages together on Windows and Linux with the pinned
toolchain, `thumbv6m-none-eabi`, Clippy, rustfmt and LLVM tools installed.

```text
cargo test --locked -p dashboard-runner -p dashboard-tools
cargo clippy --locked -p dashboard-runner -p dashboard-tools --all-targets -- -D warnings
cargo test --locked --release -p dashboard-tools gallery
```

The runner and tools inherit the root [workspace lints](../../Cargo.toml).
Compared with `cc5ffeb6`, the plan retains every previous invocation and adds
34 host checks. Sixty existing workspace invocations gain expected outputs.
The current plan has 49,550 commands. Only release verification executes the
entire plan. See [policy](../../LINT_POLICY.md) and [the CI workflow](../../.github/workflows/ci.yml).

### What requires independent review

The workflow first checks its own file and builds the preceding verifier in
a separate worktree. Its [Rust comparison](../../crates/dashboard-tools/src/policy.rs)
is shared by quick checks and release verification. It compares the base tree
with [tracked and visible untracked paths](https://git-scm.com/docs/git-ls-files).
A change to the verifier cannot authorize itself. Repository settings must
separately protect against disabling or removing the workflow.

| Change | Result |
| --- | --- |
| Gallery or telemetry client, unrelated documentation, or guide text outside the standing section | Ordinary checks apply. The containing crate alone no longer triggers review. |
| Workflow, verifier, scanner, compiler controls, release checks, runner, build and image checks, stack evidence, relevant fixtures or memory maps | A changed, added or removed control stops approval. The path summary lists up to 20 affected paths. Review the complete diff. |
| Cargo settings, toolchain, mandatory lint tables, compiler gates, harnesses and features | Frozen inputs and semantic checks still apply independently of path selection. |
| Prose in the lint guide | The unique registry marker and exact registered decisions must remain valid. |
| Reviewed owner edit | Review the full source and [refresh all its digests](../../LINT_POLICY.md#reviewed-source-changes). Both hashes and the existing exception scopes must match their evidence. |

The [attachment check](../../crates/dashboard-tools/src/suppressions/registry/continuity.rs)
uses [UTF-8 byte ranges](https://docs.rs/proc-macro2/1.0.113/proc_macro2/struct.Span.html#method.byte_range)
to associate each marker with its Rust attribute. It compares ordered decisions,
enclosing token headers and the annotated declaration, ignoring outer docs.
Function and module bodies can change under the same header. Anonymous blocks
and statements retain their tokens, including conditional branches. A changed
target, reason, rationale or filter requires review even with a fresh digest.
The [full audit](#source-audit) and compiler diagnostics remain mandatory.

For a control change, record the old and new behavior, run the affected
checks independently and keep the transition result. Never override the
base or skip a failure. Verify the next candidate with its actual predecessor
and report both outcomes. A changed source snapshot can also invalidate an
existing firmware receipt even when the policy comparison succeeds.

The [firmware performance review](../performance/firmware-pass.md#independent-control-review)
records a worked transition for new display callbacks, wireless owner
fingerprints, the vendor source aggregate and a help-text change inside a reviewed Leptos macro. The
checker keeps exact family matches and all existing stack reserves.
