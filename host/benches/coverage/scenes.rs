//! Fixed retained-render transitions and damage plans with complete-pixel acceptance checks.
use core::hint::black_box;
use std::io::Write;

use criterion::{BatchSize, Criterion};
use dashboard_host_validation::acquisition::{AcquisitionModel, DashboardSnapshot};
use dashboard_host_validation::config::{COL_WIDTH, HEADER_HEIGHT, ROW_HEIGHT};
use dashboard_host_validation::dashboard::{DashboardCache, DashboardScene, Overlay, Redraw};
use dashboard_host_validation::display::damage::DamagePlan;
use dashboard_host_validation::display::{FrameBuffer, St7789Renderer};
use dashboard_host_validation::render::FpsMode;
use dashboard_host_validation::samples::{Quality, Quantity, Sample, SensorId, Source};
use dashboard_host_validation::vehicle_status::VehicleStatus;
use embedded_graphics::pixelcolor::Rgb565;
use embedded_graphics::prelude::RgbColor as _;

use crate::registration::{Fixture as _, Series, compare};

/// Immutable scene inputs shared by timed replay and full-render reference.
#[derive(Clone, Copy)]
struct Input {
    /// Coherent acquisition state with raw quality/history evidence.
    snapshot: DashboardSnapshot,
    /// Scene presentation time in boot-relative milliseconds.
    now: u64,
    /// Physical boost-unit toggle used by following-unit widgets.
    psi: bool,
    /// Optional button/warning overlay included in retained identity.
    overlay: Option<Overlay>,
    /// Synthetic instantaneous FPS fixture; None hides FPS.
    fps: Option<f32>,
}
impl Input {
    /// Returns a legacy-layout scene borrowing this snapshot with raw readings and black backgrounds.
    fn scene(&self) -> DashboardScene<'_> {
        DashboardScene {
            readings: None,
            layout: None,
            measurements: &self.snapshot,
            status: VehicleStatus::derive(false, None, &self.snapshot, self.now),
            now_ms: self.now,
            blink_on: false,
            boost_psi: self.psi,
            fps_mode: if self.fps.is_some() {
                FpsMode::Instant
            } else {
                FpsMode::Off
            },
            fps_instant: self.fps.unwrap_or(0.0),
            fps_average: 0.0,
            backgrounds: [Rgb565::BLACK; 8],
            overlay: self.overlay,
        }
    }

    /// Returns a newly allocated complete RGB565 rendering of this scene.
    fn full(&self) -> Box<FrameBuffer> {
        let mut frame = Box::new(FrameBuffer::new());
        self.scene().draw_full(&mut St7789Renderer::new(&mut frame));
        frame
    }
}

/// Named sequence with explicit initial cache warmth.
struct Case {
    /// Stable Criterion workload identity.
    label: &'static str,
    /// Optional prewarm scene before timed transitions.
    initial: Input,
    /// Ordered snapshots applied once per replay iteration.
    steps: Vec<Input>,
    /// True skips initial rendering to measure first-use cache work.
    cold: bool,
}
/// One retained framebuffer and its scene-cache state.
struct Raster {
    /// Reused landscape RGB565 storage.
    frame: Box<FrameBuffer>,
    /// Buffer-zero retained scene identity.
    cache: DashboardCache,
}
impl Raster {
    /// Returns black storage for `case`, with its initial scene cached unless the case requests a cold render.
    ///
    /// # Panics
    /// The initial render must clear a previously unused cache.
    fn new(case: &Case) -> Self {
        let mut raster = Self {
            frame: Box::new(FrameBuffer::new()),
            cache: DashboardCache::new(),
        };
        if !case.cold {
            assert!(raster.draw(&case.initial).clear, "cold buffer");
        }
        raster
    }

    /// Applies immutable `input` to buffer zero and returns the actual retained redraw plan.
    fn draw(
        &mut self,
        input: &Input,
    ) -> Redraw {
        self.cache
            .draw(&mut St7789Renderer::new(&mut self.frame), 0, black_box(&input.scene()))
    }

    /// Applies all `case` steps in order, retaining final pixels/cache and returning the union of repainted cell masks.
    fn run(
        &mut self,
        case: &Case,
    ) -> u8 {
        let mut touched = 0;
        for input in &case.steps {
            touched |= black_box(self.draw(black_box(input))).cells;
        }
        black_box((&self.frame, touched)).1
    }
}

/// Returns fixed cold/unit/text-width/quality transitions with verified sample admission and quality states.
/// Panics if fixture acquisition contracts drift.
///
/// # Errors
/// The vehicle acquisition model rejected a timestamped sample.
fn cases() -> Result<Vec<Case>, String> {
    let mut model = AcquisitionModel::demo();
    let values = [1.2001, 90.0, 99.0, 80.0, 30.0, 750.0, 13.8, 1.0];
    if !(model.ingest_batch(values, 1000)) {
        return Err("seed measurements rejected".to_owned());
    }
    let initial = Input {
        snapshot: model.snapshot(),
        now: 1000,
        psi: false,
        overlay: None,
        fps: None,
    };
    let mut result = vec![
        Case {
            label: "cold_cache_one_frame",
            initial,
            steps: vec![initial],
            cold: true,
        },
        Case {
            label: "unit_toggle_one_frame",
            initial,
            steps: vec![Input { psi: true, ..initial }],
            cold: false,
        },
    ];
    let mut same = values;
    same[0] = 1.2002;
    if !(model.ingest_batch(same, 1001)) {
        return Err("same rounded measurement rejected".to_owned());
    }
    result.push(Case {
        label: "same_rounded_text_one_frame",
        initial,
        steps: vec![Input {
            snapshot: model.snapshot(),
            now: 1001,
            ..initial
        }],
        cold: false,
    });
    let mut wider = same;
    wider[2] = 100.0;
    if !(model.ingest_batch(wider, 1002)) {
        return Err("wider measurement rejected".to_owned());
    }
    result.push(Case {
        label: "digit_width_one_frame",
        initial,
        steps: vec![Input {
            snapshot: model.snapshot(),
            now: 1002,
            ..initial
        }],
        cold: false,
    });

    result.push(quality_transition(&initial)?);
    Ok(result)
}

/// Workload label and the previous and current full framebuffers.
struct DamagePair(
    /// Stable benchmark identifier.
    &'static str,
    /// Previously completed pixels.
    Box<FrameBuffer>,
    /// Required pixels after replay.
    Box<FrameBuffer>,
);

/// Returns named previous/current pixel pairs for digits, dense/sparse changes and popup removal.
/// The sparse pair deliberately edits pixels; other pairs come from full shared-scene rendering.
///
/// # Errors
/// The digit transition or a required framebuffer byte is absent.
fn damage_cases() -> Result<Vec<DamagePair>, String> {
    let transitions = cases()?;
    let digit = transitions
        .iter()
        .find(|suite| suite.label == "digit_width_one_frame")
        .checked()?;
    let initial = digit.initial;
    let mut output = vec![
        DamagePair(
            "one_digit",
            Input {
                fps: Some(40.0),
                ..initial
            }
            .full(),
            Input {
                fps: Some(41.0),
                ..initial
            }
            .full(),
        ),
        DamagePair("digit_width", initial.full(), digit.steps.first().checked()?.full()),
    ];
    let mut model = AcquisitionModel::demo();
    if !(model.ingest_batch([1.8, 90.0, 99.0, 80.0, 40.0, 750.0, 13.8, 1.0], 1000)) {
        return Err("damage seed rejected".to_owned());
    }
    output.push(DamagePair(
        "disjoint_full_fallback",
        initial.full(),
        Input {
            snapshot: model.snapshot(),
            ..initial
        }
        .full(),
    ));
    let mut sparse = initial.full();
    // Two glyph-sized patches wholly inside separate cells/tiles. Keep this
    // planner-only pattern separate from the real scene that exceeds the
    // payload-start cap above.
    for (x0, y0) in [(16_usize, 48_usize), (272, 176)] {
        for y in y0..y0.strict_add(12) {
            for x in x0..x0.strict_add(8) {
                let at = y.strict_mul(320).strict_add(x).strict_mul(2);
                *sparse.get_mut(at).checked()? ^= 0xFF;
                *sparse.get_mut(at.strict_add(1)).checked()? ^= 0xFF;
            }
        }
    }
    output.push(DamagePair("disjoint_sparse_cells", initial.full(), sparse));
    output.push(DamagePair(
        "popup_removal",
        Input {
            overlay: Some(Overlay::Reset),
            ..initial
        }
        .full(),
        initial.full(),
    ));
    Ok(output)
}

/// Returns the damage plan from `previous` to `current` after replaying every payload range.
/// Checks exact reconstruction, payload counts and a nonempty change.
///
/// # Errors
/// A payload extends beyond the source or panel framebuffer.
fn verify_damage(
    previous: &FrameBuffer,
    current: &FrameBuffer,
) -> Result<DamagePlan, String> {
    let plan = DamagePlan::between(previous, current);
    let mut panel = Box::new(FrameBuffer::new());
    panel.copy_from_slice(&previous[..]);
    let mut bytes = 0_usize;
    let mut transfers = 0_usize;
    for region in plan.regions() {
        for range in region.payload_ranges() {
            bytes = bytes.strict_add(range.len());
            transfers = transfers.strict_add(1);
            panel
                .get_mut(range.clone())
                .checked()?
                .copy_from_slice(current.get(range).checked()?);
        }
    }
    if !(*panel == *current) {
        return Err("region replay must restore every panel pixel".to_owned());
    }
    compare(&(bytes), &(plan.bytes()), "payload byte count")?;
    compare(&(transfers), &(plan.transfer_count()), "payload range count")?;
    if plan.is_empty() {
        return Err("damage fixture did not change pixels".to_owned());
    }
    Ok(plan)
}

/// Asserts exact retained/full pixels, expected redraw categories and sparse/full damage work counts.
///
/// # Panics
/// Any mismatch in retained pixels, transfer counts or reconstructed damage fails the case.
pub(crate) fn verify() {
    let run = || -> Result<(), String> {
        for case in cases()? {
            let mut raster = Raster::new(&case);
            for input in &case.steps {
                let redraw = raster.draw(input);
                assert!(raster.frame == input.full(), "{} pixels", case.label);
                match case.label {
                    "same_rounded_text_one_frame" => assert_eq!(redraw.cells, 0, "unchanged text"),
                    "unit_toggle_one_frame" => assert_eq!(redraw.cells, 1, "changed unit redraw"),
                    "cold_cache_one_frame" => assert!(redraw.clear && redraw.cells == 255, "cold cache redraw"),
                    _ => assert_ne!(redraw.cells, 0, "changed cells"),
                }
            }
            let mut measured = Raster::new(&case);
            let touched = measured.run(&case);
            assert_eq!(
                touched == 0,
                case.label == "same_rounded_text_one_frame",
                "changed pixels"
            );
            assert_eq!(measured.frame, raster.frame, "timed and verified raster agree");
        }
        for DamagePair(label, previous, current) in damage_cases()? {
            let plan = verify_damage(&previous, &current)?;
            if label == "disjoint_sparse_cells" {
                assert_eq!(
                    (plan.bytes(), plan.regions().len(), plan.transfer_count()),
                    (1024, 2, 32),
                    "sparse plan counts"
                );
            }
            if label == "disjoint_full_fallback" {
                assert!(plan.is_full(), "full transfer fallback");
            }
        }
        Ok(())
    };
    assert_eq!(run(), Ok(()), "verify fixture");
}

/// Registers verified cell, scene-transition and damage workloads with `suite`, logging work counts to `report`.
///
/// Setup/prechecks run outside timed bodies; results are host timings, not panel transfer or scanout measurements.
///
/// # Panics
/// Registration stops if a redraw, payload count or exact reference comparison fails.
pub(super) fn benchmarks<Output>(
    suite: &mut Series<'_, Criterion>,
    report: &mut Output,
) where
    Output: Write,
{
    let mut run = || -> Result<(), String> {
        verify();
        let initial = cases()?.remove(0).initial;
        for (label, cell) in [("boost", 0), ("lambda", 1), ("battery", 2), ("temperature", 3)] {
            let mut frame = initial.full();
            let expected = initial.full();

            let width = usize::try_from(COL_WIDTH).checked()?;
            let height = usize::try_from(ROW_HEIGHT).checked()?;
            let x0 = (cell & 3_usize).strict_mul(width);
            let y0 = usize::try_from(HEADER_HEIGHT)
                .checked()?
                .strict_add((cell >> 2_usize).strict_mul(height));
            for y in y0.strict_add(1)..y0.strict_add(height).strict_sub(1) {
                for x in x0.strict_add(1)..x0.strict_add(width).strict_sub(1) {
                    let at = y.strict_mul(320).strict_add(x).strict_mul(2);
                    *frame.get_mut(at).checked()? ^= 0xFF;
                    *frame.get_mut(at.strict_add(1)).checked()? ^= 0xFF;
                }
            }
            assert!(
                frame != expected,
                "cell preflight must begin with wrong interior pixels"
            );
            initial.scene().draw_cell(&mut St7789Renderer::new(&mut frame), cell);
            assert_eq!(frame, expected, "measured cell matches reference");
            suite.bench_function(format!("cell_render/{label}"), |bencher| {
                bencher.iter(|| {
                    black_box(initial.scene()).draw_cell(&mut St7789Renderer::new(&mut frame), black_box(cell));
                    black_box(&frame).as_ptr()
                });
            });
        }
        for case in cases()? {
            let mut check = Raster::new(&case);
            for (i, input) in case.steps.iter().enumerate() {
                let changed = check.draw(input);
                writeln!(
                    report,
                    "WORK scene {} step={i}: dirty_cells={} clear={} header={}",
                    case.label,
                    changed.cells.count_ones(),
                    changed.clear,
                    changed.header
                )
                .checked()?;
            }
            suite.bench_function(format!("scene_transition/{}", case.label), |bencher| {
                bencher.iter_batched_ref(
                    || Raster::new(&case),
                    |raster| raster.run(black_box(&case)),
                    BatchSize::PerIteration,
                );
            });
        }
        for DamagePair(label, previous, current) in damage_cases()? {
            let plan = verify_damage(&previous, &current)?;
            writeln!(
                report,
                "WORK damage {label}: bytes={} regions={} transfers={}",
                plan.bytes(),
                plan.regions().len(),
                plan.transfer_count()
            )
            .checked()?;
            suite.bench_function(format!("damage/{label}_with_ranges"), |bencher| {
                bencher.iter(|| {
                    let measured_plan = DamagePlan::between(black_box(&previous), black_box(&current));
                    let mut total = 0_usize;
                    for region in measured_plan.regions() {
                        for range in region.payload_ranges() {
                            total = total.strict_add(black_box(range).len());
                        }
                    }
                    (total, black_box(measured_plan))
                });
            });
        }
        Ok(())
    };
    assert_eq!(run(), Ok(()), "benchmarks fixture");
}

/// Returns a case preserving the layout in `initial` as coolant moves through stale, invalid and recovered
/// states.
///
/// # Errors
/// A rejected sample or unexpected quality invalidates the transition.
fn quality_transition(initial: &Input) -> Result<Case, String> {
    let mut vehicle = AcquisitionModel::new();
    let sample = |at, sequence| {
        Sample {
            value: Quantity::CoolantC(95.0),
            received_at_ms: at,
            sequence,
            source: Source::Obd { ecu: 0x7E8, pid: 5 },
        }
    };
    vehicle.ingest_sample(sample(1000, 1), 1000).checked()?;
    let valid = Input {
        snapshot: vehicle.snapshot(),
        ..*initial
    };
    let stale_at = 1001_u64.strict_add(SensorId::Water.stale_after_ms());
    let stale = Input { now: stale_at, ..valid };
    if !(vehicle.mark_fault(SensorId::Water, Quality::InvalidPayload, stale_at.strict_add(1))) {
        return Err("stale reading rejected the fault transition".to_owned());
    }
    let invalid = Input {
        snapshot: vehicle.snapshot(),
        now: stale_at.strict_add(1),
        ..valid
    };
    vehicle
        .ingest_sample(sample(stale_at.strict_add(2), 2), stale_at.strict_add(2))
        .checked()?;
    let recovered = Input {
        snapshot: vehicle.snapshot(),
        now: stale_at.strict_add(2),
        ..valid
    };
    for (input, quality) in [
        (&valid, Quality::Valid),
        (&stale, Quality::Stale),
        (&invalid, Quality::InvalidPayload),
        (&recovered, Quality::Valid),
    ] {
        compare(
            &(input.snapshot.quality(SensorId::Water, input.now)),
            &(quality),
            "expected water quality",
        )?;
    }
    Ok(Case {
        label: "quality_transitions_three_frames",
        initial: valid,
        steps: vec![stale, invalid, recovered],
        cold: false,
    })
}
