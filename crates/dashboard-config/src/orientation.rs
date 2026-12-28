//! Logical panel geometry shared by validation, rendering and editor hit tests.
use serde::{Deserialize, Serialize};

/// Mounting direction. Portrait assumes a clockwise turn from landscape;
/// inverted variants turn the corresponding mounting direction by 180 degrees.
///
/// # Examples
///
/// ```
/// use dashboard_config::Orientation;
/// assert_eq!(
///     Orientation::default(),
///     Orientation::Landscape,
///     "native mounting"
/// );
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Orientation {
    #[default]
    /// Native 320×240, four-column/two-row mounting.
    Landscape,
    /// Clockwise 240×320, two-column/four-row mounting.
    Portrait,
    /// Landscape with a 180-degree mounting reversal; logical geometry is unchanged.
    LandscapeInverted,
    /// Portrait with a 180-degree mounting reversal; logical geometry is unchanged.
    PortraitInverted,
}

impl Orientation {
    /// Stable editor enumeration, with each logical shape followed later by its reversal.
    pub const ALL: [Self; 4] = [
        Self::Landscape,
        Self::Portrait,
        Self::LandscapeInverted,
        Self::PortraitInverted,
    ];

    /// Deserialize `deserializer` into an explicit orientation or inheritance `None`.
    ///
    /// Used with `deserialize_with` so an absent JSON property is an error while
    /// explicit `null` is accepted; malformed enum values return the deserializer error.
    ///
    /// # Errors
    /// Missing keys or malformed orientations fail deserialization.
    ///
    /// Malformed orientation attributes fail strict import in
    /// [`orientation_unknowns_duplicates_and_legacy_field_injection_fail`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-config/tests/orientation.rs).
    pub(crate) fn required_override<'de, D>(deserializer: D) -> Result<Option<Self>, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        Option::<Self>::deserialize(deserializer)
    }

    /// Return the logical shape, discarding only the mounting-reversal flag.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::{Geometry, Orientation};
    /// assert_eq!(
    ///     Orientation::PortraitInverted.geometry(),
    ///     Geometry::Portrait,
    ///     "reversal preserves shape"
    /// );
    /// ```
    #[inline]
    #[must_use = "resolve logical geometry separately from mounting reversal"]
    pub const fn geometry(self) -> Geometry {
        match self {
            Self::Landscape | Self::LandscapeInverted => Geometry::Landscape,
            Self::Portrait | Self::PortraitInverted => Geometry::Portrait,
        }
    }

    /// Return whether the physical mounting reverses both panel axes.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::Orientation;
    /// assert!(
    ///     Orientation::LandscapeInverted.inverted(),
    ///     "physical reversal"
    /// );
    /// assert!(!Orientation::Portrait.inverted(), "quarter-turn only");
    /// ```
    #[inline]
    #[must_use = "preserve the physical mounting flip"]
    pub const fn inverted(self) -> bool { matches!(self, Self::LandscapeInverted | Self::PortraitInverted) }
}

/// Only the two native panel shapes are admitted. Both contain 76,800 pixels.
///
/// # Examples
///
/// ```
/// use dashboard_config::Geometry;
/// assert_eq!(Geometry::Portrait.columns(), 2, "portrait has two columns");
/// assert_eq!(Geometry::Portrait.rows(), 4, "portrait has four rows");
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Geometry {
    #[default]
    /// 320×240 pixels with four columns and two dashboard rows.
    Landscape,
    /// 240×320 pixels with two columns and four dashboard rows.
    Portrait,
}

impl Geometry {
    /// Both supported shapes; neither changes the framebuffer pixel count.
    pub const ALL: [Self; 2] = [Self::Landscape, Self::Portrait];
    /// Header height in pixels, excluded from dashboard placement and hit tests.
    pub const HEADER_HEIGHT: u16 = 26;
    /// Fixed framebuffer pixel count for either shape; RGB565 needs twice these bytes.
    pub const PIXELS: usize = 320 * 240;

    /// Return logical horizontal pixels, before physical mounting reversal.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::Geometry;
    /// assert_eq!(Geometry::Landscape.width(), 320, "landscape pixels");
    /// ```
    #[inline]
    #[must_use = "use the logical panel width for clipping"]
    pub const fn width(self) -> u16 {
        match self {
            Self::Landscape => 320,
            Self::Portrait => 240,
        }
    }

    /// Return logical vertical pixels, including the header.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::Geometry;
    /// assert_eq!(
    ///     Geometry::Portrait.height(),
    ///     320,
    ///     "portrait pixels include header"
    /// );
    /// ```
    #[inline]
    #[must_use = "use the logical panel height for clipping"]
    pub const fn height(self) -> u16 {
        match self {
            Self::Landscape => 240,
            Self::Portrait => 320,
        }
    }

    /// Return dashboard grid columns; the grid always contains eight cells.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::Geometry;
    /// assert_eq!(Geometry::Landscape.columns(), 4, "four widgets across");
    /// ```
    #[inline]
    #[must_use = "check the horizontal grid boundary"]
    pub const fn columns(self) -> u8 {
        match self {
            Self::Landscape => 4,
            Self::Portrait => 2,
        }
    }

    /// Return dashboard rows below the fixed header.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::Geometry;
    /// assert_eq!(Geometry::Landscape.rows(), 2, "two rows of cells");
    /// ```
    #[inline]
    #[must_use = "check the vertical grid boundary"]
    pub const fn rows(self) -> u8 {
        match self {
            Self::Landscape => 2,
            Self::Portrait => 4,
        }
    }

    /// Return the pixel boundary for `row` in `0..=rows()`, including the final edge.
    /// Larger indices return `None`; integer division distributes leftover pixels.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::Geometry;
    /// let grid = Geometry::Portrait;
    /// assert_eq!(grid.row_edge(1), Some(99), "first uneven row");
    /// assert_eq!(grid.row_edge(4), Some(320), "final edge");
    /// assert_eq!(grid.row_edge(5), None, "outside the panel");
    /// ```
    #[inline]
    #[must_use = "reject an unavailable row edge"]
    pub const fn row_edge(
        self,
        row: u8,
    ) -> Option<u16> {
        // Preserve the integer partition at each shared border, including
        // the alternating 73- and 74-pixel portrait rows below the header.
        match (self, row) {
            (_, 0) => Some(Self::HEADER_HEIGHT),
            (Self::Landscape, 1) => Some(133),
            (Self::Landscape, 2) | (Self::Portrait, 4) => Some(self.height()),
            (Self::Portrait, 1) => Some(99),
            (Self::Portrait, 2) => Some(173),
            (Self::Portrait, 3) => Some(246),
            _ => None,
        }
    }

    /// Return the pixel boundary for `column` in `0..=columns()`, else `None`.
    /// The final boundary is the exclusive right edge at `width()`.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::Geometry;
    /// let grid = Geometry::Landscape;
    /// assert_eq!(grid.column_edge(4), Some(320), "exclusive right edge");
    /// assert_eq!(grid.column_edge(5), None, "unavailable column");
    /// ```
    #[inline]
    #[must_use = "reject an unavailable column edge"]
    pub const fn column_edge(
        self,
        column: u8,
    ) -> Option<u16> {
        match (self, column) {
            (_, 0) => Some(0),
            (Self::Landscape, 1) => Some(80),
            (Self::Landscape, 2) => Some(160),
            (Self::Landscape, 3) => Some(240),
            (Self::Portrait, 1) => Some(120),
            (Self::Landscape, 4) | (Self::Portrait, 2) => Some(self.width()),
            _ => None,
        }
    }

    /// Return `(column, row)` containing logical pixel coordinates `x`, `y`.
    /// Uses placement's half-open integer edges, including uneven rows. Header,
    /// negative and outside coordinates return `None`; mounting is resolved by callers.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_config::Geometry;
    /// let grid = Geometry::Portrait;
    /// assert_eq!(
    ///     grid.cell_at(120, 99),
    ///     Some((1, 1)),
    ///     "border goes to the next cell"
    /// );
    /// assert_eq!(grid.cell_at(120, 25), None, "header is not a cell");
    /// ```
    #[inline]
    #[must_use = "ignore points outside the grid"]
    pub fn cell_at(
        self,
        x: i32,
        y: i32,
    ) -> Option<(u8, u8)> {
        if x < 0_i32
            || y < i32::from(Self::HEADER_HEIGHT)
            || x >= i32::from(self.width())
            || y >= i32::from(self.height())
        {
            return None;
        }
        let column = (0..self.columns())
            .zip(1..=self.columns())
            .find_map(|(index, edge)| (x < i32::from(self.column_edge(edge)?)).then_some(index))?;
        let row = (0..self.rows())
            .zip(1..=self.rows())
            .find_map(|(index, edge)| (y < i32::from(self.row_edge(edge)?)).then_some(index))?;
        Some((column, row))
    }
}
