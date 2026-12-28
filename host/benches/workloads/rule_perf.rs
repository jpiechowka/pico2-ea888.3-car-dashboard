//! Rule/peak/history/LED host workloads with full-cycle warning paging prechecks.
use core::hint::black_box;

use criterion::{BatchSize, Criterion};
use dashboard_host_validation::acquisition::AcquisitionModel;
use dashboard_host_validation::alarms::RuleIndex;
use dashboard_host_validation::view_config::{
    Channel,
    LedPatternKind,
    LedSettings,
    PeakSelection,
    Placement,
    Span,
    ValidatedConfig,
    View,
    WarningMode,
    default_config,
    default_widget,
    validate,
};
use dashboard_host_validation::view_state::WarningPager;

use crate::registration::{Fixture as _, Series, compare};

/// Returns 64 boost widgets with the first `warnings` rules enabled (values above 64 enable all).
/// `peaks` enables alternating min/max holds of 100..=6400 ms; fixture validation failures are reported.
///
/// # Errors
/// Reports invalid view names, widget capacity or configuration validation.
fn maximum(
    warnings: usize,
    peaks: bool,
) -> Result<ValidatedConfig, String> {
    let mut config = default_config();
    config.views.clear();
    config.widgets.clear();
    for view in 1..=8 {
        config
            .views
            .push(View {
                id: view,
                name: "View".try_into().checked()?,
                orientation: None,
            })
            .checked()?;
        for cell in 0..8 {
            let mut widget = default_widget(
                Channel::Boost,
                u16::from(view)
                    .strict_sub(1)
                    .strict_mul(8)
                    .strict_add(u16::from(cell))
                    .strict_add(1),
                view,
                Placement {
                    column: cell & 3,
                    row: cell >> 2,
                    span: Span::OneByOne,
                },
            );
            widget.warning.enabled = config.widgets.len() < warnings;
            if peaks {
                widget.advanced.peak_mode = if cell.is_multiple_of(2) {
                    PeakSelection::Maximum
                } else {
                    PeakSelection::Minimum
                };
                widget.advanced.peak_hold_ms = u16::try_from(config.widgets.len())
                    .checked()?
                    .strict_add(1)
                    .strict_mul(100);
            }
            config.widgets.push(widget).checked()?;
        }
    }
    validate(config).checked()
}

/// Returns success after registering rule ingestion, snapshot, paging, peak, history gap and breathing LED
/// workloads in `suite`.
///
/// Verifies all 64 rules qualify before timing snapshot/page paths; host timings establish no device performance.
///
/// # Errors
/// Reports a failed configuration, input conversion or bounded fixture setup before registration can finish.
pub(super) fn benchmarks(suite: &mut Series<'_, Criterion>) -> Result<(), String> {
    use dashboard_host_validation::status_led::{LedController, PresentedScene};
    complete_paging(suite)?;
    let mut settings = LedSettings::default();
    settings.normal.kind = LedPatternKind::Breathe;
    let mut led = LedController::new();
    let mut led_time = 0_u64;
    suite.bench_function("led/breathe_rgb_duty", |bencher| {
        bencher.iter(|| {
            led_time = led_time.saturating_add(17);
            black_box(led.update(
                black_box(&settings),
                black_box(PresentedScene::EMPTY),
                true,
                black_box(led_time),
                false,
            ))
        });
    });
    for (warnings, peaks) in [(0, false), (8, false), (64, false), (0, true)] {
        let config = maximum(warnings, peaks)?;
        let mut model = AcquisitionModel::demo_configured(&config);
        let mut at = 0_u64;
        suite.bench_function(
            format!(
                "advanced/{warnings}_warnings_{}_peaks_ingest",
                if peaks { 64_i32 } else { 0_i32 }
            ),
            |bencher| {
                bencher.iter(|| {
                    at = at.strict_add(250);
                    black_box(model.ingest_batch(black_box([10., 90., 95., 80., 30., 700., 13.8, 1.]), at))
                });
            },
        );
    }
    history_gap(suite);
    let config = maximum(64, false)?;
    let values = [10., 90., 95., 80., 30., 700., 13.8, 1.];
    let ready = || seeded(&config, values);
    let model = ready();
    let snapshot = model.snapshot();
    for i in 0..64 {
        if !(snapshot.rule_active_at(RuleIndex::new(i).checked()?, 1000)) {
            return Err("rule inactive at one second".to_owned());
        }
    }
    suite.bench_function("rules/64_ingest_eight_channels", |bencher| {
        bencher.iter_batched_ref(
            ready,
            |engine| black_box(engine.ingest_batch(black_box(values), black_box(1250))),
            BatchSize::PerIteration,
        );
    });
    suite.bench_function("rules/64_snapshot_copy", |bencher| {
        bencher.iter(|| black_box(black_box(&model).snapshot()));
    });
    let mut pager = WarningPager::new();
    if pager.select(&config, &snapshot, 1, 1000, true).is_none() {
        return Err("warning page missing".to_owned());
    }
    suite.bench_function("rules/64_warning_page", |bencher| {
        bencher.iter(|| black_box(pager.select(black_box(&config), black_box(&snapshot), 1, black_box(1000), true)));
    });
    Ok(())
}

// Snapshot creation stays outside the timed pager cycle. Each snapshot is fresh
// at its page deadline; the preflight proves every global rule is reached once.
/// Returns success after registering complete 64-rule rotations for both page modes in `suite` with
/// prebuilt fresh snapshots.
///
/// Reports any repeated or omitted rule in the preflight cycle; snapshot acquisition stays outside timing.
///
/// # Errors
/// A rejected configuration or absent page prevents the complete rotation.
fn complete_paging(suite: &mut Series<'_, Criterion>) -> Result<(), String> {
    for mode in [WarningMode::CycleOne, WarningMode::ListThree] {
        let mut raw = maximum(64, false)?.config().clone();
        raw.warnings.mode = mode;
        raw.warnings.page_ms = 500;
        let config = validate(raw).checked()?;
        let mut model = AcquisitionModel::demo_configured(&config);
        let values = [10., 90., 95., 80., 30., 700., 13.8, 1.];
        for now in [0, 250, 500, 750] {
            if !(model.ingest_batch(values, now)) {
                return Err("page sample rejected".to_owned());
            }
        }
        let count = if mode == WarningMode::CycleOne { 64 } else { 22 };
        let snapshots: Vec<_> = (0_u64..count)
            .map(|index| {
                let now = 1000_u64.strict_add(index.strict_mul(500));
                if !model.ingest_batch(values, now) {
                    return Err(format!("page sample rejected at {now}"));
                }
                Ok((now, model.snapshot()))
            })
            .collect::<Result<_, String>>()?;
        let mut preflight = WarningPager::new();
        let mut seen = 0_u64;
        for entry in &snapshots {
            let page = preflight.select(&config, &entry.1, 1, entry.0, true).checked()?;
            compare(&(seen & page.rules()), &(0), "no repeated rule")?;
            seen |= page.rules();
        }
        compare(&(seen), &(u64::MAX), "all rules observed")?;
        suite.bench_function(format!("advanced/all64_warning_cycle_{mode:?}"), |bencher| {
            bencher.iter_batched_ref(
                WarningPager::new,
                |pager| {
                    snapshots
                        .iter()
                        .filter_map(|entry| {
                            black_box(pager.select(black_box(&config), black_box(&entry.1), 1, entry.0, true))
                        })
                        .count()
                },
                BatchSize::PerIteration,
            );
        });
    }
    Ok(())
}

/// Register a full-day sample gap in `suite` with fresh state outside each measured iteration.
///
/// # Panics
/// The seed measurement must be accepted at time zero.
fn history_gap(suite: &mut Series<'_, Criterion>) {
    use dashboard_host_validation::sensor_state::SensorState;
    suite.bench_function("advanced/history_one_day_gap", |bencher| {
        bencher.iter_batched_ref(
            || {
                let mut state = SensorState::new();
                assert!(state.update_at(90., false, 0), "seed sensor history");
                state
            },
            |state| black_box(state.update_at(91., false, 86_400_000)),
            BatchSize::PerIteration,
        );
    });
}

/// Return the demo model borrowing `config` after ingesting `values` five times at 250 ms intervals outside
/// timing.
///
/// # Panics
/// Failure to ingest the fixture values invalidates the benchmark.
fn seeded(
    config: &ValidatedConfig,
    values: [f32; 8],
) -> Box<AcquisitionModel<&ValidatedConfig>> {
    let mut model = Box::new(AcquisitionModel::demo_configured(config));
    for at in [0, 250, 500, 750, 1000] {
        assert!(model.ingest_batch(values, at), "seed rule measurements");
    }
    model
}
