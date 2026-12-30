# Host commands

Run the [Rust host tools](../../docs/validation/host-tools.md) from the
repository root. This directory remains part of the frozen host and firmware
input inventories to detect local helper additions. Keep it free of executable
wrappers.

| Task | Command after `cargo run --locked -p dashboard-tools --` |
| --- | --- |
| Verify a push | `verify --quick` |
| Inspect the complete job plan | `matrix plan` |
| Check lint suppressions and reviewed owners | `suppressions` |
| Check a telemetry recording | `telemetry CAPTURE --output FILE` |
| Inspect benchmark commands | `bench --help` |

Only [experimental instruction analysis](../../firmware/research/README.md)
uses first-party Python. The upstream generator stays with its vendor sources.
