//! Hardware adapters retaining exclusive peripheral ownership across asynchronous work.
/// Display SPI setup and live divider diagnostics.
mod display;
#[cfg(feature = "longan-rx12")]
/// Optional core1 buffered UART adapter for the historical wired route.
pub(crate) mod longan;
/// Retained inverted-PWM RGB ownership for PIM715.
pub(crate) mod rgb_led;
/// Settings journal adapter over the shared checked flash handle.
pub(crate) mod settings_flash;
pub(crate) use dashboard_pico2::display::St7789Renderer;
/// Sole panel command/payload transmitter retaining DMA buffers.
pub(crate) use dashboard_pico2::panel::St7789Flusher;
/// RP2350 reset-mask correction and retained recovery evidence.
pub(crate) use dashboard_pico2::recovery_watchdog as watchdog;

pub(crate) use self::display::{display_spi_config, get_actual_spi_freq};
