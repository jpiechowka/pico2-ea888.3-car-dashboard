# Strict Rust migration and verification record

**Historical migration evidence.** The original full release run was blocked.
Use the [current push and release checks](host-tools.md#verification) for the
present tree. This offline migration started from
`c1a546d5de90587d35e45785bd261b241568a4eb`. Do not use its build output
for a flash. No hardware runs, adapter operations, ECU commands or slot writes
formed part of the migration. See the [recorded Windows results](#parallel-ci-and-dependency-recheck)
for that revision's scope and remaining failures.

## Reproduce the checks

1. Follow the [root setup](../../README.md#firmware-build-and-validation)
   on a native Windows x64 MSVC host. For release verification run `cargo run --locked -p dashboard-tools -- verify`
   from the root. The [standing rules](../../AGENTS.md) were committed first,
   in `440152b0`. The [policy](../../LINT_POLICY.md) and
   [inventory](rust-lint-inventory.json) define the required levels, incompatibilities,
   pinned registries, aliases, conditional scopes and additional denies.
2. The pin is `nightly-2026-12-27`, rustc and rustdoc 1.103.0-nightly
   (`087137af9877bea8fb2762d1d50d3930e220acb5`), Cargo
   `02e765c49a633093da82bc47b357e958fe0e7137`, Clippy 0.1.103,
   rustfmt 1.13.0-nightly and LLVM 23.1.8. The verifier compares tool identities
   in each workspace and reconciles compiler, Clippy and rustdoc listings for
   two editions across five host and cross targets. Native Cargo rules are
   bound to the reviewed Cargo commit. The inventory covers 258 rustc,
   842 Clippy, 14 rustdoc and 16 native Cargo entries, including one internal
   Cargo test rule. The initial freeze left the lockfiles unchanged. Later
   sections document the reviewed dependency changes.
3. `cargo run --locked -p dashboard-tools -- matrix plan` enumerates 49,550 commands
   over 242 Cargo targets after the [host tool additions](host-tools.md). The separate ARMv6-M ABI fixture has its own check.
   Inspect `plan.json` for exact target, feature, profile and working
   directory. The five graphs have separate output pools. The firmware
   uses `thumbv8m.main-none-eabihf` with `-C target-cpu=cortex-m33`.
   The probe and dashboard have distinct BLE dependency graphs.
4. The full command writes `verification.json`, a source digest, lists,
   probe receipts, `prerequisites/results.jsonl`, compressed diagnostics
   and raw streams under a fresh `target/rust-verification-*`. A compiler
   failure can hide errors in consumers. Any failed prerequisite leaves
   49,514 other jobs unverified. Shards and individual commands help diagnose
   failures but cannot establish full acceptance.
5. CI first checks the workflow, then compiles the preceding verifier in a
   separate trusted worktree. It applies the [targeted comparison](host-tools.md#what-requires-independent-review).
   The original migration parent predates these checks.
   The guard checks inheritance, compiler gates, formatting, Cargo profiles,
   harness settings, target and feature metadata, policy digests and generated
   Rust. Windows root test counts are bound to executable paths in launch order.
   The standalone configuration defaults exclude five JSON-only suites.
   JSON, also enabled by workspace feature unification, exercises those suites.
   Other workspace test histories still need equally detailed reconciliation.
   An external required check is needed to protect against workflow removal.

## Evidence and changes

The counts below refer to the recorded revisions. In particular, the initial
zero-exception count predates the [reviewed register](../../LINT_POLICY.md#registered-sites).
The earlier 49,516-job plan predates the Rust host commands.

| Area | Observed result and scope |
| --- | --- |
| Baseline | Original checkout on the December pin. Native root 543 tests including doctests, JSON configuration 136, core without defaults 300, Studio 432, helper 96, host 891 per outline and benchmark smoke 152. Root and Wasm Clippy flagged oversized stack frames. Three linked utility checks rejected the new FIFO wrapper. This was a subset of the matrix. |
| Policy | Removed 42 first-party suppression attributes outside vendor and three in locally changed driver code, covering 46 lint instances. Zero approved Clippy exceptions. The original dependency sources remain independently pinned. The first 96 strict jobs recorded 9 passes, 83 failures and 4 blocked entries. The counts include repeated compilations. |
| Controls | 71 verifier tests passed, including profile and harness mutation, group removal, regenerated policy, wrong invocation and wrong diagnostic controls. The isolated suite recorded 36 control, mutation and restoration triples plus three restored example checks. These are isolated fixtures. A clean whole-tree control and mutations of that clean tree remain outstanding. |
| Source contracts | The source visitor found 22 structural omissions in a late snapshot. After corrections and the lease tests it reported 24,206 items in 752 Rust files and zero structural gaps. Its 18 direct tests include a previously failing case that lost inner trait docs. This check covers syntax and required contract markers. Expanded examples, private scenarios and rendered documentation require separate checks. |
| Configuration | Both debug and release `cargo test --locked -p dashboard-config --features json --target x86_64-pc-windows-msvc` passed 137 native tests, 23 executable examples and 4 compile-fail cases. The new tests cover both blend bases, signed zero, malformed envelopes, immutable admission and fallback. `dashboard-config` with JSON checked on Wasm. Configuration and clock crates checked on Cortex-M33. |
| Host tools | Provenance passed 18 native tests and one doctest. The bounded reader accepts exactly 1 MiB, stops after the first excess byte and rejects a late read error. The configuration and helper crates each gained an executable end-to-end example. Ruff lint, Ruff format and strict Mypy passed on all 188 tracked Python files. |
| Direct comparisons | Prior-manifest comparisons retained warnings-as-errors and failed Cargo admission. Running the emitted test binaries separately gave 289 core passes per borrowed mode and 290 per allocation-enabled mode, plus 167 selected host tests per outline. Direct core rustdoc ran 11 executable and 12 negative cases in each mode. A wider host comparison had two nested preview-build failures. An isolated Edge suite and 12 Studio project tests passed. These comparisons cannot qualify a strict build. |

The [clock request](../performance/clock-reporting.md) stores named provenance
separately from supplied values. A custom recipe identical to stock still needs
Expert approval. [Fuel construction and source resolution](../configurator/configuration-format.md#rust-construction-and-wire-compatibility)
changed Rust syntax. The clock request, fuel and resolved source use 12, 32 and
6 bytes respectively on the checked layouts. Existing [Serde tags](https://serde.rs/enum-representations.html)
and [Postcard field order](https://postcard.jamesmunns.com/wire-format) are
explicitly preserved. The V6 capacity records matched the original 28-byte
blend at offsets 13,919 and 3,887. External Rust callers must also update the
[host provenance result type](../../crates/dashboard-provenance/README.md).
Synchronous cache painting requires an infallible surface. The old battery,
lambda and temperature drawing helpers return unit. Ignition still propagates
the first rendering failure.

On Wasm, the setup lease originally reserved space for a 48-byte registration
variant and a second field for the acknowledged identity. The private phase
now refers to one proposal retained by the lease. A child still requires a live
parent, an on-time owner receipt, a matching process, image, nonce and context,
and an unused slot. Rejection, a wrong direction, owner loss or 15,001 ms
elapsed prevent admission. Exactly 15,000 ms remains valid. The wire message
and operating-system verification requirements are unchanged. The two
affected libraries passed the Wasm check after the repair. A follow-up test
reproduced a pre-existing window between `Close` and `Closed`. The retiring
parent admitted a child despite cancellation. Receiving `Close` now ends
delegation immediately while preserving the original receipt. Both debug and
release passed 27 native tests and one doctest for the protocol plus both
Wasm library checks. No real process or pipe was created in these tests.

The acquisition trait uses a [module implementation restriction](https://doc.rust-lang.org/nightly/unstable-book/language-features/impl-restriction.html).
External replacement providers fail at their implementation line. Borrowed and
boxed owners retain the same admitted document. Seven move-only types rejected
a second use in separate consumer checks. Only the active alarm engine is
compared across an update. A fault that changes quality advances the sample
sequence once. The ignition overflow test checks the actual panic and unchanged
state. Probe tests check selection, revision, request identity, prompt state,
packet completion, stale tokens, segmented replies and sticky failure state.
These changes do not authorize any additional traffic.

## Memory and performance limits

- A 512 KiB host worker reproduced the old configuration decoder overflow on
  Windows. Separate schema-specific frames reduced the largest observed x64
  debug frame in the comparison from 574,896 to 64,080 bytes. Dispatch grew
  from 184 to 232 bytes. These are individual frames, not transitive peaks.
  The production worker budget and device storage limits were retained.
- The original Wasm Clippy estimates were 738,736, 519,123 and 3,882,324 bytes
  in LED, startup and editor code. The partitioned editor passed the isolated
  Wasm comparison. A matched render check passed 131 tests on each side.
  The old battery lane rendered a truncated prefix for an extreme negative
  value. Its new regression checks a complete unavailable marker and intact
  neighboring values. Both outline comparisons checked the four kernel outputs.
  No final matched Criterion pair or device timing result is available.
- Original December release static RAM and remaining main RAM in bytes were
  457,616/66,672 for the traced BLE dashboard, 411,400/112,888 for discovery,
  412,160/112,128 for identity and 413,048/111,240 for collection. The
  [memory contract](../performance/memory-layout.md) still uses two 153,600-byte
  framebuffers and preserves the existing stack reserves. These figures apply
  only to the initial comparison ELFs.
- The reviewed Thumb wrapper branches from SRAM to the FIFO routine at +4.
  Its 2-byte wrapper, 168-byte helper, 1,184-byte JEDEC routine and 328-byte
  writer must match as a complete tuple. The comparison checked reset copying,
  vector placement, branch destinations, interrupt masking and pause/resume
  acknowledgments. Mixed-body tests now use the donor displacement so unrelated
  overlap cannot explain rejection. See [RP2350 DS-4](https://pip-assets.raspberrypi.com/categories/1214-rp2350/documents/RP-008373-DS-4-rp2350-datasheet.pdf),
  [Arm calling convention](https://github.com/ARM-software/abi-aa/blob/main/aapcs32/aapcs32.rst)
  and [Pico flash API](https://www.raspberrypi.com/documentation/pico-sdk/hardware.html#hardware_flash).
  No final firmware ELF or UF2 has passed the new full gate.

## Native Windows repair pass

The 14 remaining all-feature core compiler errors at `9842a816` were
resolved. Earlier comparisons above belong to their original snapshots.
The [variant size lint](https://doc.rust-lang.org/nightly/rustc/lints/listing/allowed-by-default.html#variant-size-differences)
exposed large ownership differences. The [checked alias feature](https://doc.rust-lang.org/nightly/unstable-book/language-features/checked-type-aliases.html)
produced `incomplete_features` on the pin. The repair uses concrete types,
re-exports, explicit borrows and separate success payloads, with no internal
feature or lint exception.

- Alarm state remains inline for 64 widget rules. The synthetic legacy path
  uses the first eight lanes in channel order. A retained deadline or missing
  sample cannot create a fresh warning observation. The [transport API](../vehicle/diagnostic-transport.md)
  separates completed owned data from pending, failure and TX state.
- Both [configuration](../configurator/configuration-format.md#rust-construction-and-wire-compatibility)
  modes passed
  `cargo clippy --locked -p dashboard-config --all-targets --target x86_64-pc-windows-msvc -- -D warnings`,
  with `--features json`
  before the separator for the second build. Default tests passed 88 native,
  223 executable and four negative examples. JSON passed 141 native, 231
  executable and four negative examples. Generated formats also passed with
  8,192 cases. Integration functions moved under `tests::` where required.
  Old fixture bytes were retained. The new one-frame EASA example is checked
  byte for byte against the independent test generator.
- The native root workspace passed 916 tests including examples. The
  all-feature core passed 297 native and 87 doctest cases in both profiles.
  Studio passed 431 native tests and seven doctest cases. Its release
  `browser-tests` bundle passed the isolated Edge failure suite. The Windows
  helper passed 96 native tests. Both host outline modes passed 914 checks
  each. Host comparisons covered 55 exporter cases
  and both 152-workload smoke selections. No timing equivalence is inferred.
- The current inspection of 24,534 items in 772 Rust files found zero
  missing structural contracts. A source scan cannot establish example
  coverage. Private module re-exports and linting the extracted executable
  snippets still need separate resolution. No trusted verifier was relaxed.

The [GATT admission test](../../crates/dashboard-core/tests/discovery_evidence.rs)
reproduced a late characteristic splitting the preceding value from an
already accepted descriptor. Both arrival orders now reject the second
conflicting item. Normal inventory enumerates characteristics first.
The saved decoder applies the same boundaries. Rendering now repeats
explicit big-endian RGB565 pairs for fill and clear, preserving odd row tails.
Smoothing recognizes the exact saturated coefficient by its bits.

### Linked image evidence

A fresh practical capture with `ble-obd,cpu280-spi70-1v30,frame-trace,te-trace`
and `--expert` passed the linked configuration, memory, flash lockout and
source checks. ELF SHA-256
`4069e1d5b819103ad9ef4324870cacdcdce50dffda29d9f92521211c037878c9`.
Static use was 457,624 B and headroom was 66,664 B, 1,128 B above the floor.
The final boot bound is 6,104 B. It includes 192 B of shared formatting
frames beyond the first December capture.
Other bounds were 27,976 B for the
dashboard and 21,008 B for radio on core 0, plus 18,840 B construction and
11,096 B runtime on core 1. The two 153,600-byte buffers and the 8 KiB and
4 KiB reserves remain in place. Before the final descriptor and pixel fixes, six more linked comparisons covered
stock, both demo outlines, serial/full-frame, target-bench and Longan.
Longan used 28,112 B of the 32 KiB constructor stack budget before its 4 KiB
reserve, leaving 560 B beyond that reserve.

[ARM ELF](https://github.com/ARM-software/abi-aa/blob/main/aaelf32/aaelf32.rst),
[Rust v0 names](https://doc.rust-lang.org/rustc/symbol-mangling/v0.html) and
[LLVM stack metadata](https://doc.rust-lang.org/nightly/unstable-book/compiler-flags/emit-stack-sizes.html)
informed the [updated checker](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/e12536a40614b36ebfa3fae6ab9e942d5b49a59c/firmware/scripts/check_stack_budget.py).
Windows and Linux placed shared primitive formatters in different crates.
The gate requires exactly one copy of each reviewed specialization and
checks the entire owner tuple, emitted sizes and frame metadata. It adds
four other vtable targets, including the independent `usize` formatters.
The first twelve Windows/Linux links and four clean Linux archive links
yielded the same 5,048 B configuration sum. The hosted Longan run exposed
one more complete tuple. All four entries must still match in type, owner,
length and frame size. The BLE target benchmark has a separate linked batch
marker. Its formatters can originate in the application or the radio library.
The additional clean Linux benchmark image passes with the same bound.
All 384 targeted deletion, duplicate, frame-growth and
body-size mutations failed. Rebuild historical captures to produce receipts
under the updated accounting. Do not edit their saved measurements.

The local symbol index must distinguish raw function entries before forming
a dictionary. Repeated local ARM mapping symbols remain valid. Dropping both
Longan formatter entries previously reduced the accepted boot bound by 32 B.
The revised checks reject this mutation, duplicate function names and a
disagreement between image and selected backend. All 95 focused image and
boot tests passed in normal and optimized Python. These bounds describe the
reviewed named paths. Physical high-water use, IRQ timing and instruction-level
closure remain unverified.

## Remaining failures

Run `cargo run --locked -p dashboard-tools -- verify`. The initial integrated gate passed
23 of 31 prerequisites at `9842a816` and 28 of 31 at `ed92361e`. All 71
verification tests, the ABI fixture and 111 isolated probe receipts passed.
The remaining 49,485 jobs were blocked. Workspace Clippy and both rustdoc
surfaces still require work. Do not count duplicate targets as distinct
defects. Arithmetic, indexing, result handling, private scenarios, strict
example checks and complete documentation remain under review.

The HCI library passed all 137 native tests, all-target Clippy and private
documentation after [the BIG command change](../../firmware/vendor/bt-hci/LOCAL_PATCHES.md#big-create-sync-lint-review).
The HAL comparison below resolves the seven RP235x and six RP2040
native diagnostics from this checkpoint.

The root graph resolves `miniz_oxide` 0.8.9 through `png` and 0.9.1 through
`flate2`. In the host graph `cargo tree --locked --target all -i bitflags@1.3.2`
shows `nix` through `serialport`, while `bitflags@2.13.2` comes directly
through `serialport`. No forced incompatible dependency, exemption or lockfile
change was made in that pass. Completion still requires a passing full matrix, independent
review, matched timing comparisons and successful CI. Keep hardware qualification
separate.

## HAL source review, 28 December 2026

The [0.10.0 archive](https://static.crates.io/crates/embassy-rp/embassy-rp-0.10.0.crate)
matches SHA-256 `5d98f472894c1ecffac5596c657af5305c57282d29e8746d7fec033951931bc8`.
All 73 original inputs, 66 modified files and 10 added helpers matched the
[provenance map](../../firmware/vendor/embassy-rp-provenance.json).
A second inventory independent of the suppression checker reproduced both
fingerprints from sorted paths and normalized source bytes.

| Reviewed input | Files with findings | Findings | SHA-256 |
| --- | ---: | ---: | --- |
| `060b4f9a` | 22 | 52 | `4364f7d3e2dedfef85ee17643998756b96a079a815a4e878e996e4bbdba17851` |
| [Updated HAL](../../firmware/vendor/embassy-rp/LOCAL_PATCHES.md#native-flash-and-psram-checks) | 20 | 44 | `d53f31012c3ffd5c86ed2e2e34ae3f2f7dd7bb3ffdc71a02ab009918dabdd769` |

All eight removed attributes were inherited by `flash.rs` and `psram.rs`.
The other 20 input files were byte-identical. The old digest rejected the
candidate. Only the Embassy RP entry changed in the checker. A comparison
with the preceding trusted policy still rejects this change by design.
Record this transition independently of later source checks. No change to
CI, the trusted-base check, the archive identity or any other fingerprint.

Windows MSVC debug and release each passed 108 RP235x and 98 RP2040 tests.
Private rustdoc passed on both. A new host test caught a 256-byte combined
operation being accepted as an ordinary page write during review. A requested
erase now requires sector alignment even with data. All five HAL program
call sites still disable erase. The non-Arm checks validate arguments only.

At matching release settings, the emitted Arm assembly of both RP2040 inner
routines, RP235x dispatch, write, JEDEC and direct initialization matched
after symbol normalization. The RP235x identity routine now loads the PAC
base `0x400D0000` locally and returns KGD directly in r0. Instruction and
barrier order in the transfer loop matched after the register swap. This is
a code generation comparison, separate from linked application admission
and physical timing, flash or PSRAM validation.

## Windows integration after the HAL review

The local transition check against `060b4f9a` rejected the changed checker
as required. [CI for the independently reviewed digest](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/actions/runs/52207391041)
passed both OS-specific HAL jobs and rejected the same protected change.
Subsequent checks use published `cf5e89b1` as their preceding policy.
Two later return descriptions changed the patched flash file hash. It has
no remaining finding and the independently recomputed fingerprint is unchanged.

- The converter previously retained 614,400 bytes of compressed-frame capacity
  for a 9,712-byte asset. The new bounded sample and encoding path passed
  134 exact byte comparisons against `060b4f9a`, totaling 3,293,454 bytes.
  Conversion buffers and allocator overhead still contribute to peak memory.
- Only a syntactically valid probe digest or actual absence is accepted.
  Both startup paths must be regular files and pass the same single-line
  checks as tracked Cargo inputs. Both original and resolved paths are watched.
  This does not exclude concurrent filesystem substitution.
- Host I/O failures use the wrapped OS message. The four lockfiles gain only
  the configuration tool's direct edge to already locked
  [thiserror 2.0.21](https://docs.rs/thiserror/2.0.21/thiserror/).
  The core firmware graph does not gain a runtime error dependency.
- The [host policy types](../configurator/configuration-format.md#rust-construction-and-wire-compatibility)
  preserve 306 captured serialization and validation results, 138,028 bytes
  in total. Cold plans now reject second-peer results even with no assigned
  steps. The setup test exercises both plans, all slot bytes, both roles,
  missing step evidence and unchanged state on rejection.
- BLE admission checks the service and parent value as one identity, keeps
  descriptor boundaries distinct and rejects late ownership changes. UUID
  tests mutate every Bluetooth base octet. The packet iterator stops permanently
  after padding or one malformed-length error. No vehicle requests were added.

### Focused verification

| Selection | Observed |
| --- | --- |
| Helper protocol | 37 native tests and 186 executed examples in each profile. Strict all-target Clippy passed in debug and release, plus the Wasm library. |
| Configuration tools | 50 native tests and 68 examples per profile, Windows all-target and Wasm library Clippy passed. |
| Provenance | 22 native tests and six examples per profile. Archive, radio and tree checks passed. |
| Host validation | 917 checks in each feature selection and 152 default Criterion smoke workloads. |
| Studio and local helper | 439 Studio and 96 helper tests, Wasm browser build and 12 isolated Edge regression groups passed. |
| Source contracts | 24,863 items across 773 files with no structural omissions at the integration check. This is separate from semantic example coverage. |

The locked dashboard at `b4b996b0` with `ble-obd,cpu280-spi70-1v30,frame-trace,te-trace`
passed practical image admission. ELF SHA-256
`e5bf14a86dbeeada0be7f2fe83c1e72d4b51eecf8fbd4c0590aad27f4a7819bf`.
Static usage stayed at 457,624 bytes and free main SRAM at 66,664 bytes.
The conservative named-frame bounds are 6,104 bytes for boot, 18,840 for
construction, 27,976 for dashboard, 21,008 for radio and 11,096 for runtime.
The core reserves remain 8,192 and 4,096 bytes. None are physical high-water
measurements. The checks include rejection of 98 modified artifacts.

All seven utility ELF layouts passed with both 153,600-byte framebuffers
and a 98,304-byte reservation. Stock and 280/70 free main SRAM measured
112,920 bytes for BLE, 112,160 for identity and 111,272 for the collector.
The mixed selection left 112,896 bytes. These ELF-only checks establish
neither source-bound UF2 admission nor execution.

A [source inventory regression](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/e12536a40614b36ebfa3fae6ab9e942d5b49a59c/firmware/scripts/test_ble_probe_image.py)
caught three parent-directory names that could omit files. The check now
filters directories inside each watched root only. All 18 probe image tests
passed under a `target` ancestor in normal and optimized Python. All 188 Python
files passed lint, format and strict Mypy. The target capture suite skipped
one Windows alias test because the temporary directory lacked a distinct
8.3 alias. A fresh dashboard capture after the script change reproduced the
same ELF bytes and passed the practical gate again.

### Open verification issues

Workspace Clippy and both rustdoc scopes still fail. The helper's four
misclassified private modules were corrected in the [checker review](#checker-review).
The CLI and library documentation for the provenance package still have a
Cargo filename collision. Some release checks return two possible library
artifacts and require unambiguous attribution.

The [upstream PNG change](https://github.com/image-rs/image-png/pull/710)
removes the unused direct `miniz_oxide` dependency. The released 0.18.1
manifest retains it. The merged revision also includes unrelated decoder
changes since the release, including palette admission. No unreleased
parser or older compression backend was substituted to silence Clippy.
These gaps block release. No lint exception or threshold adjustment was made.

## Cross-platform image admission

[Hosted run 52215122802](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/actions/runs/52215122802)
rejected the CPU280 dashboard without BLE. A clean Linux build at `557cdbc1`
reproduced the `dcdd` formatter tuple. Review of 76 functions in 19 files
matched instructions after resolving relocated constants and call destinations.
For `b/h/t/u`, the respective (body, frame) byte pairs remain (38, 0),
(288, 32), (272, 32) and (16, 0). The additional reviewed local tuples
are `dcdd` and `dddd`. Ordinary BLE `pppp` requires paired build evidence.
BLE `prpp` still requires a benchmark. The observed batch has a 220-byte
body and a 48-byte frame. Its presence must agree with the captured
`target-bench` feature independently of transport.

The checker previously requested a top-level feature list absent from all
2,560 planned dashboard release jobs. Two original records reproduced the
failure. The new reader checks the versioned command shape, environment,
feature catalogue and variant. Both the 2,560 job records and 80 retained
capture recipes decoded. This exercise checked metadata only. The producer's
effective features can differ from the normalized Studio recipe, for example
through the legacy backend selection or a benchmark flag.

The first fix still accepted a benchmark symbol redirected to an undefined,
metadata or data section when the test paired the altered ELF with a new hash.
The revised checker combines the [Arm Thumb entry rule](https://github.com/ARM-software/abi-aa/blob/main/aaelf32/aaelf32.rst#symbol-values)
with [ELF section flags](https://refspecs.linuxfoundation.org/elf/gabi4+/ch4.sheader.html)
and [load mappings](https://refspecs.linuxfoundation.org/elf/gabi4+/ch5.pheader.html).
Requiring one read/execute flash mapping is specific to these images.
The 29 comparison files used reconstructed source and feature pairings. Nine
retained captures used their actual sidecars. All 38 inputs passed the
practical check. All 1,228 raw symbol mutations failed, including the six
previously accepted section changes. Separate tests rejected 912 formatter
mutations, 50 benchmark marker faults and 38 backend or benchmark mismatches.
Configuration remained 5,048 B and the boot bound 6,104 B. This evidence
covers named paths and does not establish a physical stack high-water mark.

## Shared code and linked image recheck

The 28 December follow-up through `16dc7c57` preserved both framebuffers,
the capture journal and the display transfer thresholds. An intermediate
motion calculation changed one of the then-current splash images. The original fingerprints
detected it. After correcting the order of operations, 40,086 Windows RGB565
frames matched the old renderer byte for byte. The comparison covered every
procedural theme in that revision, both geometries and every millisecond of
one cycle, plus loop, still, endpoint, custom, status and dashboard cases.
The [current startup gallery](../configurator/startup-gallery.md) covers the later five-theme redesign.
Real panel timing and scanout remain unmeasured.

- The ELM session now encodes before committing its serial, checks its
  initialized payload spans and retires the fourth pending reply. Tests
  distinguish 1,024 from 1,025 transaction bytes and check early and stale
  completions. All 256 byte classifications were exercised. The poller
  retains its fixed capacities, round-robin ordering and deadline contract.
- The [shared decoder](../../crates/dashboard-core/src/diagnostics/obd.rs)
  and synthetic BLE width selection admit the same seven PIDs. Before
  and after, 2,304 PID/length combinations agreed with the independent
  test table. The host checks exercise all 65,536 voltage words and every
  temperature byte. A replacement transport epoch stages empty capability
  pages before discarding old evidence. No new vehicle commands were enabled.
- Both display history readers preserve missing timestamps, gaps, overwrite
  counts and the distinction between absent and zero observations. The tests
  cover counter reversal, half-range ambiguity and saturation. Completion
  rates retain their original conversion and rounding order. Clippy still
  reports precision and conversion diagnostics on those four casts.
- Each of debug, release and no-default core runs on the explicit Windows
  host passed 317 native tests, 312 positive doctests and 12 negative cases.
  The two host outline selections passed 917 each and all 152 benchmark
  smoke workloads ran. The source scan counted 24,896 items in 773 files
  without structural gaps. The scoped snippet checks cover 58 session and
  decoder examples, 24 ELM and polling examples, 47 display timing examples
  and 56 startup and damage examples. Whole-crate coverage remains blocked.
  All 188 Python files passed Ruff lint, format and strict Mypy. The five
  focused firmware suites passed 105 tests each normally and with `-O`.

The shared snapshot wrapper can move between crates. Both reviewed placements
use the same 10-byte Thumb body with a zero-byte local frame, loading the
same field and tail-branching to the matching state snapshot (2,174 code
bytes, 4,208 frame bytes). Check the actual branch against its destination
using [LLVM's Thumb branch encoding](https://github.com/llvm/llvm-project/blob/main/llvm/lib/Target/ARM/MCTargetDesc/ARMAsmBackend.cpp#L471-L499).
An application-owned wrapper must match the publisher's crate ID. Longan
also emitted the reviewed `pppd` primitive tuple. All 35 comparison controls
passed with reconstructed pairings and all 514 targeted ELF mutations failed.
An intermediate Longan link used eight extra bytes in the acquisition poll.
Keeping fault and recovery work out of that frame restored the 28,112 B
constructor bound, leaving 560 B beyond the 4 KiB reserve.

The fresh BLE dashboard capture with the explicit 280/70 profile, frame
and TE tracing passed the practical gate. ELF SHA-256
`7a532ad4a9a5cc49a32d461a1adeccbb95708f3bbb7c40577c116c78fa469515`.
Static RAM 457,624 B, headroom 66,664 B. Named bounds in bytes were
6,104 boot, 18,840 construction, 11,096 runtime, 27,864 dashboard and
21,008 radio. The artifact tests rejected 98 modifications. No physical
validation, firmware transfer or ECU interaction was performed.

### Linux release follow-up

[Run 52222437393](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/actions/runs/52222437393)
passed the previously failing CPU280 profile and rejected Longan with
`pcpd`. The latter reproduced from the Git archive at the hosted path.
A second checkout emitted `drdd` in ordinary BLE. Pinned LLVM comparisons
matched the four formatter bodies and the snapshot implementation for
all 15 Linux links after resolving addresses. Each passed the practical
check with offline source and feature pairings. Their boot bound stayed
at 6,104 B. Comparing every formatter combination across the four profiles
changed two of 1,024 decisions, precisely those observed cases. The tests
also rejected 720 formatter mutations, 42 benchmark faults and 30 profile
mismatches. All 58 stack tests passed under normal and optimized Python.
Replaying the retained 280/70 dashboard with its original sidecar reproduced
the entire admission record. No firmware or memory limit changed.

At `584e153c`, 28 of 31 Windows prerequisites passed. The executed jobs
reported 6,643 distinct Clippy locations and 825 missing example locations
after grouping repeated diagnostics by package, message, lint and source spans.
These counts cover executed configurations only. The remaining 49,485 jobs
were unverified. No exception was granted.

## Checker review

The [Windows check at f2dd4600](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/actions/runs/52223737421/job/161495422715)
failed the formatting mutation as well as the three workspace prerequisites.
The malformed example still returned status 1. Rustfmt emitted ANSI escapes
before both diff markers, leaving no lines starting with a literal sign.
With `cargo fmt --all -- --check --color never` all eight terminal variations
produced the exact expected two-line diff and control/mutation/restored exits
0/1/0. Nine negative cases still failed, including an extra unrelated change.
The ordinary workspace formatting commands are unchanged.

A [glob import](https://doc.rust-lang.org/reference/items/use-declarations.html#glob-imports)
exports eligible members through the public route. The previous checker
also required doctests on the private source module, conflicting with
[`private_doc_tests`](https://doc.rust-lang.org/nightly/rustdoc/lints.html#private_doc_tests).
Comparing 2,098 expanded records across configuration, configuration tools
and helper protocol retained all definitions and changed visibility on
exactly seven private modules. All seven public import routes compiled and
the private paths failed with E0603. Named aliases, nested modules, trait
methods, transitive and cyclic re-exports retain their checks. All 78 malformed
glob flags failed. The native helper protocol report now passes with 889
items, 70 linked scenarios and 186 executed, formatted and linted examples.

The generated fallible entry point previously triggered
`clippy::absolute_paths` in its own signature. A trial trait import made an
otherwise missing bound compile. The revised wrapper imports the formatting
module under a deterministic name derived from the snippet and checked
against its tokens. The missing trait and missing external macro import
regressions fail with E0405 and E0433, respectively. A real absolute path
still fails at the original expression. Rustdoc execution is still required.

[Commit 49dfa2d8](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/commit/49dfa2d846eb063f49c66e16cc9882a015cad977)
isolates the independently reviewed checker and regression changes.
The previous trusted revision detects this change. Its result is separate
from subsequent checks against the reviewed implementation. No policy,
threshold, exclusions or workflow changed.

## Sample and probe compatibility

The Windows check at `3cdd09e9` exposed an error specific to building the
whole workspace. The compiler could not infer the element type of two empty
arrays in capture assertions. Both tests now check the remaining slice
directly. The joined all-target check passed locally. The separate
[restricted-provider check](rust-documentation.md#rendered-documentation-and-executable-examples)
keeps the original source-line requirement. The compiler resolves the
external trait declaration from the workspace for this one negative case.

### State and display

- [Sample admission](../vehicle/sample-quality.md) checks receipt, sequence
  and status together. An impossible valid record cannot authorize a warning.
  A missing prepared widget slot leaves the surface untouched. Tests
  reproduced the previous panic and compared 32 complete software frames
  and 25,000 layouts. All 229 probe gallery images matched byte for byte.
- The [acquisition path](../performance/acquisition-handoff.md) retains
  signed zeros and rejects invalid ring cursors before mutation. The replay
  matched 22,608,154 bytes across all 891 durations from 10 to 900 seconds
  and 12,000 sample updates. The previous Windows build chose the earlier
  bound on zero ties. [Rust permits either sign](https://doc.rust-lang.org/std/primitive.f32.html#method.max)
  for tied zeros, so replay now explicitly chooses the earlier bits.
- The [warning log](../performance/logging.md) preserves the complete
  exhaustion message. A clipped input that also exhausts the observation
  count contributes only one loss. [Frame validation](../performance/frame-traces.md)
  rejects two consumptions backed by only one event. Both input regressions
  failed before the repair.
- A [journal backup](../vehicle/ble-probe-captures.md#offline-journal-images)
  can be checked without a flash device. The real read-only implementation
  lets the storage examples run without a substitute for the API under test.
  All 68 storage, UI and USB examples passed execution, strict compilation,
  formatting and source-level usage checks. The eleven host suites passed
  104 tests in each profile. The journal replay matched 28,825 records.
  No physical persistence, interruption timing or RF behavior was tested.

### Timing and memory

The dashboard uses instrumented [DWT](https://arm-software.github.io/CMSIS_6/latest/Core/structDWT__Type.html)
segments. Probe work measures the duration of individual
[future polls](https://doc.rust-lang.org/std/future/trait.Future.html#tymethod.poll).
A suspended task adds no work until its next poll. Missing intervals never
become idle in the checked paths. The original narrow `utilization` helper
still returns zero when expected cycles are below one. Both routes check
memory usage in bytes before display rounding.

The core now directly uses [num-traits 0.2.19](https://docs.rs/num-traits/0.2.19/src/num_traits/cast.rs.html)
with default features disabled. The root, firmware, host and configurator
locks each gained this one edge to an existing package. Its unsigned
conversion rounds directly to binary32. A test distinguishes it from
rounding first to binary64. All 626,110 numeric and formatting observations
and 173,173 brightness replay lines matched. The
[PWM divider](https://www.raspberrypi.com/documentation/pico-sdk/hardware.html#hardware_pwm)
still uses the configured system clock and 10,000 ticks per period.

An initial benchmark comparison refused different host lockfiles. The new
pair used identical final dependency inputs and workload code on Windows.
The full-ring trend scan missed the 20% acquisition batch budget at +33.8%.
Limiting the scan to possible contributors retained physical summation order.
Each cursor position and both time boundaries were checked against a
separate full scan. With 30 samples per case, the final medians in ns were
546.04 to 555.79 for the batch, 166.39 to 160.38 for a typed update and
107.65 to 107.74 for a watch copy. These are host observations. A separate
40-pair histogram replay measured approximately 9% faster recording and
9% slower summaries, an additional 8 ns per summary on that host.

The [intermediate dashboard build](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/actions/runs/52238676359/job/161542876124)
failed the formatter identity check. Disassembly traced the extra 290-byte
formatter to the string-slice panic path in the bounded logger. Using
[`split_at_checked`](https://doc.rust-lang.org/std/primitive.str.html#method.split_at_checked)
preserves sticky errors and removes the extra formatter. The existing
image checks and ceilings are unchanged. The high inlining threshold
specified by the separate utility builder must stay scoped to those
binaries. Applying it to the dashboard overflowed flash in a local
experiment. No such flag is set in the dashboard recipe.

The subsequent practical BLE 280/70 dashboard capture with frame and TE
tracing produced ELF SHA-256
`bdb48f52cdf8d0476d832ad21bbc37f007e2db84f3624ecc049cc0f1ea05968a`.
It passed with 457,624 B static and 66,664 B headroom. Named bounds in
bytes were 6,104 boot, 18,960 construction, 11,192 runtime, 27,888 dashboard
and 21,008 radio. The tests rejected all 98 modified artifacts. These
are linked estimates. Physical high-water, power and timing remain open.

On the same Rust sources the native all-feature core passed 370 tests,
778 executable examples and 12 intentional compile failures per profile
in debug and release. Both host outline modes passed 919 each. Full
workspace Clippy and public and private rustdoc still fail. The evidence
above does not authorize a flash or qualify any live ECU channel.

## Linux benchmark identity

[Job 161545491055](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/actions/runs/52239498558/job/161545491055)
rejected the `drdd` formatter placement in a BLE benchmark. Two Linux
cross-links from the committed `a0b1641b` archive reproduced it, one at the
runner's source and output paths. Their ELF hashes start with `51adb166d90a`
and `96da68aba492`. The native Windows build selected `prpp`. In `drdd`
the configuration crate supplies the Boolean, u16 and unit formatters,
and Trouble supplies u8. Normalized Thumb instructions, direct callees,
literals and frame sizes matched by formatter across fourteen links. The
eight benchmark builds retained the same 220-byte batch and 48-byte frame.

The [stack check](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/e12536a40614b36ebfa3fae6ab9e942d5b49a59c/firmware/scripts/check_stack_budget.py) continues
to reject an unpaired `drdd` benchmark. A captured feature list alone is
insufficient. The separate Boolean must be true or the validated matrix
arguments and variant must select the benchmark. The batch symbol must
match the unique snapshot publisher's Pico crate identity. All previous
owner sets, size checks and reserves remain in place.

Comparing 3,072 owner substitutions per revision changed three results,
each a paired `drdd` benchmark. The two reproductions rejected 248 altered
cases in total, including missing Boolean evidence and mismatched publisher
identities. Independent replays checked the actual matrix job and a
matching capture recipe. The two images retained a 5,048 B configuration
sum and 6,104 B boot bound. These local comparisons do not establish the
identity of a hosted artifact.

At `a0b1641b` the native verifier passed 28 of 31 prerequisites. The
executed checks reported 3,516 distinct Clippy diagnostics and 502
missing example locations. The remaining 49,485 jobs were unverified.
The source inventory found no structural gaps among 25,077 items in 773
files. This inventory does not establish example coverage or correctness.

## Paired radio evidence

The [Linux benchmark failure](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/actions/runs/52266630258/job/161633139575)
at `f1befa9f` exposed a mismatch in the local reproduction. The earlier
cross-build used the BLE utility's filtered logging. The dashboard inherits
`DEFMT_LOG=debug` from [its Cargo configuration](../../firmware/.cargo/config.toml).
Both revisions reproduced the rejection with dashboard settings. Replaying
`e9c4d21d` and `f1befa9f` under matching settings preserved the normalized
radio task and RX instruction sequences. Windows and Linux debug links
also matched after resolving relocated constants, including 282 and 245
calls and tail transfers. The hosted ELF itself was unavailable.

The paired `drdc` placement can occur in an ordinary BLE image or a
benchmark. The checker validates the actual batch and workload, linked
publisher, four primitive formatter owners, transport, metadata and source
recipe together. Each length/frame pair below is in bytes. Section sizes
are ordinary then benchmark.

| Logging | Join poll | RX | Radio bound | `.defmt` sizes | Selected log records |
| --- | ---: | ---: | ---: | ---: | ---: |
| Filtered reproduction | 15,428 / 3,488 | 14,452 / 880 | 21,024 | 262 / 269 | 70 |
| Dashboard debug | 15,812 / 3,480 | 14,796 / 928 | 21,008 | 349 / 355 | 140 |

For these paired radio layouts, the [gate](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/e12536a40614b36ebfa3fae6ab9e942d5b49a59c/firmware/scripts/check_stack_budget.py)
requires the exact SHA-256 of the radio debug, info and warning symbol names
**and their numeric slots**. It sorts by numeric slot, hashes ASCII
`slot:name` lines joined by LF with no trailing newline, and checks the
section base, size and benchmark identity. Hashing names alone missed 16
altered layouts. The revised check rejected them and kept all 55 historical
control outcomes. Four real cross-links rejected all 60 mismatched frame
combinations. The independent replays also rejected 158 alterations each
in the ordinary and benchmark sets, plus 468 individual report and profile
mutations. These suites overlap. The original boot, core and interrupt
reserves apply to both profiles. All 14 dashboard jobs passed in the
[hosted recheck at eb7f5ef8](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/actions/runs/52270361925).
The whole workflow failed, including the Studio fixture described below.

## Studio and helper integration

The [Windows and Linux helper checks](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/actions/runs/52270361925)
exercised the portable paths separately. Additional local checks covered
the following boundaries.

1. Helper job admission retains the activity permit through worker failure
   publication. The owner protects cancellation and the process signal in
   one critical section. Cancelling before the next stage starts now skips
   pending stages. Tests cover three Build and five Flash gaps, including
   previously transferred and verified bytes. A missed join cannot manufacture
   closure. A genuine command error retains its failure category.
2. Malformed project uploads, reserved-source changes, repeated reservation
   close, conflicting phase histories, poisoned state, unsupported descriptor
   selectors and incompatible board estimates fail closed. Pending files
   convey no success. The [helper contract](../configurator/flashing-design.md)
   describes the journal and HTTP limits. A local Windows loopback check
   exercised authentication, overlapping jobs, version checks, cancellation,
   final event drainage and unsupported content types without scanning devices.
3. Two event pages from a sealed job must carry the same complete summary.
   The original paging fixture changed a stage time with the page cursor.
   The corrected [test](../../configurator/tests/helper_client.rs) splits
   one producer snapshot, rejects an altered page and then drains the valid
   remainder. A changed output-loss counter is independently rejected.
4. Typed JSON comparison rejects nonfinite floats before serialization.
   All 424 finite comparison observations matched, including invalid drafts.
   The repair avoids a second full typed decode. The measured Windows
   medians changed by +3.36% for default and +0.42% for stressed inputs,
   with concurrent load and a moving control. No browser timing claim follows.
   A reordered widget retains the accepted index for a removed band.
5. The shared clock lookup returns all eight original profiles. Existing
   Rust imports remain available for the reorganized display, BLE, capture,
   timing and Studio modules. Inline re-exports retain their documentation.
   Canonical paths and debug symbol spellings can change. Explicit imports
   avoid ambiguity from additional module names. The acquisition owner keeps
   its original linked identity. Existing captures and historical benchmark
   records retain their original source paths.

### Recheck at 4a3e995d

The selected Windows checks below are separate from the mandatory full
verifier. The core library and its unchanged callers were tested with
`--locked --target x86_64-pc-windows-msvc`. Native counts include doctest
harness results where applicable.

| Scope | Result |
| --- | --- |
| Core, all features | 1,854 each in debug and release, including 12 compile-fail cases |
| Core, default features off | 1,849 including 12 compile-fail cases |
| Host validation | 925 per outline, plus 152 successful benchmark smoke observations |
| Studio | 1,192 each in debug and release, Wasm check and 12 offline Edge groups passed |
| Native helper | 147 native Windows and 117 portable Linux tests, plus 64 executed doctests and one compile-only USB example per platform |
| Structural documentation inventory | 25,565 items in 779 files, no missing structural contracts |

Three fresh Windows Cortex-M33 release captures passed their named-frame
and image checks and rejected 98 altered artifacts each. Static/free bytes
are 457,624/66,664 for BLE 280/70 and stock BLE benchmark, 451,792/72,496
for stock Longan. Constructor bounds are 18,960/18,960/28,256 B. Longan
retains 416 bytes above the required core 1 reserve. These are software
checks. Physical stack use, timing, power and radio behavior remain unmeasured.

The separate BLE probe, NGM identity and NGM collector builds passed
source, ELF, UF2, lockout and stack checks at stock and 280/70. The three
respective static/free byte counts were 411,368/112,920, 412,128/112,160
and 413,016/111,272. Replaying all six checks matched the emitted reports
and confirmed the 98,304-byte capture reservation in each image.

**Acceptance remains blocked.** Direct Clippy runs on these sources still
reported 33 core locations, 20 Studio diagnostics on each of MSVC and Wasm,
and one helper mixed-visibility diagnostic. They cover separate graphs and
cannot be added to the main verifier's counts. Exposing private ownership
evidence, removing caller fields or silently changing the arity of public
generics would break existing contracts. The editor's infallible default
still has a fallible owner issuer. No lint exception was added.

Other blockers include the independently reproduced Cargo binary/library
[documentation collision](rust-documentation.md#rendered-documentation-and-executable-examples),
generated hidden pin projections in the strict expanded examples, and
incompatible dependency versions. The owning task wrapper occupies 4,104
bytes in the Windows immovable-future fixture. A direct async alternative
used 8,248 bytes against a 4,136-byte cap. The published
[PNG crate](https://docs.rs/crate/png/0.18.1) still brings an older
`miniz_oxide` than the locked `flate2` backend. The
[upstream dependency removal](https://github.com/image-rs/image-png/pull/710)
does not by itself qualify a different decoder. Preserve all original
targets and limits until the unresolved checks have passing receipts.

## Windows Pico library review

The native Windows pass uses the pinned MSVC tools to cross-compile for
`thumbv8m.main-none-eabihf` and Cortex-M33. No runner or board is involved.
The package still exposes `dashboard_pico2::memory`. Its private implementation
module is now named `sram`. The two linker addresses must be four bytes wide
at compile time. The 512 KiB accounting and out-of-range SP rejection remain
unchanged. The DWT probe still preserves the running count, checks progress
over 64 NOPs and publishes availability per core. The HAL crystal tree and
regulator assignments retain their stock instruction sequence.

The flash guard rechecks the context, mapping, permission, hardware and
owner state in the original order. It reads the low halfword of the ROM
device information explicitly. Each write consumes one owner observation.
The encoder bounds the two-byte selector and at most four payload bytes
before I²C. The watchdog uses the same reset mask, barriers and ROM calling
convention. The SPI owner still retains its DMA buffer through completion.
The locked HAL's SPI error enum is empty. A stalled transfer may never return.

On the first stock BLE utility link at `69dd893a`, the sum of emitted non-radio
frames rose to 12,300 B, above the 12,288 B limit. The `f2af0865` change
lets LLVM inline the sector erase path. In the matched stock trial the
48 B erase frame disappeared and the storage poll frame rose from 840 to
848 B. The non-radio sum fell to 12,260 B and the aggregate to 17,828 B.
The [inline attribute](https://doc.rust-lang.org/reference/attributes/codegen.html#the-inline-attribute)
is a hint. Recheck each linked image. No frame ceiling or reserve changed.
In the initial stock dashboard comparison the encoder poll frame grew from
104 to 112 B. Its task storage remained 336 B. None of these static sizes
measure physical stack high-water or execution time.

The [example checker](rust-documentation.md#rendered-documentation-and-executable-examples)
now resolves the direct Cargo edge in the presence of multiple transitive
versions. Windows tests cover the feature off and on with a renamed
dependency, explicit `rlib` targets, missing or duplicate artifacts and
non-boolean receipts. The prior check rejected both valid feature states.
The previous trusted revision also rejected the checker edit as intended.
Independent review covered 50 graph selections and 28 malformed receipts.
The checker and tests were committed separately in `d1d4218e`.

In the shared Pico library, the selected stock Clippy check went from
170 diagnostics to eight. Seven concern the versions of `embassy-hal-internal`,
`embedded-hal`, `embedded-io`, `embedded-io-async`, `nb`, `rand_core` and
`syn`. For example, [Embassy RP 0.10.0](https://github.com/embassy-rs/embassy/blob/embassy-rp-v0.10.0/embassy-rp/Cargo.toml)
directly requires both HAL generations and both random-number traits.
The eighth diagnostic is `missing_asserts_for_indexing` in the generated
`defmt::Format` implementation of the flash error. The pinned expansion
guards the module-name prefix with a length test. No logging format change
or lint exception was made. The compiler can still stop before checking the
binaries. The stock ARM example check compiled all 43 snippets under
Clippy and still reported 21 private functions without matched test
receipts. Hardware-only behavior remains unverified. No Linux or hosted
CI rerun is included in this Windows follow-up.

## Windows root and image recheck

The 28 December follow-up used native Windows MSVC and the pinned cross
targets. It included no Linux, hosted CI, USB, BLE or vehicle execution.
The earlier sections record their own revisions. Publication to `master`
does not establish release acceptance.

### Rust caller changes

- `dashboard_core::measurements` defines the acquisition types.
  `dashboard_core::acquisition` remains an inline re-export. This adds a
  public name and changes Rust symbol paths. Prefer explicit imports.
  [Snapshot edits](../performance/acquisition-handoff.md) retire the copied
  publication revision before mutable access. Original producer state,
  reset acknowledgments and alarm identity remain separate.
- `ButtonEdges::gesture` is `None`, `Short` or `Hold` in the `Gesture` enum.
  A delayed release can still accompany a hold. `ControlEffects` groups
  `page` and `view` under `navigation`, and `units` and `fps` under
  `preferences`. `Attention` distinguishes snoozed from enabled.
  Use `WarningPage::rules()` and `colors()` for the displayed selection.
- `BufferId::First` and `Second` replace `A` and `B` at indices 0 and 1.
  `TimerSource::Tick` and `System` distinguish clock sources without
  bypassing run-state or frequency checks. Grouped widget inputs and named
  callback types change some Rust signatures. Callers with explicit generic
  arguments may need to supply or infer additional types. The widget
  comparison matched 378 rendered frames.
- [Probe accessors](../vehicle/ble-probe-captures.md#offline-journal-images)
  keep the raw buffers and prompt sequencing separate. The [editor](../configurator/editor-state.md)
  now propagates identity exhaustion. The [helper](../configurator/flashing-design.md#job-and-device-boundaries)
  exposes upload responses by shared reference. These are source changes for
  Rust callers. They do not require a project, capture or JSON migration.

### Results and remaining checks

The pinned [PNG change](../configurator/startup.md) removes the redundant
compression dependency and rejects incomplete RGB palette entries. The old
decoder panicked on Windows and trapped in Wasm. In a 276-input replay, 264
successful conversions matched byte for byte, 11 earlier rejections remained
rejections and the malformed palette returned `Decode`. The two host-facing
lockfiles now bind the exact Git revision. No firmware dependency change
was needed. Preview frame export also reports missing, empty and unusable
destination paths and accepts native OS strings.

| Windows check | Observed result |
| --- | --- |
| Root strict Clippy | Cleared 34 original keys and 931 additional all-target locations. Default dev and all-feature dev/release passed. Core also passed without defaults. |
| Root tests with all features | 2,744 native and rustdoc harness passes, including negative examples. The joined graph exposed an ambiguous empty-slice assertion in the collection example. |
| Core | 1,905 in all-feature release and 1,900 without defaults. Wasm all-feature check passed. |
| Host validation | 925 passes per outline and 152 benchmark smoke cases. |
| Studio | 474 native and 767 doctest results including three compile-fail checks. Wasm normal and browser-test builds passed. All 12 isolated Edge groups passed again after the restore fix. Owner exhaustion was tested natively, without forcing a browser counter overflow. |
| Studio examples | The strict expanded pass checked 766 examples. Their compiled and displayed hashes matched after adding the separately tested descriptor construction rejection. |
| Windows helper | All-target Clippy and 150 tests passed per profile. All 68 examples passed strict Clippy, with 66 executed and two USB examples compile-only. |
| Documentation | Source inventory after comment review counted 25,729 items in 780 files, with no missing structural contracts. This does not prove executable coverage. |
| Python | All 188 files passed Ruff lint, format and strict Mypy. Per interpreter mode, 132 focused tests passed and one distinct short-path case skipped. |
| Formatting | Pinned rustfmt passed all five workspaces. |

At this checkpoint, strict checks still failed outside the root workspace. The host graph contained
two `bitflags` versions. Studio reports `convert_case`, `syn`, `thiserror`
and `thiserror-impl` duplicates on native and Wasm. At this point the seven Pico library
duplicates and the generated indexing diagnostic described above remained.
See the [later Windows recheck](#windows-dependency-and-firmware-recheck).
[Cargo resolution](https://doc.rust-lang.org/cargo/reference/resolver.html#semver-incompatibility)
can retain incompatible versions. Do not force them to share a major version.
Earlier failures can prevent diagnostics in downstream targets.

The expanded checker rejects hidden projection methods from
`pin-project-lite` 0.2.17. In an additional Windows fixture with a 4,112-byte
address-sensitive inner task, the current wrapper used 4,128 bytes. Two
async alternatives used 8,272 and 8,296 bytes and dropped the inner task
earlier on completion. Neither is an equivalent replacement. The helper
still has six example gaps for the privately issued `FrozenInput` and two
private USB scenarios requiring hardware. Its internal mutation test does
not supply a public constructor. The 21 previous Pico library scenario
gaps remain unverified. No lint exceptions were added.

### Paired image evidence

The [frame exporter](../../firmware/pico2/src/profiling/telemetry_export.rs)
adds two symbols when `frame-trace` is enabled. Disabling it moves some
radio log slots. `te-trace` has an independent purpose. All eight linked
combinations below were checked with the actual radio record names and
offsets. The [macro](https://github.com/knurling-rs/defmt/blob/719491ca3529abd07205165b9b10e4d988552bc2/macros/src/construct.rs)
uses a call-site hash. Only complete reviewed info/error pairs qualify.

| Logging | Mode | Radio records | `.defmt` bytes off / on | Trace info / error slots |
| --- | --- | ---: | --- | --- |
| Debug | Ordinary | 140 | 347 / 349 | 72 / 156 |
| Debug | Benchmark | 140 | 353 / 355 | 78 / 162 |
| Filtered | Ordinary | 70 | 260 / 262 | 14 / 85 |
| Filtered | Benchmark | 70 | 267 / 269 | 21 / 92 |

The paired `prpp` benchmark with the new snapshot owner has a 3,776-byte
workload body and 656-byte frame. Its extra checked-add branch did not
increase the frame. The older `prpp` and the paired `prpc` and `drdc`
shapes still require 3,736/656. The batch remains 220/48. Unpaired
placements also require matching radio and frame reports, while historically
different function layouts retain their own checks. The eight Windows
controls rejected 336 mutations and 24 raw changes to frame sizes. Replay
of 26 archived controls preserved all 23 positives and the same three
historical rejections. An ELF check cannot resolve every indirect call.

Four dashboard captures repeated at `62b490c2` matched all 676 source inputs
and five generated files per archive and rejected 98 altered artifacts each.

| Build | Static / headroom B | Core 1 constructor / runtime B | Dashboard / radio B |
| --- | --- | --- | --- |
| Stock simple outline | 401,656 / 122,632 | 19,072 / 11,304 | 26,200 / absent |
| Traced BLE 280/70 | 457,624 / 66,664 | 19,072 / 11,304 | 27,856 / 21,008 |
| Traced Longan stock | 451,792 / 72,496 | 28,256 / 12,920 | 28,880 / absent |
| Traced BLE benchmark stock | 457,624 / 66,664 | 19,072 / 11,304 | 27,928 / 21,008 |

The boot bound remained 6,104 bytes. The stock and BLE constructor and
runtime bounds rose 112 bytes. Longan still has 416 bytes above the
required 4 KiB core 1 reserve. The 8 KiB core 0 reserve is unchanged.

| Utility, stock and 280/70 | Static / headroom B | Nonradio / total frame sums B |
| --- | --- | --- |
| BLE probe | 411,360 / 112,928 | 12,260 / 17,828 |
| NGM identity | 412,120 / 112,168 | 11,460 / 18,516 |
| NGM collector | 413,008 / 111,280 | 11,972 / 20,164 |

All six utility builds passed source, ELF, UF2, lockout and 98,304-byte
capture-reservation checks. The standard probe has only 28 bytes under the
12,288-byte nonradio sum ceiling. The collector has 316 bytes under both
that ceiling and the 20,480-byte total. These are software checks of
emitted frames. Physical stack use, timing and flash behavior were not measured.

### Test and benchmark documentation

The Windows verifier at `f685e25d` passed 31 prerequisites, 76 verifier
tests, 111 control receipts and the ABI fixture. The complete matrix
then exposed a second problem. Release checks emitted two candidate
libraries, and reusing a metadata path across output directories caused
a Serde crate identity collision. A matching filename could still hide
different file contents. A separate typed fixture reproduced an incompatible
trait implementation when tests and rustdoc used different panic strategies.

The [selector check](rust-documentation.md#rendered-documentation-and-executable-examples)
now binds each supplemental check to the rustdoc directory and profile.
It preserves the all-target check and the original executable test commands.
The matrix records the graph and metadata probes next to its raw logs in
`extern-<index>.json`. A focused replay passed all 20 resolver jobs including
the seven failed or blocked jobs. Another 16-job replay covered host and
Studio benchmarks. Independent checks rejected 26 altered receipts and
seven invalid generator or completion cases. Running the examples audit
without a matching test receipt still cannot establish private scenarios.
These replays do not establish full matrix acceptance.

### Restore boundary and remaining blockers

The [restore regression](../../configurator/src/transactions.rs) reproduced
an invalid selection consuming the last available editor identity. Both
draft and complete-project restores now check the view and widget before
issuing an owner. The last valid restore succeeds, the next fails explicitly
and the recovered editor can still export. The browser reports identity
exhaustion separately from invalid project data and preserves the conflict
barrier. The native regression uses a local issuer at its limit.

The fresh Windows prerequisites also passed at `d1c454b0`. A separate
eight-job downstream run passed the core tests and helper Clippy. It failed
on hidden projection documentation, host Clippy, both Studio targets and
both ARM graphs. The two ARM runs stop at the same library. Successful
source inventory and rustdoc rendering do not clear those failures.

## Windows dependency and firmware recheck

The 28 December follow-up used Windows MSVC and the repository's
`nightly-2026-12-27` pin. The target checks cross-compiled on Windows.
No hosted CI, Linux execution, USB access, vehicle traffic or flashing
was part of this pass. Earlier measurements above refer to their own revisions.

### Changes and regression evidence

- The [reviewed dependency pins](../dependencies/probe-captures-2026-10-19.md#december-windows-dependency-review)
  collapse the host bitflags graph and the duplicate firmware internal HAL.
  Both pins require GitHub on a cold build. The host serialport revision
  is a development version. A locked build still needs the pinned sources.
- [Buffered UART](../../firmware/vendor/embassy-rp/src/uart/buffered_io.rs)
  used to offer the same byte again in one drain after the FIFO refused it
  following a successful prefix. The regression consumed three bytes instead
  of one. The drain now commits the prefix, stops on refusal and leaves the
  queued suffix for a subsequent IRQ. Ring wrap, the 32-byte budget, sticky
  faults, re-pend and wakeup rules are retained. The archive and patched
  source inventory were checked separately.
- [Flash rejection logging](../../firmware/pico2/src/flash_guard.rs)
  uses the [defmt writer](https://defmt.ferrous-systems.com/format) for all
  eleven cases. The decoded names, JEDEC bytes and nested hardware error
  survive. Internal tags can change. Decode logs with the matching ELF.
  The old generated module-path indexing was length guarded.
- [Identity flow](../../firmware/ble-probe/src/identity_flow.rs) now
  shares failure handling for open, send and receive. The session checks
  epoch and time before recording transport failures. Tests cover a stale
  owner, reversed time, exact expiry and partial sends. The SDU drops before
  queue waits. Publication resumes at the acknowledged offset. The standard
  probe remains read-only. INFO and the separately confirmed collection
  retain their previous permissions. No new request or retry was added.
- [Capture CLI](../../host/src/bin/ble_probe_captures.rs) tests selection
  before open, failed enumeration, failed open, the exact LIST command, four
  entries, End, error labels and offline decode. [Helper enumeration](../../studio-helper/src/native/devices.rs)
  now exercises the production iterator and descriptor encoder with synthetic
  fields. The seventeenth candidate rejects the list before field extraction.
  Independent encoding matched 689,148 bytes in 1,944 cases. Two USB examples
  remain compile-only. Neither these checks nor a digest establishes device
  identity or flash capacity.

### Linked image checks

All four dashboard archives matched 676 live inputs and five generated records
each. Each practical check rejected 98 altered artifacts. The two BLE builds
kept all 140 debug radio reports and the same telemetry slots. The locked
[macro source](https://docs.rs/crate/defmt-macros/1.2.0/source/src/construct.rs)
uses the call-site span for disambiguation. The reviewed ID pairs move together.
The ordinary and benchmark IDs may never be interchanged. The filtered
70-report layouts were compiled and checked separately.

The [frame checker](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/e12536a40614b36ebfa3fae6ab9e942d5b49a59c/firmware/scripts/check_stack_budget.py) now checks
the radio bodies even when all four primitive formatters reside in the Pico
binary for the `measurements` snapshot owner. The old branch admitted shortened
Join and RX symbols with regenerated test digests. Tests reproduced 30 incorrect
layout decisions before the fix. On four old/new ELFs the fixed checker rejected
132 mixed or wrong-mode ID combinations, 84 changes to function entries and
frame metadata, and 12 shortened ELF symbols with newly bound fixture digests.
Thirty historical Windows BLE captures retained 27 passes and three existing
rejections. Older `acquisition` snapshots include a different Join body and
retain their original checks.

| Dashboard configuration | Static / headroom B | Constructor / runtime B | Dashboard / radio B |
| --- | ---: | ---: | ---: |
| Stock | 401,656 / 122,632 | 19,072 / 11,304 | 26,200 / absent |
| Traced Longan | 451,792 / 72,496 | 28,256 / 12,920 | 28,880 / absent |
| Traced BLE 280/70 | 457,624 / 66,664 | 19,072 / 11,304 | 27,856 / 21,008 |
| Traced BLE stock target benchmark | 457,624 / 66,664 | 19,072 / 11,304 | 27,928 / 21,008 |

Boot bound was 6,104 bytes for each dashboard. Both 153,600-byte framebuffers
and the 32,768-byte core 1 allocation are retained. Every stock and 280/70
utility passed separate source, ELF, UF2, lockout, discriminator and 98,304-byte
capture reservation checks. The table shows the same results at both clocks.

| Utility | Static / headroom B | Non-radio / total emitted frames B | Largest frame B |
| --- | ---: | ---: | ---: |
| BLE probe | 411,208 / 113,080 | 12,244 / 17,812 | 1,064 |
| NGM identity | 412,040 / 112,248 | 11,444 / 18,844 | 1,056 |
| NGM collector | 412,928 / 111,360 | 11,876 / 19,564 | 1,056 |

Intermediate builds exceeded the limits. Returning the existing Embassy send
future, sharing the archive record decoder and keeping short rendering paths
inline brought the final sums within the unchanged 12,288 and 20,480 byte
limits. The tightest non-radio margin is **44 bytes**. These sums count
emitted frames, including mutually exclusive paths. They cannot establish
physical stack high-water, power or timing. Recheck every new image.

### Windows verification and open gates

- In `host/`, locked all-target Clippy passed for both outlines in dev and
  test profiles, and in release with default features. All 947 tests passed
  per default, default-off and release run, including 14 executable and two
  negative doctests. Both outlines retained all 152 Criterion smoke workloads.
  All 229 BLE gallery images matched byte-for-byte in debug and release.
  No matched throughput or hardware timing claim follows from smoke runs.
- The strict host library and capture binary example checks passed. The
  Windows helper passed 154 tests per profile and all-target Clippy. Its six
  remaining example diagnostics concern `FrozenInput`, privately issued
  through a storage reservation. The tested internal mutation scenario
  cannot supply an external constructor.
- Studio passed 475 native and 767 doctest harness results. Native and Wasm
  Clippy still reject the four duplicate families `convert_case`, `syn`,
  `thiserror` and `thiserror-impl`. The current Leptos configuration, networking
  and proc-macro dependencies require disjoint ranges. Cargo's same-name
  lib/bin rustdoc collision and hidden generated components also remain.
- The Pico library still has six duplicate families, `embedded-hal`,
  `embedded-io`, `embedded-io-async`, `nb`, `rand_core` and `syn`. These
  include simultaneous requirements from the HAL, USB driver and macros.
  Both default ARM jobs stop at the library. A separate binary lint pass
  also found generated defmt indexing and genuinely thread-local radio,
  executor and USB futures. [Embassy's local spawner](https://docs.rs/embassy-executor/0.10.0/embassy_executor/struct.Spawner.html)
  supports such futures. The selected lint remains enforced. Changing thread
  safety declarations without a sound ownership protocol is unacceptable.
- Core documentation still fails on hidden methods generated by
  `pin-project-lite`. The larger, earlier-dropping alternatives described above
  remain unsuitable. The [documentation inventory](rust-documentation.md)
  covered 26,060 items in 787 files with zero missing structural fields.
  Execution and expansion are separate checks. Ruff, formatting and strict
  Mypy passed on 188 Python files. The focused firmware script suites passed
  138 cases in each interpreter mode with one skip because the Windows volume
  lacked a distinct short alias.

Run `cargo run --locked -p dashboard-tools -- verify` from the repository root for full
verification. Release acceptance remains blocked. No exemption, resource
ceiling change or workflow change was introduced in this pass.

## Parallel CI and dependency recheck

30 December 2026. This section supersedes earlier dependency and push-check
instructions. It records Windows tests and cross-builds, without hardware access.

### Where the time went

The [previous master run](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/actions/runs/52334634097)
spent 21,612 seconds in the Windows verification job before cancellation,
including setup. The longest other job lasted 294 seconds. The verifier
reported 4,450 of 49,516 steps. The dashboard alone accounts for
2,560 feature selections × two profiles × nine commands = 46,080.
These are inner commands on the runner. They include independent compiler,
link, rustdoc and expanded-example invocations. Adjacent log timestamps
attribute roughly four hours of the partial run to generated API documentation
and example checks, seven minutes to ordinary doctests and ten minutes to
Clippy. These are elapsed-time estimates, with shared dependencies and
process startup included. They do not measure the cost of individual lints.

### Workflow and proof boundaries

- Pushes and PRs use `dashboard-tools verify --quick`. The six selected jobs cover
  all five formats and shared workspace Clippy. Policy continuity, inventory,
  suppression audit, control tests, compiler probes and the ABI check remain.
  Independent [CI jobs](../../.github/workflows/ci.yml) cover the other native
  and target Clippy selections, documentation, tests, browser, interpreters,
  Miri, drivers, artifact checks and image profiles. A failure in a matrix
  member leaves the other members running. Only superseded PR runs auto-cancel.
- A [published release](https://docs.github.com/en/actions/reference/workflows-and-actions/events-that-trigger-workflows#release)
  or manual dispatch selects all 36 prerequisites. A publish event verifies
  an existing release. Dispatch on the candidate before publishing if
  pre-publication evidence is needed. The workflow never publishes a release.
- [Partitioning](../../crates/dashboard-tools/src/release.rs) schedules 49,549 steps
  exactly once across 128 shards of 384–391 commands, preserving
  native/cross example relationships. The final job checks the exact file set,
  commit, attempt, plan and toolchain, rereads result records and compressed
  original example reports, then runs the final Markdown harness. Rerun all
  jobs together following a failed attempt. Runner concurrency, queue time
  and [hosted job limits](https://docs.github.com/en/actions/reference/limits)
  still apply. The plan was checked locally, including 101 archived job
  results and 16 receipt tests. A partial Markdown corpus was rejected.
  No complete distributed release run is claimed.
- The [lint policy](../../LINT_POLICY.md) keeps the current owner-approved
  Clippy selection. The site registry covers 52 dashboard, 40 probe and
  383 browser sites. In a separate Wasm replay without those browser
  expectations, all 1,120 diagnostics mapped to reviewed sites, including
  830 generated HTML paths. Multiple generated tokens can share one source
  expression. Compiler enforcement and the source guard remain separate.
  Firmware review covered the actual executor contexts, hardware ownership,
  fixed resources and logging enabled, disabled and filtered by module.
- A policy-changing push is expected to fail the preceding-revision check.
  Review the protected changes separately. Keep the check active on the
  next revision and verify that it accepts the unchanged controls.

### Windows results and limitations

[Dependency review](../dependencies/upgrade-2026-12-30.md) covers the active
locks, historical vendor locks, CLI tools and Python. The source visitor now
recognizes restricted trait syntax preserved as opaque tokens by Syn 3.
The helper tests exercise the same observer as the five snapshot examples,
including source tampering. Browser conversion checks bound input before
copying and propagate serialization failures. Late worker callbacks require
the current import token, even when the editor stamp is unchanged.

- Native all-feature root 2,747 passes, host 949 in each outline and 152
  benchmark smokes, Studio 1,243, helper 154 plus 73 doctests. Strict Clippy
  passed on the checked native paths and both Wasm feature selections.
  All twelve optimized browser groups passed in Edge at 1440×1000 and
  760×1000. Ruff, formatting and strict Mypy passed for 190 Python files
  on Windows 3.11 and 3.15. One short-path test skipped without an 8.3 alias.
- The [dashboard runtime](../../firmware/pico2/src/runtime.rs) separates
  setup, presentation, handoff and completion from the local task loop.
  The checker accounts for outlined frames, formatter placement, separate
  synchronization owners and exact logging records. All 14 normal dashboard
  release selections passed Windows image and RAM lockout checks alongside
  1,706 rejection cases. The smallest measured static headroom was 66,632
  bytes against 65,536 required. The traced wired constructor had 384 bytes
  above its required reserve. These checks used shared compilation outputs
  and a reviewed checker update. They do not authorize a flash.
- The six stock/280 utility ELFs and the standard probe with collector features
  all passed layout checks including the reserved 98,304 bytes. Non-radio
  frame totals for standard, identity, collector and mixed standard were
  12,076, 11,284, 11,716 and 12,196 bytes respectively, against 12,288.
  These are linked frame sums. Physical stack use and actual capture survival
  on the device require separate evidence.
- **Release remains blocked.** One debug BLE ELF measured 36,513,976 bytes
  against a 33,554,432-byte input bound. Removing debug data in an exploratory
  copy still left ambiguous function symbols. Neither the reader nor profile
  was relaxed. Same-name Cargo documentation collisions remain visible,
  including the configurator binary on Wasm. Hidden projection methods,
  expanded examples and private execution receipts still need full release
  verification. Ordinary CI cannot certify all feature combinations.

### Hosted follow-up

The [transition push](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/actions/runs/52650733930)
rejected changes to the previous controls as expected. The
[next run](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/actions/runs/52651652496)
accepted the unchanged policy and skipped the two release jobs. It passed
31 jobs and exposed nine unreviewed [linker placements](../performance/memory-layout.md#split-dashboard-formatter-evidence)
and a retained [vendor dependency problem](../dependencies/p256-security-2026-11-02.md#shared-coordinate-encoding).

The [UART compiler fixtures](../../crates/dashboard-tools/src/contracts/uart.rs)
now provide a documented, compile-only entry and the nightly feature gates.
Two positive controls cover construction and conversion. Six negative cases
must fail solely for their intended lifetime, Send or Sync violation.
The updated shared packet encoder passed 338 and 355 Windows tests in the
two security configurations. Discovery-only passed 277 and its incompatible
feature combination was rejected. Three updated Windows BLE dashboard links
passed the practical checks and 952 negative controls. The source visitor
reported 26,400 items in 792 files and zero uncovered structural contracts.
The full release matrix and hardware checks remain separate.

### Normal push checks and documentation follow-up

The [layout and lifetime fixes](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/actions/runs/52654457629)
and the [lint grouping change](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/actions/runs/52663907526)
each passed all 41 normal jobs. The two release jobs stayed idle. Group labels
left the parsed settings in all five manifests and the 49,516-job plan unchanged.

The [artwork repair and link update](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/commit/a4bb345a1152800d8d5a8703ab4b214fc3d45a2f)
changed two reviewed source files covering 22 existing expectation IDs. Review
and unsuppressed replay covered the updated Leptos expansion and the NGM task
owners. No expectation was added. The [transition run](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/actions/runs/52666807292)
passed 40 jobs and flagged the changed policy hashes against the previous base.
The structural check at that revision covered 26,402 items across 792 files
with no uncovered items. It checks structure, leaving semantic review to readers.

### Targeted policy comparison, 31 December 2026

The [first transition](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/actions/runs/52876642669)
recorded 41 passes, two skipped release jobs and two failures. The previous
workflow check rejected the workflow edit. The separate logging check
mistook two words in adjacent radio documentation lines for a Rust import.
The [logging correction](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/commit/f51777f6985a6bdbe86164301d3eb4e0e0dc9bc1)
uses the shared lexer and preserves the RTT graph and source checks.
The [second transition](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/actions/runs/52877767168)
passed 42 jobs, including the logging contract, and skipped the two release
jobs. The preceding verifier rejected the four changed control files as
designed. The independent Windows push check against that revision then
accepted the documentation changes and ran all six selected checks.

The [comparison tests](../../crates/dashboard-tools/src/policy/tests/continuity.rs)
exercise control additions, deletions and edits alongside ordinary tool changes.
The [owner tests](../../crates/dashboard-tools/src/suppressions/registry/continuity/tests.rs)
replay all 475 sites and reject changed scopes, moved declarations, altered
reasons and stale hashes. In the NGM change, ten refreshed hashes covered
one file. The ten existing annotations retained their scopes. Keep the
[transition checks](host-tools.md#what-requires-independent-review) separate
from hardware qualification and complete release verification.
