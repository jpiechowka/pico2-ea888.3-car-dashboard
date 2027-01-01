# Acquisition before display coalescing

## Contract

Core 1 owns all eight `SensorState` accumulators. Every accepted measurement
updates current value, extrema and time-sampled history before a
`DashboardSnapshot` is published. Core 0 only reads presentation snapshots.
Rendering fewer frames can discard intermediate presentations without losing
between-frame extrema or changing the average/history sampling cadence.

Before accepting a reading, the channel checks both due write positions for
the trend and mean. A bad position leaves values, extrema and both rings
unchanged. Trend samples are at least 200 ms apart. At most 21 can lie in
the inclusive four-second horizon. The two slices straddling a ring wrap
are summed in physical order, preserving rounding in each two-second mean.
The trend reference clock is the latest accepted sample. The reader still
checks age independently.

An absent acquisition origin disables cache reuse. The issuer never returns
zero or wraps at the maximum. Its relaxed atomic update provides uniqueness
only. Snapshot publication remains responsible for synchronization. When
Studio merges older extrema on replay, a tied bound retains the older bit
pattern, including signed zero. The current sample stays unchanged.

After sample admission, expiry, warning commands and statistics resets, the
[core 1 producer](../../firmware/pico2/src/tasks/acquisition.rs) checks the
same identity as the completed snapshot. The origin, nonzero publication
revision **and** cache-exhaustion diagnostics must match the last send before
it can skip building a copy. Graph exhaustion alone can change this proof.
The check runs outside the Watch lock and before entering the separate
snapshot stack frame. Demo normally changes on every tick and goes straight
to that frame. A missing proof always sends. Maintenance forces publication
before the park acknowledgment, and the wired link still publishes separately.
The [one-minute replay](../../host/tests/configured_acquisition.rs) checks
the proof against every snapshot, including idle expiry and reset receipts.

Rust callers can import the same types through `dashboard_core::acquisition`
or `dashboard_core::measurements`. Use `sensors()` and `metadata()` to borrow
the lanes. A mode change via `set_mode`, or merely requesting `sensors_mut()`
or `metadata_mut()`, clears the copy's publication revision before editing.
The edited snapshot cannot match a live transport receipt even if no lane
changes. The original owner, sequence, reset generation and warning run remain
intact. This keeps synthetic edits from suppressing reevaluation.

The same owner carries a separate four-cylinder ignition group in the coherent
snapshot. These observations have independent source, sequence, capture time and
quality, with no scalar history/extrema allocation. Demo batches preflight all
counters before changing admitted cylinders and advance the outer measurement
sequence once per accepted group batch. A malformed member cannot block a valid
one. Typed numeric failures publish that cylinder's invalid quality while keeping
its last-good time. The group adds no vehicle producer or decoder.

Readers expire each cylinder after 500 ms without refreshing observations.
Statistics reset leaves those observations and timestamps intact. Shared warning
dwell uses admitted sample times; elapsed display time alone cannot activate or
clear a warning. Clearing needs all four fresh cylinders at or above the shared
clear threshold. Published masks keep the group warning and its cylinder-line
popup coherent with the measurements. See [sample quality](../vehicle/sample-quality.md).

The [configured warning producer](../../crates/dashboard-core/src/alarms/configured.rs)
rebuilds the snoozed mask and packed cylinder memberships after evaluating
inputs or applying a fresh command. An expiry pass visits only the set bits,
clearing each at its exact deadline. With no set bits, there is no second
warning-bank scan. A clock reversal or any new activation, including another
ignition cylinder, interrupts all snoozes once before publication. Each
activation still advances its own event serial up to the terminal watermark.
The [warning regressions](../../host/tests/advanced_alarms.rs) check
independent deadlines, partial acknowledgments, all 64 simultaneous rules
and statistics reset without erasing warning history.

Invalid and duplicate/regressed measurements are rejected per channel. One bad
channel cannot prevent another valid channel from updating. Snapshot sequence
and reset generation reject regressions; sequence exhaustion stops acquisition
before any partial mutation. Reset requests use a single latest-generation
command. The producer acknowledges the generation together with the reset data;
the display does not report completion before this acknowledgement. Replayed
reset generations do nothing.

The new-peak highlight and trend presentation expire using the display's current monotonic time,
even without another producer snapshot. The independently configured gauge
peak hold has its own 100–60000 ms lifetime and clears on unavailable data. The integrated model now carries typed
source/quality/disconnect state; Demo is explicit and the optional BLE prototype
does not enable ECU requests. See [sample quality](../vehicle/sample-quality.md) and
[transport qualification](../vehicle/diagnostic-transport.md).

## Source checks

The [acquisition task](../../firmware/pico2/src/tasks/acquisition.rs) and
[host tests](../../host/Cargo.toml) use `embassy-sync` 0.9.0 directly.

1. In `watch.rs`, `send` replaces the value and increments a u64 revision under
   the mutex. The renderer's `try_changed` clones a new snapshot under the same
   mutex. This can coalesce publications, which caused a missed peak in the old
   handoff. Statistics now run before publication, outside that lock.
2. In `signal.rs`, `signal` replaces the previous value. The acquisition task
   uses `try_take` to consume the latest reset generation. Repeated generations
   are idempotent.
3. Published `embassy-rp` 0.10.0 `critical_section_impl.rs` uses spinlock 31,
   core ownership and interrupt masking/restoration, including nested calls.
   Host tests use the std critical-section implementation and do not validate
   RP2350 spinlock latency. Tests bound DashboardSnapshot at 4160 bytes and the
   acquisition owner at 16384 bytes. The [advanced options measurement](advanced-options-admission.md)
   recorded a 4144-byte ARM snapshot. Linked task and stack admission remain
   separate. Watch wakes registered receivers under the lock. The dashboard
   keeps statistics and rendering outside it. Target critical-section duration still
   requires measurement. Watch's own u64 revision has no wrap recovery; at
   100 Hz its exhaustion is far beyond a vehicle service life.

## Historical stage 04 verification and baseline

Eight host tests cover between-frame peaks, 20/40/60 Hz and irregular readers,
130 seconds of history including ring wrap, malformed/late/retried channels,
coalesced reset acknowledgements/replays, expired indicators, bounded storage,
and 10000 concurrent publications with coherent values/timestamps/sequences.
Producer and reader use independent deadlines on a 1 ms simulated timeline;
the 130-second regular reader counts are asserted as 2601/5201/7801, including
the read at time zero. Reset success is shown only when the latest requested
generation is acknowledged, never merely because the button was pressed.
The rest of the host suite and strict host/firmware Clippy pass. Stock and
300 MHz target release builds link. None is a physical concurrency test.

New Criterion fixtures are saved in `host/baselines/stage04_acquisition/`:

| Fixture | Host median |
| --- | ---: |
| Eight-channel batch and snapshot | 443 ns |
| Watch publish/read copy round trip | 76.5 ns |

These establish a new baseline for the new contract. They are not a speedup
comparison with the old raw-value handoff, and are not RP2350 cycle counts.
The historical baseline retains its original host/toolchain/fixture and raw
samples. For a current capture, use a new name from `host`:
`cargo run --locked --manifest-path ../Cargo.toml -p dashboard-tools -- bench capture acquisition-new-run --runner-id ea888-workstation-01 --filter acquisition`.
Use [the comparison policy](benchmark-policy.md) for matched pairs; never relabel
current expanded workloads as the old stage04 capture.
