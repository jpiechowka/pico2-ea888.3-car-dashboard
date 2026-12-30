//! Core0 initializes once before core1 starts. Only immutable references escape.
use dashboard_pico2::view_config::{BootConfig, ConfigSlot};
use static_cell::ConstStaticCell;

/// One-time runtime parse/fallback slot; no mutable reference escapes initialization.
static CONFIGURATION: ConstStaticCell<ConfigSlot> = ConstStaticCell::new(ConfigSlot::new());
// Keep the exact runtime-consumed bytes inspectable in the final linked image.
#[used]
#[unsafe(no_mangle)]
#[unsafe(link_section = ".dashboard_config")]
/// Exact build-admitted compact configuration bytes retained for linked-image checks.
static DASHBOARD_EMBEDDED_CONFIG: [u8; include_bytes!(concat!(env!("OUT_DIR"), "/dashboard.eav")).len()] =
    *include_bytes!(concat!(env!("OUT_DIR"), "/dashboard.eav"));
/// Hex SHA-256 of the embedded configuration snapshot, provided by the build script.
// CLIPPY-LOCAL D001 — Boot identity is restricted to the private configuration path.
#[expect(
    clippy::redundant_pub_crate,
    reason = "The boot source contract requires explicit parent visibility for the digest"
)]
pub(super) const SHA256: &str = env!("DASHBOARD_CONFIG_SHA256");

#[inline(never)]
/// Returns the immutable parsed boot configuration, with shared explicit fallback
/// diagnostics on invalid bytes. Panics if called twice; call before core1 starts.
// CLIPPY-LOCAL D002 — Only the boot shim can consume the configuration slot.
#[expect(
    clippy::redundant_pub_crate,
    reason = "The boot source contract requires explicit parent visibility for initialization"
)]
pub(super) fn initialize() -> &'static BootConfig { CONFIGURATION.take().load_at_boot(&DASHBOARD_EMBEDDED_CONFIG) }
