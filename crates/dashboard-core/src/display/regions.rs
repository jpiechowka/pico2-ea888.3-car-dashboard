//! Exact pixel comparison against the last completed, unmodified framebuffer.
//!
//! # Examples
//!
//! ```
//! use dashboard_config::Orientation;
//! use dashboard_core::display::damage::PanelHistory;
//! use dashboard_core::display::pipeline::{BufferId, FrameToken};
//! let mut history = PanelHistory::new();
//! let first = FrameToken {
//!     buffer: BufferId::First,
//!     sequence: 1,
//! };
//! let second = FrameToken {
//!     buffer: BufferId::Second,
//!     sequence: 2,
//! };
//! assert_eq!(history.begin_render(first), Ok(()), "render A");
//! assert_eq!(history.queue(first, None), Ok(()), "full initial transfer");
//! assert_eq!(
//!     history.begin_render(second),
//!     Ok(()),
//!     "render B while A transfers"
//! );
//! assert_eq!(history.reference(), None, "A still pending");
//! assert_eq!(
//!     history.complete(first),
//!     Ok(()),
//!     "transfer owner reports success"
//! );
//! let base = history.reference_for(Orientation::Landscape);
//! assert_eq!(base, Some(first), "A still represents panel contents");
//! assert_eq!(history.queue(second, base), Ok(()), "partial B against A");
//! ```

use core::ops::Range;

use dashboard_config::{Geometry, Orientation};
use heapless::Vec;

use super::framebuffer::FRAME_BYTES;
use super::pipeline::{BufferId, FrameToken};
use super::{FrameBuffer, HEIGHT, WIDTH};

/// Square comparison granularity in pixels; both native axes divide exactly.
const TILE: u16 = 16;
/// Maximum disjoint/merged rectangles before falling back to a full transfer.
const MAX_REGIONS: usize = 16;
/// Maximum row payload starts. A completed base also permits a contiguous replacement band.
const MAX_PAYLOAD_STARTS: usize = 128;
/// At three quarters of panel bytes or above, use a single full-frame transfer.
const FULL_THRESHOLD: usize = FRAME_BYTES.strict_mul(3).strict_div(4);

/// A nonempty panel rectangle. Coordinates and extents cannot leave the panel.
///
/// # Examples
///
/// ```
/// use dashboard_core::display::damage::Region;
/// assert_eq!(
///     Region::new(319, 239, 1, 1).map(Region::bytes),
///     Some(2),
///     "last RGB565 pixel"
/// );
/// assert_eq!(Region::new(320, 239, 1, 1), None, "past right edge");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    // Native panels have one 320-pixel axis and one 240-pixel axis. Store
    // the short axis in bytes and tag the unused high bit of the long origin.
    // This preserves all rectangles in six bytes, including full-width bands.
    /// Origin on the 320-pixel axis; high bit tags portrait geometry.
    long_origin_and_geometry: u16,
    /// Positive extent on the 320-pixel axis, at most 320.
    long_extent: u16,
    /// Origin on the 240-pixel axis, at most 239.
    short_origin: u8,
    /// Positive extent on the 240-pixel axis, at most 240.
    short_extent: u8,
}

/// Geometry tag outside the representable native coordinate range.
const PORTRAIT_BIT: u16 = 1 << 15;
/// Compile-time channel/future storage-budget constraint.
const _: () = assert!(
    size_of::<Region>() == 6,
    "packed panel region must fit the transfer lane"
);
/// Encoding assumes the landscape short axis fits in a byte.
const _: () = assert!(
    Geometry::Landscape.width() == 320 && Geometry::Landscape.height() == 240,
    "landscape axes must match packed geometry"
);
/// Encoding assumes portrait is the exact transposition of the native axes.
const _: () = assert!(
    Geometry::Portrait.width() == 240 && Geometry::Portrait.height() == 320,
    "portrait axes must match packed geometry"
);

impl Region {
    /// Returns the native geometry encoded in the high origin bit.
    ///
    /// The portrait tag selects a stride of 480 bytes for the last row.
    /// See [`every_region_origin_preserves_orientation_stride_and_inclusive_addresses`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/panel_damage.rs).
    const fn geometry(self) -> Geometry {
        if self.long_origin_and_geometry & PORTRAIT_BIT == 0 {
            Geometry::Landscape
        } else {
            Geometry::Portrait
        }
    }

    /// Returns the 320-axis origin with its geometry tag removed.
    ///
    /// Portrait row 319 decodes to 319 without the tag bit.
    /// See [`every_region_origin_preserves_orientation_stride_and_inclusive_addresses`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/panel_damage.rs).
    const fn long_origin(self) -> u16 { self.long_origin_and_geometry & !PORTRAIT_BIT }

    /// Returns logical leftmost pixel column for the encoded geometry.
    ///
    /// The bottom-right portrait pixel starts at column 239.
    /// See [`every_region_origin_preserves_orientation_stride_and_inclusive_addresses`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/panel_damage.rs).
    const fn x(self) -> u16 {
        match self.geometry() {
            Geometry::Landscape => self.long_origin(),
            Geometry::Portrait => u16::from(self.short_origin),
        }
    }

    /// Returns logical topmost pixel row for the encoded geometry.
    ///
    /// The bottom-right landscape pixel starts at row 239.
    /// See [`every_region_origin_preserves_orientation_stride_and_inclusive_addresses`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/panel_damage.rs).
    const fn y(self) -> u16 {
        match self.geometry() {
            Geometry::Landscape => u16::from(self.short_origin),
            Geometry::Portrait => self.long_origin(),
        }
    }

    /// Returns positive horizontal extent in pixels.
    ///
    /// From portrait column 239, the remaining width is one pixel.
    /// See [`every_region_origin_preserves_orientation_stride_and_inclusive_addresses`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/panel_damage.rs).
    const fn width(self) -> u16 {
        match self.geometry() {
            Geometry::Landscape => self.long_extent,
            Geometry::Portrait => u16::from(self.short_extent),
        }
    }

    /// Returns positive vertical extent in pixels.
    ///
    /// From landscape row 239, the remaining height is one pixel.
    /// See [`every_region_origin_preserves_orientation_stride_and_inclusive_addresses`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/panel_damage.rs).
    const fn height(self) -> u16 {
        match self.geometry() {
            Geometry::Landscape => u16::from(self.short_extent),
            Geometry::Portrait => self.long_extent,
        }
    }

    /// Return the rectangle after adding one tile row directly below this span.
    /// Return `None` if the extended height cannot fit the panel.
    ///
    /// Eight adjacent landscape bands merge into one 128-row window.
    /// See [`narrow_band_transfer_limit`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-core/src/display/regions.rs).
    fn extended(self) -> Option<Self> {
        Self::new_in(
            self.geometry(),
            self.x(),
            self.y(),
            self.width(),
            self.height().checked_add(TILE)?,
        )
    }

    /// Returns a landscape rectangle at `x`, `y` with pixel extents `width`,
    /// `height`, or `None` for empty/out-of-panel bounds; additions do not wrap.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::damage::Region;
    /// assert_eq!(
    ///     Region::new(0, 0, 320, 240),
    ///     Some(Region::full()),
    ///     "entire panel"
    /// );
    /// assert_eq!(Region::new(u16::MAX, 0, 2, 1), None, "end cannot wrap");
    /// ```
    #[inline]
    #[must_use = "Use the validated panel region or initialized history"]
    pub fn new(
        x: u16,
        y: u16,
        width: u16,
        height: u16,
    ) -> Option<Self> {
        Self::new_in(Geometry::Landscape, x, y, width, height)
    }

    /// Returns a rectangle in `geometry` at `x`, `y` with positive `width`,
    /// `height` in pixels, or `None` if empty or extending outside the panel.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::Geometry;
    /// use dashboard_core::display::damage::Region;
    /// assert_eq!(
    ///     Region::new_in(Geometry::Portrait, 239, 319, 1, 1).map(Region::bytes),
    ///     Some(2),
    ///     "portrait corner"
    /// );
    /// assert_eq!(
    ///     Region::new_in(Geometry::Portrait, 240, 0, 1, 1),
    ///     None,
    ///     "beyond short axis"
    /// );
    /// ```
    #[inline]
    #[must_use = "Only an admitted rectangle can describe a panel write"]
    pub fn new_in(
        geometry: Geometry,
        x: u16,
        y: u16,
        width: u16,
        height: u16,
    ) -> Option<Self> {
        if width == 0
            || height == 0
            || x.checked_add(width)? > geometry.width()
            || y.checked_add(height)? > geometry.height()
        {
            return None;
        }
        let (long_origin_and_geometry, long_extent, short_origin, short_extent) = match geometry {
            Geometry::Landscape => (x, width, y, height),
            Geometry::Portrait => (y | PORTRAIT_BIT, height, x, width),
        };
        Some(Self {
            long_origin_and_geometry,
            long_extent,
            short_origin: u8::try_from(short_origin).ok()?,
            short_extent: u8::try_from(short_extent).ok()?,
        })
    }

    /// Returns the complete 320x240 landscape rectangle.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::damage::Region;
    /// assert_eq!(
    ///     Region::full().bytes(),
    ///     153_600,
    ///     "complete landscape transfer"
    /// );
    /// ```
    #[inline]
    #[must_use = "Use the complete frame when no partial base exists"]
    pub const fn full() -> Self { Self::full_in(Geometry::Landscape) }

    /// Returns the complete panel rectangle for `geometry`, starting at (0, 0).
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::Geometry;
    /// use dashboard_core::display::damage::Region;
    /// assert_eq!(
    ///     Region::full_in(Geometry::Portrait).rows(),
    ///     [[0, 0], [1, 63]],
    ///     "320 rows"
    /// );
    /// ```
    #[inline]
    #[must_use = "Use the full panel in the specified geometry"]
    pub const fn full_in(geometry: Geometry) -> Self {
        Self {
            long_origin_and_geometry: match geometry {
                Geometry::Landscape => 0,
                Geometry::Portrait => PORTRAIT_BIT,
            },
            long_extent: Geometry::Landscape.width(),
            short_origin: 0,
            short_extent: 240,
        }
    }

    /// Returns inclusive first/last columns as big-endian ST7789 CASET parameters.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::damage::Region;
    /// assert_eq!(
    ///     Region::full().columns(),
    ///     [[0, 0], [1, 63]],
    ///     "inclusive column 319"
    /// );
    /// ```
    #[inline]
    #[must_use = "Supply both inclusive column addresses to the panel"]
    pub const fn columns(self) -> [[u8; 2]; 2] {
        [
            self.x().to_be_bytes(),
            self.x().strict_add(self.width()).strict_sub(1).to_be_bytes(),
        ]
    }

    /// Returns inclusive first/last rows as big-endian ST7789 RASET parameters.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::damage::Region;
    /// assert_eq!(
    ///     Region::full().rows(),
    ///     [[0, 0], [0, 239]],
    ///     "inclusive row 239"
    /// );
    /// ```
    #[inline]
    #[must_use = "Supply both inclusive row addresses to the panel"]
    pub const fn rows(self) -> [[u8; 2]; 2] {
        [
            self.y().to_be_bytes(),
            self.y().strict_add(self.height()).strict_sub(1).to_be_bytes(),
        ]
    }

    /// Returns RGB565 payload size, excluding address/command bytes.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::damage::Region;
    /// assert_eq!(Region::full().bytes(), 153_600, "full RGB565 frame");
    /// assert_eq!(
    ///     Region::new(0, 0, 16, 16).map(Region::bytes),
    ///     Some(512),
    ///     "one tile"
    /// );
    /// ```
    #[inline]
    #[must_use = "Account for the RGB565 payload"]
    pub const fn bytes(self) -> usize {
        usize::from(self.width())
            .strict_mul(usize::from(self.height()))
            .strict_mul(2)
    }

    /// Full-width bands are contiguous. Every narrower row has its own stride.
    /// This iterator is used by both the hardware writer and the panel model.
    /// Returns ordered, nonempty byte ranges inside the 153,600-byte framebuffer.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::damage::Region;
    /// let mut ranges = Region::full().payload_ranges();
    /// assert_eq!(ranges.next(), Some(0..153_600), "one contiguous frame");
    /// assert_eq!(ranges.next(), None, "no additional writes");
    /// assert_eq!(
    ///     Region::new(319, 239, 1, 1).and_then(|pixel| pixel.payload_ranges().next()),
    ///     Some(153_598..153_600),
    ///     "last pixel offset"
    /// );
    /// ```
    #[inline]
    pub fn payload_ranges(self) -> impl Iterator<Item = Range<usize>> {
        let stride = usize::from(self.geometry().width());
        let full_width = usize::from(self.width()) == stride;
        let count = if full_width { 1 } else { usize::from(self.height()) };
        (0..count).map(move |row| {
            let start = usize::from(self.y())
                .strict_add(row)
                .strict_mul(stride)
                .strict_add(usize::from(self.x()))
                .strict_mul(2);
            let bytes = if full_width {
                self.bytes()
            } else {
                usize::from(self.width()).strict_mul(2)
            };
            start..start.strict_add(bytes)
        })
    }
}

/// At most sixteen nonoverlapping tile rectangles, or one full-frame fallback.
///
/// # Examples
///
/// ```
/// use dashboard_core::display::FrameBuffer;
/// use dashboard_core::display::damage::DamagePlan;
/// let black = FrameBuffer::new();
/// assert!(
///     DamagePlan::between(&black, &black).is_empty(),
///     "identical images"
/// );
/// ```
#[derive(Clone, Debug)]
pub struct DamagePlan {
    /// Pixel stride and coordinate bounds shared by every region.
    geometry: Geometry,
    /// Transfer order; empty means identical pixels and no bus transactions.
    regions: Vec<Region, MAX_REGIONS>,
}

impl DamagePlan {
    /// Returns a single full landscape region with one contiguous payload.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::damage::DamagePlan;
    /// assert_eq!(
    ///     DamagePlan::full().transfer_count(),
    ///     1,
    ///     "one contiguous payload"
    /// );
    /// ```
    #[inline]
    #[must_use = "Use the complete frame when no partial base exists"]
    pub const fn full() -> Self { Self::full_in(Geometry::Landscape) }

    /// Returns a single full region for `geometry`, independent of prior contents.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::Geometry;
    /// use dashboard_core::display::damage::DamagePlan;
    /// assert_eq!(
    ///     DamagePlan::full_in(Geometry::Portrait).geometry(),
    ///     Geometry::Portrait,
    ///     "portrait stride"
    /// );
    /// ```
    #[inline]
    #[must_use = "Use the full panel in the specified geometry"]
    pub const fn full_in(geometry: Geometry) -> Self {
        let regions = Vec::from_array([Region::full_in(geometry)]);
        Self { geometry, regions }
    }

    /// Returns a landscape difference plan from completed `previous` to `current`;
    /// caller must establish that previous pixels still exactly represent the panel.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::FrameBuffer;
    /// use dashboard_core::display::damage::DamagePlan;
    /// let black = FrameBuffer::new();
    /// let mut next = FrameBuffer::new();
    /// if let Some(pixel) = next.first_mut() {
    ///     *pixel = 0xF8;
    /// }
    /// let plan = DamagePlan::between(&black, &next);
    /// assert_eq!(plan.bytes(), 512, "red corner dirties one tile");
    /// assert_eq!(plan.transfer_count(), 16, "narrow rows");
    /// ```
    #[inline]
    #[must_use = "Dispatch the selected changed regions"]
    pub fn between(
        previous: &FrameBuffer,
        current: &FrameBuffer,
    ) -> Self {
        Self::between_in(Geometry::Landscape, previous, current)
    }

    /// Compares `previous` and `current` using `geometry` and returns changed
    /// 16x16 tile runs, vertically merging equal adjacent runs.
    ///
    /// Identical buffers yield an empty plan. Falls back to full at >16 regions, >=75% payload, or
    /// more than 128 payload starts. This is a bounded policy, not a measured break-even;
    /// valid completed-base/orientation admission remains the caller's responsibility.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::Geometry;
    /// use dashboard_core::display::FrameBuffer;
    /// use dashboard_core::display::damage::{DamagePlan, Region};
    /// let black = FrameBuffer::new();
    /// let mut next = FrameBuffer::new();
    /// if let Some(pixel) = next.last_mut() {
    ///     *pixel = 1;
    /// }
    /// let plan = DamagePlan::between_in(Geometry::Portrait, &black, &next);
    /// assert_eq!(
    ///     plan.regions().first().copied(),
    ///     Region::new_in(Geometry::Portrait, 224, 304, 16, 16),
    ///     "last portrait tile"
    /// );
    /// ```
    #[inline]
    #[must_use = "Retain the geometry-specific damage plan"]
    pub fn between_in(
        geometry: Geometry,
        previous: &FrameBuffer,
        current: &FrameBuffer,
    ) -> Self {
        Self::compare(geometry, previous, current, false)
    }

    /// Compare `current` to an unmodified `completed` frame in the same `geometry` and
    /// orientation. Return a bounded plan like [`Self::between_in`].
    ///
    /// A complete diff needing over 128
    /// payload starts can use one full-width band strictly below 75% of panel bytes.
    /// Bind the plan to the completed token through [`PanelHistory::queue`]. If the
    /// base is unavailable or the orientation changed, use [`Self::full_in`] instead.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::Geometry;
    /// use dashboard_core::display::FrameBuffer;
    /// use dashboard_core::display::damage::DamagePlan;
    /// let completed = FrameBuffer::new();
    /// let plan = DamagePlan::for_completed(Geometry::Portrait, &completed, &completed);
    /// assert!(plan.is_empty(), "unchanged panel");
    /// ```
    #[inline]
    #[must_use = "queue the selected regions against the same completed generation"]
    pub fn for_completed(
        geometry: Geometry,
        completed: &FrameBuffer,
        current: &FrameBuffer,
    ) -> Self {
        Self::compare(geometry, completed, current, true)
    }

    /// Return the exact tile coverage of `previous` versus `current` in `geometry`,
    /// or full on incomplete or dense diffs. `allow_band` permits replacing an
    /// over-budget list with a single contiguous payload after the final row.
    fn compare(
        geometry: Geometry,
        previous: &FrameBuffer,
        current: &FrameBuffer,
        allow_band: bool,
    ) -> Self {
        let mut plan = Self {
            geometry,
            regions: Vec::new(),
        };
        let width = geometry.width();
        let stride = usize::from(width).strict_mul(2);
        let tile_bytes = usize::from(TILE).strict_mul(2);
        for y in (0..geometry.height()).step_by(usize::from(TILE)) {
            // Prove complete leading rows once. Retesting an entire band on
            // a late mismatch almost doubled reads for sparse vertical changes.
            let bottom = y.strict_add(TILE);
            let Some(first_dirty) = (y..bottom).find(|&row| {
                let offset = usize::from(row).strict_mul(stride);
                let limit = offset.strict_add(stride);
                match (previous.get(offset..limit), current.get(offset..limit)) {
                    (Some(before), Some(after)) => before != after,
                    _ => true,
                }
            }) else {
                continue;
            };
            let changed = |x: u16| {
                let column = usize::from(x).strict_mul(2);
                (first_dirty..bottom).any(|row| {
                    let start = usize::from(row).strict_mul(stride).strict_add(column);
                    let end = start.strict_add(tile_bytes);
                    match (previous.get(start..end), current.get(start..end)) {
                        (Some(before), Some(after)) => before != after,
                        _ => true,
                    }
                })
            };
            let mut x = 0_u16;
            while x < width {
                let start = x;
                x = x.strict_add(TILE);
                if !changed(start) {
                    continue;
                }
                while x < width && changed(x) {
                    x = x.strict_add(TILE);
                }
                let span = x.strict_sub(start);
                // The run stopped either at the edge or on an already tested clean separator.
                if x < width {
                    x = x.strict_add(TILE);
                }
                if let Some(region) = plan.regions.iter_mut().find(|region| {
                    region.x() == start && region.width() == span && region.y().strict_add(region.height()) == y
                }) {
                    let Some(extended) = region.extended() else {
                        return Self::full_in(geometry);
                    };
                    *region = extended;
                } else {
                    let Some(region) = Region::new_in(geometry, start, y, span, TILE) else {
                        return Self::full_in(geometry);
                    };
                    if plan.regions.push(region).is_err() {
                        return Self::full_in(geometry);
                    }
                }
            }
        }
        // Bound command/setup overhead for dense changes. This is a conservative
        // byte policy, not a measured SPI break-even point.
        if plan.bytes() >= FULL_THRESHOLD {
            return Self::full_in(geometry);
        }
        if plan.transfer_count() > MAX_PAYLOAD_STARTS {
            if allow_band && let Some(band) = plan.contiguous_band() {
                plan.regions.clear();
                if plan.regions.push(band).is_ok() {
                    return plan;
                }
            }
            return Self::full_in(geometry);
        }
        plan
    }

    /// Return a window covering every changed row, including gaps. Regions are inserted top-first,
    /// but an early region may extend below the last. Reject empty, invalid or dense bounds.
    fn contiguous_band(&self) -> Option<Region> {
        let top = self.regions.first()?.y();
        let bottom = self
            .regions
            .iter()
            .map(|region| region.y().strict_add(region.height()))
            .max()?;
        let band = Region::new_in(self.geometry, 0, top, self.geometry.width(), bottom.checked_sub(top)?)?;
        (band.bytes() < FULL_THRESHOLD).then_some(band)
    }

    /// Returns logical coordinates/stride used by all regions.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::Geometry;
    /// use dashboard_core::display::damage::DamagePlan;
    /// assert_eq!(
    ///     DamagePlan::full().geometry(),
    ///     Geometry::Landscape,
    ///     "default axes"
    /// );
    /// ```
    #[inline]
    #[must_use = "The plan requires this framebuffer stride"]
    pub const fn geometry(&self) -> Geometry { self.geometry }

    /// Returns the ordered region slice, empty for an unchanged frame.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::damage::{DamagePlan, Region};
    /// assert_eq!(
    ///     DamagePlan::full().regions(),
    ///     &[Region::full()],
    ///     "one region"
    /// );
    /// ```
    #[inline]
    #[must_use = "Visit the complete transfer list"]
    pub fn regions(&self) -> &[Region] { &self.regions }

    /// Returns whether no pixel payload or panel command is required.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::FrameBuffer;
    /// use dashboard_core::display::damage::DamagePlan;
    /// let black = FrameBuffer::new();
    /// assert!(
    ///     DamagePlan::between(&black, &black).is_empty(),
    ///     "skip unchanged pixels"
    /// );
    /// ```
    #[inline]
    #[must_use = "An empty plan needs no panel access"]
    pub fn is_empty(&self) -> bool { self.regions.is_empty() }

    /// Returns whether this is exactly one native full-frame region.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::FrameBuffer;
    /// use dashboard_core::display::damage::DamagePlan;
    /// let black = FrameBuffer::new();
    /// let mut white = FrameBuffer::new();
    /// white.fill(0xFF);
    /// assert!(
    ///     DamagePlan::between(&black, &white).is_full(),
    ///     "large update"
    /// );
    /// ```
    #[inline]
    #[must_use = "Rotation requires a complete transfer"]
    pub fn is_full(&self) -> bool { self.regions.as_slice() == [Region::full_in(self.geometry)] }

    /// Returns total RGB565 payload bytes, zero through 153,600, excluding commands.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::damage::DamagePlan;
    /// assert_eq!(DamagePlan::full().bytes(), 153_600, "RGB565 payload");
    /// ```
    #[inline]
    #[must_use = "Account for the RGB565 payload"]
    pub fn bytes(&self) -> usize { self.regions.iter().map(|region| region.bytes()).sum() }

    /// Returns the number of contiguous payload writes, at most 128 for generated plans.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::FrameBuffer;
    /// use dashboard_core::display::damage::DamagePlan;
    /// let black = FrameBuffer::new();
    /// assert_eq!(
    ///     DamagePlan::between(&black, &black).transfer_count(),
    ///     0,
    ///     "no bus activity"
    /// );
    /// ```
    #[inline]
    #[must_use = "Use this count when budgeting payload starts"]
    pub fn transfer_count(&self) -> usize { self.regions.iter().map(|region| region.payload_ranges().count()).sum() }
}

/// Comparison loops require complete tiles without partial edge reads.
const _: () = assert!(
    WIDTH.is_multiple_of(16) && HEIGHT.is_multiple_of(16) && TILE == 16,
    "both axes must contain complete 16-pixel tiles"
);

/// History admission failure; rejected operations preserve the previous history.
///
/// # Examples
///
/// ```
/// use dashboard_core::display::damage::{GenerationError, PanelHistory};
/// use dashboard_core::display::pipeline::{BufferId, FrameToken};
/// let mut history = PanelHistory::new();
/// let token = FrameToken {
///     buffer: BufferId::First,
///     sequence: 1,
/// };
/// assert_eq!(
///     history.queue(token, None),
///     Err(GenerationError::Stale),
///     "unknown render"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GenerationError {
    /// A pending transfer owns this render buffer or occupies the queue slot.
    Busy,
    /// Generation is obsolete, mismatched, duplicated or out of sequence.
    Stale,
    /// Partial reference is modified, not completed, same-buffer or differently oriented.
    WrongBase,
}

/// Only one panel history may authorize a partial update against the completed base.
impl !Copy for PanelHistory {}

/// Pixel generations are independent of buffer availability. A free lease is
/// only a panel reference while its exact completed generation is unchanged.
///
/// # Examples
///
/// ```
/// use dashboard_core::display::damage::PanelHistory;
/// use dashboard_core::display::pipeline::{BufferId, FrameToken};
/// let mut history = PanelHistory::new();
/// let token = FrameToken {
///     buffer: BufferId::First,
///     sequence: 1,
/// };
/// assert_eq!(history.begin_render(token), Ok(()), "lease A");
/// assert_eq!(history.queue(token, None), Ok(()), "full transfer");
/// assert_eq!(history.complete(token), Ok(()), "transfer completed");
/// assert_eq!(
///     history.reference(),
///     Some(token),
///     "completed pixels retained"
/// );
/// ```
#[derive(Debug)]
pub struct PanelHistory {
    /// Latest render identity assigned to each buffer, even if later discarded.
    buffers: [Option<FrameToken>; 2],
    /// Immutable orientation assigned when each current buffer generation began.
    orientations: [Orientation; 2],
    /// Address mode of the last successfully completed transfer, if any.
    panel_orientation: Option<Orientation>,
    /// Last completed panel generation; its former buffer may since be overwritten.
    panel: Option<FrameToken>,
    /// At most one submitted generation awaiting completion.
    pending: Option<FrameToken>,
    /// Greatest admitted render ID; render order is global across both buffers.
    last_sequence: u64,
}

impl Default for PanelHistory {
    /// Returns empty history with no trusted panel contents.
    #[inline]
    fn default() -> Self { Self::new() }
}
impl PanelHistory {
    /// Returns initial history; the first transfer requires no partial base.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::damage::PanelHistory;
    /// assert_eq!(
    ///     PanelHistory::new().reference(),
    ///     None,
    ///     "first render needs a full update"
    /// );
    /// ```
    #[inline]
    #[must_use = "Use the validated panel region or initialized history"]
    pub const fn new() -> Self {
        Self {
            buffers: [None; 2],
            orientations: [Orientation::Landscape; 2],
            panel_orientation: None,
            panel: None,
            pending: None,
            last_sequence: 0,
        }
    }

    /// Admits landscape `token` before drawing, invalidating its old pixel identity.
    /// Returns success or the busy/stale errors of [`Self::begin_render_in`].
    ///
    /// # Errors
    ///
    /// Return `Busy` if DMA owns the buffer or `Stale` for a reused generation.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::damage::{GenerationError, PanelHistory};
    /// use dashboard_core::display::pipeline::{BufferId, FrameToken};
    /// let mut history = PanelHistory::new();
    /// let token = FrameToken {
    ///     buffer: BufferId::First,
    ///     sequence: 1,
    /// };
    /// assert_eq!(history.begin_render(token), Ok(()), "lease A");
    /// assert_eq!(
    ///     history.begin_render(token),
    ///     Err(GenerationError::Stale),
    ///     "duplicate generation"
    /// );
    /// ```
    #[inline]
    pub fn begin_render(
        &mut self,
        token: FrameToken,
    ) -> Result<(), GenerationError> {
        self.begin_render_in(token, Orientation::Landscape)
    }

    /// Records new `token` with `orientation` before any pixel mutation. Returns
    /// `Busy` if its buffer is pending, `Stale` if the ID is not globally newer,
    /// or success. Discarded renders still consume IDs and invalidate old references.
    ///
    /// # Errors
    ///
    /// Reject writes to the pending buffer and any zero, repeated or decreasing sequence before changing history.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::Orientation;
    /// use dashboard_core::display::damage::{GenerationError, PanelHistory};
    /// use dashboard_core::display::pipeline::{BufferId, FrameToken};
    /// let mut history = PanelHistory::new();
    /// let token = FrameToken {
    ///     buffer: BufferId::First,
    ///     sequence: 1,
    /// };
    /// assert_eq!(history.begin_render(token), Ok(()), "lease A");
    /// assert_eq!(history.queue(token, None), Ok(()), "full transfer");
    /// assert_eq!(
    ///     history.begin_render_in(
    ///         FrameToken {
    ///             sequence: 2,
    ///             ..token
    ///         },
    ///         Orientation::Portrait
    ///     ),
    ///     Err(GenerationError::Busy),
    ///     "pending DMA owns A"
    /// );
    /// ```
    #[inline]
    pub fn begin_render_in(
        &mut self,
        token: FrameToken,
        orientation: Orientation,
    ) -> Result<(), GenerationError> {
        if self.pending.is_some_and(|pending| pending.buffer == token.buffer) {
            return Err(GenerationError::Busy);
        }
        if token.sequence <= self.last_sequence {
            return Err(GenerationError::Stale);
        }
        let slot = token.buffer.index();
        let generation = self.buffers.get_mut(slot).ok_or(GenerationError::Stale)?;
        let mounting = self.orientations.get_mut(slot).ok_or(GenerationError::Stale)?;
        *generation = Some(token);
        *mounting = orientation;
        self.last_sequence = token.sequence;
        Ok(())
    }

    /// Return the mounting recorded for the current generation of `buffer`.
    /// Callers must verify the generation before using it as a transfer base.
    ///
    /// A pending portrait B takes precedence over a completed landscape A.
    /// See [`render_transition_follows_pending_orientation_before_old_completion`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/host/tests/panel_damage.rs).
    const fn orientation(
        &self,
        buffer: BufferId,
    ) -> Orientation {
        match buffer {
            BufferId::First => self.orientations[0],
            BufferId::Second => self.orientations[1],
        }
    }

    /// Returns the completed generation only while its buffer remains unmodified;
    /// `None` means no trustworthy in-memory copy of current panel pixels.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::damage::PanelHistory;
    /// use dashboard_core::display::pipeline::{BufferId, FrameToken};
    /// let mut history = PanelHistory::new();
    /// let token = FrameToken {
    ///     buffer: BufferId::First,
    ///     sequence: 1,
    /// };
    /// assert_eq!(history.begin_render(token), Ok(()), "lease A");
    /// assert_eq!(history.queue(token, None), Ok(()), "full transfer");
    /// assert_eq!(history.complete(token), Ok(()), "transfer completed");
    /// assert_eq!(
    ///     history.begin_render(FrameToken {
    ///         sequence: 2,
    ///         ..token
    ///     }),
    ///     Ok(()),
    ///     "reuse A"
    /// );
    /// assert_eq!(history.reference(), None, "old pixels no longer available");
    /// ```
    #[inline]
    #[must_use = "Compare pixels only against an unmodified completed buffer"]
    pub fn reference(&self) -> Option<FrameToken> {
        self.panel
            .filter(|token| self.buffers.get(token.buffer.index()).copied().flatten() == Some(*token))
    }

    /// Returns the last completed orientation, or `None` before any completion.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::Orientation;
    /// use dashboard_core::display::damage::PanelHistory;
    /// use dashboard_core::display::pipeline::{BufferId, FrameToken};
    /// let mut history = PanelHistory::new();
    /// let token = FrameToken {
    ///     buffer: BufferId::First,
    ///     sequence: 1,
    /// };
    /// assert_eq!(history.begin_render(token), Ok(()), "lease A");
    /// assert_eq!(history.queue(token, None), Ok(()), "full transfer");
    /// assert_eq!(
    ///     history.panel_orientation(),
    ///     None,
    ///     "queued but still pending"
    /// );
    /// assert_eq!(history.complete(token), Ok(()), "transfer completed");
    /// assert_eq!(
    ///     history.panel_orientation(),
    ///     Some(Orientation::Landscape),
    ///     "committed mount"
    /// );
    /// ```
    #[inline]
    #[must_use = "A completed transfer determines the panel address mode"]
    pub const fn panel_orientation(&self) -> Option<Orientation> { self.panel_orientation }

    /// The mode that will precede the next submitted frame. Rendering can run
    /// ahead of completion, so the pending request takes precedence over the
    /// current panel. Merely rendering or discarding a frame never changes it.
    /// Returns `None` only before any submission or completed transfer.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::Orientation;
    /// use dashboard_core::display::damage::PanelHistory;
    /// use dashboard_core::display::pipeline::{BufferId, FrameToken};
    /// let mut history = PanelHistory::new();
    /// let token = FrameToken {
    ///     buffer: BufferId::First,
    ///     sequence: 1,
    /// };
    /// assert_eq!(history.begin_render(token), Ok(()), "lease A");
    /// assert_eq!(history.queue(token, None), Ok(()), "full transfer");
    /// assert_eq!(
    ///     history.target_orientation(),
    ///     Some(Orientation::Landscape),
    ///     "pending address mode"
    /// );
    /// assert_eq!(history.panel_orientation(), None, "no completion yet");
    /// ```
    #[inline]
    #[must_use = "The pending mode precedes the next transfer"]
    pub fn target_orientation(&self) -> Option<Orientation> {
        self.pending
            .map(|token| self.orientation(token.buffer))
            .or(self.panel_orientation)
    }

    /// Returns an unmodified completed base with exactly `orientation`, including
    /// inversion, or `None` if either its pixels or address mode cannot be reused.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::Orientation;
    /// use dashboard_core::display::damage::PanelHistory;
    /// use dashboard_core::display::pipeline::{BufferId, FrameToken};
    /// let mut history = PanelHistory::new();
    /// let token = FrameToken {
    ///     buffer: BufferId::First,
    ///     sequence: 1,
    /// };
    /// assert_eq!(history.begin_render(token), Ok(()), "lease A");
    /// assert_eq!(history.queue(token, None), Ok(()), "full transfer");
    /// assert_eq!(history.complete(token), Ok(()), "transfer completed");
    /// assert_eq!(
    ///     history.reference_for(Orientation::LandscapeInverted),
    ///     None,
    ///     "inversion needs full refresh"
    /// );
    /// ```
    #[inline]
    #[must_use = "The partial base must have exactly the requested orientation"]
    pub fn reference_for(
        &self,
        orientation: Orientation,
    ) -> Option<FrameToken> {
        self.reference().filter(|_| self.panel_orientation == Some(orientation))
    }

    /// Queues current `token` with optional completed `base`. `None` declares a
    /// full transfer; a partial base must be a distinct, unmodified buffer with
    /// matching orientation. Returns success or busy/stale/wrong-base errors.
    /// Does not inspect the actual damage plan; callers enforce full-plan intent.
    ///
    /// # Errors
    ///
    /// Reject an occupied transfer lane, a stale render or a mismatched partial base. No failed request is queued.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::Orientation;
    /// use dashboard_core::display::damage::{GenerationError, PanelHistory};
    /// use dashboard_core::display::pipeline::{BufferId, FrameToken};
    /// let mut history = PanelHistory::new();
    /// let token = FrameToken {
    ///     buffer: BufferId::First,
    ///     sequence: 1,
    /// };
    /// assert_eq!(history.begin_render(token), Ok(()), "lease A");
    /// assert_eq!(history.queue(token, None), Ok(()), "full transfer");
    /// assert_eq!(history.complete(token), Ok(()), "transfer completed");
    /// let next = FrameToken {
    ///     buffer: BufferId::Second,
    ///     sequence: 2,
    /// };
    /// assert_eq!(
    ///     history.begin_render_in(next, Orientation::Portrait),
    ///     Ok(()),
    ///     "rotate"
    /// );
    /// assert_eq!(
    ///     history.queue(next, Some(token)),
    ///     Err(GenerationError::WrongBase),
    ///     "mounting mismatch"
    /// );
    /// assert_eq!(history.queue(next, None), Ok(()), "retry as full");
    /// ```
    #[inline]
    pub fn queue(
        &mut self,
        token: FrameToken,
        base: Option<FrameToken>,
    ) -> Result<(), GenerationError> {
        if self.pending.is_some() {
            return Err(GenerationError::Busy);
        }
        if self.buffers.get(token.buffer.index()).copied().flatten() != Some(token)
            || self.panel.is_some_and(|panel| token.sequence <= panel.sequence)
        {
            return Err(GenerationError::Stale);
        }
        if base.is_some()
            && (base != self.reference_for(self.orientation(token.buffer))
                || base.is_some_and(|reference| reference.buffer == token.buffer))
        {
            return Err(GenerationError::WrongBase);
        }
        self.pending = Some(token);
        Ok(())
    }

    /// Commits exactly pending `token` as panel contents and clears the pending
    /// slot. Returns success or `Stale`; software completion must be established
    /// by the transfer owner before calling this, not inferred from elapsed time.
    ///
    /// # Errors
    ///
    /// Return `Stale` for a late, duplicate or unsubmitted completion without changing the panel reference.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::display::damage::{GenerationError, PanelHistory};
    /// use dashboard_core::display::pipeline::{BufferId, FrameToken};
    /// let mut history = PanelHistory::new();
    /// let token = FrameToken {
    ///     buffer: BufferId::First,
    ///     sequence: 1,
    /// };
    /// assert_eq!(history.begin_render(token), Ok(()), "lease A");
    /// assert_eq!(history.queue(token, None), Ok(()), "full transfer");
    /// assert_eq!(history.complete(token), Ok(()), "transfer completed");
    /// assert_eq!(
    ///     history.complete(token),
    ///     Err(GenerationError::Stale),
    ///     "duplicate completion"
    /// );
    /// ```
    #[inline]
    pub fn complete(
        &mut self,
        token: FrameToken,
    ) -> Result<(), GenerationError> {
        if self.pending != Some(token) || self.buffers.get(token.buffer.index()).copied().flatten() != Some(token) {
            return Err(GenerationError::Stale);
        }
        self.pending = None;
        self.panel = Some(token);
        self.panel_orientation = Some(self.orientation(token.buffer));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    //! Exercise exact panel budgets and non-wrapping generation admission.
    use super::{BufferId, DamagePlan, FrameBuffer, FrameToken, GenerationError, PanelHistory};

    /// Eight narrow tile bands merge into 128 payloads. A ninth requires a full update.
    ///
    /// # Panics
    ///
    /// Panics if either side of the 128-transfer cutoff produces an incorrect plan.
    #[test]
    fn narrow_band_transfer_limit() {
        let previous = FrameBuffer::new();
        let mut current = FrameBuffer::new();
        for row in current.as_chunks_mut::<640>().0.iter_mut().step_by(16).take(8) {
            if let Some(pixel) = row.first_mut() {
                *pixel = 1;
            }
        }
        let plan = DamagePlan::between(&previous, &current);
        assert_eq!(plan.regions().len(), 1, "adjacent bands share a window");
        assert_eq!(plan.bytes(), 4096, "16 by 128 RGB565 pixels");
        assert_eq!(plan.transfer_count(), 128, "inclusive payload limit");
        if let Some(pixel) = current.get_mut(81_920) {
            *pixel = 1;
        }
        assert!(
            DamagePlan::between(&previous, &current).is_full(),
            "ninth band exceeds transfer budget"
        );
    }

    /// Exhaustion at the greatest ID rejects wrap and delayed completion without retiring the pending write.
    ///
    /// # Panics
    ///
    /// Panics if history accepts a wrapped generation or loses the final pending frame.
    #[test]
    fn sequence_exhaustion_preserves_pending_frame() {
        let mut history = PanelHistory::new();
        let last = FrameToken {
            buffer: BufferId::First,
            sequence: u64::MAX,
        };
        let wrapped = FrameToken {
            buffer: BufferId::Second,
            sequence: 0,
        };
        assert_eq!(history.begin_render(last), Ok(()), "final nonzero generation");
        assert_eq!(history.queue(last, None), Ok(()), "last frame pending");
        assert_eq!(
            history.begin_render(wrapped),
            Err(GenerationError::Stale),
            "wrapped identity"
        );
        assert_eq!(
            history.complete(wrapped),
            Err(GenerationError::Stale),
            "unrelated completion"
        );
        assert_eq!(history.complete(last), Ok(()), "actual completion still accepted");
        assert_eq!(history.reference(), Some(last), "retain trusted base");
    }
}
