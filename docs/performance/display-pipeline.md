# Frame ownership and DMA start

Two fixed aligned framebuffers are allocated in `ConstStaticCell`. A one-time
take creates unique, non-copyable leases. Rendering borrows the current lease;
submitting moves it into a capacity-one channel. The flusher has read access
until the HAL write completes. Boot rendering also ends each mutable borrow
before starting SPI. There are no global mutable framebuffer references.

The production lifecycle checks `(buffer ID, monotonically increasing frame ID)`
through Free, Rendering, Ready, Queued and InFlight. Completion must match both
IDs. Sequence exhaustion, stale/double events and invalid transitions fail
closed. A failed or overdue transfer is quarantined, with no further submission.

After RAMWR completes, the driver polls the actual HAL payload future before
sending Started. The renderer waits for that event before its next synchronous
render. A generic executor yield is not the start condition. The compile-time
`serial-display` feature preserves the same ownership checks but waits for
completion before rendering another frame.

Each lease retains its own [staged draw state](../../crates/dashboard-core/src/instrument_panel.rs).
Only complete draws may seed reuse. Dropping the draw at a checkpoint invalidates
that lease. A lease with no cells to repaint can still differ from the last
completed panel. Always run the [damage checks](partial-updates.md).
Built-in startup stills retain a per-lease identity across equal frames.
Custom artwork still decodes and verifies the selected frame row by row.
Debug clears once then paints each ordinal. Standalone row updates erase old
text. Logs clears in its header before painting the captured history.

The renderer accounts for input without damage before releasing an idle token.
Only submission materializes the trace and consumes represented input.
Only `frame-trace` builds copy input totals to the trace window. Work samples,
completion counters and watchdog progress keep their own clocks.

The renderer sets a 250 ms deadline for each start or completion event. With
`frame-trace`, the [flusher](../../firmware/pico2/src/tasks/flush.rs) also
wakes after one second without a request to check for a due
[telemetry report](telemetry-windows.md). Without tracing it waits indefinitely
for a request. A receive timeout never cancels the SPI/DMA future or returns
its lease. The application stops on a protocol/transfer fault.
See [independent watchdog recovery](progress-recovery.md). The HAL's synchronous
BSY and abort loops cannot be preempted by an async timeout.

## Offline transfer checks

`display::transfer::WireCapture` records the MOSI byte stream in a caller-supplied
slice. A full landscape window uses 11 command/address bytes and 153,600 RGB565
bytes. A mode change adds two bytes. Each call reserves its complete operation
before copying. On a returned payload error, `flush_plan` deasserts selection and
leaves the already recorded prefix available. `host/tests/panel_transfer.rs`
checks capacity, framing, replay order, caller-visible cleanup and partial failures.
The model records no pin timing and requires no new allocation in firmware.
A [first poll](https://doc.rust-lang.org/core/future/trait.Future.html#tymethod.poll)
can finish immediately. Only the synchronous replay tests may discard wakeups
using [Waker::noop](https://doc.rust-lang.org/core/task/struct.Waker.html#method.noop).

## Source cross-check, 11 October 2026

- PIM715 is a 320 x 240 ST7789V panel according to its
  [manufacturer](https://shop.pimoroni.com/products/pico-display-pack-2-8).
  The [manufacturer driver](https://github.com/pimoroni/pimoroni-pico/blob/main/drivers/st7789/st7789.cpp)
  confirms the RAMWR/DC protocol, 16-bit pixel data and inclusive 0..319 / 0..239
  window bounds. The existing panel orientation and RGB565 byte order remain.
- The published `embassy-rp` 0.10.0 source was inspected locally: `spi.rs::write`
  creates `tx_dma.write(...)` before its first await; `dma.rs::configure` writes
  the addresses/count, fences, and enables the channel. After DMA completion,
  SPI write waits for BSY to clear before returning. CS rises only afterward.
  Crate source commit: `84444a19eb57d978e3c09fcdc8e60cdd7278eb03`.
- The [Raspberry Pi SDK hardware reference](https://www.raspberrypi.com/documentation/pico-sdk/hardware.html)
  distinguishes abort completion and warns about RP2350-E5 when aborting a
  chained channel. This pipeline never cancels its payload future or chains DMA.
  The locked HAL Drop implementation waits synchronously for busy to clear;
  that is another reason to retain ownership and reset on a stall.
- The original review covered `embassy-sync` 0.8.0. The [dashboard](../../firmware/pico2/Cargo.toml)
  and [host tests](../../host/Cargo.toml) now use 0.9.0 directly. A full
  channel returns the unsent message from `try_send` and keeps the queued
  message until receive. Host tests use `critical-section` 1.2.0's host
  implementation. RP2350 spinlocks, IRQ delivery and real DMA ordering
  still require device tests.

## Evidence and remaining measurements

Tests cover delayed/immediate completion, first-poll order, bounded channel
ownership, stale/wrong/double events, quarantine and ID exhaustion. Compile-fail
tests reject mutation after submission and release while pixels are borrowed.
Stock and serial fallback builds pass. FPS now counts completed HAL transfers,
not render-loop iterations. This is software-observed completion; executor delay
can extend its measured duration after the wire transfer has finished.

Debug's Waits counter counts completion receives that were not immediately ready;
ordinary pipeline backpressure is not a warning. Flush identifies the transfer
owner only while a transfer is outstanding, and shows unavailable after a
successful HAL return. Failed transfers retain their ownership indication.
The UI-work cycle fraction excludes cooperative startup-validation and raster
yields, but includes interrupt cycles during measured segments. It is not total
core utilization and does not include other tasks executing while the UI yields.
Each core checks DWT enable/availability bits and progress over a bounded 64-NOP
initialization interval. A failed check renders its work/cycle observations
unavailable. It does not reset CYCCNT, calibrate the physical clock or replace
the separate target-benchmark validation, and it cannot detect a later debugger
or external change that disables the counter.

Logic-analyzer acceptance remains open: trace payload start before the next
render, CS through the final SCK edge, alternating buffer contents, DMA stalls,
and physical scan/TE behaviour. Host tests cannot prove physical FPS, tearing,
input latency, overclock stability or ECU support.
