# Why we vendor Pico 2 W firmware dependencies

We keep four patched Rust crates and the CYW43439 radio files in
[`firmware/vendor/`](../../firmware/vendor/). The dashboard and probes depend on
these exact implementations. For example, the NGM collector asks the BLE host
to reserve space for a reply **before** sending a request. Replacing the host
with the published crate would remove the API that makes this possible.

**Upstream** means the original project maintained outside this repository.
**Vendoring** means keeping a local copy in our Git tree. An **overlay** is
the set of changes we made to that copy. These patches affect our builds and
tests. Contributing them to the original projects is a separate action.

## What we keep and why

The [firmware workspace](../../firmware/Cargo.toml) uses
[Cargo path overrides](https://doc.rust-lang.org/cargo/reference/overriding-dependencies.html#the-patch-section)
in `[patch.crates-io]` for the four Rust crates.
The [host workspace](../../host/Cargo.toml) selects the same local Trouble and
HCI sources for tests. The versions below identify the published starting
points. The patch notes explain the changes and the manifests identify the files.

| Local dependency | What depends on the local changes | Review records |
| --- | --- | --- |
| `embassy-rp` 0.10.0 | The RP2350 hardware abstraction layer (HAL) coordinates both cores during flash operations. The [flash guard](../../firmware/pico2/src/flash_guard.rs) calls `blocking_write_ram` for checked, page-aligned SRAM buffers. We also retain UART ownership, DMA and PIO fixes. | [HAL patches](../../firmware/vendor/embassy-rp/LOCAL_PATCHES.md) · [Hashes](../../firmware/vendor/embassy-rp-provenance.json) |
| `cyw43` 0.7.0 | The radio driver bounds Bluetooth buffers and checks received frames. The [radio runner](../../firmware/vendor/cyw43/src/runner.rs) exposes `run_with_boundary` so the dashboard and probes can pause for flash maintenance after bus transfers finish. | [Driver patches](../../firmware/vendor/cyw43/LOCAL_PATCHES.md) · [Hashes](../../firmware/vendor/cyw43-provenance.json) |
| `bt-hci` 0.10.1 | The Host Controller Interface (HCI) layer wakes waiting commands, handles reductions in controller credits and prevents a late response from completing a new command after cancellation. | [HCI patches](../../firmware/vendor/bt-hci/LOCAL_PATCHES.md) · [Hashes](../../firmware/vendor/bt-hci-provenance.json) |
| `trouble-host` 0.8.0 | The BLE host validates GATT discovery and handles cancellation and disconnects. The [dashboard](../../firmware/pico2/src/tasks/ble.rs) detects missed notifications with `next_checked`. The [collector](../../firmware/ble-probe/src/identity_radio.rs) uses `prepare_response`, `response_ready` and `send_prepared` to check L2CAP credits and reject unexpected input. | [Host patches](../../firmware/vendor/trouble-host/LOCAL_PATCHES.md) · [Hashes](../../firmware/vendor/trouble-host-provenance.json) |
| `cyw43-firmware` | Both [dashboard BLE](../../firmware/pico2/src/tasks/ble.rs) and [probe radio startup](../../firmware/ble-probe/src/radio.rs) embed the same Wi-Fi image, Bluetooth patch and board NVRAM. We replaced the Bluetooth bytes only. | [Binary history](../../firmware/vendor/cyw43-firmware/README.md) · [Hashes and extraction source](../../firmware/vendor/cyw43-firmware-provenance.json) |

The two application `memory.x` files are [linker scripts](full-code-audit-2026-10-20.md#complete-upstream-linker-comparison).
They define memory regions and reserved space. They contain neither HAL code nor
Bluetooth firmware.

## What changed in the December dependency update?

The [30 December update](upgrade-2026-12-30.md) refreshed the five workspace
lockfiles. The [before and after trees](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/compare/92b6c22ab3d38ea7e58bc9f040f6ae3ee457c4f4...86c465cddb0257e4b4fc06cfa08aa8b19afb647c)
retain all four original crate versions and archive hashes. The four standalone
vendor lockfiles ended the pass byte-identical to their starting versions.
On 31 December, the published versions of [embassy-rp](https://docs.rs/crate/embassy-rp/latest),
[cyw43](https://docs.rs/crate/cyw43/latest) and [trouble-host](https://docs.rs/crate/trouble-host/latest)
matched our base versions. Those release links follow the latest version.

- **Version constraint.** [Trouble 0.8.0](../../firmware/vendor/trouble-host/Cargo.toml)
  depends on the `bt-hci` 0.10 traits. Selecting [0.11.0](https://docs.rs/crate/bt-hci/0.11.0)
  for just one caller would introduce a different set of Rust trait types.
- **Local Rust changes.** We updated Trouble's [shared pairing packet encoder](p256-security-2026-11-02.md#shared-coordinate-encoding).
  A regression test checks the wire bytes. The alternate backend received
  a compile check only. Trouble's [manifest](../../firmware/vendor/trouble-host/Cargo.toml)
  moved `static_cell` to development dependencies for generated GATT tests.
  The firmware still uses it directly.
- **Radio files.** The update retained patch `0065`. It had already been
  [adopted in October](../validation/full-code-audit-2026-10-20.md).
- **Later collector work.** The [31 December L2CAP change](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/commit/c2add4e5b6573f10267f1518518e7d39de35aaff)
  added reply preparation to our local Trouble 0.8.0. It did not change the
  published base or the controller firmware.
- **Local Bluetooth TX optimization.** The [CYW43 overlay](../../firmware/vendor/cyw43/LOCAL_PATCHES.md#contiguous-bluetooth-transmit-records)
  serializes the ring header and HCI payload in the same fixed slot. Ring wraps,
  backplane windows, queue pressure and fault recovery remain explicit. This
  patch retains cyw43 0.7.0 and all three radio binaries. The standalone
  [TX failure test](../../firmware/vendor/cyw43/src/bluetooth_tx_tests.rs)
  directly imports the already locked `embedded-io` 0.7.1 writer trait through
  a development dependency. The product dependency graphs are unchanged.

For the next update, check the selected versions and paths in the
[firmware lockfile](../../firmware/Cargo.lock) and with
`cargo metadata --locked --format-version 1` from `firmware/`. Cargo resolves
the dependency graph. Updating a lockfile does not copy new upstream code
into a local path dependency or replace an embedded binary.

## The Bluetooth fix that reached develop

On 29 May 2025, a [Pico SDK maintainer reported in issue 1465](https://github.com/raspberrypi/pico-sdk/issues/1465#issuecomment-2920076214)
that the [LE Data Length Extension fix](https://github.com/georgerobotics/cyw43-driver/commit/7f422fef4ea5bff7285fb78340d3f28f5461cff2)
had reached the SDK's `develop` branch. The SDK pins a separate `cyw43-driver`
repository. Embassy distributes its own copy of the binary. An SDK update
therefore does not automatically change the file embedded by our Rust build.

**Checked 31 December 2026.** The branch names identify the snapshots below.
Follow the pinned commits to reproduce the comparison.

| Source | Bluetooth patch | Bytes | Comparison |
| --- | ---: | ---: | --- |
| [Embassy original](https://github.com/embassy-rs/embassy/blob/84444a19eb57d978e3c09fcdc8e60cdd7278eb03/cyw43-firmware/43439A0_btfw.bin) and [`main` at 210c6ec7](https://github.com/embassy-rs/embassy/blob/210c6ec7637a74a717b65cba90e1673d2cafb401/cyw43-firmware/43439A0_btfw.bin) | 0031 | 6,164 | Same older binary in both revisions |
| [Pico SDK `master` at 079c6f39](https://github.com/raspberrypi/pico-sdk/tree/079c6f39023649b154152db30f1d781e884879bc/lib) → [driver 055d6427](https://github.com/georgerobotics/cyw43-driver/blob/055d64274b014dd7b1c2fc94d26e8a18face7124/firmware/cyw43_btfw_43439.h) | 0065 | 6,970 | Exact match to our binary |
| [Pico SDK `develop` at 41108629](https://github.com/raspberrypi/pico-sdk/tree/41108629d6cedd394681b6b784d90099b4f61c0d/lib) → [driver bed438f1](https://github.com/georgerobotics/cyw43-driver/blob/bed438f119cfba03f75957fceb6a5623ef95e6d9/firmware/cyw43_btfw_43439.h) | 0065 | 6,970 | Exact match to our binary |
| [Our recorded source at bf3fa8ad](https://github.com/georgerobotics/cyw43-driver/blob/bf3fa8ad5f61a30c1b4e7ee5ce86f7dbd8b8d2e4/firmware/cyw43_btfw_43439.h) | 0065 | 6,970 | Bytes of the `cyw43_btfw_43439` array |

For a fresh comparison, resolve each SDK revision's `lib/cyw43-driver`
submodule first. Extract the named array from its header and compare the bytes
to [`43439A0_btfw.bin`](../../firmware/vendor/cyw43-firmware/43439A0_btfw.bin).
The [binary manifest](../../firmware/vendor/cyw43-firmware-provenance.json)
records separate SHA-256 values for the C header and its binary payload.
The Wi-Fi image and `nvram_rp2040.bin` still match the original Embassy files.

Data Length Extension concerns BLE link-layer packets. The collector's
[OPEN investigation](../validation/ngm-open-2026-12-30.md#credit-ordering-and-deadlines)
concerns [L2CAP flow control](https://www.bluetooth.com/wp-content/uploads/Files/Specification/HTML/Core-62/out/en/host/logical-link-control-and-adaptation-protocol-specification.html)
and reply timing. Matching patch 0065 cannot identify the cause of an OPEN
timeout, missing advertisements or a watchdog reset.

## When can we remove a patch?

**Compare behavior one patch at a time.** For example, [bt-hci issue 66](https://github.com/embassy-rs/bt-hci/issues/66)
describes commands waiting for a free slot. The [November patch notes](../../firmware/vendor/bt-hci/LOCAL_PATCHES.md#command-slots-cancellation-and-wakeups)
describe the code as it stood then. As of the December review,
[upstream `main` at e9717954](https://github.com/embassy-rs/bt-hci/blob/e97179540c03ea49e52f392451159f2d7a8359fc/bt-hci/src/controller.rs#L379-L401)
wakes waiters when a slot is freed. Our [controller](../../firmware/vendor/bt-hci/src/controller.rs)
also quarantines cancelled commands and replaces the available credit count
even when it drops to zero. Check all three behaviors against the
[controller regressions](../../firmware/vendor/bt-hci/src/controller_regression_tests.rs)
before switching.

The collector still needs its local [L2CAP methods](../../firmware/vendor/trouble-host/src/l2cap.rs).
Both the published 0.8.0 source and the reviewed [Trouble `main` at a146dcfc](https://github.com/embassy-rs/trouble/blob/a146dcfcf4bc89d8e61f1720cebb9ff77ec016f3/host/src/l2cap.rs)
lack `prepare_response`, `response_ready` and `send_prepared`.

1. Pin a candidate release or commit. Compare it with the original archive,
   the local changes and their callers. Record which fixes it covers and
   which requirements still need local code.
2. Run the existing regression tests against the candidate. For BLE, include
   [channel tests](../../firmware/vendor/trouble-host/src/host_channel_tests.rs)
   and [collector flows](../../host/tests/probe_collection_flow.rs). Exercise
   failures, cancellation, recovery and successful transfers. Check the
   dashboard and discovery-only feature sets separately in [CI](../../.github/workflows/ci.yml).
3. Update affected manifests, locks, provenance records and patch notes together.
   Preserve the original hashes for the reviewed base. Follow the
   [independent review rules](../validation/host-tools.md#what-requires-independent-review)
   when changing enforcement code.
4. Rebuild the affected dashboard and utility images. Recheck [RAM, stack and flash limits](../performance/memory-layout.md),
   [capture reservations](../vehicle/ble-probe-captures.md#offline-journal-images)
   and the [linked images](../validation/host-tools.md#probe-identity-and-collector).
   Record physical checks separately. Remove the local override only after
   the replacement meets the required contracts.

## Verify the checked-in copies

The [TX change and independent review](../performance/firmware-pass.md#independent-control-review)
also affect the [attribute inventory](../../crates/dashboard-tools/src/suppressions/inventory.rs).
It hashes complete upstream files containing lint decisions. An edit to the
TX path therefore changed the aggregate even though the two original unused
method attributes in `bluetooth.rs` and their attached methods stayed intact.
Recheck against the upstream archive and the prior aggregate before updating
that evidence.

Run these read-only checks from the repository root.

```text
cargo run --locked -p dashboard-tools -- provenance hal firmware/vendor
cargo run --locked -p dashboard-tools -- provenance radio firmware/vendor
```

The [verifier](../../crates/dashboard-provenance/README.md) checks local files
against reviewed manifests. It does not poll upstream for new releases.
The [utility build snapshot](../../crates/dashboard-tools/src/probe/source.rs)
also hashes the vendor files, including Markdown. An edit there changes the
source identity of an otherwise identical build.

## Six links in the published READMEs

The two README files match their published package hashes. Six relative
links point outside the files shipped in those packages. Use these destinations
without editing the preserved sources.

- [bt-hci 0.10.1](../../firmware/vendor/bt-hci/README.md) points to `src/uuid/`
  and `update_uuids/`. Its [library](../../firmware/vendor/bt-hci/src/lib.rs)
  re-exports the separate `btuuid` crate. See the [UUID definitions](https://github.com/embassy-rs/btuuid/blob/b6ec8adadc4638987b523aaaa5599b113346788d/src/lib.rs)
  and [generator](https://github.com/embassy-rs/btuuid/blob/b6ec8adadc4638987b523aaaa5599b113346788d/update_uuids/src/main.rs).
- [trouble-host 0.8.0](../../firmware/vendor/trouble-host/README.md) uses the
  parent repository's README. See the [Linux example](https://github.com/embassy-rs/trouble/tree/42e3e04de00db3951b126741e1f3602bfdf5df47/examples/linux),
  [examples guide](https://github.com/embassy-rs/trouble/blob/42e3e04de00db3951b126741e1f3602bfdf5df47/examples/README.md),
  [Apache license](https://github.com/embassy-rs/trouble/blob/42e3e04de00db3951b126741e1f3602bfdf5df47/LICENSE-APACHE)
  and [MIT license](https://github.com/embassy-rs/trouble/blob/42e3e04de00db3951b126741e1f3602bfdf5df47/LICENSE-MIT).
