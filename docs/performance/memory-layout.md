# Linked RAM boundaries and sampled stack depth

The [20 October diagnostics re-audit](../validation/diagnostics-reaudit-2026-10-20.md)
records measurement semantics and the images checked on that date. Dated tables below
remain evidence for their exact earlier artifacts. See the [December migration
measurements](../validation/strict-nightly-2026-12-27.md#sample-and-probe-compatibility)
for the current diagnostic changes and the difference between linked bounds
and stack-pointer observations. The [earlier Windows source-bound checks](../validation/strict-nightly-2026-12-27.md#linked-image-checks)
include the four dashboard configurations and the six stock and 280/70
utility images. All figures below remain specific to the indicated images.

The [NGM OPEN follow-up](../validation/ngm-open-2026-12-30.md#linked-images-and-shared-driver-checks)
records new linked utility and dashboard measurements after the shared
receive-credit change. The smallest utility margin was 72 bytes under the
non-radio frame sum. This is separate from runtime stack reserve.

## Split dashboard formatter evidence

The [December checks](../validation/strict-nightly-2026-12-27.md#parallel-ci-and-dependency-recheck)
include the task split, two sync versions and the linked logging layout.
LLVM can retain one copy of each primitive Debug formatter under a different
crate identity. [Hosted measurements](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/actions/runs/52651652496)
confirmed nine rejected builds with matching branch destinations by role,
widths, frames and normalized code. Four tags in `b/h/t/u` order identify
the selected bool, u8, u16 and unit copies.

The extra `dddc` layout requires three dashboard-config emitters and the
dashboard-core unit emitter. It applies only to local with or without frame
tracing, traced wired, traced BLE and traced BLE benchmark. The Windows
`popp` and `dodd` layouts select the const-oid u8 emitter in ordinary
traced BLE and traced BLE benchmark respectively. Require its exact crate
and iterator. The [hosted BLE 280/70 link](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/actions/runs/52653840699/job/162945350950)
retains the first three formatters in pico2 and the unit copy in
dashboard-core (`pppc`). This placement is also present in the frozen Windows
stock Demo build `23ede85215ca44d22b2f54fd0c0ed3f9418135867b8545db48d2b28b56188b0e`.
For `pppc`, require frame tracing without benchmark mode on local or BLE.
The four normalized bodies, literal destinations and callee frames matched the
reviewed formatter set. Boot, drawing, construction and runtime charged 6,112,
27,648, 19,176 and 11,416 bytes respectively on that specific Demo image.
Every added layout must pass all the checks for its recipe,
including the matching publisher and linked call boundaries.

The [checker](../../crates/dashboard-tools/src/dashboard_stack/formatters.rs) verifies the four
bodies against reviewed SHA-256 values after decoding relocation fields.
It checks MOVW/MOVT destinations against the referenced format strings and
digit tables in mapped read-only flash. Calls and tails must reach unique
mapped functions from the same core crate, with matching lengths and frames.
A fingerprint alone cannot establish admission. Unknown placements still
fail. The public CI diagnostics print fixed-field fingerprints only, without
dumping firmware bytes. No change to memory limits or allocation policy.

## Current linker conventions

The dashboard and BLE utilities take core0's bounds from the same Pico
[memory adapter](../../firmware/pico2/src/profiling/memory.rs). It takes the
addresses of `__sheap` and `_stack_start` without dereferencing either symbol.
The probe receives those bounds at initialization so host tests can exercise
missing and invalid samples without manufacturing hardware symbols. The image
checker still verifies placement separately. Instantaneous stack-pointer depth
cannot establish the maximum depth reached between samples.

Both active ARM maps align `_stext` to the actual `.text` section alignment,
including over-aligned sections. The scratch regions use upstream RP2350 names
`SRAM8` and `SRAM9`, at `0x20080000` and `0x20081000`, each 4096 bytes.
This naming correction changes no address, allocation or diagnostic denominator:
the main arena remains 512 KiB. The inactive copied RISC-V map uses the same
names without implying supported RISC-V firmware.

Real ARM link regressions cover 16/32/256-byte text alignment in both active
maps, exact scratch-bank origins and sizes, and independent one-byte overflow
rejection in each bank. The [complete upstream comparison](../dependencies/full-code-audit-2026-10-20.md)
accounts for the optional whole-program RAM execution mode and preserves this
project's XIP, boot metadata, settings and capture reservations.

## Schema 7 storage and admission boundaries

The four-cylinder ignition group is separate from the eight scalar source,
history and extrema slots. Each private observation occupies 32 bytes; the
complete group is 128 bytes. Private finite optional values remove 128 bytes
from the eight scalar snapshots without changing finite values or absence,
so adding the group retains the measured ARM `DashboardSnapshot` size of
4,144 bytes under its existing 4,160-byte ceiling. The measured ARM acquisition
owner is 16,184 bytes under the existing 16,384-byte ceiling.

Group warning status and member masks use existing state padding and packed
publication fields: `RuleAlerts` remains 680 bytes and `WarningPage` 88 bytes.
The configuration guards remain 14,596/14,608/14,620 bytes for Config,
ValidatedConfig and BootConfig/ConfigSlot. These are type-layout measurements
and guards, not final linked static RAM, task-stack peaks or physical high-water.
See [configuration storage](../configurator/configuration-storage.md) for the
schema 7 decoder/serializer paths and [sample quality](../vehicle/sample-quality.md)
for independently qualified cylinder data.

Both 153,600-byte framebuffers, the 32,768-byte core 1 stack, the 65,536-byte
core 0 headroom floor and the 8,192/4,096-byte core 0/core 1 reserves remain
unchanged. Final images require their own exact source/options-bound admission.
The host CLI/build script's 2 MiB worker is a separate host allocation and
cannot justify any change to those target limits.

The historical [27 October widget image matrix](../validation/ignition-retard-widget-2026-10-27.md#linked-images-and-memory)
checked seven dashboard and four standalone utility images. BLE/target-bench
allocated 458,744 bytes and left 65,544 bytes, only eight bytes above the
unchanged 65,536-byte floor. That difference is static admission margin, not
measured spare runtime stack. Probe/NGM allocations were 410,120/410,880 bytes.

The [2 November final images](../validation/full-firmware-audit-2026-11-02.md#final-linked-images)
include the reviewed host-lifetime, pinned-future and radio-buffer repairs.
Traced BLE/target-bench uses 457,600 static bytes and leaves 66,688 bytes of
core-0 headroom, 1,152 above the same floor. Probe/NGM uses 407,928/408,688 static
bytes. The NGM emitted-frame aggregate is 20,232 of 20,480 bytes and its nonradio
sum is 12,064 of 12,288 bytes. Those remaining 248/224-byte margins require
particular attention during later changes; neither sum is physical stack use.

## Original linked-boundary repair

The extended review found a linker integration regression after upgrading to
`cortex-m-rt` 0.7.7. Its default `__sheap` and `_stack_end` definitions use the
location counter after `.uninit`. Our RP2350 `.end_block` insertion switches
that counter to FLASH. An unstripped optimized build and its linker map showed:

| Boundary | Before fix | After fix |
| --- | --- | --- |
| `__euninit` | `0x2005b210` | `0x2005b210` |
| `__sheap` | `0x1002fdc0` | `0x2005b210` |
| `_stack_end` | `0x1002fdc0` | `0x2005b210` |

The new profiling implementation's range assertion would panic when opening
the profiling page. Earlier committed profiling used an estimate and did not
reference this symbol; no physical panic was reproduced. The application does
not currently install a core 0 stack guard using `_stack_end`.

`memory.x` now anchors both boundaries to the eight-byte-aligned `__euninit`,
asserts that this is inside RAM, and reserves at least 32 KiB of core 0 stack
headroom. The practical Rust gate requires at least 65,536 bytes, with
unchanged Core0/Core1 stack reserves of 8192/4096 bytes. Both guards apply;
the linker assertion itself remains 32 KiB. [`dashboard-tools dashboard-image`](../validation/host-tools.md#dashboard-stack-and-download-verification) reads the actual ELF sections and
symbols, checks all allocated RAM against those boundaries, and confirms the
boot footer stays in FLASH. The check failed on the original diagnostic ELF
and passes after the fix. CI runs it on fourteen target matrix entries, covering stock, traced Demo/Vehicle,
280/70, legacy overclocks and serial/full-outline variants; the exact matrix
is in `.github/workflows/ci.yml`.

## Practical image checks and experimental proof

Normal captures and native builds use the practical gate. It checks the exact
ELF program map and boot metadata, linked configuration envelope and identity,
RAM geometry, fixed stack reserves and conservative named stack paths, and
reviewed flash lockout/SRAM-copy/vector contracts. Capture and native admission
also bind startup inputs, frozen source/options and the converted UF2 bytes.
No stack budget or reserve is increased by selecting this gate.

From the repository root, create a new offline capture.

```text
cargo run --locked -p dashboard-tools -- dashboard-build my-static-check --firmware --features demo --image-gate practical
```

Captures freeze an explicit `source-context.json` before the gate. It contains
the two captured Boot/private Config source members, bound to the frozen ELF,
capture attempt and exact build-options bytes. Recheck an existing capture with:

```text
cargo run --locked -p dashboard-tools -- dashboard-image CAPTURE/pico2.elf --source-context CAPTURE/source-context.json --result checked.json
```

The practical result uses schema3, gate `practical_image` and status
`STATIC_IMAGE_CHECKS_PASS`. It includes exact identities, conservative bounds,
fixed assumptions and limitations; `hardware_qualified` and
`complete_instruction_proof` are both false. It contains no execution-proof
receipt. Readers rerun the checks and reject altered bounds, assumptions,
identities or a result from another gate. Native admission requires this exact
practical scope; old captures without an explicit gate cannot be substituted.

### Startup artwork and compiler boundaries

The [owner check](../../crates/dashboard-tools/src/dashboard_stack/owner.rs)
requires an exact linked startup asset and the matching Thumb code on the
split dashboard path. An empty asset has one zero storage byte. The only
reviewed nonempty inputs here are the 1,012-byte red landscape test frame
in [v1](../../crates/dashboard-config/tests/fixtures/red-landscape-v1.easa)
and [Studio v2](../../configurator/tests/build_flash.rs). A valid editor
preview alone cannot qualify other artwork for this build.

The Windows stock traced Demo replay changed byte 8 from 1 to 2 and the
container CRC at offsets 28–31 from `ee934ef3` to `2749f102` (little-endian
storage). The frame CRC remained `9c278dc1`. The v2 storage digest including
the zero sentinel is `3aefa306213d1677c07dd733589c97d2c6d66e37cd14359c9018c3b6bffcb9ec`.
[Thumb disassembly](https://llvm.org/docs/CommandGuide/llvm-objdump.html)
showed the same 22-byte leaf after checking the relocated address. It sets
the slice length to 1,012, stores the result and returns without a call.
[Stack metadata](https://llvm.org/docs/CommandGuide/llvm-readobj.html)
reported a zero-byte frame. The [mutation test](../../crates/dashboard-tools/src/dashboard_stack/tests/code.rs)
flips one bit at each instruction and storage byte independently for both encodings.

Compiler options can change the code beyond the reviewed set. A separate
280/70 Vehicle build with size optimization `s`, serial display, full frames,
full outline and traces off produced a 1,234-byte acquisition snapshot body
with a 2,832-byte frame. Both verifiers rejected it against the reviewed
2,174-byte body and 4,208-byte frame. Smaller local frames can transfer work
to other calls. Keep the failed attempt for review and never flash it.

### Deferred instruction analysis

The independent complete instruction-level proof remains experimental and
fail-closed. Run the [experimental checker](../../firmware/research/README.md)
separately with `--gate experimental-full` on paired input files. Production
capture accepts only the practical gate. The original schema 2
`full_memory_layout` contract is preserved. Its complete internal producer is
unfinished, so current actual captures in that mode fail without publishing a
successful result. There is no automatic downgrade to practical checks.

The experimental CLI reports the unfinished producer explicitly when its child
returns practical named-frame bounds. Those bounds cannot become an execution
proof by changing the result schema. The retained Source/Tail composition stops
at the original configuration Visitor return for its historical SizeZ family; loader
finalization, validation, diagnostics and complete resource composition remain
open. Its authored v4 machine/layout contracts also require a separately reviewed
port for current v7 images. A successful historical component replay would close
that component only, not the full current-image gate.

### Experimental validator allocation repair (2026-10-17)

The raw Tail handoff now compares plain model records without constructing a
second complete snapshot solely for equality. It still walks the whole graph,
checks values, types, container aliases and cycles, and retains all six Source/Tail
checkpoints. Custom getters, metadata, metaclasses and mapping proxies use the
unchanged snapshot writer, preserving callback and error order. Retained-state
revalidation and supplied-input paths keep their original checks.

A matched Windows/Python 3.15.0 pair used the same historical machine fixture with
a synthetic 128-byte payload extent, current analyzer inputs and default garbage
collection. The baseline was `a3de82a`; the repair was `9d512c1`. This is a host
component measurement, not the complete historical ELF replay or a firmware
performance measurement.

| Measure | Before | After |
| --- | ---: | ---: |
| Producer wall time | 103.559 s | 104.938 s |
| Producer CPU time | 77.500 s | 89.766 s |
| Maximum sampled process private memory | 1,352,937,472 B | 1,245,863,936 B |
| Complete snapshot constructions | 137 | 136 |
| Retained checkpoint node slots | 5,119,725 | 5,119,725 |

This pair traded more CPU work for fewer allocations: one temporary 974,371-slot
graph disappeared and the sampled private-memory maximum fell 7.91%. Ten-second
sampling can miss peaks; single-run timing varies with host load. No speedup or
full-image memory bound is claimed. The public result remained byte-identical
(40,946 bytes); a separate run reconstructed all six complete retained checkpoints
and matched their values and alias encodings with the unchanged writer.

Run the focused research regressions from `firmware/research`.

```text
python -B -m unittest test_config_sources.SourcePhaseSnapshot test_phase_comparison
python -B -O -m unittest test_config_sources.SourcePhaseSnapshot test_phase_comparison
```

CI runs both modes. These checks cover alias/type distinctions, malformed
baselines, late traversal failures, observable callbacks, cleanup and a bounded
allocation regression. The larger `test_config_tail.TailClosedProducerRelations`
tests exercise handoff mutation rejection and supplied-input equivalence; those
expensive component tests remain separate from normal production image checks.

The corrected historical fixture preflight accepts missing stack metadata only
for an already reviewed complete builtin body with the exact role, extent and
frame. It rejects changed bodies, conflicting frames and missing ordinary-function
metadata. The deferred actual-image replay previously sampled about 16.5 GB of
private memory; the small-fixture reduction above does not establish that it fits
less memory. That replay and the unfinished current-image producer are separate
remaining work, and neither is a prerequisite for Build & Flash.

### Scope of image admission

Both gates require the explicit source context. Neither discovers a sidecar or
uses current checkout source as a fallback. Each source member is limited to
65536 UTF-8 bytes and the context to262144 bytes; memory results remain bounded
to65536 bytes. Recorded pairing and source-contract checks do not prove all
compiler-consumed inputs or complete machine ownership/effects. Practical
stack admission relies on reviewed named paths and fixed child allowances;
it is not whole-program stack or exception/reset-reentry safety proof, physical
stack high-water, clock/voltage qualification, or device validation. The full
experimental source/alias/diagnostic/loader graph work remains separate.

The historical trace plus 300 MHz diagnostic build used 373264 bytes of static RAM and
left 151024 bytes before the core 0 stack top. These numbers vary with features
and source changes. They are allocation evidence, not measured worst-case
stack use. The ELF check and linker assertions are the continuing gates.

### Reviewed P256 0.14 stack shape (2026-11-02)

The scoped security dependency update changes the emitted arithmetic path.
`p256 0.14.0` uses [the `cpubits 0.1.1` ARM `v7` selection rule](https://docs.rs/cpubits/0.1.1/src/cpubits/lib.rs.html), which selects
four 64-bit limbs on the pinned Cortex-M33 target. This differs from the old
pointer-width selection. It is not a change to the firmware CPU target.
The selected source uses an eight-point table and signed radix-16 scalar
multiplication; point doubling now inlines into the emitted `Mul` function.
Field multiplication and Montgomery reduction are sequential children, and
affine inversion uses the locked `crypto-bigint 0.7.10` safegcd implementation.
See the [versioned multiplication source](https://docs.rs/primeorder/0.14.0/src/primeorder/projective.rs.html).

The checker retains frozen P256 0.13 fixtures and separately recognizes the
reviewed 0.14 shape. It rejects mixed shapes, missing or ambiguous named
boundaries, and missing frame metadata. Each resident path deduplicates symbol
aliases; alternative branches take their maximum. The 0.14 paths explicitly
include scalar multiplication, SEC1 decoding/decompression and inversion,
plus both public-key and DH-key callers. The reviewed worker boundaries are
`RxRunner::run_inner` and `ControlRunner::run_inner`; their pinned guard wrappers
inline into the already-counted host/task polling frames.

The literal `ble-stack-p256-014.json` fixture records one intermediate linked
image and its SHA-256. Its arithmetic branches are 4192 bytes for DH-key scalar
multiplication, 3496 for SEC1 decoding and 1712 for inversion. Its conservative
radio total is 21024 bytes, including the unchanged 4096-byte child allowance.
CMAC/AES/RNG and memory helper descendants were reviewed separately against
that allowance. The separate 8192-byte core-0 reserve is unchanged. The fixture
is not an admission receipt: its intermediate image still failed the independent
65536-byte static headroom floor. Final image results must come from fresh,
source-bound checks; these arithmetic figures do not establish physical stack
high-water or complete indirect-call closure.

### Historical audit images (2026-10-20)

The full-code/diagnostics audit's stock and 280/70 traced BLE dashboard images
allocate 458520 bytes and leave 65768 bytes before the core-0 stack top. This
passes the unchanged 65536-byte geometry floor by **232 bytes**. The floor is
not a physical stack measurement or an additional free-allocation budget.
The corresponding standalone probe images allocate 406432 bytes and leave
117856 bytes. Both retain two 153600-byte buffers and the 32768-byte core-1
stack. Source, compiler, features, named stack bounds and exact artifact hashes
are recorded in the [dated image evidence](../validation/full-code-audit-2026-10-20.md#final-linked-images).

### BLE prototype integration evidence (2026-10-18)

The radio adds static futures, HCI/ACL/GATT pools and security state. The selected
Bluetooth-only CYW configuration retains four RX and four TX HCI slots of 272
bytes, eight 251-byte ACL buffers and four notification values. Its inert Wi-Fi
channel retains one 64-byte slot per direction because a zero-capacity channel
panics during construction. Wi-Fi initialization is excluded. These payload
bounds are explained in the [radio dependency review](../dependencies/radio-review-2026-10-18.md);
they do not replace linked allocation measurements.

| Traced BLE artifact | Static RAM | Core 0 headroom | 65536 B geometry gate |
| --- | ---: | ---: | --- |
| Initial integration | 467040 B | 57248 B | Rejected |
| Compact buffers | 458144 B | 66144 B | Pass |
| Reviewed security/lifecycle image | 458168 B | 66120 B | Pass |

The last row is the review-stage unstripped ELF with SHA-256
`05b9b3e414e405ad890654025f4552f6ef779ea2921f6f56c7bf38ef6f47f37b`.
It used nightly-2026-10-16, the Cortex-M33 target, default features plus
`ble-obd,frame-trace,te-trace`, and `CARGO_PROFILE_RELEASE_STRIP=none`.
It leaves 584 B above the minimum headroom gate. These offline geometry and named
frame checks describe that historical artifact. Final practical captures at
`394ac1f` subsequently passed with the following geometry:

| Final capture | Static RAM | Core 0 headroom |
| --- | ---: | ---: |
| Normal BLE | 418056 B | 106232 B |
| Stock traced BLE | 458168 B | 66120 B |
| 280/70 traced BLE | 458168 B | 66120 B |
| Traced BLE, 64 widgets and 524288-byte custom artwork | 458168 B | 66120 B |

All four retained identical production source hash maps and passed independent
ELF/UF2 payload checks. Their hashes, input sizes and named-bound differences are
in the [final software validation record](../validation/ble-prototype-2026-10-18.md#exact-linked-images).
These remain artifact checks, not measured physical stack high-water.

The reviewed named bounds are boot 3336 B, core1 construction 18736 B, core1
runtime 15632 B, dashboard 28200 B and radio 16640 B. Radio adds an optional `radio`
bound to the existing frame record; no-BLE records keep their previous shape.
The radio path must fit actual core0 headroom with the unchanged 8192 B reserve.
Core1 remains 32768 B with 4096 B reserve. Both 153600-byte framebuffer payloads
remain unchanged.

Radio admission counts emitted initialization and poll frames, secure pairing
and P-256 helpers, taking the maximum of sibling paths. Static future storage
is already counted in RAM. A fixed 4096 B child allowance covers reviewed smaller
crypto, ATT/GATT/ELM, bus, executor, formatting and memory helpers. Exact named
boundaries and metadata are required; aliases count once. The mutex refinement
inlined host selection into an emitted `Join::poll`, which has its own reviewed
fixture. Missing boundaries cannot silently remove radio admission.

The v6 configuration path retains both BleSettings helpers and their folded
Color decoder/serializer children. Frame growth and malformed/missing metadata,
radio initialization, sibling maxima, old captures and altered receipt fields
have regressions. Dependency or compiler outlining changes require renewed
source/disassembly review of the allowances. This remains a practical named-path
check, with no complete indirect-call, recursion, exception or hardware high-water
proof. Later source or configuration changes need their own exact image admission.

The runtime script was checked at the exact published
[cortex-m-rt revision](https://github.com/rust-embedded/cortex-m/blob/f259e379457008329659c3b1207f61316c35b6f0/cortex-m-rt/link.x.in),
against the locked crate's script and the linked symbols. Core 1's separate
32 KiB stack bounds come from the actual HAL `Stack.mem` allocation; its
MSPLIM initialization was checked in locked Embassy RP 0.10.0 `multicore.rs`.

Core 0 reports the current SP depth. Core 1 reports the greatest depth observed
at sampling points. Neither measures the deepest unobserved call frame. The
old sentinel scan of live stack words was removed: initialization and aliasing
requirements were not established, and untouched bytes in deep frames could
understate use. No stack memory is read by the replacement. Both measurements
still require target stress tests; neither proves a safe worst-case margin.

Debug rounds observed stack byte depths upward to KiB on both cores; an invalid
current core 0 SP renders unavailable rather than zero. Its `Static` row counts
linked allocations in the 512 KiB main RAM arena, including framebuffers and the
reserved core 1 stack. It is neither total live usage nor all 520 KiB of physical
SRAM: the two extra 4 KiB banks lie outside this arena.

The standalone probe samples SP around task polls and retains the largest accepted
depth for each core. The dashboard keeps a current core-0 observation and the
largest core-1 acquisition observation. These scopes differ. Both routes report
unavailable until a valid observation exists; neither scans or paints live stack
memory. Core-1 work and stack fields cross cores in one timestamped publication,
while the historical stack maximum is retained independently of work freshness.

Compact `K` labels mean KiB rounded upward for both numerator and capacity, after
checking exact byte bounds. Rounded stack capacities must not be added to the
rounded `Static` value to reconstruct RAM: the core-1 stack is already a static
allocation, and the core-0 capacity describes the remaining linked arena. Capture
buffers, USB buffers and task futures belong in the new image's static count even
when their contents are idle or empty. A reserved flash capture region is not RAM.
Keep each image's exact-byte linked receipt as the memory admission evidence;
screen photographs and synthetic gallery values cannot replace it.

### Optional cycle evidence without growing the trace ring (2026-10-19)

Preserving missing cycle observations initially grew each stored trace by eight
bytes. The traced BLE dashboard then had 65384 bytes of core-0 headroom and was
correctly rejected by the unchanged 65536-byte gate. Private `FrameTrace` storage
now places an independent cycle-presence flag in existing padding, while its
public `RenderTrace` API retains `Option<u64>`. Missing, zero and `u64::MAX` remain
distinct; there is no sentinel, narrowing, packed representation or unsafe cast.

The pinned ARM compiler reports 152 bytes per stored trace, restoring the
64-entry ring's linked allocation to 9752 bytes including its wrapper. Final
traced BLE stock and 280/70 images use 458344 static bytes and leave 65944 bytes,
408 above the admission floor. The total reduction from the rejected image is
560 bytes across the ring and other stored copies. This does not change stack
reserves or establish physical worst-case depth. Exact image identities and
verification scope are in the [delivery record](../validation/probe-offline-audit-2026-10-19.md).

### Discovery boundary and rejected-evidence follow-up (2026-10-19)

The subsequent checked stock and 280/70 probe images use 401696 static bytes and
leave 122592 bytes of core-0 headroom. The bounded rejected-declaration prefix and
capture v2 preserve the existing buffers, 32768-byte core-1 stack and stack
reserves. The probe's nonradio emitted-frame total is 12080 bytes, 208 below its
unchanged 12288-byte gate; its largest emitted frame is 1504 bytes. Named bounds
are boot 17128, core 0 17240, radio 24648 and render 17272 bytes.

The corresponding traced BLE dashboard images use 458360 static bytes and leave
65928 bytes, 392 above the unchanged 65536-byte geometry floor. The shared client
repair changes its radio named bound to 17352 bytes; boot/construction/runtime/
dashboard bounds remain 3336/18736/15632/28200 bytes. Traced demo images use
441584 static bytes and leave 82704 bytes. Their construction/runtime bounds are
18808/15704 bytes, with no radio bound. Both clock profiles passed the same
practical checks for all three image types.

Exact hashes, compiler/options and the source-drift comparison are in the
[discovery follow-up record](../validation/probe-discovery-followup-2026-10-19.md#exact-linked-images).
The narrow margins remain visible; no gate or reserve was weakened. These figures
describe the linked artifacts and reviewed paths, not observed worst-case stack
use, total live RAM, CPU utilization or physical hardware qualification.
