# Host benchmark capture and comparison

Correctness tests and Rust Criterion benchmarks run on the host. Their timings
do not establish RP2350 cycles, physical display FPS or ECU support.

Run from the repository root with the pinned Rust compiler and no concurrent
builds, other benchmarks or source edits. Use new names on each run.

```text
cargo run --locked -p dashboard-tools -- bench capture before-change --runner-id ea888-workstation-01 --filter 'scene/|acquisition/'
# Apply the implementation change, keeping the workload and capture tools fixed.
cargo run --locked -p dashboard-tools -- bench capture after-change --runner-id ea888-workstation-01 --filter 'scene/|acquisition/'
cargo run --locked -p dashboard-tools -- bench compare host/baselines/before-change host/baselines/after-change --budget-percent 20
```

`runner-id` is an operator attestation identifying one physical controlled
machine. Assign a different ID to each machine; OS/CPU descriptions cannot prove
machine identity. The identifier is not an automatic load, thermal or power
policy check. Keep those conditions stable and inspect distributions. Shared
GitHub runners run correctness and benchmark smoke checks, with no timing gate.

Capture policy 2 rejects direct compiler overrides (`RUSTC`), compiler wrappers,
target, profile and rustflags environment overrides, and effective Cargo
configuration overrides. The repository's only accepted host build setting
is `build.warnings = "deny"`. The root `.cargo/config.toml` is bound into the
comparison. Do not compare older captures lacking that policy as a matched pair.
`RUSTUP_TOOLCHAIN` is an allowed rustup selector. Its
value is recorded and must match between captures. Cargo uses the exact resolved
rustup compiler recorded by path and `-Vv`; the wrapper pins `RUSTC` internally
after rejecting caller overrides. The dated toolchain,
manifests, lockfiles, Rust implementation, all benchmark files and capture
tools are archived before execution and checked again afterward. Keep
`CARGO_TARGET_DIR` and `CRITERION_HOME` unset. Set `--features` or
`--no-default-features` identically on both captures. A filter must be a single
argument and cannot begin with a dash. The default `--timeout-seconds` is
3,600. Each child stream is capped at 8 MiB.

The [native collector](../../crates/dashboard-tools/src/bench/capture.rs)
saves `source.zip` and `run-inputs.json` before starting Criterion. A failed
benchmark retains those inputs and any available raw data. Only a rechecked
run receives `metadata.json`. Inspect the exit status and diagnostics even if
files exist. Names cannot reuse an existing capture or Criterion raw directory.

The comparison checks ZIP CRC, all archived hashes, complete raw files, at
least 30 finite positive samples per case, and identical measurement coverage.
It independently derives the median from Criterion's `time / iterations`
samples. Runner identity, OS/CPU, compiler, environment, Cargo configuration,
build options, host manifest/lock/toolchain, every benchmark helper and capture
tools must match, including the shared source inventory and process supervisor
when present. A newly introduced shared helper also changes workload identity.
An implementation difference is allowed; a changed workload requires separate
review and a new matched pair. Source archives also make such review possible.

New policy-2 records identify `dashboard-tools/bench` in `capture_tool`. They
bind the native CLI, runner, root Cargo inputs and source inventory. Historical
policy-2 pairs retain their original Python producer identity. Mixing producers
is rejected. The separate `bench compare-selected` command reproduces only the
[archived orientation review](orientation-landscape-2026-10-17.md#evidence-and-reproduction).
It cannot produce a passing strict comparison.

To restore an archived measurement into the local Criterion tree, use
`cargo run --locked -p dashboard-tools -- bench restore ae94c721`.
Repeated restoration verifies byte equality and rejects conflicting files.
The [host guide](../../host/README.md) shows the equivalent commands from `host/`.

The supplied percentage budget is explicit. Changes within budget pass; a
larger point estimate requires review. Disjoint 95% median intervals beyond
the budget are labeled regression. `--gate` fails on either review or
regression and is appropriate only on a controlled quiet runner. This heuristic
is not proof of causality or a substitute for repeated measurements.

Earlier checked-in captures remain historical evidence. Some predate source
archives, and captures through `stage07_maintenance` predate the effective
compiler/configuration checks and explicit runner ID. They cannot pass policy
2 comparisons and are not retroactively upgraded. Their reported costs and
correctness changes remain documented with their original limitations.

Primary implementation references: [Cargo configuration and precedence](https://doc.rust-lang.org/cargo/reference/config.html),
[effective configuration inspection](https://doc.rust-lang.org/cargo/reference/unstable.html#config),
and the locked Criterion 0.8.2 `src/analysis/mod.rs` median calculation.
