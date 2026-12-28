//! Known standard data frames with an explicit length, independent of raw receives.
/// Invalid classical standard-data frame representation or bridge serialization.
///
/// # Examples
///
/// ```
/// use dashboard_core::diagnostics::{CanFrame, FrameError};
/// assert_eq!(
///     CanFrame::new(0x800, &[]),
///     Err(FrameError::Identifier),
///     "extended ID rejected"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameError {
    /// Identifier exceeds the 11-bit standard CAN range.
    Identifier,
    /// Payload exceeds eight bytes or is not exactly DLC8 for Longan TX14.
    Length,
}

/// Standard CAN data frame with a known DLC. No remote or extended frames.
/// Longan RX12 does not carry enough information to construct this implicitly.
///
/// # Examples
///
/// ```
/// use dashboard_core::diagnostics::{CanFrame, FrameError};
/// let frame = CanFrame::new(0x7E8, &[1]);
/// assert_eq!(
///     frame.and_then(|value| value.longan_tx()),
///     Err(FrameError::Length),
///     "no automatic padding"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CanFrame {
    /// Standard 11-bit CAN identifier, at most 0x7FF.
    id: u16,
    /// Initialized payload storage; only the first len bytes belong to the frame.
    data: [u8; 8],
    /// Known data length code interpreted as byte length, zero through eight.
    len: u8,
}
impl CanFrame {
    /// Returns a standard data frame for 11-bit `id` and zero-to-eight `bytes`,
    /// copying the payload and zeroing unused storage. No traffic is sent.
    ///
    /// # Errors
    /// Rejects identifiers above 0x7FF before checking the eight-byte limit.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::{CanFrame, FrameError};
    /// assert_eq!(
    ///     CanFrame::new(0x7FF, &[]).map(|entry| entry.id()),
    ///     Ok(0x7FF),
    ///     "largest standard ID"
    /// );
    /// assert_eq!(
    ///     CanFrame::new(1, &[0; 9]),
    ///     Err(FrameError::Length),
    ///     "nine bytes"
    /// );
    /// ```
    #[inline]
    pub fn new(
        id: u16,
        bytes: &[u8],
    ) -> Result<Self, FrameError> {
        if id > 0x7FF {
            return Err(FrameError::Identifier);
        }
        if bytes.len() > 8 {
            return Err(FrameError::Length);
        }
        let mut data = [0; 8];
        data.get_mut(..bytes.len())
            .ok_or(FrameError::Length)?
            .copy_from_slice(bytes);
        Ok(Self {
            id,
            data,
            len: u8::try_from(bytes.len()).map_err(|_overflow| FrameError::Length)?,
        })
    }

    /// Returns the validated standard CAN identifier.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::CanFrame;
    /// let id = CanFrame::new(0x7E8, &[]).map(|frame| CanFrame::id(&frame));
    /// assert_eq!(id, Ok(0x7E8), "responder ID");
    /// ```
    #[must_use = "Check the sender or destination identifier."]
    #[inline]
    pub const fn id(&self) -> u16 { self.id }

    /// Returns exactly the known DLC payload, excluding initialized unused tail bytes.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::CanFrame;
    /// let frame = CanFrame::new(1, &[1, 2]);
    /// assert!(frame.is_ok(), "valid frame");
    /// if let Ok(entry) = frame {
    ///     assert_eq!(CanFrame::data(&entry), &[1, 2], "no padded tail");
    /// }
    /// ```
    #[must_use = "Use only the bytes covered by the frame length."]
    #[inline]
    pub fn data(&self) -> &[u8] { self.data.split_at(usize::from(self.len).min(self.data.len())).0 }

    /// The published Longan firmware always transmits DLC8. Reject shorter
    /// frames rather than changing their semantics by silently adding padding.
    ///
    /// Returns TX14 bytes: big-endian 32-bit ID, zero EXT/RTR flags, eight data
    /// bytes. See
    /// [Longan protocol](https://docs.longan-labs.cc/1030001/#working-mode).
    ///
    /// # Errors
    /// Rejects any payload shorter than eight bytes. No padding is inferred.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::{CanFrame, FrameError};
    /// let full = CanFrame::new(0x7E0, &[2, 1, 0, 0, 0, 0, 0, 0]);
    /// assert_eq!(
    ///     full.and_then(|frame| CanFrame::longan_tx(&frame)),
    ///     Ok([0, 0, 7, 0xE0, 0, 0, 2, 1, 0, 0, 0, 0, 0, 0]),
    ///     "TX14 layout"
    /// );
    /// let short = CanFrame::new(0x7E0, &[2, 1, 0]);
    /// assert_eq!(
    ///     short.and_then(|frame| CanFrame::longan_tx(&frame)),
    ///     Err(FrameError::Length),
    ///     "short frame"
    /// );
    /// ```
    #[inline]
    pub fn longan_tx(&self) -> Result<[u8; 14], FrameError> {
        if self.len != 8 {
            return Err(FrameError::Length);
        }
        let mut bytes = [0; 14];
        bytes[..4].copy_from_slice(&u32::from(self.id).to_be_bytes());
        bytes[6..].copy_from_slice(&self.data);
        Ok(bytes)
    }
}
