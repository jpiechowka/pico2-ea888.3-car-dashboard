# Measurement source and quality

The acquisition owner now accepts canonical `Quantity` values with an explicit
source, capture time and per-channel sequence. Publication sequence and reset
acknowledgement remain separate. Vehicle mode starts with every channel unknown.
The `demo` Cargo feature explicitly selects synthetic data; disconnects never
select it automatically. The configured acquisition and diagnostic session
owners are integrated; transport and ECU qualification remain separate gates.

Vehicle ingestion rejects future times, duplicate/regressed sequences or sample
times, source/PID mismatches, non-diagnostic response IDs and changes of responder
or source within a channel. Invalid numeric payloads invalidate quality without
altering last-good statistics. Faults preserve those statistics and their original
timestamp. Recovery requires a newer valid sample. Sequence exhaustion is terminal
and checked before mutation, including mixed typed and batch Demo ingestion.

For scalar samples marked `Valid`, a zero sequence, missing receipt, or
receipt different from the status timestamp is `InvalidPayload`. Time zero
itself is valid. The snapshot value also needs a matching sample timestamp
and an admitted source. Faults can have a newer status timestamp than their
retained last-good value. They retain their explicit fault quality.

Freshness is evaluated against the presentation clock, so a coalesced or stopped
producer cannot keep a stale value visible. Provisional age limits are 500 ms for
boost/lambda, 2 s for module voltage and 3 s for temperatures. These are software
presentation limits, not validated polling rates for this car. Unknown, stale,
unsupported, transport-faulted or invalid channels show `--` with a status label;
they do not show zero or old graphs. A configured remembered warning uses a
separate steady latch/acknowledgment badge with the actual unavailable quality;
it never supplies a fresh reading or a raw active decision. A valid zero remains distinct.
Both retained framebuffer caches include the effective quality and source.

## Four-cylinder ignition correction

Ignition has four independent observations outside the eight scalar channels.
Each carries signed degrees, source, capture/status times, sequence and quality.
Only explicit Demo input is admitted; Vehicle shows unsupported (`N/A`). There
is no ECU request, decoder or automatic synthetic fallback. Studio and firmware
Demo use the same elapsed-time generator.

Finite values in −327.68 through 327.67 are accepted as representation bounds,
not validated engine limits. A valid observation remains fresh through age
500 ms and becomes stale after that. Readers check age using their current
monotonic clock; repainting, statistics reset and a stopped producer cannot
refresh it. One cylinder's missing/faulted input does not invalidate the others.
Typed invalid numeric input hides the previous value while preserving its
last-good timestamp; future, regressed and wrong-source candidates reject.
Recovery requires a newer admitted observation. Owner clock reversal invalidates
stored valid observations so advancing back to the old time cannot revive them.

Every widget size shows cylinders 1/2 above 3/4, not firing order or engine
position. Numeric, OK/RET and simultaneous status/number modes share quality
gates. Raw negative degrees mean RET even when rounding displays zero; signed
zero and positive values mean OK. Unavailable quadrants show `NO DATA`, `STALE`,
`N/A`, `LINK ERR` or `INVALID`, never a stale number or OK.

The optional warning remains DemoOnly. One shared strict-below trigger and
at-or-above clear threshold govern the group; all four must be fresh and clear
to finish clearing. Dwell requires new admitted measurements. Latch, snooze and
completed-page acknowledgment retain their existing rules. Cylinder-line popups
identify active or remembered members without treating remembered data as fresh.
See [warning controls](../configurator/advanced-controls.md).

## Scalar source qualification

Lambda is the canonical mixture quantity. No unconditional lean/optimal alarm
is inferred from a fixed AFR threshold. `ECU V` identifies control-module
voltage, not a battery-terminal measurement. Default Vehicle alarm coloring remains unavailable until source semantics and
policies are qualified. Configured VehicleAndDemo rules still require the actual
source, quality and operating-context gates. Demo thresholds are synthetic UI
fixtures, not vehicle limits; see [alarm policy](alarm-policy.md).

An accepted typed source does not establish vehicle compatibility. The transport
must still enforce selected responder, request, payload width, capabilities,
scaling and epoch. In particular, PID4F can change MAP/wideband scaling; the
decoder must not silently assume the default when scaling is unknown.
No DNU-specific DID, DSG oil or physical EGT source is enabled by this change.
See [vehicle evidence limits](canchecked-dnu-evidence.md).

## Lambda and derived AFR

The default lambda cell includes a secondary gasoline-equivalent readout:
`AFR = lambda * 14.7`, labelled `EQ 14.7`. Configured readouts may select lambda,
AFR or both and an explicit stoichiometry/blend estimate; see
[advanced controls](../configurator/advanced-controls.md). Examples: lambda 0.800 gives 11.76, 1.000 gives 14.70, and 1.200
gives 17.64. Current AFR and lambda use the same prepared canonical value before rounding,
including display smoothing when enabled. Raw warnings, history, extrema and
peaks remain unsmoothed. The graph, acquisition and alarm model continue
to use lambda; this adds no second sensor or independent AFR alarm.

The user's fuel is Shell V-Power Racing 100 labelled E5.
[E5 denotes up to 5% ethanol](https://www.gov.uk/guidance/e10-petrol-explained);
the fuel name and label do not supply the actual tank blend or its
stoichiometric mass ratio.
Consequently the 14.7 display scale is a convention, not a claim of exact E5 AFR.
The [AEM X-Series manual](https://documents.aemelectronics.com/7de5aac1eb25d0b33b15314fdaed2446291df20e.pdf)
explains fuel-dependent AFR conversion and uses 14.65 for its own gasoline
display. That product-specific scale is not assumed to identify this fuel.

Derived text and retained-frame keys share the same formatter, including AFR
changes that do not change the rounded lambda digits. It shows `AFR --` for
nonfinite, nonpositive or unrepresentable results outside the 0.01..999.99
display window. This is a formatting bound, not a validated sensor range.
The entire cell still obeys lambda's source, payload, timestamp and freshness
guards. Stale or unqualified lambda cannot retain an apparently live AFR.
Vehicle lambda remains unavailable until its actual source/scaling is qualified;
Demo continues to use synthetic lambda.

## Historical stage 06 verification and cost

114 runtime host tests and two compile-fail ownership checks pass in both outline
modes. New tests cover absence versus zero, all channel stale boundaries,
timestamp/source/replay rejection, invalid/fault recovery, mixed Demo sequence
monotonicity and preflight exhaustion. Actual retained pixel replay covers both
buffers through valid, stale, link-fault and recovery states. The original numeric
shortening and timed trend tests retain their original meaning under these rules.
An independent review found the mixed Demo sequence defect; its regression test
failed before the correction and passes afterward.

Strict host and firmware Clippy pass. Stock Vehicle and Demo with both traces at
300 MHz cross-build and pass the ELF RAM boundary gate: stock static 374352 B,
headroom 149936 B; Demo/trace300 static 381136 B, headroom 143152 B. These figures
are linked capacity, not measured stack maxima.

The raw 30-sample Criterion run in `host/baselines/stage06_typed` records source
hashes, command, host and toolchain. Local medians:

| Fixture | Median |
| --- | ---: |
| Typed single-channel ingestion and snapshot | 277.5 ns |
| Eight-channel Demo batch and snapshot | 436.5 ns |
| Coherent Watch copy roundtrip | 77.7 ns |
| Full eight-cell scene | 105.480 us |
| Retained stationary scene | 1.955 us |
| Full scene with one changing cell | 104.313 us |
| Retained one changing cell | 11.217 us |

This establishes the new typed/canonical-lambda baseline. Earlier scene output
included AFR text and different labels, so cross-stage differences are not an
isolated optimization measurement. Same-contract paired render paths remain
comparable. Acquisition/copy costs are close to the earlier 443.2/76.5 ns run,
within the observed local variation. No physical FPS, ECU support, UART timing or
vehicle alarm validation is established by these host measurements.
