//! Core0 display indicators and configuration diagnostics.
use dashboard_pico2::backlight::Backlight;
use dashboard_pico2::status_led::{LedController, PresentedLed};
use dashboard_pico2::{samples, settings, view_config as views};
use embassy_rp::clocks;
use embassy_rp::pwm::{Config as PwmConfig, Pwm};
use embassy_time::Instant;

use crate::{drivers, log_fault, log_info};

/// Applies `backlight` compare to owned `pwm` only when cached `config` changes;
/// preserves the configured divider/TOP and performs no feedback timing itself.
pub(crate) fn apply_backlight(
    pwm: &mut Pwm<'_>,
    config: &mut PwmConfig,
    backlight: &Backlight,
) {
    if config.compare_a != backlight.compare() {
        config.compare_a = backlight.compare();
        pwm.set_config(config);
    }
}

/// Evaluates configured LED policy in `controller` from completed `presentation`, current `backlight`,
/// and `config`, then applies light duty to owned `rgb`.
///
/// Uses monotonic milliseconds; queued/uncompleted warnings do not become visible.
pub(crate) fn apply_indicator(
    rgb: &mut drivers::rgb_led::RgbLed<'_>,
    controller: &mut LedController,
    presentation: &PresentedLed,
    backlight: &Backlight,
    config: &views::Config,
) {
    rgb.apply(controller.update(
        &config.led,
        presentation.visible(),
        backlight.compare() != 0,
        Instant::now().as_millis(),
        config.reduced_motion,
    ));
}

/// Returns the admitted RP2350 VSEL setting in millivolts, or None for an invalid
/// encoding; this register observation is not an ADC/electrical measurement.
pub(crate) fn vreg_setting_mv() -> Option<u32> {
    // HAL validates the RP2350 VSEL encoding. This is a setting, not an ADC reading.
    use clocks::CoreVoltage;
    Some(match clocks::core_voltage().ok()? {
        CoreVoltage::V0_55 => 550,
        CoreVoltage::V0_60 => 600,
        CoreVoltage::V0_65 => 650,
        CoreVoltage::V0_70 => 700,
        CoreVoltage::V0_75 => 750,
        CoreVoltage::V0_80 => 800,
        CoreVoltage::V0_85 => 850,
        CoreVoltage::V0_90 => 900,
        CoreVoltage::V0_95 => 950,
        CoreVoltage::V1_00 => 1000,
        CoreVoltage::V1_05 => 1050,
        CoreVoltage::V1_10 => 1100,
        CoreVoltage::V1_15 => 1150,
        CoreVoltage::V1_20 => 1200,
        CoreVoltage::V1_25 => 1250,
        CoreVoltage::V1_30 => 1300,
    })
}

/// Returns Demo only for the explicit demo feature; otherwise returns Vehicle
/// even when no qualified transport can publish live measurements.
pub(crate) const fn data_mode() -> samples::DataMode {
    if cfg!(feature = "demo") {
        samples::DataMode::Demo
    } else {
        samples::DataMode::Vehicle
    }
}

/// Logs `error` with retained HAL/JEDEC detail; debug-build rejection is an Info
/// volatile-settings notice. Does not retry, clear state, or mutate flash.
pub(crate) fn log_settings_error(error: settings::Error<drivers::settings_flash::Error>) {
    use dashboard_pico2::settings::Error as JournalError;

    use crate::drivers::settings_flash::Error;
    match error {
        JournalError::Storage(Error::Hardware(cause)) => log_fault!("Flash: {:?}", cause),
        JournalError::Storage(Error::Identity([manufacturer, family, capacity])) => {
            let id = u32::from_be_bytes([0, manufacturer, family, capacity]);
            log_fault!("Unknown flash: {:06x}", id);
        }
        JournalError::Storage(Error::DebugBuild) => log_info!("Debug settings: volatile"),
        JournalError::Readback
        | JournalError::Ambiguous
        | JournalError::Unsupported
        | JournalError::Exhausted
        | JournalError::Storage(
            Error::Context
            | Error::Configuration
            | Error::Mapping
            | Error::Unqualified
            | Error::Busy
            | Error::Range
            | Error::RamBuffer
            | Error::Permit,
        ) => log_fault!("Settings: {:?}", error),
    }
}
