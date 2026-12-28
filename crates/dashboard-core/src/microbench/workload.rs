//! Fixed production workloads. Setup and output checks are outside timing.
//!
//! # Examples
//!
//! The host allocates a local frame for replay. Device code borrows its existing static frame.
//!
//! ```rust
//! use dashboard_core::display::FrameBuffer;
//! use dashboard_core::microbench::ITERATIONS;
//! use dashboard_core::microbench::workload::{Fixture, Kernel};
//! let mut frame = FrameBuffer::new();
//! let mut fixture = Fixture::new();
//! for _ in 0..ITERATIONS {
//!     fixture.run(Kernel::History, &mut frame);
//! }
//! assert_eq!(
//!     fixture.checksum(Kernel::History, &frame),
//!     Ok(2_271_814_903),
//!     "full history batch"
//! );
//! ```
use core::hint::black_box;
use core::{array, fmt};

use embedded_graphics::pixelcolor::Rgb565;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::Rectangle;

use super::Error;
use crate::display::{FrameBuffer, St7789Renderer};
use crate::sensor_state::{PeakMode, SensorSnapshot, SensorState};
use crate::widgets::primitives::{GraphRing, draw_mini_graph};
use crate::widgets::{BoostDisplay, CellBounds, draw_boost_cell};

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Stable suite kernel IDs; each operates on shared production implementations.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::microbench::workload::Kernel;
/// assert_eq!(Kernel::ALL.first(), Some(&Kernel::Clear), "clear first");
/// assert_eq!(Kernel::ALL.last(), Some(&Kernel::History), "history last");
/// ```
pub enum Kernel {
    /// Full landscape RGB565 buffer clear.
    Clear = 0,
    /// Partially off-panel contiguous fill with deterministic source pixels.
    Clipped = 1,
    /// Sixty-point graph plus legacy boost widget text rendering.
    GraphWidget = 2,
    /// Sixty-four canonical sensor/history updates and snapshot publication per run.
    History = 3,
}
impl Kernel {
    /// Fixed suite ordering used by result records and operation-budget accounting.
    pub const ALL: [Self; 4] = [Self::Clear, Self::Clipped, Self::GraphWidget, Self::History];

    /// Returns the reference FNV-1a checksum after eight runs with a fresh fixture
    /// and initially zero framebuffer. Checksums identify output, not timing or hardware health.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::microbench::workload::Kernel;
    /// assert_eq!(
    ///     Kernel::Clipped.expected_checksum(),
    ///     4_004_879_533,
    ///     "reference raster"
    /// );
    /// ```
    #[must_use = "verify each kernel outside its timed interval"]
    #[inline]
    pub const fn expected_checksum(self) -> u32 {
        match self {
            Self::Clear => 3_402_950_085,
            Self::Clipped => 4_004_879_533,
            Self::GraphWidget => 3_907_113_197,
            Self::History => 2_271_814_903,
        }
    }
}

/// Returns the exact synthetic reading for `step` in the repeating -9 through +9 sequence.
///
/// The seed spans -9 through +9, with -7 at the last step.
/// See [`synthetic_history_exhaustion_invalidates_checksum`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/microbench/workload.rs).
fn sample(step: u64) -> f32 {
    // Only the low byte is significant because the residue lies in 0..=18.
    f32::from(step.rem_euclid(19).to_le_bytes()[0]) - 9.0
}

/// Untimed deterministic setup shared by native/target workload execution.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::microbench::workload::Fixture;
/// let fixture = Fixture::default();
/// assert_eq!(
///     fixture.snapshot().sampled_at_ms(),
///     Some(295_000),
///     "last of sixty seeded samples"
/// );
/// ```
pub struct Fixture {
    /// Seeded production sensor state; mutated only by the History kernel.
    history: SensorState,
    /// Next synthetic history step; timestamp is step*5000 milliseconds.
    next: u64,
    /// Fixed sixty graph values, including a spike at index16.
    graph: [f32; 60],
    /// Sticky history-ingestion status across setup and all runs.
    valid: bool,
}
impl Default for Fixture {
    /// Returns the same deterministic seeded fixture as [`Self::new`].
    ///
    /// The initial fixture ends at step 59 and the first update uses step 60.
    /// See [`synthetic_history_exhaustion_invalidates_checksum`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/microbench/workload.rs).
    #[inline]
    fn default() -> Self { Self::new() }
}
impl Fixture {
    /// Returns sixty seeded sensor steps and fixed graph data; setup is outside timed work.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::microbench::workload::Fixture;
    /// let fixture = Fixture::new();
    /// assert_eq!(fixture.snapshot().value(), Some(-7.0), "step 59");
    /// ```
    #[must_use = "use a fresh fixture for each kernel"]
    #[inline]
    pub fn new() -> Self {
        let mut history = SensorState::new();
        let mut valid = true;
        for step in 0_u64..60 {
            valid &= history.ingest(sample(step), step.strict_mul(5000), PeakMode::Maximum);
        }
        // An index modulo 11 fits exactly in one byte and in binary32.
        let mut graph = array::from_fn(|index: usize| f32::from(index.rem_euclid(11).to_le_bytes()[0]) * 0.25);
        graph[16] = 8.0;
        Self {
            history,
            next: 60,
            graph,
            valid,
        }
    }

    #[inline(never)]
    /// Executes one `kind` operation against caller-owned `frame`, with optimizer
    /// barriers. Rendering kernels mutate pixels. History performs 64 ingestions and
    /// advances fixture state. Intended for the bounded eight-iteration suite;
    /// a timestamp outside `u64` milliseconds stops history work and permanently
    /// invalidates this fixture's checksum. Other kernels never ingest samples.
    ///
    /// # Examples
    ///
    /// Replay one operation on a host-owned frame.
    ///
    /// ```rust
    /// use dashboard_core::display::FrameBuffer;
    /// use dashboard_core::microbench::workload::{Fixture, Kernel};
    /// let mut frame = FrameBuffer::new();
    /// let mut fixture = Fixture::new();
    /// fixture.run(Kernel::History, &mut frame);
    /// assert_eq!(
    ///     fixture.snapshot().sampled_at_ms(),
    ///     Some(615_000),
    ///     "64 more samples"
    /// );
    /// ```
    pub fn run(
        &mut self,
        kind: Kernel,
        frame: &mut FrameBuffer,
    ) {
        let mut display = St7789Renderer::new(black_box(&mut *frame));
        match black_box(kind) {
            Kernel::Clear => display.clear_buffer(black_box(Rgb565::new(3, 17, 29))),
            Kernel::Clipped => {
                let area = black_box(Rectangle::new(Point::new(-3, 221), Size::new(23, 27)));
                // Keep the reference kernel's signed 32-bit iterator. A narrower
                // counter would change the measured work even with identical pixels.
                let colors = (0_i32..black_box(23_i32 * 27_i32)).map(|index| {
                    // Nonnegative positions, keeping just the 5, 6 and 5 low color bits.
                    Rgb565::new(
                        index.to_le_bytes()[0] & 31,
                        index.strict_div(5).to_le_bytes()[0] & 63,
                        index.strict_div(11).to_le_bytes()[0] & 31,
                    )
                });
                let Ok(()) = display.fill_contiguous(&area, colors);
            }
            Kernel::GraphWidget => {
                draw_mini_graph(
                    &mut display,
                    Rectangle::new(Point::new(160, 184), Size::new(155, 55)),
                    GraphRing {
                        buffer: black_box(&self.graph),
                        capacity: 60,
                        start: 17,
                        count: 60,
                    },
                    (0.0, 8.0),
                    |_| Rgb565::WHITE,
                );
                draw_boost_cell(
                    &mut display,
                    CellBounds {
                        left: 0,
                        top: 0,
                        width: 160,
                        height: 110,
                    },
                    black_box(1.6),
                    black_box(2.7),
                    BoostDisplay {
                        show_psi: true,
                        show_easter_egg: false,
                        blink_on: true,
                        shake_offset: 0,
                    },
                );
            }
            Kernel::History => {
                for _ in 0_u8..64 {
                    let Some(at_ms) = self.next.checked_mul(5000) else {
                        self.valid = false;
                        break;
                    };
                    self.valid &= black_box(&mut self.history).ingest(
                        black_box(sample(self.next)),
                        black_box(at_ms),
                        PeakMode::Maximum,
                    );
                    // A representable product by 5000 leaves room for the next step.
                    self.next = self.next.strict_add(1);
                }
                // Include publication of an owned snapshot in the timed kernel.
                // The caller verifies its contents outside the timed interval.
                let _: SensorSnapshot = black_box(self.history.snapshot());
            }
        }
        // Make the completed writes observable before the next iteration.
        // This is an optimizer barrier, not a DMA or scanout fence.
        let _: &mut FrameBuffer = black_box(frame);
    }

    /// Returns the current owned sensor snapshot for untimed correctness inspection.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::microbench::workload::Fixture;
    /// let fixture = Fixture::new();
    /// let snapshot = fixture.snapshot();
    /// assert_eq!(snapshot.minimum(), Some(-9.0), "seed minimum");
    /// assert_eq!(snapshot.maximum(), Some(9.0), "seed maximum");
    /// ```
    #[must_use = "inspect history outside the timed batch"]
    #[inline]
    pub fn snapshot(&self) -> SensorSnapshot { self.history.snapshot() }

    /// Returns FNV-1a of the output for `kind`: full `frame` bytes for rendering,
    /// or canonical history/value/extrema metadata for History. Returns Checksum
    /// after any failed ingestion or missing required history evidence. Does not
    /// compare against the expected constant; caller performs that untimed admission.
    ///
    /// # Errors
    ///
    /// Returns `Checksum` on failed ingestion, timestamp overflow or missing history evidence.
    ///
    /// # Examples
    ///
    /// A valid checksum still needs comparison against the expected result.
    ///
    /// ```rust
    /// use dashboard_core::display::FrameBuffer;
    /// use dashboard_core::microbench::Error;
    /// use dashboard_core::microbench::workload::{Fixture, Kernel};
    /// let mut frame = FrameBuffer::new();
    /// let mut fixture = Fixture::new();
    /// assert_ne!(
    ///     fixture.checksum(Kernel::Clear, &frame),
    ///     Err(Error::Checksum),
    ///     "fresh fixture is valid"
    /// );
    /// assert_ne!(
    ///     fixture.checksum(Kernel::Clear, &frame),
    ///     Ok(Kernel::Clear.expected_checksum()),
    ///     "zero frame has not been cleared"
    /// );
    /// fixture.run(Kernel::Clear, &mut frame);
    /// assert_eq!(
    ///     fixture.checksum(Kernel::Clear, &frame),
    ///     Ok(Kernel::Clear.expected_checksum()),
    ///     "full clear output"
    /// );
    /// ```
    #[inline]
    pub fn checksum(
        &self,
        kind: Kernel,
        frame: &FrameBuffer,
    ) -> Result<u32, Error> {
        if !self.valid {
            return Err(Error::Checksum);
        }
        let mut hash = 2_166_136_261_u32;
        let mut append = |byte| {
            hash = (hash ^ u32::from(byte)).wrapping_mul(16_777_619);
        };
        if kind == Kernel::History {
            let snapshot = self.history.snapshot();
            let history = snapshot.history();
            let (min, max) = history.bounds().ok_or(Error::Checksum)?;
            let values = [
                snapshot.value(),
                snapshot.minimum(),
                snapshot.maximum(),
                snapshot.get_average(),
                Some(min),
                Some(max),
            ];
            for reading in values {
                for byte in reading.ok_or(Error::Checksum)?.to_bits().to_le_bytes() {
                    append(byte);
                }
            }
            // This witness hashes the low four little-endian bytes of each counter.
            // Use the same width on both 32- and 64-bit targets.
            for field in [
                history.newest_ordinal().to_le_bytes().as_slice(),
                history.count().to_le_bytes().as_slice(),
                snapshot
                    .sampled_at_ms()
                    .ok_or(Error::Checksum)?
                    .to_le_bytes()
                    .as_slice(),
            ] {
                for &byte in field.first_chunk::<4>().ok_or(Error::Checksum)? {
                    append(byte);
                }
            }
            for (at, value) in history.iter() {
                for byte in at.to_le_bytes() {
                    append(byte);
                }
                append(u8::from(value.is_some()));
                for byte in value.unwrap_or(0.0).to_bits().to_le_bytes() {
                    append(byte);
                }
            }
        } else {
            for &byte in frame.iter() {
                append(byte);
            }
        }
        Ok(hash)
    }
}

impl fmt::Debug for Fixture {
    /// Report progress and seed validity without traversing the timed data.
    ///
    /// # Errors
    ///
    /// Returns any error writing this summary to `f`.
    ///
    /// A timestamp overflow marks the fixture invalid without printing sample data.
    /// See [`synthetic_history_exhaustion_invalidates_checksum`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/microbench/workload.rs).
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("Fixture")
            .field("next", &self.next)
            .field("valid", &self.valid)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
/// Host-only probes for synthetic step boundaries.
mod tests {
    extern crate alloc;
    use self::alloc::format;
    use super::{Error, Fixture, FrameBuffer, Kernel};
    /// The first unrepresentable sample time must poison the witness without a wrapped ingestion.
    ///
    /// # Panics
    ///
    /// Panics on changed seed values, timestamp wrap, missing failure evidence or a valid checksum after overflow.
    #[test]
    fn synthetic_history_exhaustion_invalidates_checksum() {
        let mut fixture = Fixture::default();
        let mut frame = FrameBuffer::new();
        let seed = fixture.snapshot();
        assert_eq!(seed.value(), Some(-7.0));
        assert_eq!(seed.minimum(), Some(-9.0));
        assert_eq!(seed.maximum(), Some(9.0));
        assert_eq!(fixture.next, 60);
        fixture.next = u64::MAX;
        fixture.run(Kernel::History, &mut frame);
        assert_eq!(fixture.next, u64::MAX);
        assert_eq!(fixture.snapshot().sampled_at_ms(), Some(295_000));
        assert_eq!(fixture.checksum(Kernel::History, &frame), Err(Error::Checksum));
        assert_eq!(fixture.checksum(Kernel::Clear, &frame), Err(Error::Checksum));
        let summary = format!("{fixture:?}");
        assert!(summary.contains("valid: false"));
        assert!(!summary.contains("history"));
    }
}
