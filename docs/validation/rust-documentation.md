# Rust documentation contracts and checks

Rust comments are part of the implementation contract. Update them with code,
including private functions, fields, variants, constants, tests, build scripts
and reviewed vendor overlays. Keep prose short and state the actual bounds,
units, ownership, errors, partial effects and state transitions.

Use `cargo run --locked -p dashboard-tools -- verify --quick` for the local push checks.
Run `cargo run --locked -p dashboard-tools -- verify` at the repository root for the full release
[strict policy](../../LINT_POLICY.md). The [documentation inventory](../../host/examples/rustdoc_inventory.rs)
and its visitor are [protected controls](host-tools.md#what-requires-independent-review).
The [migration report](strict-nightly-2026-12-27.md) preserves earlier results.
Individual commands below help diagnose a failure.

## Writing contracts

- Describe each named input and the returned value, including `None`, sentinels,
  saturation, ordering and unavailable observations. Use the exact parameter name
  in backticks. Explain primitive values in their domain, not by restating Rust's
  type definition. Receivers inherit the owning type's state contract.
- Document errors, panics and partial mutation where applicable. Async/hardware
  operations must describe cancellation, retained ownership and completion scope.
  Unsafe APIs require a `# Safety` section with the caller's obligations.
- Fields and enum payloads need their meaning, units and constraints. Local
  variables use ordinary comments only where the algorithm or invariant needs
  explanation; `///` cannot document arbitrary expressions or primitive types.
- Document generated items in their macro or build generator. Preserve safe
  abstraction boundaries: `pin-project-lite` 0.2.19 does not accept arbitrary
  field attributes, so its generated field meanings live in the enclosing type's
  contract and ordinary source comments. Do not replace safe projection with
  handwritten unsafe code to attach field documentation.
- Link primary specifications and the locked implementation when relevant.
  Distinguish source guarantees, assumptions, software checks and physical evidence.
  A digest is not authentication; a successful build is not hardware qualification.
- Use valid Markdown, escape angle-bracket type syntax with backticks and
  disambiguate function links such as `resolve()` from modules named `resolve`.
  Avoid suppressing rustdoc warnings or hiding items to satisfy coverage.

References: [writing Rust documentation](https://doc.rust-lang.org/rustdoc/how-to-write-documentation.html),
[rustdoc lints](https://doc.rust-lang.org/rustdoc/lints.html),
[private-item rendering](https://doc.rust-lang.org/rustdoc/command-line-arguments.html#--document-private-items-show-items-that-are-not-public),
[Cargo documentation targets](https://doc.rust-lang.org/cargo/commands/cargo-doc.html),
[Serde visitor contracts](https://serde.rs/impl-deserialize.html).

## Source inventory

From `host/`:

```powershell
cargo test --locked --example rustdoc_inventory
cargo run --locked --example rustdoc_inventory -- .. --check
```

The AST inventory reads Git-tracked and new unignored `.rs` files, including
private and cfg-disabled syntax. It records file/module and defining-item docs,
fields, variants, associated items and nested declarations. Functions require
named-input mentions and a return description; explicitly unsafe functions
require a safety section. It rejects parse/read errors instead of reporting an
empty successful result. Output is JSON; `--check` fails on uncovered contracts.
File reads are capped at 4 MiB and the Git path listing at 2 MiB.

Literal `include!("relative.rs")` fragments cannot carry inner file docs in their
expansion position. Their file-level contract may instead come from every
direct includer's documented file and enclosing named scopes. The inventory
resolves these paths within the already validated source list and records each
owner's path/line in `included_file_docs_from`; it never waives documentation for
the fragment's individual items. Shared owner prose belongs in the including
crate/module docs so rustdoc actually renders it, rather than on the `include!`
invocation. Review that prose in each supported entrypoint's rendered output.

Undocumented owners (including cfg-disabled ones), orphan fragments and computed
include paths cannot supply inherited coverage. Inheritance is direct, not
transitively manufactured through another undocumented fragment. Missing literal
targets, root escapes, include cycles and paths containing more than 128 files
are errors, regardless of traversal order or shared tails. The optional trailing
comma in `include!("relative.rs",)` retains the same ownership checks.
Qualified `core::include!`/`std::include!` invocations follow the same rules. This
is source ownership evidence, not arbitrary macro expansion or a filename exemption.

This is structural coverage, not a prose-quality or correctness proof. Imports
and impl containers inherit item contracts. Out-of-line modules are checked in
their source files. Macros are not expanded by this tool; generator templates,
computed doc attributes and generated APIs also require semantic and rendered
review. The parser is pinned to `syn` 3.0.12, independently of the Rust compiler.
For a top-level `pub impl(self) trait` declaration, the inventory parses the
restriction separately, then visits the original declaration, outer and inner
attributes, methods and following items. Both inventory and include resolution
use this parser. Rustc enforces the restriction.

The locked external `trouble-host-macros` 0.6.0 dependency drops some input docs
and emits undocumented handles/accessors for its service/server test fixtures.
The tracked fixture modules, macro invocations and fields describe their contracts;
this does not establish complete documentation of the dependency's expanded API.
Do not edit Cargo's registry cache or vendor a new dependency just to change these
test-only generated pages. Repository-owned generators remain fully in scope.

## Rendered documentation and executable examples

Document public items with an executable `# Examples` section. Show a real
call and observable outcome, including a failure or boundary for fallible APIs.
For private behavior, explain the scenario and link to the test that ran it.
The [example checker](../../crates/dashboard-tools/src/quality_fixtures/examples.rs) matches the selected
rustdoc items, exact expanded snippets, imports, features and test receipts.
It checks de-hidden formatting and invokes the Clippy driver on the original
code. Review generated pages and semantics independently.

The checker pairs the pinned [Cargo unit graph](https://doc.rust-lang.org/cargo/reference/unstable.html#unit-graph)
with the [emitted artifacts](https://doc.rust-lang.org/cargo/reference/external-tools.html#artifact-messages).
The native root is the doctest unit. On ARM and Wasm the root is the selected
library build. Only active direct edges supply imports, using their Cargo
aliases. Indirect dependencies still supply search directories. Check the
package ID, target, features, profile and artifact location, and require a
single successful build receipt. An unexpected graph schema, missing artifact
or ambiguous direct mapping fails verification. This relies on Cargo's own
reported edges and paths.

For example, the Pico library receives no direct `embedded_io_async` import
in its stock profile, even though its dependencies use both 0.6 and 0.7.
With `longan-rx12` the direct import selects 0.7. Resolve edges from the selected Cargo units even when several versions
are present. The duplicate-version lint is outside the current policy. Matching an ARM snippet to an
artifact proves neither execution nor private test coverage.

For integration tests and benchmarks, keep the full all-target check.
A separate metadata check in the same rustdoc output directory uses the
exact test or bench selector. Even two files with the same basename from
different directories can represent incompatible dependencies. Compare
the documented and checked [unit graphs](https://doc.rust-lang.org/cargo/reference/unstable.html#unit-graph).
Supply only missing direct imports. Match the library by manifest,
target, features, profile and emitted metadata. A zero-byte test harness
stub is never the library. If rustdoc uses the abort strategy, only that
supplemental check and its graph use [Cargo's panic option](https://doc.rust-lang.org/cargo/reference/unstable.html#panic-abort-tests).
Executable tests retain their existing panic strategy.

Pair negative examples with a working example and name the expected Rust error.
The pinned compiler emits no error number for a foreign `ConfigurationHandle`
implementation. That case requires the exact rejection, primary implementation
line and note pointing to the restricted trait. A different failure cannot
satisfy the check. Only this unnumbered negative uses the Cargo workspace
root as the compiler working directory, so rustc can read the external
declaration at its workspace-relative path. Numbered negatives and ordinary
examples keep the package directory. The package manifest directory and
lint arguments stay unchanged. A missing declaration line still fails.
The source file remains `src/acquisition.rs`. Its owner may appear under
`measurements` or the original `acquisition` module in rustdoc output. The
negative example must still import `acquisition::ConfigurationHandle`.
Changing the source, trait, attempted implementation or rejection fails the check.
A target-only compile does not prove execution on hardware.

From the repository root in PowerShell, with the pinned toolchain:

```powershell
$env:RUSTDOCFLAGS = '-D warnings'
cargo doc --locked --workspace --lib --all-features --no-deps --document-private-items
cargo doc --locked --workspace --bins --all-features --no-deps --document-private-items --target-dir target/rustdoc-bins
cargo test --locked --workspace --all-features --doc
```

Separate output directories protect the first invocation from subsequent
commands. They cannot separate a same-named library and binary scheduled
within one invocation. On the pinned Cargo, running
`cargo doc --no-deps --bin studio-helper` can also schedule library docs
and warn about a collision. This affects `dashboard-configurator` as well.
Even a separate Wasm `cargo rustdoc --bin dashboard-configurator` invocation
reported the collision. Keep that warning visible. See the [integration evidence](strict-nightly-2026-12-27.md#studio-and-helper-integration).
Use the library-only result to inspect the public API. The old module paths
remain available through [inline re-exports](https://doc.rust-lang.org/rustdoc/write-documentation/re-exports.html).
Prefer a single module description at its definition so example source
coordinates resolve to the file containing the tested code.

Open `target/doc/index.html` when available, or the
individual crate's `index.html`; binary pages are under `target/rustdoc-bins/doc/`.
Inspect representative pages, signatures, fields, safety sections and navigation
in a browser in addition to compilation. A warning-free build does not establish
that every page was visually reviewed.

[CI](../../.github/workflows/ci.yml) specifies native, Wasm, helper, host/example,
HAL/radio and separate dashboard/probe documentation routes. Firmware must use
`thumbv8m.main-none-eabihf` and
`RUSTDOCFLAGS='-D warnings -C target-cpu=cortex-m33'`. Do not use `--all-features`
on firmware or combine the probe's discovery-only BLE feature set with dashboard
pairing/security. Feature-specific builds complement the source inventory;
unsupported boards and physical behavior still require separate qualification.

Native tests exercise doctests where supported. Cross-target documentation builds
render APIs but do not execute embedded examples on hardware. Keep executable
examples bounded and free of automatic device writes, network traffic or destructive
filesystem actions.

The packet, command, retained-connection and aligned-buffer regressions also run under
[Miri](https://github.com/rust-lang/miri)
with the same nightly pin and its `miri`/`rust-src` components:

```powershell
cargo miri test --locked --manifest-path firmware/vendor/trouble-host/Cargo.toml --target x86_64-unknown-linux-gnu --lib packet_pool::tests -- --test-threads=1
cargo miri test --locked --manifest-path firmware/vendor/bt-hci/Cargo.toml --target x86_64-unknown-linux-gnu --lib controller::regression_tests::tests -- --test-threads=1
cargo miri test --locked --manifest-path firmware/vendor/trouble-host/Cargo.toml --target x86_64-unknown-linux-gnu --features iso --lib host::lifetime_tests -- --test-threads=1
cargo miri test --locked --manifest-path firmware/vendor/cyw43/Cargo.toml --target x86_64-unknown-linux-gnu --lib -- --test-threads=1
cargo miri test --locked --manifest-path firmware/vendor/cyw43/Cargo.toml --target x86_64-unknown-linux-gnu --features bluetooth,log --lib runner::tests::ioctl_framing_retains_full_payload_capacity -- --exact --test-threads=1
```

The explicit Linux target supports interpretation from Windows. These tests keep
live packet slices across other allocations and releases, intrusive waiters across
cancellation, retained connection/future owners across terminal transitions, and
aligned partial-buffer views across radio framing. The complete default CYW suite
and the selected Bluetooth runner test terminate cleanly. The complete Bluetooth
suite leaves the locked Embassy standard clock driver's background thread running;
Miri rejects its shutdown even when its test bodies pass. No leak-check suppression
is used, and that result is not reported as a complete-suite pass.
Miri checks its current experimental aliasing model. This is neither a complete soundness proof nor a
radio, DMA or cross-core timing test.

CI also links the retained RP2040 integer-intrinsic fixture against the actual
HAL and compiler-builtins archives. It checks that 64-bit bit-count symbols come
from compiler-builtins and are not aliases of the HAL's 32-bit ROM wrappers.
The fixture has no vector table and must never be flashed or executed. This
link check does not add RP2040 board support or validate ROM behavior physically.

## Review and provenance

Read full implementations, relevant callers and existing tests before writing
behavioral claims. Record bugs separately and reproduce them with meaningful
regressions. Review docs-only changes for accidental signature/serialization or
runtime drift, especially when editing macro-generated APIs.

Vendor source retains immutable upstream/original hashes. Intentional comments or
fixes update reviewed overlay hashes and patch notes through the existing
provenance checks. The source inventory does not grant an exception for vendor,
test or generated-template code. Do not commit private audit trackers or raw device
captures as documentation evidence.
