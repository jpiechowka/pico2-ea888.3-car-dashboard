# Progress supervision and RP2350 recovery

The dashboard watchdog starts after HAL initialization and before core 1 is
launched. The initial 15-second limit bounds startup failure. After display
initialization, a core-0 task checks progress every 50 ms and on maintenance
mailbox readiness. Both supervisors [keep the periodic deadline](../../firmware/pico2/src/supervision.rs)
across early wakes. Begin permits one entry feed. An early End does not
cause an extra feed. Outside maintenance, ordinary feeds require a due
periodic observation and passing health checks. The hardware deadline is two
seconds. A fault takes priority even on an early wake.

- Acquisition, rendering and input must each advance within 500 ms.
  A completed input reconnect failure counts as progress.
- Pending display work requires a completed transfer within 250 ms.
- The supervisor rejects gaps over 250 ms and backward time.

With `ble-obd`, the [supervisor](../../firmware/pico2/src/tasks/recovery.rs)
also checks the radio fatal flag and [progress counter](../../crates/dashboard-core/src/ble/runtime.rs).
The first change has a 10 s budget. After that, 500 ms without observed
progress latches a failure. During [flash maintenance](../hardware/flash-persistence.md)
the supervisor rebases radio progress and feeds once on entry. The
[maintenance monitor](../../crates/dashboard-core/src/health.rs) requires an idle,
unchanged display and at most 1,000 ms for the pause. Feeding resumes only
after a validated exit.

Any fault latches until reset. No further feeding occurs, even if a counter
later changes. This checks task operation: lack of valid ECU measurements must
produce stale/unavailable data, not be confused with a dead acquisition task.
The no-damage display path marks display idle and sleeps for 16 ms while
keeping acquisition, input and UI progress requirements. Queuing a later
transfer starts a fresh completion deadline. The queue generation counter is
observed as well as the pending flag, so a short idle transition missed between
supervisor polls cannot give a new transfer the previous job's deadline.

The transfer timeout cancels only channel reception. A stalled SPI/DMA future
keeps its framebuffer until hardware reset. The watchdog is intended to cover
HAL busy loops, lost timer alarms, a dead executor, and panics that stop useful
progress. No software reset or unsafe lease release is attempted on timeout.

## Register correction and checks

The published Embassy RP 0.10.0 watchdog uses `0x0001fffc` for PSM.WDSEL, the
RP2040 layout. On RP2350, ROSC/XOSC are bits 2/3 and the register extends through
bit 24. The [`RecoveryWatchdog` wrapper](../../firmware/pico2/src/drivers/watchdog.rs)
immediately replaces that mask after HAL start with `0x01fffff3`, then
checks the readback, enabled/running 1 MHz
tick, watchdog enable and disabled debug-pause bits.
It exposes feeding, boot evidence and retained fault recording. The raw HAL
watchdog stays private so callers cannot restore the incorrect mask by
restarting it or calling `trigger_reset`.

Cross-checked against:

1. Raspberry Pi's [RP2350 datasheet](https://datasheets.raspberrypi.com/rp2350/rp2350-datasheet.pdf),
   section 7.4 PSM reset sequencing and WDSEL register layout.
2. The official SDK's [watchdog implementation](https://github.com/raspberrypi/pico-sdk/blob/079c6f39023649b154152db30f1d781e884879bc/src/rp2_common/hardware_watchdog/watchdog.c)
   and [RP2350 register definitions](https://github.com/raspberrypi/pico-sdk/blob/079c6f39023649b154152db30f1d781e884879bc/src/rp2350/hardware_regs/include/hardware/regs/psm.h).
3. Exact locked `embassy-rp` 0.10.0 watchdog/clocks source and `rp-pac` 7.0.0
   RP2350 PSM/TICKS accessors. Enabling `unstable-pac` exposes those existing
   typed accessors without changing HAL runtime features or locked versions.

The original mask is inconsistent with RP2350 and the SDK. Since PSM resets are
sequenced, missing CPU bits alone does not prove a particular observed reset
failure. No such physical failure has been reproduced here.

The [October dependency review](../dependencies/upgrade-2026-10-11.md) tracked
Embassy's [RP2350 lost-alarm report #6528](https://github.com/embassy-rs/embassy/issues/6528)
and [DMA EN-clear fix #6002](https://github.com/embassy-rs/embassy/pull/6002).
The [vendored HAL](../../firmware/vendor/embassy-rp/src/dma.rs) still writes
the abort bit and waits for BUSY to clear without first clearing EN. This application
does not chain or cancel payload DMA, and makes no general cancellation-safety
claim for that HAL version.

## Verification boundary

Host fault tests exercise independent stalls, healthy counter wrap, idle-display
rules, late supervisor polls, clock regression and latched failure. Strict host
and firmware Clippy plus stock/300 release builds pass. Physical acceptance
requires injecting each stall, measuring the reset delay, checking both cores
and peripherals restart, and verifying cold/USB/SWD/watchdog boot and timer-wrap
soak. The watchdog does not remove those hardware validation requirements.

Recovery still depends on the shared reference clock; this cannot guarantee recovery from every hardware failure.
