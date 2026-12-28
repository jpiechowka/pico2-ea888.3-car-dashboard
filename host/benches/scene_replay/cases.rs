//! Fixed worst-change fixture shared with pixel/metadata acceptance tests.
use core::array::from_fn;
use core::hint::black_box;

use dashboard_host_validation::acquisition::{AcquisitionModel, DashboardSnapshot};
use dashboard_host_validation::backlight::Brightness;
use dashboard_host_validation::colors;
use dashboard_host_validation::dashboard::{DashboardCache, DashboardScene, Overlay};
use dashboard_host_validation::display::{FrameBuffer, St7789Renderer};
use dashboard_host_validation::render::FpsMode;
use dashboard_host_validation::samples::{Quality, SensorId};
use dashboard_host_validation::vehicle_status::VehicleStatus;
use dashboard_host_validation::view_config::ValidatedConfig;

/// Number of measured scene transitions in one fixed replay iteration.
pub(super) const STEPS: usize = 8;
/// Number of synthetic measurements used to prefill statistics before timing.
const SEED: u64 = 60;
/// Fixed measurement spacing in milliseconds, retaining explicit graph gaps.
const PERIOD_MS: u64 = 5000;

/// Returns eight canonical channel values from periodic sample `index`, changing all channels together.
fn values(index: u64) -> [f32; 8] {
    let wave = f32::from(index.rem_euclid(13).to_le_bytes()[0]);
    [
        0.8 + wave / 10.0,
        85.0 + wave,
        80.0 + wave,
        70.0 + wave,
        20.0 + wave,
        wave.mul_add(10.0, 700.0),
        12.0 + wave / 10.0,
        0.8 + wave / 50.0,
    ]
}

/// Returns a demo model prefilled with sixty five-second samples; fixture admission failure panics.
///
/// # Panics
/// Every seeded sample must be accepted in timestamp order.
pub(super) fn model() -> AcquisitionModel<&'static ValidatedConfig> {
    let mut model = AcquisitionModel::demo();
    for index in 0..SEED {
        assert!(
            model.ingest_batch(values(index), index.strict_mul(PERIOD_MS)),
            "history seed accepted"
        );
    }
    model
}

/// Advances seeded `model` with zero-based replay `step` and returns its coherent snapshot.
/// Panics on rejected/repeated ordering; callers replay steps 0..STEPS once from the seeded model.
///
/// # Panics
/// An out-of-range or repeated replay step violates the fixed trace.
fn update(
    model: &mut AcquisitionModel<&ValidatedConfig>,
    step: usize,
) -> DashboardSnapshot {
    assert!(step < STEPS, "replay step in trace");
    let index = SEED.strict_add(u64::from(step.to_le_bytes()[0]));
    assert!(
        model.ingest_batch(black_box(values(index)), black_box(index.strict_mul(PERIOD_MS))),
        "replay input accepted"
    );
    model.snapshot()
}

/// Returns all eight snapshots from the fixed seeded acquisition trace.
pub(super) fn snapshots() -> [DashboardSnapshot; STEPS] {
    let mut model = model();
    from_fn(|step| update(&mut model, step))
}

/// Two prewarmed framebuffers with retained identities for timed alternating presentation.
pub(super) struct Raster {
    /// Independent landscape buffers selected by step parity.
    frames: [Box<FrameBuffer>; 2],
    /// Shared retained-scene metadata for both buffers.
    cache: DashboardCache,
}
impl Raster {
    /// Returns both buffers prewarmed from `initial` before measurement; missing boost sample time panics.
    ///
    /// # Panics
    /// Both initially cold buffers must receive complete repaints.
    pub(super) fn new(initial: &DashboardSnapshot) -> Self {
        let mut raster = Self {
            frames: [Box::new(FrameBuffer::new()), Box::new(FrameBuffer::new())],
            cache: DashboardCache::new(),
        };
        // Warm both buffer caches outside measurement. The measured first step
        // therefore changes real retained content rather than testing startup.
        assert_eq!(raster.draw(initial, 0, true).1, u8::MAX, "warm frame A");
        assert_eq!(raster.draw(initial, 1, true).1, u8::MAX, "warm frame B");
        raster
    }

    /// Draws `snapshot` with fixed visual changes selected by `step`; `retained` chooses cached versus full rendering.
    /// Returns the parity-selected framebuffer and repaint mask. Panics if the boost sample has no timestamp.
    ///
    /// # Panics
    /// A replay snapshot must contain a qualified boost timestamp.
    fn draw(
        &mut self,
        snapshot: &DashboardSnapshot,
        step: usize,
        retained: bool,
    ) -> (&FrameBuffer, u8) {
        let sampled = snapshot.sensors()[0].sampled_at_ms();
        assert!(sampled.is_some(), "prepared replay requires a boost timestamp");
        let scene = DashboardScene {
            readings: None,
            layout: None,
            measurements: black_box(snapshot),
            now_ms: sampled.unwrap_or_default(),
            status: VehicleStatus::Demo,
            blink_on: step.is_multiple_of(2),
            boost_psi: step.is_multiple_of(2),
            fps_mode: FpsMode::Combined,
            fps_instant: 40.0 + f32::from(step.to_le_bytes()[0]),
            fps_average: 39.0,
            backgrounds: if step.is_multiple_of(2) {
                [colors::ORANGE; 8]
            } else {
                [colors::BLACK; 8]
            },
            overlay: match step {
                1 => Some(Overlay::Reset),
                3 => Some(Overlay::Brightness(Brightness::Percent(30))),
                4 => Some(Overlay::Critical(SensorId::Egt, true)),
                5 => Some(Overlay::Critical(SensorId::Egt, false)),
                6 => Some(Overlay::Fps(FpsMode::Combined)),
                _ => None,
            },
        };
        let buffer = step & 1;
        let frame = if buffer == 0 {
            &mut self.frames[0]
        } else {
            &mut self.frames[1]
        };
        let mut display = St7789Renderer::new(frame);
        let cells = if retained {
            self.cache.draw(&mut display, buffer, black_box(&scene)).cells
        } else {
            black_box(&scene).draw_full(&mut display);
            u8::MAX
        };
        (black_box(&*frame), cells)
    }

    /// Replays prepared `snapshots` through both buffers; `retained` selects cache or full paint at every step.
    /// Returns the union of repainted cell masks across all frames.
    pub(super) fn run(
        &mut self,
        snapshots: &[DashboardSnapshot; STEPS],
        retained: bool,
    ) -> u8 {
        let mut touched = 0;
        for (step, snapshot) in snapshots.iter().enumerate() {
            touched |= self.draw(snapshot, step, retained).1;
        }
        touched
    }
}

/// Advances seeded `model` and paints all eight steps into `raster`, with `retained` selecting the draw path.
///
/// Returns the union of repainted cell masks. Mutates both owners; repeated use without resetting the model rejects
/// timestamps and panics.
pub(super) fn run_model(
    model: &mut AcquisitionModel<&ValidatedConfig>,
    raster: &mut Raster,
    retained: bool,
) -> u8 {
    let mut touched = 0;
    for step in 0..STEPS {
        let snapshot = update(black_box(&mut *model), step);
        touched |= raster.draw(&snapshot, step, retained).1;
    }
    touched
}

/// Asserts all channels change with exact sample time, quality and sparse history, and both draw paths match every
/// pixel.
///
/// # Panics
/// Snapshot, history and pixel comparisons must agree for all eight steps.
pub(super) fn verify() {
    let prepared = snapshots();
    let mut model = model();
    let mut previous = model.snapshot();
    let mut retained = Raster::new(&previous);
    let mut reference = Raster::new(&previous);
    for (step, expected) in prepared.iter().enumerate() {
        let current = update(&mut model, step);
        assert_eq!(current, *expected, "prepared and live snapshots agree");
        for id in SensorId::ALL {
            let sensor = current.sensor(id);
            let at = (SEED.strict_add(u64::from(step.to_le_bytes()[0]))).strict_mul(PERIOD_MS);
            assert_eq!(sensor.sampled_at_ms(), Some(at), "sensor sample timestamp");
            assert_eq!(current.quality(id, at), Quality::Valid, "sample remains valid");
            assert_ne!(sensor.value(), previous.sensor(id).value(), "each input changes");
            let history = sensor.history();
            assert_eq!(history.count(), 24, "qualified entries separated by gaps"); // Qualified points remain separated by timed gaps.
            assert!(
                history.newest_ordinal() > previous.sensor(id).history().newest_ordinal(),
                "history advances"
            );
        }
        assert!(
            retained.draw(&current, step, true).0 == reference.draw(expected, step, false).0,
            "replay pixels at step {step}"
        );
        previous = current;
    }
    // Exercise the actual measured loops as well as individual checkpoints.
    let mut owner = self::model();
    let initial = owner.snapshot();
    let mut live = Raster::new(&initial);
    let mut frozen = Raster::new(&initial);
    assert_eq!(run_model(&mut owner, &mut live, true), u8::MAX, "every channel changes");
    assert_eq!(frozen.run(&prepared, false), u8::MAX, "all cells redrawn");
    assert_eq!(live.frames, frozen.frames, "replay pixels agree");
}
