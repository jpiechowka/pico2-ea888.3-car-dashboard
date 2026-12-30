//! The shared encoder is exercised by the host collector integration test.
#[cfg(feature = "longan-rx12")]
use dashboard_pico2::diagnostics::session::Telemetry;
use dashboard_pico2::display::window;
use dashboard_pico2::telemetry_protocol;
/// Emits bounded protocol lines for frame-window `value` through defmt; logs an
/// encoding error rather than publishing an invented or partial success marker.
pub(crate) fn frames(value: &window::WindowReport) {
    if telemetry_protocol::frames(*value, |line| {
        // CLIPPY-LOCAL L007 — Defmt guards the module path before indexing.
        #[cfg_attr(
            filter_pico2_info,
            expect(
                clippy::missing_asserts_for_indexing,
                reason = "The generated defmt path check first bounds the prefix"
            )
        )]
        {
            defmt::info!("{}", line);
        }
    })
    .is_err()
    {
        // CLIPPY-LOCAL L008 — Defmt guards the module path before indexing.
        #[cfg_attr(
            filter_pico2_error,
            expect(
                clippy::missing_asserts_for_indexing,
                reason = "The generated defmt path check first bounds the prefix"
            )
        )]
        {
            defmt::error!("Frame telemetry encoding failed");
        }
    }
}
#[cfg(feature = "longan-rx12")]
/// Encodes diagnostic `value` under stream `sequence` and boot-relative
/// `published_ms`; logs an encoder error. The sink does not measure UART/ECU time.
pub(crate) fn diagnostics(
    sequence: u64,
    published_ms: u64,
    value: &Telemetry,
) {
    if telemetry_protocol::diagnostics(sequence, published_ms, *value, |line| {
        // CLIPPY-LOCAL L009 — Defmt guards the module path before indexing.
        #[cfg_attr(
            filter_pico2_info,
            expect(
                clippy::missing_asserts_for_indexing,
                reason = "The generated defmt path check first bounds the prefix"
            )
        )]
        {
            defmt::info!("{}", line);
        }
    })
    .is_err()
    {
        // CLIPPY-LOCAL L010 — Defmt guards the module path before indexing.
        #[cfg_attr(
            filter_pico2_error,
            expect(
                clippy::missing_asserts_for_indexing,
                reason = "The generated defmt path check first bounds the prefix"
            )
        )]
        {
            defmt::error!("Diagnostic telemetry encoding failed");
        }
    }
}
