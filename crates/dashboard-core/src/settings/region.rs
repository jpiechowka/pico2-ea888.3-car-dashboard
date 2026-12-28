//! Physical CS0 offsets, checked before reaching any HAL flash operation.
//!
//! # Examples
//!
//! ```rust
//! use dashboard_core::settings::region::{BASE, Range};
//! assert_eq!(
//!     Range::program(0).map(|range| range.start()),
//!     Some(BASE),
//!     "first page"
//! );
//! assert!(Range::program(1).is_none(), "unaligned page");
//! ```
use super::{PAGE_BYTES, PAGE_SIZE, SECTOR_BYTES, SECTOR_SIZE, STORAGE_BYTES};
/// Physical CS0 flash byte offset of the two-sector settings reservation, excluding XIP base.
pub const BASE: u32 = 0x001F_E000;

/// Checked nonempty physical half-open range wholly inside the settings reservation.
///
/// # Examples
///
/// ```rust
/// use dashboard_core::settings::region::Range;
/// assert_eq!(
///     Range::read(8191, 1).map(|range| range.end()),
///     Some(0x0020_0000),
///     "last byte"
/// );
/// ```
#[derive(Copy, Clone, Debug)]
pub struct Range {
    /// Inclusive physical byte offset, at least [`BASE`].
    start: u32,
    /// Exclusive physical byte offset, at most `BASE` plus `STORAGE_SIZE`.
    end: u32,
}
impl Range {
    /// Returns the physical range for reservation-relative `offset` and byte `length`.
    /// Zero length, usize-to-u32 loss, addition overflow or end beyond the reservation
    /// returns `None`; read offsets need no page/sector alignment.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::settings::region::{BASE, Range};
    /// assert_eq!(
    ///     Range::read(0, 1).map(|range| range.start()),
    ///     Some(BASE),
    ///     "first byte"
    /// );
    /// assert!(Range::read(8191, 2).is_none(), "past reservation");
    /// ```
    #[must_use = "reject unreserved reads"]
    #[inline]
    pub fn read(
        offset: u32,
        length: usize,
    ) -> Option<Self> {
        let width = u32::try_from(length).ok()?;
        let end = offset.checked_add(width)?;
        if width == 0 || end > u32::from(STORAGE_BYTES) {
            return None;
        }
        Some(Self {
            start: BASE.checked_add(offset)?,
            end: BASE.checked_add(end)?,
        })
    }

    /// Returns one page's physical range for reservation-relative `offset`, or `None`
    /// unless page-aligned and wholly inside the reservation. Performs no programming.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::settings::region::Range;
    /// assert!(Range::program(255).is_none(), "unaligned");
    /// assert_eq!(
    ///     Range::program(7936).map(|range| range.end()),
    ///     Some(0x0020_0000),
    ///     "last page"
    /// );
    /// ```
    #[must_use = "reject unaligned or unreserved writes"]
    #[inline]
    pub fn program(offset: u32) -> Option<Self> {
        offset.is_multiple_of(u32::from(PAGE_BYTES)).then_some(())?;
        Self::read(offset, PAGE_SIZE)
    }

    /// Returns one sector's physical range for reservation-relative `offset`, or `None`
    /// unless sector-aligned and wholly inside the reservation. Performs no erasure.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::settings::region::Range;
    /// assert_eq!(
    ///     Range::erase(4096).map(|range| range.start()),
    ///     Some(0x001F_F000),
    ///     "second sector"
    /// );
    /// assert!(Range::erase(8192).is_none(), "outside reservation");
    /// ```
    #[must_use = "erase only a checked sector"]
    #[inline]
    pub fn erase(offset: u32) -> Option<Self> {
        offset.is_multiple_of(u32::from(SECTOR_BYTES)).then_some(())?;
        Self::read(offset, SECTOR_SIZE)
    }

    /// Returns `self`'s inclusive physical CS0 byte offset, not an XIP virtual address.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::settings::region::Range;
    /// assert!(matches!(Range::read(1,2),Some(region) if Range::start(&region)==0x001f_e001),"inclusive address");
    /// ```
    #[must_use = "use the physical start offset"]
    #[inline]
    pub const fn start(&self) -> u32 { self.start }

    /// Returns `self`'s exclusive physical CS0 byte offset.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_core::settings::region::Range;
    /// assert!(matches!(Range::read(1,2),Some(region) if Range::end(&region)==0x001f_e003),"exclusive address");
    /// ```
    #[must_use = "respect the exclusive end"]
    #[inline]
    pub const fn end(&self) -> u32 { self.end }
}
