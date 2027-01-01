# Flash persistence contract and lockout prerequisite

## Reviewed source defect and correction

Published Embassy RP 0.10.0 places its RP2350 `SIO_IRQ_FIFO` pause handler in
flash. The optimized pre-change ELF confirmed address `0x10022a29`. Once that
handler acknowledges PAUSE_TOKEN, core0 may erase/program flash. Executing the
parked loop from flash violates the flash operation's preconditions.

This was checked against the [published HAL](https://github.com/embassy-rs/embassy/blob/84444a19eb57d978e3c09fcdc8e60cdd7278eb03/embassy-rp/src/multicore.rs),
the [RP2350 datasheet section 5.4.8.10](https://pip-assets.raspberrypi.com/categories/1214-rp2350/documents/RP-008373-DS-2-rp2350-datasheet.pdf),
and [Pico SDK 2.3.1's explicit RAM handler](https://github.com/raspberrypi/pico-sdk/blob/079c6f39023649b154152db30f1d781e884879bc/src/rp2_common/pico_multicore/multicore.c#L230-L247).
No matching upstream fix was found in the reviewed current multicore source.

The local fork adds RAM placement to the interrupt and extracts its unchanged
body into a private non-inlined RAM helper. Exact cortex-m-rt-macros 0.7.7 forwards
`link_section` to the trampoline and inner function but rejects `inline` on the
interrupt; the normal helper supplies that boundary. Exact cortex-m 0.7.10 uses
native inline assembly. No additional cortex-m feature is needed.

The [saved optimized disassembly](flash-lockout-arm.txt) shows:

- Exported IRQ wrapper: 10 bytes, address `0x20000000`, tail branch to `+12`.
- Helper: 168 bytes, address `0x2000000c`. All branches stay within it; no calls
  or PC-relative literal loads. SIO address `0xd0000050`, NVIC software-trigger
  address `0xe000ef00` and token constants are constructed with immediate
  instructions. Stack accesses use the existing SRAM stack.
- Pause acknowledgement through the WFE/FIFO loop and resume acknowledgement
  remains in these SRAM instructions. Return occurs after core0 restores XIP.
- The secure vector at exception `16+25` contains the Thumb wrapper address.
  Unused nonsecure `SIO_IRQ_FIFO_NS` remains the default handler and is unrelated
  to this secure pause protocol.

[`dashboard-tools image ELF --flash-lockout`](../validation/host-tools.md#program-bytes) checks complete symbol extents, initialized `.data`
placement, vector, relative branch destination and exact reviewed instruction
digests. It also verifies `.data` flags, complete startup copy bounds, and the
unique initialized LOAD mapping against `__sidata`. This deliberately fails on different generated code: re-disassemble and
review before changing hashes. It is a fixed-code verification gate, not a
general machine-code safety analyzer. Nine corrupted artifact fixtures are
rejected. Stock, Longan and Demo300+both-traces pass identical code gates.

The fork provenance manifest retains all 73 original file hashes. The subsequent
[core0 integration review](flash-core0.md) covers the newly linked JEDEC and
erase/program helpers, expanding the gate to all four RAM functions and 17
negative artifact fixtures.

## Reserved layout

Keep the repository's conservative 2 MiB flash contract. Official Pico 2 W has
4 MiB W25Q32RV ([board datasheet](https://datasheets.raspberrypi.com/picow/pico-2-w-datasheet.pdf),
[SDK board header](https://github.com/raspberrypi/pico-sdk/blob/079c6f39023649b154152db30f1d781e884879bc/src/boards/include/boards/pico2_w.h)).
Dashboard program FLASH ends at `0x101fe000` (2040 KiB). Settings sectors occupy physical
offsets `0x1fe000` and `0x1ff000`, ending at `0x200000`. They have no initialized
ELF sections. The ELF gate checks every flash PT_LOAD physical file range,
including the flash copy of RAM data/code and the final boot block.

An ordinary loader using only ELF/UF2 ranges should preserve those sectors;
actual update preservation remains a hardware gate. Erase-all/flash-nuke clears
settings. No persistence guarantee follows from a linker reservation alone.

The standalone probe additionally reserves `0x1e6000..0x1fe000` (96 KiB) for
four capture slots. Its program limit is therefore `0x101e6000` (1944 KiB).
Each slot has two 12 KiB copies and an 8192-byte payload limit. The probe's
ELF/UF2 admission checks all load and erase extents against this boundary;
settings remain outside its writable region. A dashboard or older firmware
can use the capture area: export captures before installing another image.
[Capture format, recovery and limitations](../vehicle/ble-probe-captures.md).

## Shared guard and probe capture maintenance (2026-10-19)

`pico2::flash_guard::CheckedFlash` owns the peripheral and applies the same
release-only boot qualification and per-operation checks to both firmware
routes. Its selected region is immutable: settings or captures. The dashboard
settings adapter retains its journal and maintenance policy; the probe has a
single core0 storage task, with separate affine UI and USB byte buffers. USB
offers only directory and read operations and cannot erase or save a slot.

Both routes program checked 256-byte SRAM pages through the RP235x
`blocking_write_ram` API. It checks flash capacity and page alignment and requires
the complete source slice within lower 512 KiB SRAM (`0x20000000..0x20080000`);
source byte alignment is unrestricted. This intentionally narrower source contract
avoids the general API's partial-page scratch copy. The existing core0/IRQ/DMA/XIP
exclusion and caller readback checks remain. General partial-page writes and the
RP2040 path are unchanged. See the reviewed
[HAL overlay](../../firmware/vendor/embassy-rp/LOCAL_PATCHES.md).

Probe capture writes use one maintenance window per 4 KiB erase or 256-byte
program, retaining the 400 ms preparation, 500 ms write and 1000 ms total limits.
The display drains its current transfer and acknowledges quiescence before the
supervisor issues a ticket. Core1 UI, core0 input/I2C and radio bus owners park;
interrupts remain available for the HAL's SRAM multicore lockout. No DMA or
I2C operation is canceled to make the gate pass. Owners resume between journal
steps and must make fresh progress before another ticket. Write/resume failure
cannot keep the watchdog alive through a feed loop.

The [probe](../../firmware/ble-probe/src/tasks.rs) and
[dashboard](../../firmware/pico2/src/tasks/recovery.rs) supervisors wake on
Begin and End mailbox readiness or the next [50 ms deadline](../../firmware/pico2/src/supervision.rs).
Readiness leaves the request queued while the supervisor checks current
progress and faults. Early wakes leave the periodic deadline fixed. Only
successful Begin admission issues the single entry feed. Ordinary feeds
require a periodic check with no outstanding ticket and no failure. Probe
LEDs retain the periodic cadence, with an immediate override on failure.
A failed supervisor ignores further requests. [Host tests](../../host/tests/progress_health.rs)
exercise all 74 request wakes for a maximum capture, stalled owners and a
queued request after failure. The number of physical mutations is unchanged.

The [dashboard radio owner](../../firmware/pico2/src/tasks/ble.rs) advances
its session generation at the completed bus boundary before waking the
active connection waiter. The probe uses the same [single-waiter mechanism](../../firmware/pico2/src/tasks/intent.rs)
for [UI requests and cancellation](../../firmware/ble-probe/src/request_state.rs).
The waiter registers before checking authoritative state. A same-generation
collector stop interrupts active work, while a post-cleanup waiter requires a
new revision before another connection. A wake cannot acknowledge a park,
confirm a disconnect or authorize another command. The independent CYW43
idle-service timer and checks for actual link cleanup remain in effect.

The inactive copy is erased, programmed and read back before its separate commit
page is written. A normal save retains the previously valid copy through torn
writes. Unknown journal or capture payload formats block replacement, including
an unknown inactive copy. A distinct local Reset confirmation is required to
erase both copies; Reset itself cannot promise power-loss preservation. Readable
supported copies remain accessible when replacement is blocked. Neither CRC nor
a source digest authenticates the capture's origin.

The configuration, startup art, settings and capture formats share the
[64-byte CRC-32 table](../../crates/dashboard-config/src/startup_asset.rs). Each
format still selects its own byte ranges, including the omitted checksum
fields. Reads and checksum calculations run with XIP available, outside the
HAL's SRAM-only program and erase calls. [Host checks](../../host/tests/settings_journal.rs)
compare complete and segmented updates against an independent bitwise loop.

All four logical slots can be occupied: replacing one uses its own inactive
copy and needs no spare logical slot. Generation exhaustion blocks save before
erase and requires explicit Reset; the final committed generation remains
readable. See the [full-slot audit and tests](../validation/probe-slot4-followup-2026-10-21.md#full-slots-replacement-and-reset).

The common guard checks full SRAM program-buffer extent, physical flash bounds,
mapping, all DMA channels, SPI busy/TX state, display CS, I2C idle and radio
ownership again for every mutation. Probe admission also runs the unchanged
reviewed SRAM flash-code/vector checks. These are software and artifact checks;
USB reconnects, power cuts, concurrent RF load and physical stack maxima still
need the exact-image hardware runbook.

## Runtime ownership contract

The dashboard settings save path coordinates both cores throughout each write.

1. One core0 flash owner limits all operations to the two journal sectors and
   verifies identity QMI mapping. No outer critical section/IRQ context: HAL
   pauses core1 before acquiring its own global critical section, otherwise a
   cross-core spinlock/IRQ deadlock is possible.
2. Stop display admission and drain the actual affine DMA lease; leave CS high,
   SPI idle, all owned DMA idle, no chained transfers and XIP STREAM_CTR zero.
3. Obtain a finite maintenance ticket from the supervisor while healthy.
   The ticket cannot clear a latched fault or renew itself. Keep the hardware
   watchdog active and never feed it inside a synchronous flash operation.
4. Let the encoder finish I2C and park core1 acquisition with IRQs available
   for HAL lockout. On `longan-rx12`, drain UART TX/BUSY and invalidate the
   diagnostic epoch. On `ble-obd`, park the core0 radio owner at a completed
   bus boundary. Never cancel a live HAL I2C or DMA future.
5. A two-sector journal uses distinct 256-byte data and commit pages, binds
   schema/length/generation/CRC, checks value ranges, and verifies blank erase,
   programmed data and committed readback. Never erase the latest valid sector
   before a replacement commits. Torn slots remain consumed.
6. On the wired backend, resume UART through discard and a fresh qualified
   handshake because the 32-byte hardware FIFO cannot bridge a flash erase.
   On BLE, invalidate sessions spanning the pause. Preserve actual sample
   ages and explicitly break TE interval measurements across maintenance.

HAL async erase/write call blocking operations. Timer cancellation cannot bound
their ROM waits. W25Q32RV's manufacturer AC table gives 240 ms maximum 4 KiB erase
and 2 ms page program under specified conditions, not under hardware failure.
The 250 ms normal supervisor-gap policy therefore has a separate finite
maintenance ticket. Relevant upstream issues are
[4464](https://github.com/embassy-rs/embassy/issues/4464) (blocking erase),
[3764](https://github.com/embassy-rs/embassy/issues/3764) (translated XIP reads), and
[4506](https://github.com/embassy-rs/embassy/issues/4506) (older release-build hang,
not a reproduced 0.10.0 defect).

## Shared maintenance models

The host and firmware compile the same three prerequisite models:

- `ProgressMonitor` grants a move-only ticket for at most 1000 ms total,
  including preparation, flash and resumption. Entry requires normal health and
  an idle display. Observe calls during the window do not make watchdog feeding
  eligible. Nested, expired, replayed or exhausted tickets fail closed; faults
  remain latched. No display submission or completion is allowed in the window.
  Exit rebases task liveness once, preserving all sensor timestamps. Another
  grant requires fresh progress from acquisition, rendering and input.
- `Vehicle` stops admission and completes every byte of an existing UART
  command, software flush and BUSY-clear under its original 100 ms deadline.
  Old TX completion callbacks cannot schedule more traffic. Only then does it
  invalidate the receive/session epoch and park. Resume requires bounded
  discard and a fresh bootstrap. Terminal quarantine is never reset by a save.
- `TeObservations` keeps raw history, counts maintenance gaps, discards the
  first pending edge result after a gap and requires two new observations
  before exposing another interval. It never cancels the HAL edge future.

Nine added host tests cover these contracts including partial 14-byte commands,
queued old replies, inactive-Pump flush checks, fixed deadline boundaries,
clock/generation failures, fresh progress and retained trace history. Both
outline modes pass 228 runtime tests and two compile-fail checks. Strict host
and Longan firmware lints pass. Longan release uses 381080 bytes static SRAM
with 143208 bytes core0 headroom at that prerequisite commit. See below for the
later integrated artifact measurements. Hardware validation remains separate.

## Checked owner barrier and physical range

The [dashboard barrier](../../firmware/pico2/src/tasks/maintenance.rs) uses
[`Gate::with_radio`](../../crates/dashboard-core/src/maintenance.rs) to require
input and acquisition acknowledgments in every build. With `ble-obd`, it
also requires the radio owner even when the configuration disables BLE.
Each required owner must acknowledge the current Park generation before
writing. Stale, duplicate, failed or previous-phase replies cannot grant it.
Preparation has 400 ms, synchronous work has 500 ms from admission, and the
existing health ticket caps the whole window at 1000 ms. Release also works
after rejected preparation, but every required owner must acknowledge Resume before the
ticket can end. Write/resume expiry and backwards initiator time remain fatal
across release. No lock or hardware wait is hidden in this model.

`settings::region::Range` independently confines reads, aligned 256-byte page
programs and aligned 4096-byte erases to the reserved 8192 bytes. It checks zero
length, addition/conversion overflow and end bounds before adding the physical
base. Five barrier tests exercise both owner orders, exact deadline boundaries,
replay/cancellation/failure and clock regression within each phase. The range
test checks every byte offset, page/sector boundary and oversized inputs.

These shared tests establish software admission rules; actual owner
acknowledgements and peripheral behavior still need hardware fault injection.

## Integrated startup and save path

Core0 owns the blocking Flash peripheral for its entire lifetime. With the
startup watchdog armed, before core1 launch, it checks the secure ARM flash boot
profile: normal 3.3 V QSPI mux, no configured CS1, identity address translation,
empty direct FIFOs and zero XIP streaming. It executes the reviewed RAM JEDEC
probe and permits the conservative two-sector layout only for EF/40/16.
`get_sys_info` provides configured capacity, not chip detection; JEDEC is a
separate check. Debug builds use volatile defaults because only release machine
code is qualified by the current artifact gate.

On blank/corrupt storage, validated defaults load. Storage errors, unsupported
schema or ambiguous generations disable saving and keep the live UI usable.
Valid boost unit and FPS preferences apply before normal presentation.
Brightness starts at Full on every boot; legacy brightness fields are normalized
in memory without scheduling a write, and live brightness is runtime-only.
Debug and logs expose DEFAULT, UNSAVED, SAVING,
SAVED, FAILED or VOLATILE. Saving is shown for an ordinary frame before pausing;
only verified readback reports success. An immutable older save does not clear
a newer UI change.

Main waits for the exact outstanding display completion and retains both affine
leases before requesting maintenance. The supervisor grants one entry feed and
then withholds all feeds until matching completion; the 2-second hardware
watchdog remains active. Input acknowledges only between complete I2C iterations
and after the peripheral reports idle. Acquisition stops admission and parks
with IRQs enabled. The wired owner first drains the whole UART command,
flushes, waits for BUSY to clear and invalidates transport samples. The
[BLE owner](../../firmware/pico2/src/tasks/ble.rs) checks radio CS and DMA1,
invalidates earlier sessions even on a rejected save and acknowledges Resume
before new bus work. See the [radio pause contract](../vehicle/ble-runtime.md#flash-cancellation-and-watchdog).

Every page/erase rechecks the live 500 ms write permit, range/mapping/profile,
all DMA channels idle, display DMA chaining disabled, SPI idle/TX empty, CS high
and I2C idle. Program buffers must be entirely in SRAM. HAL performs its own
core1 pause and global critical section; there is no outer critical section or
manual pause. A mid-operation timeout cannot safely cancel ROM work. Failed
restoration stays in RAM without feeding; failed owner resumption retains the
health ticket until watchdog recovery.

After the final synchronous operation and before yielding, TE records a gap.
The optional UART resumes through fresh discard/bootstrap. Encoder events/debounce and all
four button states reset, while sample timestamps retain wall-clock age. Main
discards the pre-maintenance render, invalidates its cache and renders again
from the current quality/link state before submitting another frame.

At the original settings integration checkpoint, source and linked-code
reviews found no additional blocker. Both outlines passed 237 host runtime
tests and two compile-fail checks. Strict host and Longan Clippy passed.
Release static SRAM was 380368 B stock, 383656 B Longan with TE, and 387160 B
Demo300 with both traces. Corresponding core0 headroom was 143920, 140632
and 137128 B. These figures describe linked allocations at that checkpoint.
Peak stack use requires hardware measurement. Serial/full-frame also passed
the byte/layout gates.

## Hardware acceptance boundary

Host journal power-cut models, release code gates and builds cannot qualify the
board. Still required: actual flash revision, clock/supply limits, cold-cache
dual-core writes, active UART/display/input transitions, watchdog fault injection,
every rollover/power-cut boundary, and reboot/update retention. Overclock modes
are not persistence-qualified by successful builds.
## December 27 nightly review

With rustc `087137af9877bea8fb2762d1d50d3930e220acb5` and the existing
Cortex-M33 Speed3 settings, the dashboard with both BLE traces and all three
stock utility ELFs linked a second reviewed form of the SRAM handler.

- IRQ25 still points to `0x20000001`. The two-byte Thumb wrapper at
  `0x20000000` contains `E000`, an unconditional branch to PC+4. It preserves
  exception LR and skips alignment padding. The former wrapper set and restored
  a frame pointer before the branch.
- The 168-byte helper at `0x20000004` preserves the old push of r7 and LR.
  Offsets [2,48) equal old [4,50), omitting only the frame-pointer assignment.
  Halfwords `E001 BF00` skip the padding and initial WFE. Offsets [52,168)
  are identical. Both exits restore the saved pair to r7 and PC.
- No call or literal fetch escapes SRAM in the pause loop. The status, write and
  read words use offsets 0x50, 0x54 and 0x58 from the SIO base. CPSID precedes
  the pause acknowledgment. Only the matching resume token reaches CPSIE,
  the ready check, resume acknowledgment and SEV. The core0 JEDEC and write
  bodies match the prior 1184-byte and 328-byte images exactly.
- The reset vector, startup copy bounds and unique initialized LOAD mapping
  were checked separately in all four artifacts. The gate accepts only a whole
  reviewed tuple with its own wrapper displacement. Mixed-body tests preserve
  that displacement and verify every inserted byte before expecting rejection.

See the [SDK FIFO definitions](https://github.com/raspberrypi/pico-sdk/blob/master/src/rp2350/hardware_regs/include/hardware/regs/sio.h#L636-L705),
[interrupt map](https://github.com/raspberrypi/pico-sdk/blob/master/src/rp2350/hardware_regs/include/hardware/regs/intctrl.h)
and [Arm procedure call standard](https://github.com/ARM-software/abi-aa/blob/main/aapcs32/aapcs32.rst).
This review covers those instruction sequences. It gives no physical timing,
power-loss or asynchronous fault qualification.
