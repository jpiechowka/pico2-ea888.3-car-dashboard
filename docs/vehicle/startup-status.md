# Startup and transport status

After display initialization, the configurable startup path shows completed
boot checks and current transport status, then the selected splash and Dashboard.
The defaults are a brief 600 ms status screen and a 2500 ms animation. It never
asserts ECU connection or vehicle identity before evidence exists. Acquisition
continues throughout; faults and protected recovery exit startup immediately.
See [startup settings and previews](../configurator/startup.md). Demo remains an
explicit synthetic data build, with no automatic fallback.

The [header status](../../crates/dashboard-core/src/vehicle_status.rs) depends
on the acquisition mode. Demo leaves the transport label blank. Both vehicle
transports share `NO LINK`, `STARTING`, `RETRY`, `MAINT` and `RESET REQ`.
`MAINT` marks a maintenance pause. `RESET REQ` marks a terminal transport fault
requiring reset or power cycling while the UI continues to run.

- The [BLE prototype](ble-runtime.md) shows `PAIRING` during security setup,
  `BLE ONLY` for a ready adapter or `TEST PEER` for a ready synthetic peer.
  Neither ready state supplies vehicle measurements.
- The legacy wired transport can show `RAW ONLY`, `WAIT ECU`, `DATA` or
  `STALE`. Raw framing alone cannot establish ECU communication. `DATA`
  requires at least one fresh source-matching typed measurement. Other
  channels and the exact ECU software can remain unqualified. Staleness is
  reevaluated from time even without a new publication.

The Debug page and startup log use the shared `BootEvidence` classifier over
the raw RP2350 WATCHDOG_REASON and validated ROM boot metadata. Labels are
WD FORCED, WD TIMEOUT, WD BOTH, WD UNKNOWN, ROM REBOOT or OTHER. Known nonnormal
intentional ROM boot types produce ROM REBOOT; unknown reason bits stay visible.
OTHER does not assert power-on rather than an external or software reset.
A controlled NORMAL ROM reboot also uses the watchdog timer and may invalidate
the retained stage record. WD TIMEOUT describes the hardware indication, not
proof that firmware stalled or missed a feed. See the
[shared reset trace](../validation/probe-slot4-followup-2026-10-21.md#post-flash-watchdog-evidence).

The shared status policy has table-driven source/freshness cases and actual
pixel comparisons of both retained framebuffer headers through every link
state. Existing popup removal and full/retained replays still pass. These host
checks do not measure cold/warm device startup time, first physical pixel or
first ECU sample; those remain hardware acceptance measurements.
