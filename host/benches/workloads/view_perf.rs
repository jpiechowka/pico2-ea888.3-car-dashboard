//! Configured full/retained renderer workloads with geometry, smoothing and graph-history variants.
use core::hint::black_box;
use core::mem::take;
use core::time::Duration;

use criterion::{BatchSize, Criterion};
use dashboard_host_validation::acquisition::{AcquisitionModel, DashboardSnapshot};
use dashboard_host_validation::configured_scene::Layout;
use dashboard_host_validation::dashboard::{DashboardCache, DashboardScene};
use dashboard_host_validation::display::St7789Renderer;
use dashboard_host_validation::presentation::PresentationState;
use dashboard_host_validation::render::FpsMode;
use dashboard_host_validation::vehicle_status::VehicleStatus;
use dashboard_host_validation::view_config::{
    Band,
    Channel,
    Color,
    GaugeKind,
    Geometry,
    Orientation,
    PeakSelection,
    Placement,
    Span,
    ValidatedConfig,
    default_config,
    default_widget,
    validate,
};
use dashboard_host_validation::{AlignedFrame, colors};

use crate::registration::{Fixture as _, Series, compare};

/// Returns success after registering all gauge styles, default and wide layouts, advanced updates and
/// geometry workloads in `suite`.
///
/// Validates fixture configs and both retained buffers before measuring; reports invalid fixtures or pixel mismatches.
///
/// # Errors
/// Reports a failed configuration, input conversion or bounded fixture setup before registration can finish.
pub(super) fn benchmarks(suite: &mut Series<'_, Criterion>) -> Result<(), String> {
    orientation(suite)?;
    advanced(suite)?;
    graph_retention(suite)?;
    for kind in GaugeKind::ALL {
        for wide in [false, true] {
            let config = gauge_config(kind, wide)?;
            let mut model = gauge_history(&config)?;
            let snapshot = model.snapshot();
            let scene = gauge_scene(&config, &snapshot);
            let (mut frames, mut cache) = gauge_frames(&scene)?;
            let base = if wide { "wide" } else { "default" };
            let name = if kind.is_numeric() {
                base.to_owned()
            } else {
                format!("{kind:?}_{base}")
            };
            let mut presentation = PresentationState::new();
            suite.bench_function(format!("views/{name}_full"), |bencher| {
                bencher.iter(|| {
                    let readings = presentation.prepare(&config, black_box(&snapshot), 1, 118_000, false);
                    let prepared_scene = DashboardScene {
                        readings: Some(&readings),
                        ..scene
                    };
                    black_box(&prepared_scene).draw_full(&mut St7789Renderer::new(&mut frames[0].0));
                    black_box(&frames[0].0).as_ptr()
                });
            });
            let mut stationary_slot = 0;
            suite.bench_function(format!("views/{name}_retained_stationary"), |bencher| {
                bencher.iter(|| {
                    stationary_slot ^= 1;
                    let readings = presentation.prepare(&config, black_box(&snapshot), 1, 118_000, false);
                    let prepared_scene = DashboardScene {
                        readings: Some(&readings),
                        ..scene
                    };
                    let redraw = black_box(cache.draw(
                        &mut St7789Renderer::new(if stationary_slot == 0 {
                            &mut frames[0].0
                        } else {
                            &mut frames[1].0
                        }),
                        stationary_slot,
                        black_box(&prepared_scene),
                    ));
                    (
                        redraw,
                        black_box(if stationary_slot == 0 {
                            &frames[0].0
                        } else {
                            &frames[1].0
                        })
                        .as_ptr(),
                    )
                });
            });

            if !kind.is_numeric() {
                if !(model.ingest_batch([1.81, 88., 96., 83., 39., 801., 13.7, 0.91], 118_001)) {
                    return Err("scene sample rejected".to_owned());
                }
                let changed_snapshot = model.snapshot();
                let changed = DashboardScene {
                    readings: None,
                    measurements: &changed_snapshot,
                    now_ms: 118_001,
                    ..scene
                };
                // Steady changed input alternates on every use of each physical buffer.
                let mut iteration = 0_usize;
                suite.bench_function(format!("views/{name}_retained_moving"), |bencher| {
                    bencher.iter(|| {
                        let slot = iteration & 1;
                        let next = if iteration & 2 == 0 { &scene } else { &changed };
                        iteration = iteration.wrapping_add(1);
                        let readings =
                            presentation.prepare(&config, black_box(next.measurements), 1, next.now_ms, false);
                        let prepared_next = DashboardScene {
                            readings: Some(&readings),
                            ..*next
                        };
                        let redraw = black_box(cache.draw(
                            &mut St7789Renderer::new(if slot == 0 { &mut frames[0].0 } else { &mut frames[1].0 }),
                            slot,
                            black_box(&prepared_next),
                        ));
                        (
                            redraw,
                            black_box(if slot == 0 { &frames[0].0 } else { &frames[1].0 }).as_ptr(),
                        )
                    });
                });
            }
        }
    }
    Ok(())
}

// The complete timed path prepares eight filters once, uses the same readings
// for keys and drawing, then computes physical-buffer damage. Setup is excluded.
/// Returns success after registering smoothed, banded updates for eight gauges in `suite`, including
/// prepared readings, both draws and damage planning.
///
/// Moving/subpixel prechecks require all gauges to change or no visible change respectively; setup is untimed.
///
/// # Errors
/// An invalid configuration or out-of-range widget placement prevents registration.
fn advanced(suite: &mut Series<'_, Criterion>) -> Result<(), String> {
    use dashboard_host_validation::display::damage::DamagePlan;
    for (kind, moving) in [GaugeKind::Circular, GaugeKind::Horizontal]
        .into_iter()
        .flat_map(|kind| [false, true].map(|moving| (kind, moving)))
    {
        let config = advanced_config(kind)?;
        let initial = [1., 80., 90., 75., 30., 700., 13.8, 0.9];
        let mut model = AcquisitionModel::demo_configured(&config);
        if !(model.ingest_batch(initial, 0)) {
            return Err("scene sample rejected".to_owned());
        }
        let before = model.snapshot();
        if !(model.ingest_batch(
            initial.map(|value| if moving { value * 1.5 } else { value + 0.001 }),
            100,
        )) {
            return Err("scene sample rejected".to_owned());
        }
        let after = model.snapshot();
        let make_scene = |snapshot, now_ms| {
            DashboardScene {
                readings: None,
                layout: Layout::new(&config, 1, false),
                measurements: snapshot,
                now_ms,
                status: VehicleStatus::Demo,
                blink_on: false,
                boost_psi: false,
                fps_mode: FpsMode::Off,
                fps_instant: 0.,
                fps_average: 0.,
                backgrounds: [colors::BLACK; 8],
                overlay: None,
            }
        };
        let ready = || warm_filters(&config, &before, &make_scene(&before, 0));
        let mut checked = ready();
        let verified_readings = checked.0.prepare(&config, &after, 1, 100, false);
        let verified_scene = DashboardScene {
            readings: Some(&verified_readings),
            ..make_scene(&after, 100)
        };
        let mut full = AlignedFrame::boxed();
        verified_scene.draw_full(&mut St7789Renderer::new(&mut full.0));
        compare(
            &(full.0 == checked.2[0].0),
            &(!moving),
            "fixture must distinguish visible motion",
        )?;
        for (slot, frame) in checked.2.iter_mut().enumerate() {
            let redraw = checked
                .1
                .draw(&mut St7789Renderer::new(&mut frame.0), slot, &verified_scene);
            if moving {
                compare(&(redraw.cells), &(255), "all eight gauges must move")?;
            }
            compare(&(frame.0), &(full.0), "retained orientation matches full pixels")?;
        }
        let [baseline, _] = ready().2;
        let suffix = if moving { "moving" } else { "subpixel" };
        suite.bench_function(
            format!("advanced/{kind:?}_eight_smoothed_three_bands_{suffix}"),
            |bencher| {
                bencher.iter_batched_ref(
                    ready,
                    |prepared| {
                        let (state, cache, frames) = (&mut prepared.0, &mut prepared.1, &mut prepared.2);
                        let readings = state.prepare(&config, black_box(&after), 1, 100, false);
                        let scene = DashboardScene {
                            readings: Some(&readings),
                            ..make_scene(&after, 100)
                        };
                        let mut touched = 0;
                        for (slot, frame) in frames.iter_mut().enumerate() {
                            touched |=
                                black_box(cache.draw(&mut St7789Renderer::new(&mut frame.0), slot, &scene)).cells;
                        }
                        (
                            touched,
                            black_box(DamagePlan::between(
                                if moving { &baseline.0 } else { &frames[0].0 },
                                &frames[1].0,
                            )),
                        )
                    },
                    BatchSize::PerIteration,
                );
            },
        );
    }
    Ok(())
}

/// Returns success after registering retained and rebuilt graph previews in `suite`. Only the rebuilt case
/// replays input.
///
/// Both paths prepare appearance and alternate physical buffers using the same 118-second fixture time.
///
/// # Errors
/// An invalid configuration or out-of-range widget placement prevents registration.
fn graph_retention(suite: &mut Series<'_, Criterion>) -> Result<(), String> {
    let config = validate(default_config()).checked()?;
    let reconstruct = || graph_snapshot(&config);
    let snapshot = reconstruct();
    let mut frames = [AlignedFrame::boxed(), AlignedFrame::boxed()];
    let mut cache = DashboardCache::new();
    let mut state = PresentationState::new();
    let mut slot = 0;
    for rebuilt in [false, true] {
        suite.bench_function(
            if rebuilt {
                "advanced/graph_reconstructed_preview"
            } else {
                "advanced/graph_retained_static"
            },
            |bencher| {
                bencher.iter(|| {
                    let rebuilt_snapshot;
                    let chosen_snapshot = if rebuilt {
                        rebuilt_snapshot = reconstruct();
                        &rebuilt_snapshot
                    } else {
                        &snapshot
                    };
                    let readings = state.prepare_appearance(&config, black_box(chosen_snapshot), 1, 118_000, false);
                    let scene = DashboardScene {
                        readings: Some(&readings),
                        layout: Layout::new(&config, 1, false),
                        measurements: chosen_snapshot,
                        now_ms: 118_000,
                        status: VehicleStatus::Demo,
                        blink_on: false,
                        boost_psi: false,
                        fps_mode: FpsMode::Off,
                        fps_instant: 0.,
                        fps_average: 0.,
                        backgrounds: [colors::BLACK; 8],
                        overlay: None,
                    };
                    slot ^= 1;
                    let redraw = black_box(cache.draw(
                        &mut St7789Renderer::new(if slot == 0 { &mut frames[0].0 } else { &mut frames[1].0 }),
                        slot,
                        &scene,
                    ));
                    (
                        redraw,
                        black_box(if slot == 0 { &frames[0].0 } else { &frames[1].0 }).as_ptr(),
                    )
                });
            },
        );
    }
    Ok(())
}

/// Returns success after registering full, idle and one-cell draws in both geometries with a 30-sample
/// group in `suite`.
///
/// Uses one-second warmup and two-second measurement periods; displayed FPS is a fixed synthetic scene input.
///
/// # Errors
/// An invalid configuration or out-of-range widget placement prevents registration.
fn orientation(suite: &mut Series<'_, Criterion>) -> Result<(), String> {
    let (runner, names) = suite.parts();
    let mut live = runner.map(|criterion| criterion.benchmark_group("orientation"));
    let mut group = Series::new(live.as_mut());
    group.configure(|settings| settings.sample_size(30));
    group.configure(|settings| settings.warm_up_time(Duration::from_secs(1)));
    group.configure(|settings| settings.measurement_time(Duration::from_secs(2)));
    for geometry in Geometry::ALL {
        let mut raw = default_config();
        raw.orientation = if geometry == Geometry::Portrait {
            Orientation::Portrait
        } else {
            Orientation::Landscape
        };
        for (index, widget) in raw.widgets.iter_mut().enumerate() {
            let ordinal = u8::try_from(index).checked()?;
            widget.placement.column = ordinal.checked_rem(geometry.columns()).checked()?;
            widget.placement.row = ordinal.checked_div(geometry.columns()).checked()?;
            widget.display.graph = true;
            widget.display.average = true;
            widget.display.extrema = true;
            widget.display.trend = true.into();
        }
        let config = validate(raw).checked()?;
        let mut model = AcquisitionModel::demo_configured(&config);
        for n in 0_u64..60 {
            if !(model.ingest_batch(
                [
                    1. + f32::from(n.to_le_bytes()[0] & 7) / 10.,
                    90.,
                    95.,
                    80.,
                    30.,
                    700.,
                    13.8,
                    1.,
                ],
                n.strict_mul(2000),
            )) {
                return Err("scene sample rejected".to_owned());
            }
        }
        let snapshot = model.snapshot();
        let scene = DashboardScene {
            readings: None,
            layout: Layout::new(&config, 1, false),
            measurements: &snapshot,
            now_ms: 118_000,
            status: VehicleStatus::Demo,
            blink_on: false,
            boost_psi: false,
            fps_mode: FpsMode::Combined,
            fps_instant: 60.,
            fps_average: 60.,
            backgrounds: [colors::BLACK; 8],
            overlay: None,
        };
        let mut frame = AlignedFrame::boxed();
        let mut cache = DashboardCache::new();
        group.bench_function(format!("{geometry:?}/full"), |bencher| {
            bencher.iter(|| {
                scene.draw_full(&mut St7789Renderer::with_geometry(&mut frame.0, geometry));
                black_box(&frame.0).as_ptr()
            });
        });
        if !(cache
            .draw(&mut St7789Renderer::with_geometry(&mut frame.0, geometry), 0, &scene)
            .clear)
        {
            return Err("initial render did not initialize the frame".to_owned());
        }
        group.bench_function(format!("{geometry:?}/retained_idle"), |bencher| {
            bencher
                .iter(|| black_box(cache.draw(&mut St7789Renderer::with_geometry(&mut frame.0, geometry), 0, &scene)));
        });
        group.bench_function(format!("{geometry:?}/one_cell"), |bencher| {
            bencher.iter(|| {
                scene.draw_cell(&mut St7789Renderer::with_geometry(&mut frame.0, geometry), 7);
                black_box(&frame.0).as_ptr()
            });
        });
    }
    let entries = take(group.parts().1);
    drop(group);
    names.extend(entries.into_iter().map(|name| format!("orientation/{name}")));
    if let Some(owner) = live.take() {
        owner.finish();
    }
    drop(live);
    Ok(())
}

/// Returns a validated layout using gauge `kind` for two large widgets when `wide` is true or eight default
/// widgets otherwise.
///
/// # Errors
/// Invalid widget placement, bands or failed validation prevent the workload.
fn gauge_config(
    kind: GaugeKind,
    wide: bool,
) -> Result<ValidatedConfig, String> {
    let mut draft = default_config();
    if wide {
        draft.widgets.clear();
        for (slot, channel) in [Channel::Lambda, Channel::Egt].into_iter().enumerate() {
            let mut widget = default_widget(
                channel,
                u16::try_from(slot).checked()?.strict_add(1),
                1,
                Placement {
                    column: u8::try_from(slot).checked()?.strict_mul(2),
                    row: 0,
                    span: Span::TwoByTwo,
                },
            );
            widget.display.average = true;
            widget.display.extrema = true;
            draft.widgets.push(widget).checked()?;
        }
    }
    for widget in &mut draft.widgets {
        widget.gauge.kind = kind;
        widget.gauge.expand = !kind.is_numeric();
    }
    validate(draft).checked()
}

/// Returns a validated layout of eight fixed-range gauges of `kind` with five-second smoothing and three
/// adjacent color bands.
///
/// # Errors
/// Invalid widget placement, bands or failed validation prevent the workload.
fn advanced_config(kind: GaugeKind) -> Result<ValidatedConfig, String> {
    let mut raw = default_config();
    for w in &mut raw.widgets {
        w.gauge.kind = kind;
        w.gauge.expand = false;
        w.display.decimals = 0;
        w.display.extrema = false;
        w.display.average = false;
        w.display.graph = false;
        w.display.trend = false.into();
        w.advanced.smoothing_ms = 5000;
        w.advanced.peak_mode = PeakSelection::Off;
        let (lo, hi) = (w.gauge.min, w.gauge.max);
        let one = lo + (hi - lo) / 3.;
        let two = lo + (hi - lo) * 2. / 3.;
        w.advanced
            .set_bands(&[
                Band::new(lo, one, Color(0x07E0), "LOW").checked()?,
                Band::new(one, two, Color(0x07FF), "MID").checked()?,
                Band::new(two, hi, Color(0xF81F), "HIGH").checked()?,
            ])
            .checked()?;
    }
    validate(raw).checked()
}

/// Returns the demo model borrowing `config` after sixty samples two seconds apart.
///
/// # Errors
/// Reports a rejected sample before a scene is built.
fn gauge_history(config: &ValidatedConfig) -> Result<AcquisitionModel<&ValidatedConfig>, String> {
    let mut model = AcquisitionModel::demo_configured(config);
    for n in 0_u64..60 {
        let wave = f32::from(n.to_le_bytes()[0] & 7);
        if !(model.ingest_batch(
            [
                1.0 + wave / 10.0,
                80.0 + wave,
                90.0,
                75.0,
                30.0,
                wave.mul_add(10.0, 700.0),
                13.8,
                0.8,
            ],
            n.strict_mul(2000),
        )) {
            return Err("scene sample rejected".to_owned());
        }
    }
    Ok(model)
}

/// Returns two warmed buffers and their cache after comparing each initial repaint of `scene` with a full
/// render.
///
/// # Errors
/// A missing clear or any pixel mismatch prevents registration.
fn gauge_frames(scene: &DashboardScene<'_>) -> Result<([Box<AlignedFrame>; 2], DashboardCache), String> {
    let mut reference = AlignedFrame::boxed();
    let mut frames = [AlignedFrame::boxed(), AlignedFrame::boxed()];
    let mut cache = DashboardCache::new();
    scene.draw_full(&mut St7789Renderer::new(&mut reference.0));
    for (slot, frame) in frames.iter_mut().enumerate() {
        if !(cache.draw(&mut St7789Renderer::new(&mut frame.0), slot, scene).clear) {
            return Err("initial render did not initialize the frame".to_owned());
        }
        compare(&(frame.0), &(reference.0), "full and retained pixels agree")?;
    }
    Ok((frames, cache))
}

/// Returns the graph snapshot after replaying sixty samples two seconds apart with `config`.
///
/// # Panics
/// The demo model must accept every graph sample.
fn graph_snapshot(config: &ValidatedConfig) -> DashboardSnapshot {
    let mut model = AcquisitionModel::demo_configured(config);
    for n in 0_u64..60 {
        assert!(
            model.ingest_batch([1., 80., 90., 75., 30., 700., 13.8, 0.9], n.strict_mul(2000)),
            "graph sample accepted"
        );
    }
    model.snapshot()
}

/// Returns smoothing state, cache and two rendered buffers. Prepare `before` with `config` for view one at
/// zero milliseconds and apply the readings to `initial`.
///
/// # Panics
/// The first update must clear both physical buffers.
fn warm_filters(
    config: &ValidatedConfig,
    before: &DashboardSnapshot,
    initial: &DashboardScene<'_>,
) -> (PresentationState, DashboardCache, [Box<AlignedFrame>; 2]) {
    let mut state = PresentationState::new();
    let readings = state.prepare(config, before, 1, 0, false);
    let scene = DashboardScene {
        readings: Some(&readings),
        ..*initial
    };
    let mut frames = [AlignedFrame::boxed(), AlignedFrame::boxed()];
    let mut cache = DashboardCache::new();
    for (slot, frame) in frames.iter_mut().enumerate() {
        assert!(
            cache.draw(&mut St7789Renderer::new(&mut frame.0), slot, &scene).clear,
            "first render initializes the frame"
        );
    }
    (state, cache, frames)
}

/// Returns view one of `config` showing `snapshot` at 118 seconds with FPS hidden and black backgrounds.
fn gauge_scene<'source>(
    config: &'source ValidatedConfig,
    snapshot: &'source DashboardSnapshot,
) -> DashboardScene<'source> {
    DashboardScene {
        readings: None,
        layout: Layout::new(config, 1, false),
        measurements: snapshot,
        now_ms: 118_000,
        status: VehicleStatus::Demo,
        blink_on: false,
        boost_psi: false,
        fps_mode: FpsMode::Off,
        fps_instant: 0.0,
        fps_average: 0.0,
        backgrounds: [colors::BLACK; 8],
        overlay: None,
    }
}
