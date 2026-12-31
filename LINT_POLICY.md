# Rust lint and documentation policy

The standing rules in [AGENTS.md](AGENTS.md) apply to all first-party sources,
including examples, generated code, tests, build scripts and firmware tools.
A failing check blocks acceptance. No hardware run is part of verification.

Approved Clippy exceptions: reviewed sites only

The owner permits local expectations for individual **nursery or restriction**
diagnostics. These are engineering decisions. No claim of a Clippy false
positive is implied. Keep each attribute on the narrowest applicable expression
or item with an adjacent `CLIPPY-LOCAL` ID, explanation and specific reason.
Review a changed owner in context before updating its SHA-256. Do not blanket
a crate, generated tree, lint group or build with an exemption. The [guard](crates/dashboard-tools/src/suppressions.rs)
matches each [registered site](#registered-sites) once against the pinned
inventory and full LF-normalized source. Rust's [unfulfilled expectations](https://doc.rust-lang.org/reference/attributes/diagnostics.html#the-expect-attribute)
remain errors when Clippy runs the applicable configuration. Delete the
attribute and row as soon as the trigger goes away.

## Push checks and release verification

- For development use `cargo run --locked -p dashboard-tools -- verify --quick`. It checks
  policy continuity, inventory, sources, negative controls, ABI, five format
  checks and shared Clippy. [CI](.github/workflows/ci.yml) runs the other
  native, browser, firmware, driver, Python and image checks in parallel.
- CI builds the [verifier](crates/dashboard-tools/src/policy/verify.rs) in a
  separate checkout of the preceding trusted revision. Its [control list](crates/dashboard-tools/src/policy.rs)
  protects the gates, their fixtures and execution. CI also checks its own
  workflow before running the verifier. Changes to those controls require
  independent review. [Examples and failure handling](docs/validation/host-tools.md#what-requires-independent-review)
  distinguish them from ordinary tools, prose and owner hash updates.
- A published release or manual dispatch runs the same independent jobs and
  the full verification plan. `--preflight` checks the shared prerequisites
  first. Then 128 Windows jobs partition the plan, preserving native execution
  evidence for cross builds. A final job validates all receipts and tests the
  collected Markdown. Rerun **all** jobs together after a failure. Receipts
  cannot cross commits, workflow runs or attempts.
- Publication triggers verification after the release exists. Dispatch manually
  on the intended commit to verify before publishing. Partial modes cannot
  certify a release. Local full verification uses the command below.

### Reviewed source changes

An edit to a file with a registered expectation still invalidates its old
SHA-256. Review the change and replace **every** affected digest with the
hash of the full UTF-8 owner after removing a leading BOM and normalizing CRLF
to LF. The verifier never writes these hashes. It [checks both versions](crates/dashboard-tools/src/suppressions/registry/continuity.rs)
against their respective registrations when the digest changes.

Keep IDs, paths, lints, reasons, configuration gates, rationale and attached
scope intact. A move, a new exception or removal requires independent review.
Remove obsolete attributes and rows together. The separate [source audit](docs/validation/host-tools.md#source-audit)
still requires an exact match for every registered finding. Run the affected
Clippy configurations too. Token comparison cannot verify macro expansion or
the continued need for an exception.

## Frozen scope

Use `cargo run --locked -p dashboard-tools -- verify` from the repository root.
A partial replay, a plan and a compiler-only check cannot establish acceptance.
See [the machine-readable inventory](docs/validation/rust-lint-inventory.json)
for the rule names, groups, defaults, gates, selected levels, conflicts and
per-root additions. `via` names the Cargo lint key, group, compiler default
or recorded incompatibility. Rustc uses the `rust` table. Warnings are denied
at priority -1 and explicitly listed members at 0. No numeric Clippy thresholds
are adjusted. An inventory entry is a policy decision. Execution receipts
determine which cases were verified.

The pin is `nightly-2026-12-27`, rustc/rustdoc 1.103.0-nightly
`087137af9877bea8fb2762d1d50d3930e220acb5`, LLVM 23.1.8, Cargo
`02e765c49a633093da82bc47b357e958fe0e7137`, Clippy 0.1.103 and
rustfmt 1.13.0-nightly. No first-party manifest declares an older MSRV.
The five graphs use Edition 2024. The retained upstream graphs also use
2021. No first-party compiler selection depends on the default rustup channel.

| Registry | Entries | Policy |
| --- | ---: | --- |
| [rustc](https://github.com/rust-lang/rust/blob/087137af9877bea8fb2762d1d50d3930e220acb5/compiler/rustc_lint/src/lib.rs) | 258 | 62 opt-ins, 142 warn, 54 deny. Includes the special warnings entry. |
| [rustdoc](https://github.com/rust-lang/rust/blob/087137af9877bea8fb2762d1d50d3930e220acb5/src/librustdoc/lint.rs) | 14 | All 13 group members plus the separately gated missing-example lint. |
| [Clippy](https://github.com/rust-lang/rust/blob/087137af9877bea8fb2762d1d50d3930e220acb5/src/tools/clippy/clippy_lints/src/declared_lints.rs) | 842 | All 499 default, 149 pedantic, 52 nursery and four of five cargo members. Review all 137 restrictions individually. |
| [Cargo](https://github.com/rust-lang/cargo/blob/02e765c49a633093da82bc47b357e958fe0e7137/src/diagnostics/rules/mod.rs) | 16 | 15 public, one test-only. Require kebab-case packages and features. Keep the externally used host executable `ble_probe_captures`. |

### Decisions before remediation

- `clippy::all` is an [alias of default](https://github.com/rust-lang/rust/blob/087137af9877bea8fb2762d1d50d3930e220acb5/src/tools/clippy/declare_clippy_lint/src/lib.rs#L46-L72).
  Both names select the same 499 rules. Use the complete default,
  pedantic and nursery groups. Each of the five workspace Clippy tables
  also names 210 individual checks. Of these, 117 are restriction checks,
  89 are explicit members of the three full groups, and four are Cargo
  checks. The inventory's `clippy_explicit` list is a 115-name subset.
  The four Cargo checks are
  `cargo_common_metadata`, `negative_feature_names`, `redundant_feature_names`
  and `wildcard_dependencies`. The owner removed the duplicate-version rule.
  Retain its inventory entry solely for toolchain drift detection. Selecting
  the Cargo group would turn it back on. Check [dependency currency](docs/dependencies/upgrade-2026-12-30.md)
  separately. The [Cargo lints](https://doc.rust-lang.org/nightly/cargo/reference/lints.html)
  are separate. Do not select contradictory snake-case rules or Cargo's
  [internal test fixture](https://github.com/rust-lang/cargo/blob/02e765c49a633093da82bc47b357e958fe0e7137/src/diagnostics/rules/im_a_teapot.rs).
- Match compiler names against [the opt-ins](https://doc.rust-lang.org/nightly/rustc/lints/listing/allowed-by-default.html)
  and the [pinned registry](https://github.com/rust-lang/rust/blob/087137af9877bea8fb2762d1d50d3930e220acb5/compiler/rustc_lint_defs/src/builtin.rs).
  The migration spellings for async identifiers, disjoint closures, elided
  lifetimes, or-patterns and single-use lifetimes are in `rustc_renamed`.
  `keyword_idents` expands to the 2018 and 2024 diagnostics.
  Edition 2021 changes the defaults for `static_mut_refs` and
  `unsafe_op_in_unsafe_fn`. Host, Wasm, ARMv8-M and the ARMv6-M link fixture
  give identical registries for a given edition.
- Require the seven non-internal lint gates in crate roots. The manifest
  alone cannot enable their diagnostics. Enabling `unstable_features`
  then rejects those declarations. `link_llvm_intrinsics` triggers
  `internal_features`. The latter and `deprecated_in_future` are reserved
  for compiler/standard library code. Gated compiler defaults in the inventory
  only apply where that language feature is active.
- Keep the [rustdoc example gate](https://doc.rust-lang.org/nightly/rustdoc/lints.html)
  separate from `rustdoc::all`. Rustdoc can insert allowances in generated
  harnesses. Check the original expanded snippets with the matching compiler
  and Clippy as well as running the host doctests. A cross-target metadata
  compile is distinct from a link and from execution.
- Firmware uses explicit protocol byte order. No native byte order is allowed.
  Preserve floating-point signal calculations, integer checks and the distinction
  between bounded saturation, wrapping counters and rejected overflow.
  Restriction conflicts and root-specific additions are recorded in the inventory.
  Device and portable contracts deny console output. Cargo build scripts still
  emit their required directives. Do not turn a single-use safety boundary into
  a duplicated or inlined hardware operation to satisfy a style rule.
- The [Cargo configuration](https://doc.rust-lang.org/nightly/cargo/reference/config.html#buildwarnings)
  sets lint warnings to deny. Check other warning streams separately. Vendor
  originals remain pinned by archive identity. Local overlay deltas are reviewed
  against their upstream owners. Original suppressions are never a template for
  new code. A changed vendor finding must pass both source and origin review.

### Coverage and verification

`cargo run --locked -p dashboard-tools -- matrix plan` writes an exact command per
workspace, target, profile and feature set. Inspect `plan.json` before using
`--only` or `--shard I/N` to reproduce a failure. A partial selection always
remains partial. Use isolated output for same-named targets and inspect
both the command result and actual emitted artifacts. Build scripts execute
on the host. The five first-party inputs contain 242 Cargo targets. The
retained RP2040 ABI object is an additional compile/link-only fixture.
[Existing CI](.github/workflows/ci.yml) retains separate vendor, Miri,
browser, performance smoke and physical-image admission checks. Never run
a device runner as a documentation test.

The initial migration removed 42 first-party suppression attributes outside
vendor trees and three in locally changed driver code. Later reviews introduced
the individual expectations in the register below. The vendor comparison
checks origin and owner, since moving an attribute to a different function
can leave a count unchanged. A source scan cannot establish what arbitrary
generators emit. Check build outputs and expanded APIs too.

## Scope of the local decisions

Review the adjacent Rust comments and reasons before changing an owner.
The following families describe the pinned build and are subject to the same
source, compiler and feature checks on the next change.

| IDs | Why the diagnostic is local | Recheck and removal |
| --- | --- | --- |
| D001–D042 | Dashboard boot visibility, local Embassy tasks, two wire discriminants and fail-stop resource invariants | Review private boot ownership, actual generated task, representation and watchdog recovery. Remove when the invariant or expansion changes. |
| P001–P031 | Probe, identity and collector futures retain local peripherals, references or spawners | Verify per-core executor affinity and disconnect or cancellation ownership for all three binaries. Do not mark the underlying resources Send. |
| L001–L019 | Defmt generates a guarded module-path index for enabled messages | Retest off, default and module-specific filters against [the pinned macro](docs/performance/logging.md). Delete when the generated index no longer triggers the check. |
| W001–W044 | Browser promises and callbacks remain local to the originating JavaScript environment. Two visibility annotations keep the mount boundary private. | Review cancellation, expiry, mount visibility and worker replies in both Wasm configurations. |
| V001–V339 | Leptos and TypedBuilder generate paths, prop bindings, builders and required-prop markers. One expression can expand to several tag paths. | Recheck each expansion with the locked dependencies and both browser feature selections. Remove the local attribute when the expansion changes or has no remaining hit. |

[Verification evidence](docs/validation/strict-nightly-2026-12-27.md#parallel-ci-and-dependency-recheck)
records the independent review, compiled configurations and residual limits.

## Registered sites

| ID | Owner | Clippy lint | Reviewed owner SHA-256 (LF) |
| --- | --- | --- | --- |
| D001 | `firmware/pico2/src/view_config.rs` | `redundant_pub_crate` | 687a8c4708cd4f6919dfb56eacd37ca0c5dd1de0915cc2b60e8a1a58752fb16b |
| D002 | `firmware/pico2/src/view_config.rs` | `redundant_pub_crate` | 687a8c4708cd4f6919dfb56eacd37ca0c5dd1de0915cc2b60e8a1a58752fb16b |
| D003 | `firmware/pico2/src/main.rs` | `future_not_send` | 42d1ecd0a9b1dc86d2c57dfc03402bf84f2c46abceecb7d145001ca6871063a2 |
| D004 | `firmware/pico2/src/main.rs` | `future_not_send` | 42d1ecd0a9b1dc86d2c57dfc03402bf84f2c46abceecb7d145001ca6871063a2 |
| D005 | `firmware/pico2/src/tasks/acquisition.rs` | `future_not_send` | bb7d57af4798fc1c584767c74e63d90b975276c5c7af430f1fa1664628579f50 |
| D006 | `firmware/pico2/src/tasks/ble.rs` | `future_not_send` | 1afddaa1c82342915339a5e2eec72256e24d0b158a1c6ca049b02e8c3d30c81f |
| D007 | `firmware/pico2/src/tasks/ble.rs` | `future_not_send` | 1afddaa1c82342915339a5e2eec72256e24d0b158a1c6ca049b02e8c3d30c81f |
| D008 | `firmware/pico2/src/tasks/ble.rs` | `future_not_send` | 1afddaa1c82342915339a5e2eec72256e24d0b158a1c6ca049b02e8c3d30c81f |
| D009 | `firmware/pico2/src/tasks/ble.rs` | `future_not_send` | 1afddaa1c82342915339a5e2eec72256e24d0b158a1c6ca049b02e8c3d30c81f |
| D010 | `firmware/pico2/src/tasks/ble.rs` | `future_not_send` | 1afddaa1c82342915339a5e2eec72256e24d0b158a1c6ca049b02e8c3d30c81f |
| D011 | `firmware/pico2/src/tasks/ble.rs` | `future_not_send` | 1afddaa1c82342915339a5e2eec72256e24d0b158a1c6ca049b02e8c3d30c81f |
| D012 | `firmware/pico2/src/tasks/ble.rs` | `future_not_send` | 1afddaa1c82342915339a5e2eec72256e24d0b158a1c6ca049b02e8c3d30c81f |
| D013 | `firmware/pico2/src/tasks/ble.rs` | `future_not_send` | 1afddaa1c82342915339a5e2eec72256e24d0b158a1c6ca049b02e8c3d30c81f |
| D014 | `firmware/pico2/src/profiling/target_bench.rs` | `as_conversions` | b0b2feb90956c6fd7bf66899c0155c39ffcf7ed4c12aecdb724eb819c8b42af2 |
| D015 | `firmware/pico2/src/profiling/target_bench.rs` | `as_conversions` | b0b2feb90956c6fd7bf66899c0155c39ffcf7ed4c12aecdb724eb819c8b42af2 |
| D016 | `firmware/pico2/src/runtime.rs` | `expect_used` | c2cc525d9e130dfd5f55fcaee1cd78e1a55bbcc56f467ad9c16116d692f402fb |
| D017 | `firmware/pico2/src/runtime.rs` | `expect_used` | c2cc525d9e130dfd5f55fcaee1cd78e1a55bbcc56f467ad9c16116d692f402fb |
| D018 | `firmware/pico2/src/runtime.rs` | `expect_used` | c2cc525d9e130dfd5f55fcaee1cd78e1a55bbcc56f467ad9c16116d692f402fb |
| D019 | `firmware/pico2/src/runtime.rs` | `expect_used` | c2cc525d9e130dfd5f55fcaee1cd78e1a55bbcc56f467ad9c16116d692f402fb |
| D020 | `firmware/pico2/src/runtime.rs` | `expect_used` | c2cc525d9e130dfd5f55fcaee1cd78e1a55bbcc56f467ad9c16116d692f402fb |
| D021 | `firmware/pico2/src/runtime.rs` | `expect_used` | c2cc525d9e130dfd5f55fcaee1cd78e1a55bbcc56f467ad9c16116d692f402fb |
| D022 | `firmware/pico2/src/runtime.rs` | `expect_used` | c2cc525d9e130dfd5f55fcaee1cd78e1a55bbcc56f467ad9c16116d692f402fb |
| D023 | `firmware/pico2/src/runtime.rs` | `expect_used` | c2cc525d9e130dfd5f55fcaee1cd78e1a55bbcc56f467ad9c16116d692f402fb |
| D024 | `firmware/pico2/src/runtime.rs` | `expect_used` | c2cc525d9e130dfd5f55fcaee1cd78e1a55bbcc56f467ad9c16116d692f402fb |
| D025 | `firmware/pico2/src/runtime.rs` | `expect_used` | c2cc525d9e130dfd5f55fcaee1cd78e1a55bbcc56f467ad9c16116d692f402fb |
| D026 | `firmware/pico2/src/runtime.rs` | `expect_used` | c2cc525d9e130dfd5f55fcaee1cd78e1a55bbcc56f467ad9c16116d692f402fb |
| D027 | `firmware/pico2/src/runtime.rs` | `expect_used` | c2cc525d9e130dfd5f55fcaee1cd78e1a55bbcc56f467ad9c16116d692f402fb |
| D028 | `firmware/pico2/src/runtime.rs` | `expect_used` | c2cc525d9e130dfd5f55fcaee1cd78e1a55bbcc56f467ad9c16116d692f402fb |
| D029 | `firmware/pico2/src/main.rs` | `expect_used` | 42d1ecd0a9b1dc86d2c57dfc03402bf84f2c46abceecb7d145001ca6871063a2 |
| D030 | `firmware/pico2/src/runtime.rs` | `expect_used` | c2cc525d9e130dfd5f55fcaee1cd78e1a55bbcc56f467ad9c16116d692f402fb |
| D031 | `firmware/pico2/src/tasks/ble.rs` | `expect_used` | 1afddaa1c82342915339a5e2eec72256e24d0b158a1c6ca049b02e8c3d30c81f |
| D032 | `firmware/pico2/src/tasks/ble.rs` | `expect_used` | 1afddaa1c82342915339a5e2eec72256e24d0b158a1c6ca049b02e8c3d30c81f |
| D033 | `firmware/pico2/src/tasks/ble.rs` | `expect_used` | 1afddaa1c82342915339a5e2eec72256e24d0b158a1c6ca049b02e8c3d30c81f |
| D034 | `firmware/pico2/src/tasks/acquisition.rs` | `expect_used` | bb7d57af4798fc1c584767c74e63d90b975276c5c7af430f1fa1664628579f50 |
| D035 | `firmware/pico2/src/tasks/acquisition.rs` | `expect_used` | bb7d57af4798fc1c584767c74e63d90b975276c5c7af430f1fa1664628579f50 |
| D036 | `firmware/pico2/src/tasks/maintenance.rs` | `expect_used` | 2680564a07e5e49bbaa8e616b7cbc794360c7ec4bc5af8a3adbc97f70e2f5556 |
| D037 | `firmware/pico2/src/tasks/flush.rs` | `expect_used` | 9b255841a827e0df13ed490a7bf46e618578f50bcac180d16d7be7b4d6c1bcae |
| D038 | `firmware/pico2/src/tasks/flush.rs` | `expect_used` | 9b255841a827e0df13ed490a7bf46e618578f50bcac180d16d7be7b4d6c1bcae |
| D039 | `firmware/pico2/src/tasks/flush.rs` | `panic` | 9b255841a827e0df13ed490a7bf46e618578f50bcac180d16d7be7b4d6c1bcae |
| D040 | `firmware/pico2/src/tasks/flush.rs` | `panic` | 9b255841a827e0df13ed490a7bf46e618578f50bcac180d16d7be7b4d6c1bcae |
| D041 | `firmware/pico2/src/tasks/recovery.rs` | `panic` | f6fca5d909602c58ba5d4dfaa18918d78920411b64665a91205558d4cb9e170e |
| D042 | `firmware/pico2/src/tasks/acquisition.rs` | `future_not_send` | bb7d57af4798fc1c584767c74e63d90b975276c5c7af430f1fa1664628579f50 |
| L001 | `firmware/pico2/src/profiling/target_bench.rs` | `missing_asserts_for_indexing` | b0b2feb90956c6fd7bf66899c0155c39ffcf7ed4c12aecdb724eb819c8b42af2 |
| L002 | `firmware/pico2/src/profiling/target_bench.rs` | `missing_asserts_for_indexing` | b0b2feb90956c6fd7bf66899c0155c39ffcf7ed4c12aecdb724eb819c8b42af2 |
| L003 | `firmware/pico2/src/profiling/target_bench.rs` | `missing_asserts_for_indexing` | b0b2feb90956c6fd7bf66899c0155c39ffcf7ed4c12aecdb724eb819c8b42af2 |
| L004 | `firmware/pico2/src/profiling/target_bench.rs` | `missing_asserts_for_indexing` | b0b2feb90956c6fd7bf66899c0155c39ffcf7ed4c12aecdb724eb819c8b42af2 |
| L005 | `firmware/pico2/src/profiling/target_bench.rs` | `missing_asserts_for_indexing` | b0b2feb90956c6fd7bf66899c0155c39ffcf7ed4c12aecdb724eb819c8b42af2 |
| L006 | `firmware/pico2/src/profiling/target_bench.rs` | `missing_asserts_for_indexing` | b0b2feb90956c6fd7bf66899c0155c39ffcf7ed4c12aecdb724eb819c8b42af2 |
| L007 | `firmware/pico2/src/profiling/telemetry_export.rs` | `missing_asserts_for_indexing` | f192c544c0789da834636caa21ff714c0671c7ecccaeb98d113a4a1f1f5f723f |
| L008 | `firmware/pico2/src/profiling/telemetry_export.rs` | `missing_asserts_for_indexing` | f192c544c0789da834636caa21ff714c0671c7ecccaeb98d113a4a1f1f5f723f |
| L009 | `firmware/pico2/src/profiling/telemetry_export.rs` | `missing_asserts_for_indexing` | f192c544c0789da834636caa21ff714c0671c7ecccaeb98d113a4a1f1f5f723f |
| L010 | `firmware/pico2/src/profiling/telemetry_export.rs` | `missing_asserts_for_indexing` | f192c544c0789da834636caa21ff714c0671c7ecccaeb98d113a4a1f1f5f723f |
| L011 | `firmware/ble-probe/src/main.rs` | `missing_asserts_for_indexing` | 7e975ba1c8cfd202fb7e08c85c0cd26b25b8690bf5ad6cb7d4724f3cece31761 |
| L012 | `firmware/ble-probe/src/main.rs` | `missing_asserts_for_indexing` | 7e975ba1c8cfd202fb7e08c85c0cd26b25b8690bf5ad6cb7d4724f3cece31761 |
| L013 | `firmware/ble-probe/src/main.rs` | `missing_asserts_for_indexing` | 7e975ba1c8cfd202fb7e08c85c0cd26b25b8690bf5ad6cb7d4724f3cece31761 |
| L014 | `firmware/ble-probe/src/bin/ngm_identity.rs` | `missing_asserts_for_indexing` | c49a305f6a6c6705ff1be57d1e940369baddab723b9d032fe7950d8ecd600bd3 |
| L015 | `firmware/ble-probe/src/bin/ngm_identity.rs` | `missing_asserts_for_indexing` | c49a305f6a6c6705ff1be57d1e940369baddab723b9d032fe7950d8ecd600bd3 |
| L016 | `firmware/ble-probe/src/bin/ngm_identity.rs` | `missing_asserts_for_indexing` | c49a305f6a6c6705ff1be57d1e940369baddab723b9d032fe7950d8ecd600bd3 |
| L017 | `firmware/ble-probe/src/bin/ngm_collector.rs` | `missing_asserts_for_indexing` | a1d74099d74c4e207e3c36188f301a577a1fa1f51a3a2d8777dd1300b167b4e8 |
| L018 | `firmware/ble-probe/src/bin/ngm_collector.rs` | `missing_asserts_for_indexing` | a1d74099d74c4e207e3c36188f301a577a1fa1f51a3a2d8777dd1300b167b4e8 |
| L019 | `firmware/ble-probe/src/bin/ngm_collector.rs` | `missing_asserts_for_indexing` | a1d74099d74c4e207e3c36188f301a577a1fa1f51a3a2d8777dd1300b167b4e8 |
| P001 | `firmware/ble-probe/src/main.rs` | `future_not_send` | 7e975ba1c8cfd202fb7e08c85c0cd26b25b8690bf5ad6cb7d4724f3cece31761 |
| P002 | `firmware/ble-probe/src/bin/ngm_identity.rs` | `future_not_send` | c49a305f6a6c6705ff1be57d1e940369baddab723b9d032fe7950d8ecd600bd3 |
| P003 | `firmware/ble-probe/src/bin/ngm_collector.rs` | `future_not_send` | a1d74099d74c4e207e3c36188f301a577a1fa1f51a3a2d8777dd1300b167b4e8 |
| P004 | `firmware/ble-probe/src/tasks.rs` | `future_not_send` | 4d4d2e630ea92f46969b478fe4eee6a35393feb3e33c2e755534e8f7dd585ae3 |
| P005 | `firmware/ble-probe/src/usb.rs` | `future_not_send` | a33289ce6f08457483685b97e8b9e83ecc1e57d6c46a095f678cdabe4a951b1c |
| P006 | `firmware/ble-probe/src/usb.rs` | `future_not_send` | a33289ce6f08457483685b97e8b9e83ecc1e57d6c46a095f678cdabe4a951b1c |
| P007 | `firmware/ble-probe/src/usb.rs` | `future_not_send` | a33289ce6f08457483685b97e8b9e83ecc1e57d6c46a095f678cdabe4a951b1c |
| P008 | `firmware/ble-probe/src/usb.rs` | `future_not_send` | a33289ce6f08457483685b97e8b9e83ecc1e57d6c46a095f678cdabe4a951b1c |
| P009 | `firmware/ble-probe/src/usb.rs` | `future_not_send` | a33289ce6f08457483685b97e8b9e83ecc1e57d6c46a095f678cdabe4a951b1c |
| P010 | `firmware/ble-probe/src/radio.rs` | `future_not_send` | 26ad9886a28303664c9b2d3a4379204c97b4366e667ecae4d443254c9cc78416 |
| P011 | `firmware/ble-probe/src/radio.rs` | `future_not_send` | 26ad9886a28303664c9b2d3a4379204c97b4366e667ecae4d443254c9cc78416 |
| P012 | `firmware/ble-probe/src/radio.rs` | `future_not_send` | 26ad9886a28303664c9b2d3a4379204c97b4366e667ecae4d443254c9cc78416 |
| P013 | `firmware/ble-probe/src/radio.rs` | `future_not_send` | 26ad9886a28303664c9b2d3a4379204c97b4366e667ecae4d443254c9cc78416 |
| P014 | `firmware/ble-probe/src/radio.rs` | `future_not_send` | 26ad9886a28303664c9b2d3a4379204c97b4366e667ecae4d443254c9cc78416 |
| P015 | `firmware/ble-probe/src/radio.rs` | `future_not_send` | 26ad9886a28303664c9b2d3a4379204c97b4366e667ecae4d443254c9cc78416 |
| P016 | `firmware/ble-probe/src/radio.rs` | `future_not_send` | 26ad9886a28303664c9b2d3a4379204c97b4366e667ecae4d443254c9cc78416 |
| P017 | `firmware/ble-probe/src/radio.rs` | `future_not_send` | 26ad9886a28303664c9b2d3a4379204c97b4366e667ecae4d443254c9cc78416 |
| P018 | `firmware/ble-probe/src/radio.rs` | `future_not_send` | 26ad9886a28303664c9b2d3a4379204c97b4366e667ecae4d443254c9cc78416 |
| P019 | `firmware/ble-probe/src/standard_radio.rs` | `future_not_send` | ff9ac561918c73dbb24f0b0a80a9b195cd37f9609c8d95bafa486155e3f4d07a |
| P020 | `firmware/ble-probe/src/standard_radio.rs` | `future_not_send` | ff9ac561918c73dbb24f0b0a80a9b195cd37f9609c8d95bafa486155e3f4d07a |
| P021 | `firmware/ble-probe/src/standard_radio.rs` | `future_not_send` | ff9ac561918c73dbb24f0b0a80a9b195cd37f9609c8d95bafa486155e3f4d07a |
| P022 | `firmware/ble-probe/src/identity_radio.rs` | `future_not_send` | 95cc8d19599707e9550d77a0a5a04a03a13026843041d994d7c721c431c4c5e5 |
| P023 | `firmware/ble-probe/src/identity_radio.rs` | `future_not_send` | 95cc8d19599707e9550d77a0a5a04a03a13026843041d994d7c721c431c4c5e5 |
| P024 | `firmware/ble-probe/src/identity_radio.rs` | `future_not_send` | 95cc8d19599707e9550d77a0a5a04a03a13026843041d994d7c721c431c4c5e5 |
| P025 | `firmware/ble-probe/src/identity_radio.rs` | `future_not_send` | 95cc8d19599707e9550d77a0a5a04a03a13026843041d994d7c721c431c4c5e5 |
| P026 | `firmware/ble-probe/src/identity_radio.rs` | `future_not_send` | 95cc8d19599707e9550d77a0a5a04a03a13026843041d994d7c721c431c4c5e5 |
| P027 | `firmware/ble-probe/src/identity_radio.rs` | `future_not_send` | 95cc8d19599707e9550d77a0a5a04a03a13026843041d994d7c721c431c4c5e5 |
| P028 | `firmware/ble-probe/src/identity_radio.rs` | `future_not_send` | 95cc8d19599707e9550d77a0a5a04a03a13026843041d994d7c721c431c4c5e5 |
| P029 | `firmware/ble-probe/src/identity_radio.rs` | `future_not_send` | 95cc8d19599707e9550d77a0a5a04a03a13026843041d994d7c721c431c4c5e5 |
| P030 | `firmware/ble-probe/src/identity_radio.rs` | `future_not_send` | 95cc8d19599707e9550d77a0a5a04a03a13026843041d994d7c721c431c4c5e5 |
| P031 | `firmware/ble-probe/src/identity_radio.rs` | `future_not_send` | 95cc8d19599707e9550d77a0a5a04a03a13026843041d994d7c721c431c4c5e5 |
| V001 | `configurator/src/ui/advanced.rs` | `absolute_paths` | c7d31cba1c546043f09f1bd8dfdcfb769a861d5be297403b833faaf9f9fa8267 |
| V002 | `configurator/src/ui/advanced.rs` | `absolute_paths` | c7d31cba1c546043f09f1bd8dfdcfb769a861d5be297403b833faaf9f9fa8267 |
| V003 | `configurator/src/ui/advanced.rs` | `absolute_paths` | c7d31cba1c546043f09f1bd8dfdcfb769a861d5be297403b833faaf9f9fa8267 |
| V004 | `configurator/src/ui/advanced.rs` | `absolute_paths` | c7d31cba1c546043f09f1bd8dfdcfb769a861d5be297403b833faaf9f9fa8267 |
| V005 | `configurator/src/ui/advanced.rs` | `absolute_paths` | c7d31cba1c546043f09f1bd8dfdcfb769a861d5be297403b833faaf9f9fa8267 |
| V006 | `configurator/src/ui/ble.rs` | `absolute_paths` | c4fffa12d4eaa2d4dc775176747c6dbaf1b5abdcb6d3f8e11e66ac5c7cfbb17d |
| V007 | `configurator/src/ui/ble.rs` | `absolute_paths` | c4fffa12d4eaa2d4dc775176747c6dbaf1b5abdcb6d3f8e11e66ac5c7cfbb17d |
| V008 | `configurator/src/ui/build_flash.rs` | `absolute_paths` | 040ee1d4bcf01a25d0e93a370705669a58637d6bc727c2117feede9aa2c8c4ae |
| V009 | `configurator/src/ui/build_flash.rs` | `absolute_paths` | 040ee1d4bcf01a25d0e93a370705669a58637d6bc727c2117feede9aa2c8c4ae |
| V010 | `configurator/src/ui/build_flash.rs` | `absolute_paths` | 040ee1d4bcf01a25d0e93a370705669a58637d6bc727c2117feede9aa2c8c4ae |
| V011 | `configurator/src/ui/build_flash.rs` | `absolute_paths` | 040ee1d4bcf01a25d0e93a370705669a58637d6bc727c2117feede9aa2c8c4ae |
| V012 | `configurator/src/ui/build_flash.rs` | `absolute_paths` | 040ee1d4bcf01a25d0e93a370705669a58637d6bc727c2117feede9aa2c8c4ae |
| V013 | `configurator/src/ui/command_palette.rs` | `absolute_paths` | 754e34abe020b0c7424153eefb6a14a91dccc77feaacb9d28939be94c9da7404 |
| V014 | `configurator/src/ui/command_palette.rs` | `absolute_paths` | 754e34abe020b0c7424153eefb6a14a91dccc77feaacb9d28939be94c9da7404 |
| V015 | `configurator/src/ui/command_palette.rs` | `absolute_paths` | 754e34abe020b0c7424153eefb6a14a91dccc77feaacb9d28939be94c9da7404 |
| V016 | `configurator/src/ui/command_palette.rs` | `absolute_paths` | 754e34abe020b0c7424153eefb6a14a91dccc77feaacb9d28939be94c9da7404 |
| V017 | `configurator/src/ui/command_palette.rs` | `absolute_paths` | 754e34abe020b0c7424153eefb6a14a91dccc77feaacb9d28939be94c9da7404 |
| V018 | `configurator/src/ui/controls.rs` | `absolute_paths` | 45b0f284bf5a69841db62d0f59d3c2d6e0b8a28473e0cae441e67cf201d00184 |
| V019 | `configurator/src/ui/controls.rs` | `absolute_paths` | 45b0f284bf5a69841db62d0f59d3c2d6e0b8a28473e0cae441e67cf201d00184 |
| V020 | `configurator/src/ui/controls.rs` | `absolute_paths` | 45b0f284bf5a69841db62d0f59d3c2d6e0b8a28473e0cae441e67cf201d00184 |
| V021 | `configurator/src/ui/controls.rs` | `absolute_paths` | 45b0f284bf5a69841db62d0f59d3c2d6e0b8a28473e0cae441e67cf201d00184 |
| V022 | `configurator/src/ui/controls.rs` | `absolute_paths` | 45b0f284bf5a69841db62d0f59d3c2d6e0b8a28473e0cae441e67cf201d00184 |
| V023 | `configurator/src/ui/controls.rs` | `absolute_paths` | 45b0f284bf5a69841db62d0f59d3c2d6e0b8a28473e0cae441e67cf201d00184 |
| V024 | `configurator/src/ui/controls.rs` | `absolute_paths` | 45b0f284bf5a69841db62d0f59d3c2d6e0b8a28473e0cae441e67cf201d00184 |
| V025 | `configurator/src/ui/ecu_reference.rs` | `absolute_paths` | a9a4b9f039cfd727cad4070e1c49b6b38d0827c1fdc868420352c3f7f7f774e7 |
| V026 | `configurator/src/ui/ecu_reference.rs` | `absolute_paths` | a9a4b9f039cfd727cad4070e1c49b6b38d0827c1fdc868420352c3f7f7f774e7 |
| V027 | `configurator/src/ui/ecu_reference.rs` | `absolute_paths` | a9a4b9f039cfd727cad4070e1c49b6b38d0827c1fdc868420352c3f7f7f774e7 |
| V028 | `configurator/src/ui/ecu_reference.rs` | `absolute_paths` | a9a4b9f039cfd727cad4070e1c49b6b38d0827c1fdc868420352c3f7f7f774e7 |
| V029 | `configurator/src/ui/ecu_reference.rs` | `absolute_paths` | a9a4b9f039cfd727cad4070e1c49b6b38d0827c1fdc868420352c3f7f7f774e7 |
| V030 | `configurator/src/ui/ecu_reference.rs` | `absolute_paths` | a9a4b9f039cfd727cad4070e1c49b6b38d0827c1fdc868420352c3f7f7f774e7 |
| V031 | `configurator/src/ui/ecu_reference.rs` | `absolute_paths` | a9a4b9f039cfd727cad4070e1c49b6b38d0827c1fdc868420352c3f7f7f774e7 |
| V032 | `configurator/src/ui/event_log.rs` | `absolute_paths` | 901f69579e41197665fe90a9697e9637fb009f518de3fe8bc5a5b12583218a59 |
| V033 | `configurator/src/ui/event_log.rs` | `absolute_paths` | 901f69579e41197665fe90a9697e9637fb009f518de3fe8bc5a5b12583218a59 |
| V034 | `configurator/src/ui/event_log.rs` | `absolute_paths` | 901f69579e41197665fe90a9697e9637fb009f518de3fe8bc5a5b12583218a59 |
| V035 | `configurator/src/ui/event_log.rs` | `absolute_paths` | 901f69579e41197665fe90a9697e9637fb009f518de3fe8bc5a5b12583218a59 |
| V036 | `configurator/src/ui/fields.rs` | `absolute_paths` | 2c90300b0245425968f373b6a99987a741aef09226026a137b90b9ef1446b991 |
| V037 | `configurator/src/ui/fields.rs` | `absolute_paths` | 2c90300b0245425968f373b6a99987a741aef09226026a137b90b9ef1446b991 |
| V038 | `configurator/src/ui/fields.rs` | `absolute_paths` | 2c90300b0245425968f373b6a99987a741aef09226026a137b90b9ef1446b991 |
| V039 | `configurator/src/ui/fields.rs` | `absolute_paths` | 2c90300b0245425968f373b6a99987a741aef09226026a137b90b9ef1446b991 |
| V040 | `configurator/src/ui/fields.rs` | `absolute_paths` | 2c90300b0245425968f373b6a99987a741aef09226026a137b90b9ef1446b991 |
| V041 | `configurator/src/ui/fields.rs` | `absolute_paths` | 2c90300b0245425968f373b6a99987a741aef09226026a137b90b9ef1446b991 |
| V042 | `configurator/src/ui/fields.rs` | `absolute_paths` | 2c90300b0245425968f373b6a99987a741aef09226026a137b90b9ef1446b991 |
| V043 | `configurator/src/ui/fields.rs` | `absolute_paths` | 2c90300b0245425968f373b6a99987a741aef09226026a137b90b9ef1446b991 |
| V044 | `configurator/src/ui/helper/artifacts.rs` | `absolute_paths` | 8f7ddc2d8400087aabd2645d6099b2dbdfc4858de153b4e1c6728909b8ca670d |
| V045 | `configurator/src/ui/helper/artifacts.rs` | `absolute_paths` | 8f7ddc2d8400087aabd2645d6099b2dbdfc4858de153b4e1c6728909b8ca670d |
| V046 | `configurator/src/ui/helper/devices.rs` | `absolute_paths` | 4a58963f830f7f49159e4b9caccb64c1356d96e7ce0250030ad850a29a83227f |
| V047 | `configurator/src/ui/helper/devices.rs` | `absolute_paths` | 4a58963f830f7f49159e4b9caccb64c1356d96e7ce0250030ad850a29a83227f |
| V048 | `configurator/src/ui/helper/devices.rs` | `absolute_paths` | 4a58963f830f7f49159e4b9caccb64c1356d96e7ce0250030ad850a29a83227f |
| V049 | `configurator/src/ui/helper/devices.rs` | `absolute_paths` | 4a58963f830f7f49159e4b9caccb64c1356d96e7ce0250030ad850a29a83227f |
| V050 | `configurator/src/ui/helper/history.rs` | `absolute_paths` | 492f8b137ecfe5a98d843326c62b9ea4b0a8744ccd44de182daa1de150723a47 |
| V051 | `configurator/src/ui/helper/history.rs` | `absolute_paths` | 492f8b137ecfe5a98d843326c62b9ea4b0a8744ccd44de182daa1de150723a47 |
| V052 | `configurator/src/ui/helper/history.rs` | `absolute_paths` | 492f8b137ecfe5a98d843326c62b9ea4b0a8744ccd44de182daa1de150723a47 |
| V053 | `configurator/src/ui/helper/history.rs` | `absolute_paths` | 492f8b137ecfe5a98d843326c62b9ea4b0a8744ccd44de182daa1de150723a47 |
| V054 | `configurator/src/ui/helper/prerequisites.rs` | `absolute_paths` | da5c54f4114b25f5985a9f6197a83e897692972aee7f8cf54735692506baadbf |
| V055 | `configurator/src/ui/helper/prerequisites.rs` | `absolute_paths` | da5c54f4114b25f5985a9f6197a83e897692972aee7f8cf54735692506baadbf |
| V056 | `configurator/src/ui/helper/prerequisites.rs` | `absolute_paths` | da5c54f4114b25f5985a9f6197a83e897692972aee7f8cf54735692506baadbf |
| V057 | `configurator/src/ui/helper/prerequisites.rs` | `absolute_paths` | da5c54f4114b25f5985a9f6197a83e897692972aee7f8cf54735692506baadbf |
| V058 | `configurator/src/ui/helper/storage.rs` | `absolute_paths` | 429b552618e52d44655ab8a831b8dd3ed3340571b459c08dfcd9bb2f71005582 |
| V059 | `configurator/src/ui/helper/storage.rs` | `absolute_paths` | 429b552618e52d44655ab8a831b8dd3ed3340571b459c08dfcd9bb2f71005582 |
| V060 | `configurator/src/ui/helper/storage.rs` | `absolute_paths` | 429b552618e52d44655ab8a831b8dd3ed3340571b459c08dfcd9bb2f71005582 |
| V061 | `configurator/src/ui/helper/storage.rs` | `absolute_paths` | 429b552618e52d44655ab8a831b8dd3ed3340571b459c08dfcd9bb2f71005582 |
| V062 | `configurator/src/ui/helper/storage.rs` | `absolute_paths` | 429b552618e52d44655ab8a831b8dd3ed3340571b459c08dfcd9bb2f71005582 |
| V063 | `configurator/src/ui/helper/storage.rs` | `absolute_paths` | 429b552618e52d44655ab8a831b8dd3ed3340571b459c08dfcd9bb2f71005582 |
| V064 | `configurator/src/ui/helper.rs` | `absolute_paths` | 6aa3285ad0e4077716e606f4261ffe8b957bd07e1ac5dd679cc84dffdebe4823 |
| V065 | `configurator/src/ui/helper.rs` | `absolute_paths` | 6aa3285ad0e4077716e606f4261ffe8b957bd07e1ac5dd679cc84dffdebe4823 |
| V066 | `configurator/src/ui/helper.rs` | `absolute_paths` | 6aa3285ad0e4077716e606f4261ffe8b957bd07e1ac5dd679cc84dffdebe4823 |
| V067 | `configurator/src/ui/helper.rs` | `absolute_paths` | 6aa3285ad0e4077716e606f4261ffe8b957bd07e1ac5dd679cc84dffdebe4823 |
| V068 | `configurator/src/ui/helper.rs` | `absolute_paths` | 6aa3285ad0e4077716e606f4261ffe8b957bd07e1ac5dd679cc84dffdebe4823 |
| V069 | `configurator/src/ui/inspector.rs` | `absolute_paths` | a9f775dc45a0c3de949460c3b78907591ecfb9d67eea55e3114bff58756622ce |
| V070 | `configurator/src/ui/inspector.rs` | `absolute_paths` | a9f775dc45a0c3de949460c3b78907591ecfb9d67eea55e3114bff58756622ce |
| V071 | `configurator/src/ui/inspector.rs` | `absolute_paths` | a9f775dc45a0c3de949460c3b78907591ecfb9d67eea55e3114bff58756622ce |
| V072 | `configurator/src/ui/inspector.rs` | `absolute_paths` | a9f775dc45a0c3de949460c3b78907591ecfb9d67eea55e3114bff58756622ce |
| V073 | `configurator/src/ui/inspector.rs` | `absolute_paths` | a9f775dc45a0c3de949460c3b78907591ecfb9d67eea55e3114bff58756622ce |
| V074 | `configurator/src/ui/inspector.rs` | `absolute_paths` | a9f775dc45a0c3de949460c3b78907591ecfb9d67eea55e3114bff58756622ce |
| V075 | `configurator/src/ui/inspector.rs` | `absolute_paths` | a9f775dc45a0c3de949460c3b78907591ecfb9d67eea55e3114bff58756622ce |
| V076 | `configurator/src/ui/inspector.rs` | `absolute_paths` | a9f775dc45a0c3de949460c3b78907591ecfb9d67eea55e3114bff58756622ce |
| V077 | `configurator/src/ui/inspector.rs` | `absolute_paths` | a9f775dc45a0c3de949460c3b78907591ecfb9d67eea55e3114bff58756622ce |
| V078 | `configurator/src/ui/inspector.rs` | `absolute_paths` | a9f775dc45a0c3de949460c3b78907591ecfb9d67eea55e3114bff58756622ce |
| V079 | `configurator/src/ui/inspector.rs` | `absolute_paths` | a9f775dc45a0c3de949460c3b78907591ecfb9d67eea55e3114bff58756622ce |
| V080 | `configurator/src/ui/inspector.rs` | `absolute_paths` | a9f775dc45a0c3de949460c3b78907591ecfb9d67eea55e3114bff58756622ce |
| V081 | `configurator/src/ui/inspector.rs` | `absolute_paths` | a9f775dc45a0c3de949460c3b78907591ecfb9d67eea55e3114bff58756622ce |
| V082 | `configurator/src/ui/inspector.rs` | `absolute_paths` | a9f775dc45a0c3de949460c3b78907591ecfb9d67eea55e3114bff58756622ce |
| V083 | `configurator/src/ui/inspector.rs` | `absolute_paths` | a9f775dc45a0c3de949460c3b78907591ecfb9d67eea55e3114bff58756622ce |
| V084 | `configurator/src/ui/inspector.rs` | `absolute_paths` | a9f775dc45a0c3de949460c3b78907591ecfb9d67eea55e3114bff58756622ce |
| V085 | `configurator/src/ui/inspector.rs` | `absolute_paths` | a9f775dc45a0c3de949460c3b78907591ecfb9d67eea55e3114bff58756622ce |
| V086 | `configurator/src/ui/io.rs` | `absolute_paths` | 327860dbeffaaa1b09a28fbd0d75b48b31001b358c17fb953500ce9784ab5629 |
| V087 | `configurator/src/ui/json_editor.rs` | `absolute_paths` | 0d050b0fab5a93026a3654778570e2e420f080fd36f25c55b59e2e2ffd23c693 |
| V088 | `configurator/src/ui/json_editor.rs` | `absolute_paths` | 0d050b0fab5a93026a3654778570e2e420f080fd36f25c55b59e2e2ffd23c693 |
| V089 | `configurator/src/ui/json_editor.rs` | `absolute_paths` | 0d050b0fab5a93026a3654778570e2e420f080fd36f25c55b59e2e2ffd23c693 |
| V090 | `configurator/src/ui/led.rs` | `absolute_paths` | ccad5b114b0a1515db808eda3419e489692877aee2179d7844df80f2299ad439 |
| V091 | `configurator/src/ui/led.rs` | `absolute_paths` | ccad5b114b0a1515db808eda3419e489692877aee2179d7844df80f2299ad439 |
| V092 | `configurator/src/ui/metrics.rs` | `absolute_paths` | d8d297c116683d3bc98886c0e3b4a8a54033a2c9e81d41bc661534d429b638ec |
| V093 | `configurator/src/ui/orientation.rs` | `absolute_paths` | 8795621f0c01f4147acd22a1c1736d48f46ce9dc28362b2a81f608a4cca720ac |
| V094 | `configurator/src/ui/orientation.rs` | `absolute_paths` | 8795621f0c01f4147acd22a1c1736d48f46ce9dc28362b2a81f608a4cca720ac |
| V095 | `configurator/src/ui/orientation.rs` | `absolute_paths` | 8795621f0c01f4147acd22a1c1736d48f46ce9dc28362b2a81f608a4cca720ac |
| V096 | `configurator/src/ui/orientation.rs` | `absolute_paths` | 8795621f0c01f4147acd22a1c1736d48f46ce9dc28362b2a81f608a4cca720ac |
| V097 | `configurator/src/ui/orientation.rs` | `absolute_paths` | 8795621f0c01f4147acd22a1c1736d48f46ce9dc28362b2a81f608a4cca720ac |
| V098 | `configurator/src/ui/orientation.rs` | `absolute_paths` | 8795621f0c01f4147acd22a1c1736d48f46ce9dc28362b2a81f608a4cca720ac |
| V099 | `configurator/src/ui/relay.rs` | `absolute_paths` | 9c000ce252acb2047833de37118be998f368952270ee1c2024b99fe3a6e6320d |
| V100 | `configurator/src/ui/resources.rs` | `absolute_paths` | 9f35cad2691baa716315b2adb7d2425486149df037637070fe1330aefedd4369 |
| V101 | `configurator/src/ui/resources.rs` | `absolute_paths` | 9f35cad2691baa716315b2adb7d2425486149df037637070fe1330aefedd4369 |
| V102 | `configurator/src/ui/resources.rs` | `absolute_paths` | 9f35cad2691baa716315b2adb7d2425486149df037637070fe1330aefedd4369 |
| V103 | `configurator/src/ui/resources.rs` | `absolute_paths` | 9f35cad2691baa716315b2adb7d2425486149df037637070fe1330aefedd4369 |
| V104 | `configurator/src/ui/resources.rs` | `absolute_paths` | 9f35cad2691baa716315b2adb7d2425486149df037637070fe1330aefedd4369 |
| V105 | `configurator/src/ui/resources.rs` | `absolute_paths` | 9f35cad2691baa716315b2adb7d2425486149df037637070fe1330aefedd4369 |
| V106 | `configurator/src/ui/resources.rs` | `absolute_paths` | 9f35cad2691baa716315b2adb7d2425486149df037637070fe1330aefedd4369 |
| V107 | `configurator/src/ui/resources.rs` | `absolute_paths` | 9f35cad2691baa716315b2adb7d2425486149df037637070fe1330aefedd4369 |
| V108 | `configurator/src/ui/simulation.rs` | `absolute_paths` | 957d34236386d960c37fa383eb1f7a6e486f5c1040dc0054bbb93dda860f2412 |
| V109 | `configurator/src/ui/simulation.rs` | `absolute_paths` | 957d34236386d960c37fa383eb1f7a6e486f5c1040dc0054bbb93dda860f2412 |
| V110 | `configurator/src/ui/simulation.rs` | `absolute_paths` | 957d34236386d960c37fa383eb1f7a6e486f5c1040dc0054bbb93dda860f2412 |
| V111 | `configurator/src/ui/simulation.rs` | `absolute_paths` | 957d34236386d960c37fa383eb1f7a6e486f5c1040dc0054bbb93dda860f2412 |
| V112 | `configurator/src/ui/simulation.rs` | `absolute_paths` | 957d34236386d960c37fa383eb1f7a6e486f5c1040dc0054bbb93dda860f2412 |
| V113 | `configurator/src/ui/simulation.rs` | `absolute_paths` | 957d34236386d960c37fa383eb1f7a6e486f5c1040dc0054bbb93dda860f2412 |
| V114 | `configurator/src/ui/simulation.rs` | `absolute_paths` | 957d34236386d960c37fa383eb1f7a6e486f5c1040dc0054bbb93dda860f2412 |
| V115 | `configurator/src/ui/simulation.rs` | `absolute_paths` | 957d34236386d960c37fa383eb1f7a6e486f5c1040dc0054bbb93dda860f2412 |
| V116 | `configurator/src/ui/stage.rs` | `absolute_paths` | 521cfd30c6f4af42898648ce874786def9c7349f6b0e8e9838c5496664fc3e6a |
| V117 | `configurator/src/ui/stage.rs` | `absolute_paths` | 521cfd30c6f4af42898648ce874786def9c7349f6b0e8e9838c5496664fc3e6a |
| V118 | `configurator/src/ui/stage.rs` | `absolute_paths` | 521cfd30c6f4af42898648ce874786def9c7349f6b0e8e9838c5496664fc3e6a |
| V119 | `configurator/src/ui/stage.rs` | `absolute_paths` | 521cfd30c6f4af42898648ce874786def9c7349f6b0e8e9838c5496664fc3e6a |
| V120 | `configurator/src/ui/stage.rs` | `absolute_paths` | 521cfd30c6f4af42898648ce874786def9c7349f6b0e8e9838c5496664fc3e6a |
| V121 | `configurator/src/ui/stage.rs` | `absolute_paths` | 521cfd30c6f4af42898648ce874786def9c7349f6b0e8e9838c5496664fc3e6a |
| V122 | `configurator/src/ui/startup.rs` | `absolute_paths` | c6082e0955b4a324399c5f7b6997a9d7b8cbf0ebb1366523b58ccfe3fd292396 |
| V123 | `configurator/src/ui/startup.rs` | `absolute_paths` | c6082e0955b4a324399c5f7b6997a9d7b8cbf0ebb1366523b58ccfe3fd292396 |
| V124 | `configurator/src/ui/startup.rs` | `absolute_paths` | c6082e0955b4a324399c5f7b6997a9d7b8cbf0ebb1366523b58ccfe3fd292396 |
| V125 | `configurator/src/ui/startup.rs` | `absolute_paths` | c6082e0955b4a324399c5f7b6997a9d7b8cbf0ebb1366523b58ccfe3fd292396 |
| V126 | `configurator/src/ui/startup.rs` | `absolute_paths` | c6082e0955b4a324399c5f7b6997a9d7b8cbf0ebb1366523b58ccfe3fd292396 |
| V127 | `configurator/src/ui/startup_artwork.rs` | `absolute_paths` | 3a71d31ff33410b114ea0df29ba39fc4acabe2b75e134cfa23bea828bccbcc15 |
| V128 | `configurator/src/ui/startup_artwork.rs` | `absolute_paths` | 3a71d31ff33410b114ea0df29ba39fc4acabe2b75e134cfa23bea828bccbcc15 |
| V129 | `configurator/src/ui/widget_menu.rs` | `absolute_paths` | a967282bf0e380572880d38bf925ee446ce6ca1e2544709d0c70d8028ce71f40 |
| V130 | `configurator/src/ui/widget_menu.rs` | `absolute_paths` | a967282bf0e380572880d38bf925ee446ce6ca1e2544709d0c70d8028ce71f40 |
| V131 | `configurator/src/ui/widget_menu.rs` | `absolute_paths` | a967282bf0e380572880d38bf925ee446ce6ca1e2544709d0c70d8028ce71f40 |
| V132 | `configurator/src/ui/widget_menu.rs` | `absolute_paths` | a967282bf0e380572880d38bf925ee446ce6ca1e2544709d0c70d8028ce71f40 |
| V133 | `configurator/src/ui/workspaces.rs` | `absolute_paths` | 4d5a123c50cf932dd45a44d2dd9571fa57887da04afc218443d9a1a190a1bc04 |
| V134 | `configurator/src/ui/workspaces.rs` | `absolute_paths` | 4d5a123c50cf932dd45a44d2dd9571fa57887da04afc218443d9a1a190a1bc04 |
| V135 | `configurator/src/ui/workspaces.rs` | `absolute_paths` | 4d5a123c50cf932dd45a44d2dd9571fa57887da04afc218443d9a1a190a1bc04 |
| V136 | `configurator/src/ui/workspaces.rs` | `absolute_paths` | 4d5a123c50cf932dd45a44d2dd9571fa57887da04afc218443d9a1a190a1bc04 |
| V137 | `configurator/src/ui/workspaces.rs` | `absolute_paths` | 4d5a123c50cf932dd45a44d2dd9571fa57887da04afc218443d9a1a190a1bc04 |
| V138 | `configurator/src/ui/workspaces.rs` | `absolute_paths` | 4d5a123c50cf932dd45a44d2dd9571fa57887da04afc218443d9a1a190a1bc04 |
| V139 | `configurator/src/ui/workspaces.rs` | `absolute_paths` | 4d5a123c50cf932dd45a44d2dd9571fa57887da04afc218443d9a1a190a1bc04 |
| V140 | `configurator/src/ui.rs` | `absolute_paths` | afa7b9a14e5663fbe4f79403d9477b55a8fcd8f912d9f842ca77880437c60b1a |
| V141 | `configurator/src/ui.rs` | `absolute_paths` | afa7b9a14e5663fbe4f79403d9477b55a8fcd8f912d9f842ca77880437c60b1a |
| V142 | `configurator/src/ui.rs` | `absolute_paths` | afa7b9a14e5663fbe4f79403d9477b55a8fcd8f912d9f842ca77880437c60b1a |
| V143 | `configurator/src/ui.rs` | `absolute_paths` | afa7b9a14e5663fbe4f79403d9477b55a8fcd8f912d9f842ca77880437c60b1a |
| V144 | `configurator/src/ui.rs` | `absolute_paths` | afa7b9a14e5663fbe4f79403d9477b55a8fcd8f912d9f842ca77880437c60b1a |
| V145 | `configurator/src/ui.rs` | `absolute_paths` | afa7b9a14e5663fbe4f79403d9477b55a8fcd8f912d9f842ca77880437c60b1a |
| V146 | `configurator/src/ui.rs` | `absolute_paths` | afa7b9a14e5663fbe4f79403d9477b55a8fcd8f912d9f842ca77880437c60b1a |
| V147 | `configurator/src/ui.rs` | `absolute_paths` | afa7b9a14e5663fbe4f79403d9477b55a8fcd8f912d9f842ca77880437c60b1a |
| V148 | `configurator/src/ui.rs` | `absolute_paths` | afa7b9a14e5663fbe4f79403d9477b55a8fcd8f912d9f842ca77880437c60b1a |
| V149 | `configurator/src/ui.rs` | `absolute_paths` | afa7b9a14e5663fbe4f79403d9477b55a8fcd8f912d9f842ca77880437c60b1a |
| V150 | `configurator/src/ui.rs` | `absolute_paths` | afa7b9a14e5663fbe4f79403d9477b55a8fcd8f912d9f842ca77880437c60b1a |
| V151 | `configurator/src/ui.rs` | `absolute_paths` | afa7b9a14e5663fbe4f79403d9477b55a8fcd8f912d9f842ca77880437c60b1a |
| V152 | `configurator/src/ui.rs` | `absolute_paths` | afa7b9a14e5663fbe4f79403d9477b55a8fcd8f912d9f842ca77880437c60b1a |
| V153 | `configurator/src/ui.rs` | `absolute_paths` | afa7b9a14e5663fbe4f79403d9477b55a8fcd8f912d9f842ca77880437c60b1a |
| V154 | `configurator/src/ui.rs` | `absolute_paths` | afa7b9a14e5663fbe4f79403d9477b55a8fcd8f912d9f842ca77880437c60b1a |
| V155 | `configurator/src/ui.rs` | `same_name_method` | afa7b9a14e5663fbe4f79403d9477b55a8fcd8f912d9f842ca77880437c60b1a |
| V156 | `configurator/src/ui.rs` | `same_name_method` | afa7b9a14e5663fbe4f79403d9477b55a8fcd8f912d9f842ca77880437c60b1a |
| V157 | `configurator/src/ui.rs` | `empty_enums` | afa7b9a14e5663fbe4f79403d9477b55a8fcd8f912d9f842ca77880437c60b1a |
| V158 | `configurator/src/ui.rs` | `shadow_reuse` | afa7b9a14e5663fbe4f79403d9477b55a8fcd8f912d9f842ca77880437c60b1a |
| V159 | `configurator/src/ui/advanced.rs` | `same_name_method` | c7d31cba1c546043f09f1bd8dfdcfb769a861d5be297403b833faaf9f9fa8267 |
| V160 | `configurator/src/ui/advanced.rs` | `empty_enums` | c7d31cba1c546043f09f1bd8dfdcfb769a861d5be297403b833faaf9f9fa8267 |
| V161 | `configurator/src/ui/advanced.rs` | `shadow_reuse` | c7d31cba1c546043f09f1bd8dfdcfb769a861d5be297403b833faaf9f9fa8267 |
| V162 | `configurator/src/ui/advanced.rs` | `same_name_method` | c7d31cba1c546043f09f1bd8dfdcfb769a861d5be297403b833faaf9f9fa8267 |
| V163 | `configurator/src/ui/advanced.rs` | `empty_enums` | c7d31cba1c546043f09f1bd8dfdcfb769a861d5be297403b833faaf9f9fa8267 |
| V164 | `configurator/src/ui/advanced.rs` | `shadow_reuse` | c7d31cba1c546043f09f1bd8dfdcfb769a861d5be297403b833faaf9f9fa8267 |
| V165 | `configurator/src/ui/advanced.rs` | `same_name_method` | c7d31cba1c546043f09f1bd8dfdcfb769a861d5be297403b833faaf9f9fa8267 |
| V166 | `configurator/src/ui/advanced.rs` | `empty_enums` | c7d31cba1c546043f09f1bd8dfdcfb769a861d5be297403b833faaf9f9fa8267 |
| V167 | `configurator/src/ui/advanced.rs` | `shadow_reuse` | c7d31cba1c546043f09f1bd8dfdcfb769a861d5be297403b833faaf9f9fa8267 |
| V168 | `configurator/src/ui/advanced.rs` | `same_name_method` | c7d31cba1c546043f09f1bd8dfdcfb769a861d5be297403b833faaf9f9fa8267 |
| V169 | `configurator/src/ui/advanced.rs` | `empty_enums` | c7d31cba1c546043f09f1bd8dfdcfb769a861d5be297403b833faaf9f9fa8267 |
| V170 | `configurator/src/ui/advanced.rs` | `shadow_reuse` | c7d31cba1c546043f09f1bd8dfdcfb769a861d5be297403b833faaf9f9fa8267 |
| V171 | `configurator/src/ui/advanced.rs` | `same_name_method` | c7d31cba1c546043f09f1bd8dfdcfb769a861d5be297403b833faaf9f9fa8267 |
| V172 | `configurator/src/ui/advanced.rs` | `empty_enums` | c7d31cba1c546043f09f1bd8dfdcfb769a861d5be297403b833faaf9f9fa8267 |
| V173 | `configurator/src/ui/advanced.rs` | `shadow_reuse` | c7d31cba1c546043f09f1bd8dfdcfb769a861d5be297403b833faaf9f9fa8267 |
| V174 | `configurator/src/ui/advanced.rs` | `same_name_method` | c7d31cba1c546043f09f1bd8dfdcfb769a861d5be297403b833faaf9f9fa8267 |
| V175 | `configurator/src/ui/advanced.rs` | `empty_enums` | c7d31cba1c546043f09f1bd8dfdcfb769a861d5be297403b833faaf9f9fa8267 |
| V176 | `configurator/src/ui/advanced.rs` | `shadow_reuse` | c7d31cba1c546043f09f1bd8dfdcfb769a861d5be297403b833faaf9f9fa8267 |
| V177 | `configurator/src/ui/ble.rs` | `same_name_method` | c4fffa12d4eaa2d4dc775176747c6dbaf1b5abdcb6d3f8e11e66ac5c7cfbb17d |
| V178 | `configurator/src/ui/ble.rs` | `empty_enums` | c4fffa12d4eaa2d4dc775176747c6dbaf1b5abdcb6d3f8e11e66ac5c7cfbb17d |
| V179 | `configurator/src/ui/ble.rs` | `shadow_reuse` | c4fffa12d4eaa2d4dc775176747c6dbaf1b5abdcb6d3f8e11e66ac5c7cfbb17d |
| V180 | `configurator/src/ui/ble.rs` | `same_name_method` | c4fffa12d4eaa2d4dc775176747c6dbaf1b5abdcb6d3f8e11e66ac5c7cfbb17d |
| V181 | `configurator/src/ui/ble.rs` | `empty_enums` | c4fffa12d4eaa2d4dc775176747c6dbaf1b5abdcb6d3f8e11e66ac5c7cfbb17d |
| V182 | `configurator/src/ui/ble.rs` | `shadow_reuse` | c4fffa12d4eaa2d4dc775176747c6dbaf1b5abdcb6d3f8e11e66ac5c7cfbb17d |
| V183 | `configurator/src/ui/build_flash.rs` | `same_name_method` | 040ee1d4bcf01a25d0e93a370705669a58637d6bc727c2117feede9aa2c8c4ae |
| V184 | `configurator/src/ui/build_flash.rs` | `empty_enums` | 040ee1d4bcf01a25d0e93a370705669a58637d6bc727c2117feede9aa2c8c4ae |
| V185 | `configurator/src/ui/build_flash.rs` | `shadow_reuse` | 040ee1d4bcf01a25d0e93a370705669a58637d6bc727c2117feede9aa2c8c4ae |
| V186 | `configurator/src/ui/build_flash.rs` | `same_name_method` | 040ee1d4bcf01a25d0e93a370705669a58637d6bc727c2117feede9aa2c8c4ae |
| V187 | `configurator/src/ui/build_flash.rs` | `empty_enums` | 040ee1d4bcf01a25d0e93a370705669a58637d6bc727c2117feede9aa2c8c4ae |
| V188 | `configurator/src/ui/build_flash.rs` | `shadow_reuse` | 040ee1d4bcf01a25d0e93a370705669a58637d6bc727c2117feede9aa2c8c4ae |
| V189 | `configurator/src/ui/build_flash.rs` | `same_name_method` | 040ee1d4bcf01a25d0e93a370705669a58637d6bc727c2117feede9aa2c8c4ae |
| V190 | `configurator/src/ui/build_flash.rs` | `empty_enums` | 040ee1d4bcf01a25d0e93a370705669a58637d6bc727c2117feede9aa2c8c4ae |
| V191 | `configurator/src/ui/build_flash.rs` | `shadow_reuse` | 040ee1d4bcf01a25d0e93a370705669a58637d6bc727c2117feede9aa2c8c4ae |
| V192 | `configurator/src/ui/command_palette.rs` | `same_name_method` | 754e34abe020b0c7424153eefb6a14a91dccc77feaacb9d28939be94c9da7404 |
| V193 | `configurator/src/ui/command_palette.rs` | `empty_enums` | 754e34abe020b0c7424153eefb6a14a91dccc77feaacb9d28939be94c9da7404 |
| V194 | `configurator/src/ui/command_palette.rs` | `shadow_reuse` | 754e34abe020b0c7424153eefb6a14a91dccc77feaacb9d28939be94c9da7404 |
| V195 | `configurator/src/ui/controls.rs` | `same_name_method` | 45b0f284bf5a69841db62d0f59d3c2d6e0b8a28473e0cae441e67cf201d00184 |
| V196 | `configurator/src/ui/controls.rs` | `empty_enums` | 45b0f284bf5a69841db62d0f59d3c2d6e0b8a28473e0cae441e67cf201d00184 |
| V197 | `configurator/src/ui/controls.rs` | `shadow_reuse` | 45b0f284bf5a69841db62d0f59d3c2d6e0b8a28473e0cae441e67cf201d00184 |
| V198 | `configurator/src/ui/controls.rs` | `same_name_method` | 45b0f284bf5a69841db62d0f59d3c2d6e0b8a28473e0cae441e67cf201d00184 |
| V199 | `configurator/src/ui/controls.rs` | `empty_enums` | 45b0f284bf5a69841db62d0f59d3c2d6e0b8a28473e0cae441e67cf201d00184 |
| V200 | `configurator/src/ui/controls.rs` | `shadow_reuse` | 45b0f284bf5a69841db62d0f59d3c2d6e0b8a28473e0cae441e67cf201d00184 |
| V201 | `configurator/src/ui/controls.rs` | `same_name_method` | 45b0f284bf5a69841db62d0f59d3c2d6e0b8a28473e0cae441e67cf201d00184 |
| V202 | `configurator/src/ui/controls.rs` | `empty_enums` | 45b0f284bf5a69841db62d0f59d3c2d6e0b8a28473e0cae441e67cf201d00184 |
| V203 | `configurator/src/ui/controls.rs` | `shadow_reuse` | 45b0f284bf5a69841db62d0f59d3c2d6e0b8a28473e0cae441e67cf201d00184 |
| V204 | `configurator/src/ui/controls.rs` | `same_name_method` | 45b0f284bf5a69841db62d0f59d3c2d6e0b8a28473e0cae441e67cf201d00184 |
| V205 | `configurator/src/ui/controls.rs` | `empty_enums` | 45b0f284bf5a69841db62d0f59d3c2d6e0b8a28473e0cae441e67cf201d00184 |
| V206 | `configurator/src/ui/controls.rs` | `shadow_reuse` | 45b0f284bf5a69841db62d0f59d3c2d6e0b8a28473e0cae441e67cf201d00184 |
| V207 | `configurator/src/ui/ecu_reference.rs` | `same_name_method` | a9a4b9f039cfd727cad4070e1c49b6b38d0827c1fdc868420352c3f7f7f774e7 |
| V208 | `configurator/src/ui/ecu_reference.rs` | `empty_enums` | a9a4b9f039cfd727cad4070e1c49b6b38d0827c1fdc868420352c3f7f7f774e7 |
| V209 | `configurator/src/ui/ecu_reference.rs` | `shadow_reuse` | a9a4b9f039cfd727cad4070e1c49b6b38d0827c1fdc868420352c3f7f7f774e7 |
| V210 | `configurator/src/ui/event_log.rs` | `same_name_method` | 901f69579e41197665fe90a9697e9637fb009f518de3fe8bc5a5b12583218a59 |
| V211 | `configurator/src/ui/event_log.rs` | `empty_enums` | 901f69579e41197665fe90a9697e9637fb009f518de3fe8bc5a5b12583218a59 |
| V212 | `configurator/src/ui/event_log.rs` | `shadow_reuse` | 901f69579e41197665fe90a9697e9637fb009f518de3fe8bc5a5b12583218a59 |
| V213 | `configurator/src/ui/fields.rs` | `same_name_method` | 2c90300b0245425968f373b6a99987a741aef09226026a137b90b9ef1446b991 |
| V214 | `configurator/src/ui/fields.rs` | `empty_enums` | 2c90300b0245425968f373b6a99987a741aef09226026a137b90b9ef1446b991 |
| V215 | `configurator/src/ui/fields.rs` | `shadow_reuse` | 2c90300b0245425968f373b6a99987a741aef09226026a137b90b9ef1446b991 |
| V216 | `configurator/src/ui/helper/artifacts.rs` | `same_name_method` | 8f7ddc2d8400087aabd2645d6099b2dbdfc4858de153b4e1c6728909b8ca670d |
| V217 | `configurator/src/ui/helper/artifacts.rs` | `empty_enums` | 8f7ddc2d8400087aabd2645d6099b2dbdfc4858de153b4e1c6728909b8ca670d |
| V218 | `configurator/src/ui/helper/artifacts.rs` | `shadow_reuse` | 8f7ddc2d8400087aabd2645d6099b2dbdfc4858de153b4e1c6728909b8ca670d |
| V219 | `configurator/src/ui/helper/devices.rs` | `same_name_method` | 4a58963f830f7f49159e4b9caccb64c1356d96e7ce0250030ad850a29a83227f |
| V220 | `configurator/src/ui/helper/devices.rs` | `empty_enums` | 4a58963f830f7f49159e4b9caccb64c1356d96e7ce0250030ad850a29a83227f |
| V221 | `configurator/src/ui/helper/devices.rs` | `shadow_reuse` | 4a58963f830f7f49159e4b9caccb64c1356d96e7ce0250030ad850a29a83227f |
| V222 | `configurator/src/ui/helper/history.rs` | `same_name_method` | 492f8b137ecfe5a98d843326c62b9ea4b0a8744ccd44de182daa1de150723a47 |
| V223 | `configurator/src/ui/helper/history.rs` | `empty_enums` | 492f8b137ecfe5a98d843326c62b9ea4b0a8744ccd44de182daa1de150723a47 |
| V224 | `configurator/src/ui/helper/history.rs` | `shadow_reuse` | 492f8b137ecfe5a98d843326c62b9ea4b0a8744ccd44de182daa1de150723a47 |
| V225 | `configurator/src/ui/helper/prerequisites.rs` | `same_name_method` | da5c54f4114b25f5985a9f6197a83e897692972aee7f8cf54735692506baadbf |
| V226 | `configurator/src/ui/helper/prerequisites.rs` | `empty_enums` | da5c54f4114b25f5985a9f6197a83e897692972aee7f8cf54735692506baadbf |
| V227 | `configurator/src/ui/helper/prerequisites.rs` | `shadow_reuse` | da5c54f4114b25f5985a9f6197a83e897692972aee7f8cf54735692506baadbf |
| V228 | `configurator/src/ui/helper/storage.rs` | `same_name_method` | 429b552618e52d44655ab8a831b8dd3ed3340571b459c08dfcd9bb2f71005582 |
| V229 | `configurator/src/ui/helper/storage.rs` | `empty_enums` | 429b552618e52d44655ab8a831b8dd3ed3340571b459c08dfcd9bb2f71005582 |
| V230 | `configurator/src/ui/helper/storage.rs` | `shadow_reuse` | 429b552618e52d44655ab8a831b8dd3ed3340571b459c08dfcd9bb2f71005582 |
| V231 | `configurator/src/ui/helper.rs` | `same_name_method` | 6aa3285ad0e4077716e606f4261ffe8b957bd07e1ac5dd679cc84dffdebe4823 |
| V232 | `configurator/src/ui/helper.rs` | `empty_enums` | 6aa3285ad0e4077716e606f4261ffe8b957bd07e1ac5dd679cc84dffdebe4823 |
| V233 | `configurator/src/ui/helper.rs` | `shadow_reuse` | 6aa3285ad0e4077716e606f4261ffe8b957bd07e1ac5dd679cc84dffdebe4823 |
| V234 | `configurator/src/ui/inspector.rs` | `same_name_method` | a9f775dc45a0c3de949460c3b78907591ecfb9d67eea55e3114bff58756622ce |
| V235 | `configurator/src/ui/inspector.rs` | `empty_enums` | a9f775dc45a0c3de949460c3b78907591ecfb9d67eea55e3114bff58756622ce |
| V236 | `configurator/src/ui/inspector.rs` | `shadow_reuse` | a9f775dc45a0c3de949460c3b78907591ecfb9d67eea55e3114bff58756622ce |
| V237 | `configurator/src/ui/inspector.rs` | `same_name_method` | a9f775dc45a0c3de949460c3b78907591ecfb9d67eea55e3114bff58756622ce |
| V238 | `configurator/src/ui/inspector.rs` | `empty_enums` | a9f775dc45a0c3de949460c3b78907591ecfb9d67eea55e3114bff58756622ce |
| V239 | `configurator/src/ui/inspector.rs` | `shadow_reuse` | a9f775dc45a0c3de949460c3b78907591ecfb9d67eea55e3114bff58756622ce |
| V240 | `configurator/src/ui/inspector.rs` | `same_name_method` | a9f775dc45a0c3de949460c3b78907591ecfb9d67eea55e3114bff58756622ce |
| V241 | `configurator/src/ui/inspector.rs` | `empty_enums` | a9f775dc45a0c3de949460c3b78907591ecfb9d67eea55e3114bff58756622ce |
| V242 | `configurator/src/ui/inspector.rs` | `shadow_reuse` | a9f775dc45a0c3de949460c3b78907591ecfb9d67eea55e3114bff58756622ce |
| V243 | `configurator/src/ui/inspector.rs` | `same_name_method` | a9f775dc45a0c3de949460c3b78907591ecfb9d67eea55e3114bff58756622ce |
| V244 | `configurator/src/ui/inspector.rs` | `empty_enums` | a9f775dc45a0c3de949460c3b78907591ecfb9d67eea55e3114bff58756622ce |
| V245 | `configurator/src/ui/inspector.rs` | `shadow_reuse` | a9f775dc45a0c3de949460c3b78907591ecfb9d67eea55e3114bff58756622ce |
| V246 | `configurator/src/ui/inspector.rs` | `same_name_method` | a9f775dc45a0c3de949460c3b78907591ecfb9d67eea55e3114bff58756622ce |
| V247 | `configurator/src/ui/inspector.rs` | `empty_enums` | a9f775dc45a0c3de949460c3b78907591ecfb9d67eea55e3114bff58756622ce |
| V248 | `configurator/src/ui/inspector.rs` | `shadow_reuse` | a9f775dc45a0c3de949460c3b78907591ecfb9d67eea55e3114bff58756622ce |
| V249 | `configurator/src/ui/inspector.rs` | `same_name_method` | a9f775dc45a0c3de949460c3b78907591ecfb9d67eea55e3114bff58756622ce |
| V250 | `configurator/src/ui/inspector.rs` | `empty_enums` | a9f775dc45a0c3de949460c3b78907591ecfb9d67eea55e3114bff58756622ce |
| V251 | `configurator/src/ui/inspector.rs` | `shadow_reuse` | a9f775dc45a0c3de949460c3b78907591ecfb9d67eea55e3114bff58756622ce |
| V252 | `configurator/src/ui/inspector.rs` | `same_name_method` | a9f775dc45a0c3de949460c3b78907591ecfb9d67eea55e3114bff58756622ce |
| V253 | `configurator/src/ui/inspector.rs` | `empty_enums` | a9f775dc45a0c3de949460c3b78907591ecfb9d67eea55e3114bff58756622ce |
| V254 | `configurator/src/ui/inspector.rs` | `shadow_reuse` | a9f775dc45a0c3de949460c3b78907591ecfb9d67eea55e3114bff58756622ce |
| V255 | `configurator/src/ui/inspector.rs` | `same_name_method` | a9f775dc45a0c3de949460c3b78907591ecfb9d67eea55e3114bff58756622ce |
| V256 | `configurator/src/ui/inspector.rs` | `empty_enums` | a9f775dc45a0c3de949460c3b78907591ecfb9d67eea55e3114bff58756622ce |
| V257 | `configurator/src/ui/inspector.rs` | `shadow_reuse` | a9f775dc45a0c3de949460c3b78907591ecfb9d67eea55e3114bff58756622ce |
| V258 | `configurator/src/ui/io.rs` | `same_name_method` | 327860dbeffaaa1b09a28fbd0d75b48b31001b358c17fb953500ce9784ab5629 |
| V259 | `configurator/src/ui/io.rs` | `empty_enums` | 327860dbeffaaa1b09a28fbd0d75b48b31001b358c17fb953500ce9784ab5629 |
| V260 | `configurator/src/ui/io.rs` | `shadow_reuse` | 327860dbeffaaa1b09a28fbd0d75b48b31001b358c17fb953500ce9784ab5629 |
| V261 | `configurator/src/ui/json_editor.rs` | `same_name_method` | 0d050b0fab5a93026a3654778570e2e420f080fd36f25c55b59e2e2ffd23c693 |
| V262 | `configurator/src/ui/json_editor.rs` | `empty_enums` | 0d050b0fab5a93026a3654778570e2e420f080fd36f25c55b59e2e2ffd23c693 |
| V263 | `configurator/src/ui/json_editor.rs` | `shadow_reuse` | 0d050b0fab5a93026a3654778570e2e420f080fd36f25c55b59e2e2ffd23c693 |
| V264 | `configurator/src/ui/led.rs` | `same_name_method` | ccad5b114b0a1515db808eda3419e489692877aee2179d7844df80f2299ad439 |
| V265 | `configurator/src/ui/led.rs` | `empty_enums` | ccad5b114b0a1515db808eda3419e489692877aee2179d7844df80f2299ad439 |
| V266 | `configurator/src/ui/led.rs` | `shadow_reuse` | ccad5b114b0a1515db808eda3419e489692877aee2179d7844df80f2299ad439 |
| V267 | `configurator/src/ui/led.rs` | `same_name_method` | ccad5b114b0a1515db808eda3419e489692877aee2179d7844df80f2299ad439 |
| V268 | `configurator/src/ui/led.rs` | `empty_enums` | ccad5b114b0a1515db808eda3419e489692877aee2179d7844df80f2299ad439 |
| V269 | `configurator/src/ui/led.rs` | `shadow_reuse` | ccad5b114b0a1515db808eda3419e489692877aee2179d7844df80f2299ad439 |
| V270 | `configurator/src/ui/metrics.rs` | `same_name_method` | d8d297c116683d3bc98886c0e3b4a8a54033a2c9e81d41bc661534d429b638ec |
| V271 | `configurator/src/ui/metrics.rs` | `empty_enums` | d8d297c116683d3bc98886c0e3b4a8a54033a2c9e81d41bc661534d429b638ec |
| V272 | `configurator/src/ui/metrics.rs` | `shadow_reuse` | d8d297c116683d3bc98886c0e3b4a8a54033a2c9e81d41bc661534d429b638ec |
| V273 | `configurator/src/ui/orientation.rs` | `same_name_method` | 8795621f0c01f4147acd22a1c1736d48f46ce9dc28362b2a81f608a4cca720ac |
| V274 | `configurator/src/ui/orientation.rs` | `empty_enums` | 8795621f0c01f4147acd22a1c1736d48f46ce9dc28362b2a81f608a4cca720ac |
| V275 | `configurator/src/ui/orientation.rs` | `shadow_reuse` | 8795621f0c01f4147acd22a1c1736d48f46ce9dc28362b2a81f608a4cca720ac |
| V276 | `configurator/src/ui/relay.rs` | `same_name_method` | 9c000ce252acb2047833de37118be998f368952270ee1c2024b99fe3a6e6320d |
| V277 | `configurator/src/ui/relay.rs` | `empty_enums` | 9c000ce252acb2047833de37118be998f368952270ee1c2024b99fe3a6e6320d |
| V278 | `configurator/src/ui/relay.rs` | `shadow_reuse` | 9c000ce252acb2047833de37118be998f368952270ee1c2024b99fe3a6e6320d |
| V279 | `configurator/src/ui/resources.rs` | `same_name_method` | 9f35cad2691baa716315b2adb7d2425486149df037637070fe1330aefedd4369 |
| V280 | `configurator/src/ui/resources.rs` | `empty_enums` | 9f35cad2691baa716315b2adb7d2425486149df037637070fe1330aefedd4369 |
| V281 | `configurator/src/ui/resources.rs` | `shadow_reuse` | 9f35cad2691baa716315b2adb7d2425486149df037637070fe1330aefedd4369 |
| V282 | `configurator/src/ui/simulation.rs` | `same_name_method` | 957d34236386d960c37fa383eb1f7a6e486f5c1040dc0054bbb93dda860f2412 |
| V283 | `configurator/src/ui/simulation.rs` | `empty_enums` | 957d34236386d960c37fa383eb1f7a6e486f5c1040dc0054bbb93dda860f2412 |
| V284 | `configurator/src/ui/simulation.rs` | `shadow_reuse` | 957d34236386d960c37fa383eb1f7a6e486f5c1040dc0054bbb93dda860f2412 |
| V285 | `configurator/src/ui/stage.rs` | `same_name_method` | 521cfd30c6f4af42898648ce874786def9c7349f6b0e8e9838c5496664fc3e6a |
| V286 | `configurator/src/ui/stage.rs` | `empty_enums` | 521cfd30c6f4af42898648ce874786def9c7349f6b0e8e9838c5496664fc3e6a |
| V287 | `configurator/src/ui/stage.rs` | `shadow_reuse` | 521cfd30c6f4af42898648ce874786def9c7349f6b0e8e9838c5496664fc3e6a |
| V288 | `configurator/src/ui/stage.rs` | `same_name_method` | 521cfd30c6f4af42898648ce874786def9c7349f6b0e8e9838c5496664fc3e6a |
| V289 | `configurator/src/ui/stage.rs` | `empty_enums` | 521cfd30c6f4af42898648ce874786def9c7349f6b0e8e9838c5496664fc3e6a |
| V290 | `configurator/src/ui/stage.rs` | `shadow_reuse` | 521cfd30c6f4af42898648ce874786def9c7349f6b0e8e9838c5496664fc3e6a |
| V291 | `configurator/src/ui/startup.rs` | `same_name_method` | c6082e0955b4a324399c5f7b6997a9d7b8cbf0ebb1366523b58ccfe3fd292396 |
| V292 | `configurator/src/ui/startup.rs` | `empty_enums` | c6082e0955b4a324399c5f7b6997a9d7b8cbf0ebb1366523b58ccfe3fd292396 |
| V293 | `configurator/src/ui/startup.rs` | `shadow_reuse` | c6082e0955b4a324399c5f7b6997a9d7b8cbf0ebb1366523b58ccfe3fd292396 |
| V294 | `configurator/src/ui/startup.rs` | `same_name_method` | c6082e0955b4a324399c5f7b6997a9d7b8cbf0ebb1366523b58ccfe3fd292396 |
| V295 | `configurator/src/ui/startup.rs` | `empty_enums` | c6082e0955b4a324399c5f7b6997a9d7b8cbf0ebb1366523b58ccfe3fd292396 |
| V296 | `configurator/src/ui/startup.rs` | `shadow_reuse` | c6082e0955b4a324399c5f7b6997a9d7b8cbf0ebb1366523b58ccfe3fd292396 |
| V297 | `configurator/src/ui/startup.rs` | `same_name_method` | c6082e0955b4a324399c5f7b6997a9d7b8cbf0ebb1366523b58ccfe3fd292396 |
| V298 | `configurator/src/ui/startup.rs` | `empty_enums` | c6082e0955b4a324399c5f7b6997a9d7b8cbf0ebb1366523b58ccfe3fd292396 |
| V299 | `configurator/src/ui/startup.rs` | `shadow_reuse` | c6082e0955b4a324399c5f7b6997a9d7b8cbf0ebb1366523b58ccfe3fd292396 |
| V300 | `configurator/src/ui/startup_artwork.rs` | `same_name_method` | 3a71d31ff33410b114ea0df29ba39fc4acabe2b75e134cfa23bea828bccbcc15 |
| V301 | `configurator/src/ui/startup_artwork.rs` | `empty_enums` | 3a71d31ff33410b114ea0df29ba39fc4acabe2b75e134cfa23bea828bccbcc15 |
| V302 | `configurator/src/ui/startup_artwork.rs` | `shadow_reuse` | 3a71d31ff33410b114ea0df29ba39fc4acabe2b75e134cfa23bea828bccbcc15 |
| V303 | `configurator/src/ui/startup_artwork.rs` | `same_name_method` | 3a71d31ff33410b114ea0df29ba39fc4acabe2b75e134cfa23bea828bccbcc15 |
| V304 | `configurator/src/ui/startup_artwork.rs` | `empty_enums` | 3a71d31ff33410b114ea0df29ba39fc4acabe2b75e134cfa23bea828bccbcc15 |
| V305 | `configurator/src/ui/startup_artwork.rs` | `shadow_reuse` | 3a71d31ff33410b114ea0df29ba39fc4acabe2b75e134cfa23bea828bccbcc15 |
| V306 | `configurator/src/ui/widget_menu.rs` | `same_name_method` | a967282bf0e380572880d38bf925ee446ce6ca1e2544709d0c70d8028ce71f40 |
| V307 | `configurator/src/ui/widget_menu.rs` | `empty_enums` | a967282bf0e380572880d38bf925ee446ce6ca1e2544709d0c70d8028ce71f40 |
| V308 | `configurator/src/ui/widget_menu.rs` | `shadow_reuse` | a967282bf0e380572880d38bf925ee446ce6ca1e2544709d0c70d8028ce71f40 |
| V309 | `configurator/src/ui/widget_menu.rs` | `same_name_method` | a967282bf0e380572880d38bf925ee446ce6ca1e2544709d0c70d8028ce71f40 |
| V310 | `configurator/src/ui/widget_menu.rs` | `empty_enums` | a967282bf0e380572880d38bf925ee446ce6ca1e2544709d0c70d8028ce71f40 |
| V311 | `configurator/src/ui/widget_menu.rs` | `shadow_reuse` | a967282bf0e380572880d38bf925ee446ce6ca1e2544709d0c70d8028ce71f40 |
| V312 | `configurator/src/ui/workspaces.rs` | `same_name_method` | 4d5a123c50cf932dd45a44d2dd9571fa57887da04afc218443d9a1a190a1bc04 |
| V313 | `configurator/src/ui/workspaces.rs` | `empty_enums` | 4d5a123c50cf932dd45a44d2dd9571fa57887da04afc218443d9a1a190a1bc04 |
| V314 | `configurator/src/ui/workspaces.rs` | `shadow_reuse` | 4d5a123c50cf932dd45a44d2dd9571fa57887da04afc218443d9a1a190a1bc04 |
| V315 | `configurator/src/ui/workspaces.rs` | `same_name_method` | 4d5a123c50cf932dd45a44d2dd9571fa57887da04afc218443d9a1a190a1bc04 |
| V316 | `configurator/src/ui/workspaces.rs` | `empty_enums` | 4d5a123c50cf932dd45a44d2dd9571fa57887da04afc218443d9a1a190a1bc04 |
| V317 | `configurator/src/ui/workspaces.rs` | `shadow_reuse` | 4d5a123c50cf932dd45a44d2dd9571fa57887da04afc218443d9a1a190a1bc04 |
| V318 | `configurator/src/ui/workspaces.rs` | `same_name_method` | 4d5a123c50cf932dd45a44d2dd9571fa57887da04afc218443d9a1a190a1bc04 |
| V319 | `configurator/src/ui/workspaces.rs` | `empty_enums` | 4d5a123c50cf932dd45a44d2dd9571fa57887da04afc218443d9a1a190a1bc04 |
| V320 | `configurator/src/ui/workspaces.rs` | `shadow_reuse` | 4d5a123c50cf932dd45a44d2dd9571fa57887da04afc218443d9a1a190a1bc04 |
| V321 | `configurator/src/ui/workspaces.rs` | `same_name_method` | 4d5a123c50cf932dd45a44d2dd9571fa57887da04afc218443d9a1a190a1bc04 |
| V322 | `configurator/src/ui/workspaces.rs` | `empty_enums` | 4d5a123c50cf932dd45a44d2dd9571fa57887da04afc218443d9a1a190a1bc04 |
| V323 | `configurator/src/ui/workspaces.rs` | `shadow_reuse` | 4d5a123c50cf932dd45a44d2dd9571fa57887da04afc218443d9a1a190a1bc04 |
| V324 | `configurator/src/ui.rs` | `same_name_method` | afa7b9a14e5663fbe4f79403d9477b55a8fcd8f912d9f842ca77880437c60b1a |
| V325 | `configurator/src/ui.rs` | `empty_enums` | afa7b9a14e5663fbe4f79403d9477b55a8fcd8f912d9f842ca77880437c60b1a |
| V326 | `configurator/src/ui.rs` | `shadow_reuse` | afa7b9a14e5663fbe4f79403d9477b55a8fcd8f912d9f842ca77880437c60b1a |
| V327 | `configurator/src/ui.rs` | `impl_trait_in_params` | afa7b9a14e5663fbe4f79403d9477b55a8fcd8f912d9f842ca77880437c60b1a |
| V328 | `configurator/src/ui.rs` | `same_name_method` | afa7b9a14e5663fbe4f79403d9477b55a8fcd8f912d9f842ca77880437c60b1a |
| V329 | `configurator/src/ui.rs` | `empty_enums` | afa7b9a14e5663fbe4f79403d9477b55a8fcd8f912d9f842ca77880437c60b1a |
| V330 | `configurator/src/ui.rs` | `shadow_reuse` | afa7b9a14e5663fbe4f79403d9477b55a8fcd8f912d9f842ca77880437c60b1a |
| V331 | `configurator/src/ui.rs` | `same_name_method` | afa7b9a14e5663fbe4f79403d9477b55a8fcd8f912d9f842ca77880437c60b1a |
| V332 | `configurator/src/ui.rs` | `empty_enums` | afa7b9a14e5663fbe4f79403d9477b55a8fcd8f912d9f842ca77880437c60b1a |
| V333 | `configurator/src/ui.rs` | `shadow_reuse` | afa7b9a14e5663fbe4f79403d9477b55a8fcd8f912d9f842ca77880437c60b1a |
| V334 | `configurator/src/ui.rs` | `same_name_method` | afa7b9a14e5663fbe4f79403d9477b55a8fcd8f912d9f842ca77880437c60b1a |
| V335 | `configurator/src/ui.rs` | `empty_enums` | afa7b9a14e5663fbe4f79403d9477b55a8fcd8f912d9f842ca77880437c60b1a |
| V336 | `configurator/src/ui.rs` | `shadow_reuse` | afa7b9a14e5663fbe4f79403d9477b55a8fcd8f912d9f842ca77880437c60b1a |
| V337 | `configurator/src/ui.rs` | `same_name_method` | afa7b9a14e5663fbe4f79403d9477b55a8fcd8f912d9f842ca77880437c60b1a |
| V338 | `configurator/src/ui.rs` | `empty_enums` | afa7b9a14e5663fbe4f79403d9477b55a8fcd8f912d9f842ca77880437c60b1a |
| V339 | `configurator/src/ui.rs` | `shadow_reuse` | afa7b9a14e5663fbe4f79403d9477b55a8fcd8f912d9f842ca77880437c60b1a |
| W001 | `configurator/src/ui/helper/transport.rs` | `future_not_send` | 3067c66911b9b3915604f3fb242f13d41ebea1eb39c6bdecb9f6e013618a74cf |
| W002 | `configurator/src/ui/helper.rs` | `future_not_send` | 6aa3285ad0e4077716e606f4261ffe8b957bd07e1ac5dd679cc84dffdebe4823 |
| W003 | `configurator/src/ui/helper.rs` | `future_not_send` | 6aa3285ad0e4077716e606f4261ffe8b957bd07e1ac5dd679cc84dffdebe4823 |
| W004 | `configurator/src/ui/helper.rs` | `future_not_send` | 6aa3285ad0e4077716e606f4261ffe8b957bd07e1ac5dd679cc84dffdebe4823 |
| W005 | `configurator/src/ui/idb.rs` | `future_not_send` | 7c5878e43b6c3e6867fd2cb6d446839e4880d24b2e4ab6eb6fac770e403688bd |
| W006 | `configurator/src/ui/idb.rs` | `future_not_send` | 7c5878e43b6c3e6867fd2cb6d446839e4880d24b2e4ab6eb6fac770e403688bd |
| W007 | `configurator/src/ui/idb.rs` | `future_not_send` | 7c5878e43b6c3e6867fd2cb6d446839e4880d24b2e4ab6eb6fac770e403688bd |
| W008 | `configurator/src/ui/idb.rs` | `future_not_send` | 7c5878e43b6c3e6867fd2cb6d446839e4880d24b2e4ab6eb6fac770e403688bd |
| W009 | `configurator/src/ui/originals.rs` | `future_not_send` | 4f07bde27f10ee2ced6dd0f79b78ebc22e0dcd11422e9842621f23b54b31430d |
| W010 | `configurator/src/ui/originals.rs` | `future_not_send` | 4f07bde27f10ee2ced6dd0f79b78ebc22e0dcd11422e9842621f23b54b31430d |
| W011 | `configurator/src/ui/originals.rs` | `future_not_send` | 4f07bde27f10ee2ced6dd0f79b78ebc22e0dcd11422e9842621f23b54b31430d |
| W012 | `configurator/src/ui/originals.rs` | `future_not_send` | 4f07bde27f10ee2ced6dd0f79b78ebc22e0dcd11422e9842621f23b54b31430d |
| W013 | `configurator/src/ui/originals.rs` | `future_not_send` | 4f07bde27f10ee2ced6dd0f79b78ebc22e0dcd11422e9842621f23b54b31430d |
| W014 | `configurator/src/ui/originals.rs` | `future_not_send` | 4f07bde27f10ee2ced6dd0f79b78ebc22e0dcd11422e9842621f23b54b31430d |
| W015 | `configurator/src/ui/originals.rs` | `future_not_send` | 4f07bde27f10ee2ced6dd0f79b78ebc22e0dcd11422e9842621f23b54b31430d |
| W016 | `configurator/src/ui/originals.rs` | `future_not_send` | 4f07bde27f10ee2ced6dd0f79b78ebc22e0dcd11422e9842621f23b54b31430d |
| W017 | `configurator/src/ui/originals.rs` | `future_not_send` | 4f07bde27f10ee2ced6dd0f79b78ebc22e0dcd11422e9842621f23b54b31430d |
| W018 | `configurator/src/ui/originals.rs` | `future_not_send` | 4f07bde27f10ee2ced6dd0f79b78ebc22e0dcd11422e9842621f23b54b31430d |
| W019 | `configurator/src/ui/originals.rs` | `future_not_send` | 4f07bde27f10ee2ced6dd0f79b78ebc22e0dcd11422e9842621f23b54b31430d |
| W020 | `configurator/src/ui/originals.rs` | `future_not_send` | 4f07bde27f10ee2ced6dd0f79b78ebc22e0dcd11422e9842621f23b54b31430d |
| W021 | `configurator/src/ui/project_io.rs` | `future_not_send` | dea30aadc74108e6fec5df67409a9df579902e9dc3c0549e6df28f374fe33966 |
| W022 | `configurator/src/ui/project_io.rs` | `future_not_send` | dea30aadc74108e6fec5df67409a9df579902e9dc3c0549e6df28f374fe33966 |
| W023 | `configurator/src/ui/startup_artwork.rs` | `future_not_send` | 3a71d31ff33410b114ea0df29ba39fc4acabe2b75e134cfa23bea828bccbcc15 |
| W024 | `configurator/src/ui/browser_tests.rs` | `future_not_send` | 3fb25afc1d7c305f52d3b1427b00f02719de64866995313424546319157342d2 |
| W025 | `configurator/src/ui/browser_tests.rs` | `future_not_send` | 3fb25afc1d7c305f52d3b1427b00f02719de64866995313424546319157342d2 |
| W026 | `configurator/src/ui/browser_tests.rs` | `future_not_send` | 3fb25afc1d7c305f52d3b1427b00f02719de64866995313424546319157342d2 |
| W027 | `configurator/src/ui/browser_tests.rs` | `future_not_send` | 3fb25afc1d7c305f52d3b1427b00f02719de64866995313424546319157342d2 |
| W028 | `configurator/src/ui/browser_tests.rs` | `future_not_send` | 3fb25afc1d7c305f52d3b1427b00f02719de64866995313424546319157342d2 |
| W029 | `configurator/src/ui/browser_tests.rs` | `future_not_send` | 3fb25afc1d7c305f52d3b1427b00f02719de64866995313424546319157342d2 |
| W030 | `configurator/src/ui/browser_tests.rs` | `future_not_send` | 3fb25afc1d7c305f52d3b1427b00f02719de64866995313424546319157342d2 |
| W031 | `configurator/src/ui/ble_browser_tests.rs` | `future_not_send` | 79bc6a934f92d17863b4f75c089058d7a1af507cc1cdb148f0c95b749ed419ee |
| W032 | `configurator/src/ui/ble_browser_tests.rs` | `future_not_send` | 79bc6a934f92d17863b4f75c089058d7a1af507cc1cdb148f0c95b749ed419ee |
| W033 | `configurator/src/ui/ble_browser_tests.rs` | `future_not_send` | 79bc6a934f92d17863b4f75c089058d7a1af507cc1cdb148f0c95b749ed419ee |
| W034 | `configurator/src/ui/ble_browser_tests.rs` | `future_not_send` | 79bc6a934f92d17863b4f75c089058d7a1af507cc1cdb148f0c95b749ed419ee |
| W035 | `configurator/src/ui/ble_browser_tests.rs` | `future_not_send` | 79bc6a934f92d17863b4f75c089058d7a1af507cc1cdb148f0c95b749ed419ee |
| W036 | `configurator/src/ui/ble_browser_tests.rs` | `future_not_send` | 79bc6a934f92d17863b4f75c089058d7a1af507cc1cdb148f0c95b749ed419ee |
| W037 | `configurator/src/ui/originals.rs` | `future_not_send` | 4f07bde27f10ee2ced6dd0f79b78ebc22e0dcd11422e9842621f23b54b31430d |
| W038 | `configurator/src/ui/project_io.rs` | `future_not_send` | dea30aadc74108e6fec5df67409a9df579902e9dc3c0549e6df28f374fe33966 |
| W039 | `configurator/src/ui/browser_tests.rs` | `future_not_send` | 3fb25afc1d7c305f52d3b1427b00f02719de64866995313424546319157342d2 |
| W040 | `configurator/src/ui/browser_tests.rs` | `future_not_send` | 3fb25afc1d7c305f52d3b1427b00f02719de64866995313424546319157342d2 |
| W041 | `configurator/src/ui/startup_artwork.rs` | `future_not_send` | 3a71d31ff33410b114ea0df29ba39fc4acabe2b75e134cfa23bea828bccbcc15 |
| W042 | `configurator/src/ui/browser_tests.rs` | `future_not_send` | 3fb25afc1d7c305f52d3b1427b00f02719de64866995313424546319157342d2 |
| W043 | `configurator/src/ui.rs` | `redundant_pub_crate` | afa7b9a14e5663fbe4f79403d9477b55a8fcd8f912d9f842ca77880437c60b1a |
| W044 | `configurator/src/ui.rs` | `redundant_pub_crate` | afa7b9a14e5663fbe4f79403d9477b55a8fcd8f912d9f842ca77880437c60b1a |
