# Firmware performance and Studio parity

The baseline is `ce2e7fe8`. The firmware through `935f7725` covers the
dashboard, standard BLE probe, NGM Identity, NGM Collector and Studio.
This was an offline pass. No device was flashed. No ECU request, physical
display measurement or RF qualification is implied.

## How to read the results

The table below keeps the original audit IDs. A and B are implemented.
Time figures are native Windows results or explicitly labeled isolated
replays. Counts describe work on the stated fixture. They cannot establish
Pico cycle counts, scanout, watchdog margins or physical link stability.
See the [benchmark policy](benchmark-policy.md) and
[The Rust Performance Book](https://nnethercote.github.io/perf-book/benchmarking.html).

### Dashboard and Studio

| ID | Change and evidence | Guard |
| --- | --- | --- |
| A01 | Logs clears 153,600 bytes once instead of twice | Checkpoint before capture, frozen window, busy and overwritten fault cases |
| A02 | Fresh Debug pages avoid 32 row fills, 106,240 bytes landscape or 103,936 portrait | Standalone lines still clear on replacement |
| A03 | Pass the row ordinal on the fresh walk | The prior ARM binary already folded the lookup. No cycle saving claimed |
| A04 | Remove the unused input-count sink in untraced builds | Correlation, health and completion counters stay active |
| A05 | Idle skips trace materialization including the eight-channel minimum and queue timestamp | Preserve no-damage input accounting and traced counters before discard |
| A06 | Borrow the validated layout through smoothing and paint | Preserve unknown views, resets, source changes and reversed clocks |
| B07 | Check proofs before constructing a snapshot. A scripted minute avoided 570 of 600 copies. Demo sent all 6,000 | Missing proof, diagnostics changes and maintenance still publish. Link publication is independent |
| A08 | No snoozes skips a deadline walk, mask rebuild and two snapshots. No-source tick about 289–297 to 121–135 ns | Expired bits only. Preserve latch and time reversal |
| B09 | One simultaneous activation batch clears deadlines at most once, up to 64 stores instead of 4,096 | Keep individual serials and grouped cylinder membership. Five of six timing pairs improved |
| B10 | Share scoped visibility and attention. Empty attention skips sorting | The event frontier still advances. Snoozed eligibility and visible popup rules remain distinct |
| B11 | Dirty valid cells format once and reuse current text and flags during synchronous paint | Interrupted staged drawing invalidates only its active lease. No formatted borrow survives suspension |
| A12 | Reuse header FPS strings and fitted fonts. One primary fit per paint lane | Actual outline, size, units and glyph bounds still apply |
| B13 | One fewer clip predicate per interior pixel | Test all gauges and spans against four external clips |
| A14 | Full circular gauge uses 48 strokes instead of 96 | Keep track and accent order at fractional joins |
| B15 | Horizontal half-fill uses 1,520 solid stores instead of 2,280 in the measured fixture | Compare every quantized extent to the layered reference |
| B16 | Read chronological graph values without up to 60 timestamp reconstructions per pass | Preserve signed zero, gaps, ring wrap, stale samples, clock reversal and public timestamps |
| B17 | Warning panel solid stores fell from 56,676 to 29,376, with five fill calls instead of two | Fully opaque foreground remains last. Colored ignition backgrounds keep distinct fills |
| B18 | Reuse a built-in frame only for the same lease, orientation and exact status or selected artwork time | Custom assets retain row checks. Count configured sources once. First ready completion, faults and input remain live |
| A19 | Each clean run separator is tested once | Exact exclusive ends at both panel edges |
| B20 | Skip contiguous equal rows before testing the remaining tiles | Byte equality only. A differing row can pay extra comparison work |
| B21 | Isolated landscape warning inversion falls from 153,600 to 92,160 payload bytes. Portrait stays at 76,800 | One payload in both cases. Requires a complete diff and trusted base. Never waive the 16-region, 128-start or 75% limits |

### Probes, storage and radio

| ID | Change and evidence | Guard |
| --- | --- | --- |
| A24 | Count logical rows but format only the visible page | Compare every archived page and off-page overflow handling |
| A25 | Skip the live page recount when page zero is already selected. Clamp fixture about 235 to 2 ns | Preserve out-of-range last-page clamping |
| A26 | Omit fills that duplicate a freshly cleared background | Poison previous pixels and compare list and slot images. Full-list times were noisy |
| B27 | Admit saved bytes once and borrow the checked index between frames | Revoke before mutable access. Ignore obsolete bufferless replies. Validate actual returns, CRC and page counts. Keep current hardware diagnostics live |
| A28 | Reuse the validated header during decoding | Reject malformed lengths and partial relationships, keep old formats readable |
| B29 | Shared 64-byte CRC table. The final 8,192-byte check took 27.77 µs versus 44.59 µs. A 252-byte check took 0.839 µs versus 1.375 µs | Independent bitwise oracle, exact exclusions, empty and segmented inputs |
| B30 | 74 test mailbox requests woke without 73 intervening 50 ms waits | Synthetic delivery excludes flash and owner work. Early wakes preserve the periodic watchdog deadline |
| B31 | Inspect slot prefixes during verified reads. The two-copy fixture used 37 page reads instead of 76 | Retain rejection and read-error paths, unknown-format protection, full load and commit readback |
| B32 | Queue the revision and advertisement together. The host queue fell from 3,136 to 2,112 bytes | Keep capacity, loss counts, reliable lane and stale generation rejection |
| B33 | Share one advertising-data walk. Nameless events about 47.7 to 26.0 ns, complete-name events 30.1 to 24.9 ns | Check malformed tails even after finding a name when reporting faults. 67-report loss and recovery sequence stayed near 3.9 µs |
| A34 | Fixed-width peer address formatting about 137 to 10 ns | Preserve wire order, bounded prefixes and distinct random/public peers |
| B35 | Equal activity avoids an atomic write, about 11.8 to 7.2 ns | Retain the first fault and all latch bits across concurrent updates |
| B36 | Replace operation-intent timers with coalesced hints. Unrelated polls about 63 to 16 ns in isolated native replay | Register first, check authority, distinguish retained stop from generation change. Keep deadlines and bus fallback |
| B37 | Eleven GSPI fixtures used 20 payload commands instead of 26, avoiding 48 envelope bytes and 12 DMA legs | Test every length, wrap, gap, stale padding, partial serializer failure, retry and terminal fault. Pointer and interrupt precede slot release |

The name-cache experiment initially slowed complete packets. The final guard
keeps diagnostic suffix checks when needed and takes an earlier exit only
without a fault consumer. Six balanced replays put the direct complete-cache
case at 14.49 and 14.59 ns, within noise. The queue saturation and recovery
benchmark models advertisements and stale drains. It cannot establish how a
physical adapter handles link loss or a partially transmitted request.

## Matched timing evidence

On the same Windows runner, policy 2 compared `ce2e7fe8` with `935f7725`
using nightly-2026-12-27. The [full table](firmware-pass-timings.md)
contains all 55 Criterion cases, 30 samples each. All were within the
20% review budget on the final comparison with `--gate`. Forty medians
were lower and fifteen higher.

| Workload | Before µs | After µs | Change |
| --- | ---: | ---: | ---: |
| Default full scene | 292.71 | 200.08 | −31.6% |
| Moving retained circular gauges | 234.11 | 133.57 | −42.9% |
| Moving horizontal, eight smoothed widgets | 241.36 | 161.21 | −33.2% |
| Reconstructed graph preview | 298.70 | 239.36 | −19.9% |
| 64-warning ingest, no peaks | 2.826 | 2.646 | −6.4% |
| Dense damage plan | 0.689 | 0.785 | +13.9% |
| 64-rule snapshot copy | 0.431 | 0.489 | +13.5% |

A first iteration comparing whole bands regressed by 63.3% on one changed
last byte per band. The final planner skips only proved equal leading rows.
That case was still 12.1% slower, 7.14 to 8.01 µs, while stationary planning
improved by 3.2%. Retain the tradeoff for bounded repeated reads and the
separate completed-panel payload reduction. The first 64-warning ingest
measurement rose 28.8% but did not repeat on the same ingestion code.
The unchanged full-clear control moved −0.45% and the Watch round trip
rose 4.38%. Small host differences are sensitive to machine load and code layout.

In extra isolated native replays, a static status render took around 31 µs
and a splash around 200 µs. A matching key check alone took around 10 ns.
Layout projection and preparation went from 122 to 75 ns on a default fixture.
The no-attention shared scope took about 46 ns compared with 76 ns for
two separate evaluations on the updated code. Checking a 1,446-byte saved
capture fell from roughly 12.6 to 9.6 µs before considering reuse. A saved
view reborrow does no decode. Tiny saved-frame timings and Debug row times
varied, so use the work counts above. For A04–05, A12–13, B11 and the
hardware-facing paths, the evidence is emitted operations, test counts or
combined workloads. There is no separate per-item MCU timing claim.

## Presentation and diagnostic audit

The driver review followed both cores from sample acceptance through expiry,
publication, render, queue ownership, HAL completion, abort and recovery.
The UI review compared a clean paint to staged repaint, alternating both
leases, user feedback, warning replacement, removal, hidden screens and
identical pixels with a new acknowledgment identity. No stale render can
authorize an acknowledgment. A successful HAL return and CS release are the
software completion boundary. Physical refresh and tearing remain unmeasured.

- Debug uses the existing 32 row definitions. The fresh-row checks cover
  both geometries and both unavailable and measured inputs, 128 comparisons.
  They include valid zero, shortening text, clocks, stack bounds and clipped
  individual updates. The independent landscape bitmap remains the reference.
- Dashboard active work counts the observed input and paint intervals, with
  cooperative waits excluded. The panel planner runs after that interval.
  Producer windows, input timestamps and software completion FPS retain
  their distinct sources. Sampled SP is a point observation. Static RAM
  and reserve calculations come from the linked image.
- The utility header reflects current FPS, work and memory even when the
  body shows a saved capture. Offline replay compared 95 archived pages,
  four isolated warning frames and 32 alternating scenes, byte for byte.
  Studio does not invent hardware FPS. See the [diagnostic contracts](../validation/diagnostics-reaudit-2026-10-20.md).
- Normal simulation now phases both generators from elapsed time while
  retaining absolute receipt times. Simple and detailed outlines follow
  the build choice. A failed canvas upload retries frozen bytes.
  In 161 frames per outline, the independent warning pager, ignition
  vectors and full RGB565 images agreed with staged paint. Each series
  included 141 overlays. A separate 40-frame run retried 10 failures.
  The project, EAV, profile and converted custom artwork were regenerated
  from the same Studio fixture. No build starts from a preview change.

[Transfer policy](partial-updates.md) · [Display ownership](display-pipeline.md) ·
[Acquisition](acquisition-handoff.md) · [Recovery](progress-recovery.md) ·
[Vendored drivers](../dependencies/vendoring.md) · [Studio build](../configurator/building.md)

## Linked evidence

The frozen nightly emits a separate checkpoint callback in the dashboard
render future. The image checker now charges the function in addition to
`draw_page` and completion. Inspected with the pinned LLVM tools, the
charge changed from 3,400 bytes to 3,240 local/wired or 3,224 BLE. This is
a conservative sum of frames. The inner renderer also has a fixed 16 KiB
child allowance. No reserve, image limit or task capacity was raised.

| Linked image | Static RAM B | Ordinary headroom B | Additional evidence |
| --- | ---: | ---: | --- |
| Stock dashboard | 401,616 | 122,672 | Named dashboard path 25,768 B |
| Studio Demo 280/70, custom asset | 441,800 | 82,488 | 27,432 B dashboard path |
| Studio detailed, serial and full frame | 441,800 | 82,488 | 27,432 B dashboard path |
| Dashboard BLE 280/70 traced | 457,736 | 66,552 | 27,416 B dashboard, 21,032 B radio |
| Longan traced | 451,880 | 72,408 | Core 1 constructor 28,288 B, 384 B left beyond the 4 KiB reserve |
| Standard probe | 410,512 | 113,776 | 12,228 B nonradio sum |
| NGM Identity | 411,344 | 112,944 | 11,500 B nonradio sum |
| NGM Collector 280/70 | 412,288 | 112,000 | 12,140 B nonradio sum |

Compared with the preceding LED build, traced dashboard BLE used 80 more
static bytes. The three utilities used 856 fewer bytes each. The ordinary
dashboard minimum headroom remains 65,536 bytes. The standard probe first
exceeded the 12,288-byte nonradio sum by four bytes. Sharing one formatting
loop removed 64 bytes from this sum. The remaining 60 bytes are a static
admission margin. Only hardware tests can establish actual stack peaks.

### Independent control review

The prior verifier correctly refused unfamiliar code. Existing configuration
and snapshot publisher boundaries were retained. Exact checks now bind the
new callback, renderer, radio Join, receive worker and synchronization
inventories together. Missing, mixed and ambiguous pairs fail. The
untraced BLE formatter placement also requires all four body fingerprints,
literal and call-target checks. The archived Studio and BLE images still
pass the original families. No additional compiler exception was introduced.

| Reviewed path | Previous code / frame B | Staged code / frame B |
| --- | --- | --- |
| Local or wired draw | 25,598 / 2,744 | 22,278 / 2,536 and callback 428 / 48 |
| BLE draw | 25,578 / 2,744 | 22,258 / 2,536 and callback 408 / 32 |
| Debug Join | 16,464 / 3,496 | 16,572 / 3,496 |
| Filtered Join | 16,364 / 3,496 | 16,076 / 3,504 |

The independent review used symbol names, stack metadata, prologues, branch
targets, report tables and independently sorted inventories. Filtered BLE
was inspected as a separate compiled ELF. It is not a Studio preset.
Ordinary traced and untraced debug BLE and benchmark captures have separate
recipe checks. See [production verification](../validation/host-tools.md#what-requires-independent-review).
The [preceding policy](../validation/host-tools.md#what-requires-independent-review)
refused this transition at the Studio help-text change. That literal changes
tokens in the V011 macro and enclosing V183–188 blocks. It changes no tags
or suppression decisions. Formatting also collapsed P004 to one line, with
the same lint, reason and radio owner. Review of the 91 decisions in changed
owners retained all 475 registry IDs. No CI or lint rule was disabled.

CYW43's preceding attribute inventory digest began `f553dece`. The updated
digest begins `bc9da8d5`. Independent recalculation matched both complete
digests. The changed TX source is the sole changed owner among 11 files.
All 36 upstream attribute decisions match the original crate. The new
test-only dependency uses the existing locked embedded-io 0.7.1.
[Driver patch record](../../firmware/vendor/cyw43/LOCAL_PATCHES.md).
The separately checked attribute aggregate is recorded in `035cc7b9`.
The post-change probe, identity and collector images were rebuilt against
that source inventory. The dashboard rows summarize linked checks during
the pass. Configuration-only and wired rows precede the final row-comparison
refinement. The two Studio demos, traced BLE and the on-target benchmark
were relinked after it. None of these receipts authorizes flashing.

## Deferred experiments

These are deliberately outside this implementation. Each requires baseline
replay, a separate review and hardware timing before adoption.

| ID | Proposal | Required evidence |
| --- | --- | --- |
| C22 | Skip an idle diff using a proof of equality | Prove equality against the completed panel generation across both leases. No dirty cells on one lease is insufficient |
| C23 | Replace opaque warning pixels without restoring the underlay first | Prove actual occlusion, including changed bounds, text, controls, hidden pages, blink, orientation and dismissal |
| C38 | Separate host polls from wireless bus polls | Verify IRQ, fairness, credit, watchdog, cancellation and radio-park progress under stalls |
| C39 | Change the five small LCD setup transfers per window | Measure CS/DC timing, command order, start acknowledgments and DMA completion on a logic analyzer |
| C40 | Change DMA success teardown | Verify error, busy, cancellation, ownership and abort behavior against the locked HAL and RP2350 reference |

## References

The [Bluetooth advertising data types](https://www.bluetooth.com/wp-content/uploads/Files/Specification/HTML/CSS_v14/out/en/core-supplementary-features/data-types-specification.html)
define local name fields. The [Pico SDK transport](https://github.com/raspberrypi/pico-sdk/blob/master/src/rp2_common/pico_cyw43_driver/cybt_shared_bus/cybt_shared_bus.c#L178-L222)
and its [HCI header](https://github.com/raspberrypi/pico-sdk/blob/master/src/rp2_common/pico_cyw43_driver/cybt_shared_bus/cybt_shared_bus.c#L306-L325)
provide independent ring and length references. Check the locked implementation
alongside [Embassy channel readiness](https://docs.rs/embassy-sync/0.9.0/embassy_sync/channel/struct.Channel.html#method.ready_to_receive)
and [Rust stack-size metadata](https://doc.rust-lang.org/beta/unstable-book/compiler-flags/emit-stack-sizes.html).
