# Bounded configuration storage

The shared configuration library offers `ConfigSlot` for loading one configuration into its final storage. A caller can initialize it with `ConfigSlot::new()` in constant static storage, obtain exclusive access during startup, and call `load_at_boot(bytes)`. The result is an immutable `&BootConfig` borrowing that slot. Rust prevents another load while a previously returned result is still in use.

The slot's initialized placeholder is private. Loading checks file size, magic, envelope version, exact length and checksum before parsing. The Postcard seed assigns fields individually and fills the bounded view and widget collections one element at a time. Complete input consumption, streaming comparison with canonical serialization and the shared semantic validator are required before a reference escapes. A failed load replaces every field with the reviewed default and publishes the original fault alongside it. The slot exposes no storage getter, mutable validated reference or unchecked conversion.

`ConfigSlot` accepts only current version 7 EAV files, including in host builds with the JSON feature enabled. Owned `decode`, `load_at_boot`, `validate` and `default_config` remain available. Host JSON import and owned binary import upgrade the frozen version 1 through 6 formats. JSON uses strict Serde, including bounded band and flat warning adapters; the explicit seed is private and supports the Postcard sequence representation only.

Version 7 adds the four-cylinder `IgnitionRetard` widget selector, three readouts
and the required `Global`/`CylinderLines` popup selector. The eight scalar source
settings and histories remain separate; `WidgetChannel` has nine selectors and
is not a scalar channel index. Frozen scalar migrations preserve their settings
and receive `Global`. Version 6 introduced bounded BLE settings after version 5
device/view orientation; both remain preserved. See the [current wire contract](configuration-format.md#current-v7-contract).

Capacity remains eight views and sixty-four widgets, with a 16 KiB EAV limit and
128 KiB JSON limit. Current 32-bit size guards remain Config 14,596,
ValidatedConfig 14,608 and BootConfig/ConfigSlot 14,620 bytes. Widget remains at
most 220 bytes and AdvancedDisplay exactly 64 bytes: its new one-byte popup
selector uses existing layout padding. Padding is never a wire field; the
selector is explicitly serialized after `reference_mode`. Historical v4
measurements were 14,576/14,588/14,600 bytes and were admitted against that
release's whole-artifact headroom and stack reserves. Type-size guards do not
establish a linked image's RAM or stack peak. The slot path uses no heap,
configuration-sized decode temporary or configuration-sized canonicality buffer.
Its defaults and semantic validation are shared with the owned APIs.

Creating a local slot still puts its storage on the caller's stack. Firmware uses one `ConstStaticCell<ConfigSlot>` initialized with `ConfigSlot::new()`. Core0 takes it once, loads the embedded bytes, then publishes `&'static BootConfig` before Core1 starts. The thin startup task spawns the dashboard task and returns before its large runtime frame is polled. That lifetime boundary must remain intact.

Host migration/admission in the configuration CLI and firmware build script runs
on a joined 2 MiB worker stack. Spawn/admission failures reject the operation;
this host reserve does not change either device stack or an image gate.

## Schema 7 named-path accounting

The [December build](../validation/strict-nightly-2026-12-27.md#native-windows-repair-pass)
inlines the canonical comparison and most validation leaves. Admission checks
the remaining `ValidatedConfig::validate_ref`, ordered threshold check, Postcard
serializer, bounded decoder, UTF-8 and associated symbols against reviewed
identities. It sums all their frames, including mutually exclusive paths.
The required Debug adapters include shared vtable targets. Rust may place
identical formatters under different crate names on Windows and Linux.
The complete observed owner tuple must match the linked backend, with
exact per-function lengths and stack bytes for these shared targets.
The captured effective features must agree with the linked transport and
benchmark. The capture CLI records a feature list. The strict release matrix
records the Cargo arguments, variant, label and environment. Its decoder
checks the reviewed command and clock choices without consulting a different
checkout. Both routes require a unique benchmark batch only for
`target-bench`. A regular Linux BLE link can retain the same four
application-owned formatters as a benchmark. Their names alone cannot
establish the build mode. The shared Linux `drdd` benchmark placement also
requires the benchmark flag in the capture record or the corresponding
validated matrix command. The linked batch and unique snapshot publisher
must use the same Pico crate identity. See the [reproduction and negative
checks](../validation/strict-nightly-2026-12-27.md#linux-benchmark-identity).

The Linux `drdc` placement is shared by ordinary BLE and target benchmarks.
The [paired radio checks](../validation/strict-nightly-2026-12-27.md#paired-radio-evidence)
bind the logging profile, report slots, poll and RX frames. All six benchmark
reports must be present in a nonloaded `.defmt` section for a benchmark,
and absent for an ordinary link. Report slots must be distinct and cannot
overlap any other data-bearing symbol. A missing batch cannot turn a
benchmark with retained reports into an ordinary image.

For the December BLE family, the captured `frame-trace` feature must also
match the linked report pair and exact radio slots. A schema 2 capture repeats
this choice in the normalized features and requested settings. Both must agree.
`te-trace` samples the display edge separately. The Windows benchmark can
share the `prpp` or `prpc` formatter placement with an ordinary image.
Check the batch, workload, publisher, logging profile and linked radio frames
together. The [Windows recheck](../validation/strict-nightly-2026-12-27.md#windows-root-and-image-recheck)
lists the measured layouts.

The December checker verifies that configuration helpers, shared formatters
and transport/benchmark markers have disjoint Thumb bodies in file-backed,
executable flash. Missing sizes, conflicting aliases and unreviewed shapes
fail admission. The acquisition snapshot wrapper must emit once. Its two
reviewed placements require the same 10-byte load and tail branch to the
matching shared state implementation. The program-owned placement must
match the publishing crate identity. The renamed `measurements` owner
requires that explicit Pico emitter and a single state target in the same
module. The original `acquisition` spelling retains its reviewed alternatives.
See the [cross-platform replay](../validation/strict-nightly-2026-12-27.md#cross-platform-image-admission).

For the earlier schema 7 family the gate counts the popup selector decoder under AdvancedDisplay and
its serializer under Widget and canonical comparison. `Readout::compatible_widget`
is a required emitted validation child in the reviewed schema 7 family.
`Gauge::valid_domain` is inlined in that family's counted `validate_ref`; if the
exact method is emitted separately, its frame is counted beneath validation.
Missing or ambiguous required boundaries, missing metadata and unreviewed
configuration helpers reject admission. Frozen predecessor families retain
their original required gauge boundary.

The literal schema 7 fixture and mutation tests in
[the Rust stack suite](../../crates/dashboard-tools/src/dashboard_stack/tests/config.rs) preserve parent/child accounting and
the unchanged allowances and reserves. These checks describe conservative
named paths, not a complete instruction or physical stack proof. Every final
image still needs its own source/options-bound ELF/UF2 and memory admission;
the historical figures below do not admit schema 7 images.

## Historical v3 target admission, 13 October 2026

The then-current version 3 configuration passed software admission on both standard traced 280 MHz / 70 MHz builds, with default simple outline and parallel rendering. The selected eight-view / sixty-four-widget input was `firmware/target/gauge-audit/maximum-v2.eav`; the build compiler migrated it to current version 3. These measurements do not admit future widget-field growth.

These historical commands require the original checkout. Use the [native
build command](../validation/host-tools.md#dashboard-build) and an explicit
`--expert` for a fresh overclocked capture.

```powershell
python firmware/scripts/capture_target_bench.py slot2-demo280-traced --firmware --features demo,cpu280-spi70-1v30,frame-trace,te-trace --dashboard-config D:/GitHub/pico2-ea888.3-car-dashboard/firmware/target/gauge-audit/maximum-v2.eav
python firmware/scripts/capture_target_bench.py slot2-vehicle280-traced --firmware --features longan-rx12,cpu280-spi70-1v30,frame-trace,te-trace --dashboard-config D:/GitHub/pico2-ea888.3-car-dashboard/firmware/target/gauge-audit/maximum-v2.eav
```

Each ignored capture directory under `firmware/target/bench-captures` retains `pico2.elf`, `manifest.json`, `source.zip`, the selected input and normalized embedded configuration. The workflow sets `CARGO_PROFILE_RELEASE_STRIP=none`, uses the checked-in `-Z emit-stack-sizes` flags, and records its exact `cargo build --locked` command and effective compiler/configuration. Both archives include the new `slot.rs` and `decode_in_place.rs` sources.

| Identity | Value |
| --- | --- |
| Toolchain | nightly-2026-10-12, rustc 1.101.0-nightly `080cc27146389dbb5c8772c476b1937be9c6110f`, LLVM 23.1.3 |
| Historical locked dependencies | static_cell 2.1.1, serde 1.0.229, postcard 1.1.3, heapless 0.9.3 |
| Firmware Cargo.lock SHA-256 | `448c2dfd4ac7d8138e654862ba0d5fb9686c223aec45ce41bab0ec4d56391465` |
| Selected maximum v2 SHA-256 | `1c997388c33605f05a24bc08f85d4a02d56b45ee3b34f0e5af74218beef165c1` |
| Embedded maximum v3 SHA-256 | `e8a02f13e60930e37d32b0c7762c2b2675d1ea132962c109c084d25f6bb89c38` |
| Demo ELF SHA-256 | `18bd1a8adfd5938efc7e79b1b10273dbdce5203f4bee17da7b25554d19f905ab` |
| Vehicle ELF SHA-256 | `f81420b4fed05c3168c112652881dfea012f2dadecca1a2396b7c908edccc973` |

The actual `static_cell` source initializes its `UnsafeCell<T>` in `const fn new`; `take` atomically claims and borrows that existing storage. Application code introduces no unsafe. The linked configuration cell is 9,692 bytes at `0x2000069c` in both images, including the cell's claim flag/padding around the 9,688-byte slot. Its legal enum-containing initial value resides in `.data`. This replaces the previous static allocation; it does not add another configuration.

| Software resource | Demo | Vehicle |
| --- | ---: | ---: |
| Static RAM, including alignment | 445,632 B | 455,616 B |
| Core0 headroom | 78,656 B | 68,672 B |
| Boot path admission | 2,356 B | 2,356 B |
| Core1 construction admission | 7,616 B | 25,456 B |
| Core1 runtime admission | 14,784 B | 13,592 B |
| Dashboard admission | 33,504 B | 34,464 B |
| Last flash LOAD end (exclusive) | `0x1006dde0` | `0x100785b8` |

Compared with `controls5-demo280-traced` and `controls5-vehicle280-traced`, total static RAM, Core0 headroom, Core1 admission and dashboard admission are unchanged. Boot admission decreases from 50,536 to 2,356 bytes, a 48,180-byte reduction. Initialized RAM grows by 9,688 bytes while `.bss` shrinks by 9,696 bytes; alignment leaves the total unchanged. The flash LOAD end increases by 9,128 bytes for Demo and 9,136 bytes for Vehicle, remaining below the settings journal at `0x101fe000`.

## Historical v3 reviewed call paths

Both linked images have the same configuration frames. The initializer is 8 bytes and the slot loader is 768 bytes. Header/CRC checks, the top-level seed, both vector seed loops, clear operations and fallback construction are inlined into that loader. Legal constant embedded-header checks can be folded by LLVM. Collection clear reduces length; these element types need no drop calls. Disassembly shows per-field/per-element stores and copies into the static object, with no whole-Config return, assignment or local decode buffer. Owned `load_at_boot`, `decode` and `default_config` are absent from the linked firmware path.

| Path below the loader | Simultaneous compiler frames |
| --- | ---: |
| View element -> UTF-8 | 40 + 36 = 76 B |
| Widget -> warning -> bounded text -> UTF-8 | 296 + 144 + 48 + 36 = 524 B |
| Source array -> source -> color | 424 + 72 + 16 = 512 B |
| Controls -> screen bindings -> action | 120 + 64 + 16 = 200 B |
| Canonical comparison -> widget serialization -> warning colors | 56 + 56 + 40 = 152 B |
| Borrowed validator -> widget color validation | 200 + 132 = 332 B |

Other nested widget children (graph range, gauge, colors), scalar field decoders, serializer children and validator helpers are required by the named gate and included in their branch maxima. The inlined fallback runs after failed decode, canonicality or validation children return, then calls the same borrowed validator. Early envelope faults use that same refill path. The fallback's default-widget construction and catalogue work are inlined; any separately emitted seed or fallback frame is counted at its source call-tree position. Emitted `validate_controls` and `text_valid` frames are counted beneath `validate_ref`. Every other unaccounted configuration helper fails the gate for review, including validation descendants. The explicit exceptions are three dashboard cache equality implementations and panic Debug formatting covered by the existing allowance; Debug functions still require metadata and a frame no larger than the observed 80 bytes.

The compiler-frame configuration maximum is `768 + 524 = 1,292` bytes. Boot admission adds the 32-byte startup poll, conservatively retains the initializer's 8-byte frame even though the normal path tail-calls the loader, and retains the existing 1,024-byte allowance for resident entry/executor, memory helpers and panic formatting: `32 + 8 + 1292 + 1024 = 2356`. Compiler builtins lack `.stack_sizes`: disassembly shows memcpy uses 72 bytes, the aligned memcpy wrapper uses at most 16 before a tail call, and memcmp uses 32. They fit that reviewed allowance. It is not a whole-program stack proof; changes to compiler, dependencies, source call structure or those helper allowances require renewed disassembly review.

The 8 KiB Core0 reserve, 4 KiB Core1 reserve and 32 KiB Core1 stack remain unchanged. Both artifacts pass memory/flash layout, exact flash-helper checks and the revised stack gate. Fourteen stack regression tests pass normally and with Python `-O`; capture/policy tests, both configuration feature suites, host contracts, both traced firmware Clippy commands with `-D warnings`, and all four workspace formatter checks pass. The gate's validation-helper checks were tightened after capture, and both immutable ELFs were rechecked with unchanged admissions; the archives retain their original capture-time Python sources. Clippy still reports pre-existing dependency notices: deprecated `cortex_m_rt::pre_init` in vendored embassy-rp and future incompatibility E0365 in proc-macro-error2 2.0.1. They are outside this change and do not fail the pinned checks.

Device stack high-water, simultaneous interrupt/exception use, physical display/SPI timing and vehicle behavior remain unverified. No target code was run and no device was flashed during this admission. Future advanced fields must retain all established capacities and undergo a separate measured admission before changing object guards or storage representation.

## Historical v4 schema admission, 13 October 2026

Normal `Build-Dashboard.ps1 -Profile 280-70` captures `v4-schema1-demo280-traced`
and `v4-schema3-vehicle280-traced` admit the complete v4 schema using the same
14,007-byte synthetic maximum input, SHA-256
`c4b7d75f87fa0388a78e5316394c8f4a61321c0bf8a9ebb2771377eb2eee2d02`.
All 228 manifest source hashes match each frozen source archive. The temporary
size-measurement cfg is absent from these normal builds and the source.

| Software resource | Demo | Vehicle |
| --- | ---: | ---: |
| Static RAM | 444,744 B | 454,728 B |
| Core0 headroom | 79,544 B | 69,560 B |
| Boot admission | 2,816 B | 2,816 B |
| Core1 construction admission | 7,136 B | 26,448 B |
| Core1 runtime admission | 15,504 B | 12,632 B |
| Dashboard admission | 27,288 B | 28,320 B |

Demo ELF SHA-256 is
`2c9048abab9303e517bc87cca48d977186d789599b24f104cddbd2df0552976f`;
Vehicle is `7ecbced406e3de55ca21fce035bcb96303f620eed3c6cc954390e704c5ac0961`.
Minimum headroom remains 65,536 B, Core0 reserve 8,192 B and Core1 reserve
4,096 B. Vehicle retains 4,024 B above minimum headroom. Both artifacts pass
memory, named stack, exact flash helper and mutation checks. No target code
was executed; these figures are software admission, not hardware high-water.

Both configurations use a 904-byte loader. The largest configuration child is
source-array 760 + source 72 + color 16 = 848 B; widget 408 + advanced 384 +
UTF-8 36 = 828 B is smaller. The boot bound is therefore
32 + 8 + 904 + 848 + 1,024 = 2,816 B. Warning, history and LED children,
canonical serializers, borrowed validation and fallback are included at their
reviewed branch positions. Debug diagnostics now have an observed 112-byte
maximum single frame and fit the unchanged 1,024-byte formatting/entry
allowance; unknown configuration helpers continue to fail closed. Exact
M33 disassembly includes floating-point register saves.

This checkpoint admitted the v4 data contract before its advanced runtime
adapters. The later [advanced release](advanced-v4-release.md) records their
integration; these historical figures do not qualify subsequent changes.


### October 16 startup helper admission

LLVM 23 / nightly 2026-10-16 emits four additional configuration-related
boundaries in the current ARM release. The gate matches their full Rust symbol
identities after removing only crate disambiguators, requires frame metadata,
and caps `startup_asset::Asset::frame` at 24 B, `startup_asset::crc_update` at
32 B, and the `Result::unwrap_failed` instantiations for `Utf8Error` and
`ValidationError` at 16 B each. An unknown method/type, ambiguous entry,
missing metadata, or larger frame fails admission.

Source and linked-code review found CRC to be a leaf; `Asset::frame` has only
slice/bounds panic callees; both result adapters call `unwrap_failed_inner`.
The bounded ASCII label and reviewed default configuration checks remain
fail-closed invariants. They are not replaced with silent defaults or unchecked
UTF-8. Panic formatting descendants remain within the existing 1024 B allowance;
dashboard startup drawing retains its existing 16 KiB child allowance.
All four emitted frames are additionally counted together on the configuration
bound, a conservative 88 B even though these branches are not simultaneously
resident. No reserve or allowance was increased. Frozen predecessor captures
retain their previous values when these helpers are absent.

Focused admission of the existing unstripped ARM release gave boot 2896 B,
core1 construction 18744 B, core1 runtime 15640 B, and dashboard 26224 B.
These are static admission bounds, not hardware high-water measurements or a
replacement for the complete capture audit.
