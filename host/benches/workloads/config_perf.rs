//! Default/maximal bounded configuration admission and codec workloads, including late semantic fallback.
use core::hint::black_box;
use std::env::var_os;
use std::fs::write;

use criterion::{BatchSize, Criterion};
use dashboard_config::{
    Applicability,
    Band,
    Blend,
    Channel,
    Color,
    Config,
    ConfigError,
    ConfigSlot,
    ControlAction,
    Fuel,
    GaugeKind,
    GraphRange,
    HEADER_BYTES,
    LedPatternKind,
    LimitMode,
    MAX_FILE_BYTES,
    PeakSelection,
    Poll,
    Priority,
    ReferenceMode,
    Route,
    View,
    decode,
    default_config,
    encode,
    validate,
};

use crate::batch::batched;
use crate::registration::{Fixture as _, Series, compare, measured};

/// Returns an unvalidated 64-widget/eight-view fixture with maximum-length text and varied advanced settings.
///
/// Uses explicit illustrative E5 fuel and fixed physical routes; bounded fixture failures return diagnostics.
///
/// # Errors
/// Reports a rejected widget, label, band, identifier or warning limit.
fn maximum() -> Result<Config, String> {
    let mut config = default_config();
    let widgets = config.widgets.clone();
    config.views.first_mut().checked()?.name = "12345678901234".try_into().checked()?;
    for view in 2..=8 {
        config
            .views
            .push(View {
                id: view,
                name: "12345678901234".try_into().checked()?,
                orientation: None,
            })
            .checked()?;
        for (slot, template) in widgets.iter().enumerate() {
            let mut widget = template.clone();
            widget.view = view;
            widget.id = u16::from(view)
                .strict_sub(1)
                .strict_mul(8)
                .strict_add(u16::try_from(slot).checked()?)
                .strict_add(1);
            config.widgets.push(widget).checked()?;
        }
    }
    config.history_seconds = [900, 840, 780, 720, 660, 600, 540, 480];
    config.controls.screens[0].buttons[0].tap = ControlAction::AcknowledgeWarnings;
    config.led.normal.kind = LedPatternKind::Breathe;
    config.led.normal.period_ms = 9876;
    config.led.normal.on_percent = 87;
    config.led.warning.kind = LedPatternKind::Blink;
    config.led.warning.period_ms = 7654;
    config.led.warning.on_percent = 23;
    config.led.sync_warning_blink = false;
    config.led.during_feedback = true;
    config.led.on_debug = true.into();
    config.led.on_logs = true.into();
    config.led.backlight_off = true;
    configure_widgets(&mut config)?;
    for source in &mut config.sources {
        source.route = Route::Physical11 {
            request: 0x7E0,
            response: 0x7E8,
        };
        source.poll = Poll::EveryMs(10_000);
    }
    config.fuel = Fuel::ethanol_blend(Blend {
        percent: 5.0,
        ..Blend::illustrative()
    });
    Ok(config)
}

/// Returns success after registering default and maximal configuration validation, codec, boot-slot
/// fallback and rejection workloads in `suite`.
///
/// Verifies roundtrip/error classes first; optional `TASK11_MAX_EAV` writes the maximal fixture and reports I/O
/// failures.
///
/// # Errors
/// Reports a failed configuration, input conversion or bounded fixture setup before registration can finish.
pub(super) fn benchmarks(suite: &mut Series<'_, Criterion>) -> Result<(), String> {
    for (name, boxed) in [
        ("default", Box::new(default_config())),
        ("maximum", Box::new(maximum()?)),
    ] {
        let config = *boxed;
        let valid = validate(config.clone()).checked()?;
        let mut scratch = [0; MAX_FILE_BYTES];
        let bytes = encode(&valid, &mut scratch).checked()?.to_vec();
        compare(&(decode(&bytes).checked()?), &(valid), "configuration round trip")?;
        if bytes.len() >= MAX_FILE_BYTES {
            return Err("encoded fixture exceeds its slot budget".to_owned());
        }
        let mut slot = Box::new(ConfigSlot::new());
        compare(
            &(slot.load_at_boot(&bytes).config),
            &(valid),
            "boot reads canonical configuration",
        )?;
        suite.bench_function(format!("config/{name}_slot_decode"), |bencher| {
            bencher.iter(|| black_box(slot.load_at_boot(black_box(&bytes))).fault);
        });
        // Reseal an unterminated final varint so fallback follows a late
        // bounded decode failure rather than CRC rejection.
        let mut late = bytes.clone();
        *late.last_mut().checked()? = 0xFF;
        let crc = crc32(
            late.get(..8)
                .checked()?
                .iter()
                .chain(late.get(HEADER_BYTES..).checked()?.iter())
                .copied(),
        );
        late.get_mut(8..12).checked()?.copy_from_slice(&crc.to_le_bytes());
        compare(
            &(slot.load_at_boot(&late).config),
            &(validate(default_config()).checked()?),
            "late error restores defaults",
        )?;
        compare(
            &(slot.load_at_boot(&late).fault),
            &(Some(ConfigError::Payload)),
            "late malformed payload classified",
        )?;
        suite.bench_function(format!("config/{name}_slot_late_fallback"), |bencher| {
            bencher.iter(|| black_box(slot.load_at_boot(black_box(&late))).fault);
        });
        if name == "maximum"
            && suite.parts().0.is_some()
            && let Some(path) = var_os("TASK11_MAX_EAV")
        {
            write(path, &bytes).checked()?;
        }
        suite.bench_function(format!("config/{name}_validate"), |bencher| {
            bencher.iter_batched(
                || config.clone(),
                |input| batched(|| Ok(black_box(validate(black_box(input)).checked()?))),
                BatchSize::SmallInput,
            );
        });
        suite.bench_function(format!("config/{name}_decode"), |bencher| {
            bencher.iter(|| measured(|| Ok(black_box(decode(black_box(&bytes)).checked()?))));
        });
        suite.bench_function(format!("config/{name}_encode"), |bencher| {
            bencher.iter(|| measured(|| Ok(black_box(encode(black_box(&valid), &mut scratch).checked()?).len())));
        });
        let mut corrupt = bytes;
        *corrupt.last_mut().checked()? ^= 1;
        compare(
            &(decode(&corrupt)),
            &(Err(ConfigError::Checksum)),
            "CRC failure classified",
        )?;
        suite.bench_function(format!("config/{name}_bad_crc"), |bencher| {
            bencher.iter(|| black_box(decode(black_box(&corrupt))));
        });
    }
    oversize(suite);
    Ok(())
}

/// Consumes `bytes` and returns reflected CRC32 with polynomial 0xEDB88320 and initial/final complements.
/// Used to reseal malformed payload fixtures so decoding reaches the intended semantic boundary.
fn crc32(bytes: impl Iterator<Item = u8>) -> u32 {
    let mut crc = !0_u32;
    for byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0_i32..8_i32 {
            crc = (crc >> 1_i32) ^ (0xEDB8_8320 & 0_u32.wrapping_sub(crc & 1));
        }
    }
    !crc
}

/// Returns success after filling the 64 widget copies in `config` with long labels, warning periods and
/// manual bands.
///
/// # Errors
/// Invalid text lengths, rule priorities, gauge selections or bands interrupt setup.
fn configure_widgets(config: &mut Config) -> Result<(), String> {
    for (index, widget) in config.widgets.iter_mut().enumerate() {
        let ordinal = u16::try_from(index).checked()?;
        widget.id = widget.id.strict_add(60_000);
        widget.label = "123456789012".try_into().checked()?;
        widget.warning.message = "12345678901234567890".try_into().checked()?;
        widget.warning.on_ms = 30_000;
        widget.warning.off_ms = 30_000;
        let (min, max) = widget.channel.domain();
        widget.display.graph_range = GraphRange::Fixed { min, max };
        widget.gauge.kind = *GaugeKind::ALL.get(index.rem_euclid(GaugeKind::ALL.len())).checked()?;
        widget.gauge.expand = true;
        let step = (max - min) / 8.;
        let offset = step * f32::from(ordinal) / 128.;
        widget.advanced.reference_mode = ReferenceMode::Manual;
        widget.advanced.reference = min + step + offset;
        widget.advanced.smoothing_ms = 5000_u16.strict_sub(ordinal);
        widget.advanced.peak_hold_ms = 60_000_u16.strict_sub(ordinal);
        widget.advanced.peak_mode = if index.is_multiple_of(2) {
            PeakSelection::Maximum
        } else {
            PeakSelection::Minimum
        };
        widget
            .advanced
            .set_bands(&[
                Band::new(min, min + step + offset, Color(0x07E0), "LOW").checked()?,
                Band::new(min + step + offset, max - step - offset, Color(0x07FF), "MID").checked()?,
                Band::new(max - step - offset, max, Color(0xF81F), "HIGH").checked()?,
            ])
            .checked()?;
        widget.warning.enabled = true;
        widget.warning.applicability = Applicability::VehicleAndDemo;
        widget.warning.on_ms = widget.warning.on_ms.strict_sub(ordinal);
        widget.warning.off_ms = widget.warning.off_ms.strict_sub(ordinal);
        widget.warning.advanced.priority = [Priority::Low, Priority::Normal, Priority::High, Priority::Critical]
            .get(index & 3)
            .copied()
            .checked()?;
        widget.warning.advanced.latch = index.is_multiple_of(2);
        widget.warning.advanced.snooze_s = 900_u16.strict_sub(ordinal);
        if widget.channel != Channel::Lambda.into() {
            let double_step = 2. * step;
            let outer_low = min + step;
            let inner_low = min + double_step;
            let inner_high = max - double_step;
            let outer_high = max - step;
            if index.is_multiple_of(2) {
                widget.warning.mode = LimitMode::OutsideWindow;
                widget.warning.trigger = outer_low;
                widget.warning.clear = inner_low;
                widget.warning.advanced.clear_high = inner_high;
                widget.warning.advanced.trigger_high = outer_high;
            } else {
                widget.warning.mode = LimitMode::InsideWindow;
                widget.warning.clear = outer_low;
                widget.warning.trigger = inner_low;
                widget.warning.advanced.trigger_high = inner_high;
                widget.warning.advanced.clear_high = outer_high;
            }
        }
    }
    Ok(())
}

/// Register oversized input in `suite` and check the exact length error.
///
/// # Panics
/// The decoder must reject an over-limit file before parsing its bytes.
fn oversize(suite: &mut Series<'_, Criterion>) {
    suite.bench_function("config/oversize_reject", |bencher| {
        let bytes = vec![0; MAX_FILE_BYTES + 1];
        assert_eq!(decode(&bytes), Err(ConfigError::Length), "oversize classified");
        bencher.iter(|| black_box(decode(black_box(&bytes))));
    });
}
