//! SPI setup and register-derived diagnostic frequency for the display owner.
use dashboard_pico2::{clock_profile, diagnostic_values};
use embassy_rp::pac;
use embassy_rp::spi::Config as SpiConfig;

/// Returns default HAL SPI mode/word settings with the selected build profile's
/// requested frequency in hertz; HAL divisors determine the achievable frequency.
pub(crate) fn display_spi_config() -> SpiConfig {
    let mut config = SpiConfig::default();

    config.frequency = clock_profile::REQUESTED_SPI_HZ;

    config
}

/// Returns the divider-derived SPI0 rate in hertz from `peripheral_clk_hz` (`clk_peri`), or `None` for
/// unavailable clocks or invalid register divisors.
///
/// Reads RP2350 SPI0 directly; this is not a physical clock measurement.
pub(crate) fn get_actual_spi_freq(peripheral_clk_hz: u32) -> Option<u32> {
    // Read the same fields that the pinned Embassy SPI driver programs.
    // RP2350 SSPCR0.SCR and SSPCPSR.CPSDVSR are read-only observations here.
    let serial = pac::SPI0.cr0().read().scr();
    let prescaler = pac::SPI0.cpsr().read().cpsdvsr();
    diagnostic_values::spi_clock_hz(peripheral_clk_hz, prescaler, serial)
}
