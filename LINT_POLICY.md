# Rust lint and documentation policy

The standing rules in [AGENTS.md](AGENTS.md) apply to all first-party sources,
including examples, generated code, tests, build scripts and firmware tools.
A failing check blocks acceptance. No hardware run is part of verification.

Approved Clippy exceptions: 0

No expectation is authorized. A new one requires the complete three-part proof,
independent review, site-specific evidence and an executable unsuppressed replay
in the same change. The guard rejects every expectation while the registry is empty.

## Frozen scope

Use `python host/scripts/verify_rust.py` from the repository root.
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
| [Clippy](https://github.com/rust-lang/rust/blob/087137af9877bea8fb2762d1d50d3930e220acb5/src/tools/clippy/clippy_lints/src/declared_lints.rs) | 842 | All 499 default, 149 pedantic, 52 nursery and 5 cargo members. Review all 137 restrictions individually. |
| [Cargo](https://github.com/rust-lang/cargo/blob/02e765c49a633093da82bc47b357e958fe0e7137/src/diagnostics/rules/mod.rs) | 16 | 15 public, one test-only. Require kebab-case packages and features. Keep the externally used host executable `ble_probe_captures`. |

### Decisions before remediation

- `clippy::all` is an [alias of default](https://github.com/rust-lang/rust/blob/087137af9877bea8fb2762d1d50d3930e220acb5/src/tools/clippy/declare_clippy_lint/src/lib.rs#L46-L72).
  Both names select the same 499 rules. All 112 requested individual
  Clippy keys exist on this pin. The four complete groups are mandatory,
  including multiple crate versions. The [Cargo lints](https://doc.rust-lang.org/nightly/cargo/reference/lints.html)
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

`python host/scripts/rust_matrix.py plan` writes an exact command per
workspace, target, profile and feature set. Inspect `plan.json` before using
`--only` or `--shard I/N` to reproduce a failure. A partial selection always
remains partial. Use isolated output for same-named targets and inspect
both the command result and actual emitted artifacts. Build scripts execute
on the host. The five first-party inputs contain 240 Cargo targets. The
retained RP2040 ABI object is an additional compile/link-only fixture.
[Existing CI](.github/workflows/ci.yml) retains separate vendor, Miri,
browser, performance smoke and physical-image admission checks. Never run
a device runner as a documentation test.

The first-party suppression audit found 42 attributes outside vendor trees
and three in locally changed driver code. All were removed. The compiler
and Clippy must now report any unresolved diagnostics. The vendor comparison
checks origin and owner, since moving an attribute to a different function
can leave a count unchanged. A source scan cannot establish what arbitrary
generators emit. Check build outputs and expanded APIs too.
