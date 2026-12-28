//! Generic OBD capabilities and exact-width admitted quantity decoders.
//!
//! Reviewed generic Mode01 subset. Wideband/MAP scaling and manufacturer DIDs
//! remain unqualified; no guessed conversion can produce a live sample here.
//! Conversion cross-checks: [python-OBD temperature decoder](https://github.com/brendan-w/python-OBD/blob/a378bdd81d58c67d08050e4244173a9a7dbda73d/obd/decoders.py)
//! and [ELMduino Mode01 voltage implementation](https://github.com/PowerBroker2/ELMduino/blob/e9d6b55fd63f4afd7789d0981861e9990cdfcd8e/src/ELMduino.cpp).
//! These implementation references do not qualify any particular ECU.
use crate::samples::Quantity;

/// Capability evidence, keeping absent responses distinct from an explicit cleared bit.
///
/// # Examples
///
/// ```
/// use dashboard_core::diagnostics::obd::{Capabilities, Support};
/// let caps = Capabilities::new(0x7E8, 1);
/// assert_eq!(
///     caps.map(|pages| pages.supported(5)),
///     Ok(Support::Unknown),
///     "no page yet"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Support {
    /// Required page has not been received or lies beyond the retained pages.
    Unknown,
    /// The admitted responder advertised the PID.
    Supported,
    /// An admitted bitmap clears the PID or a prerequisite continuation bit.
    Unsupported,
}
/// Rejected capability evidence; existing pages remain unchanged.
///
/// # Examples
///
/// ```
/// use dashboard_core::diagnostics::obd::{Capabilities, CapabilityError};
/// let result = Capabilities::new(0x7E8, 3).and_then(|mut caps| caps.record_page(0x7E8, 2, 0, 0));
/// assert_eq!(result, Err(CapabilityError::Source), "stale epoch");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CapabilityError {
    /// Invalid OBD responder identifier, or evidence from another responder/epoch.
    Source,
    /// Bitmap base is not 0x00, 0x20 or 0x40.
    Page,
    /// Previous pages have not positively advertised this continuation page.
    Unadvertised,
    /// A previously recorded page changed within the same epoch.
    Changed,
}
/// Three immutable-once-recorded Mode 01 capability pages for one responder/epoch.
///
/// # Examples
///
/// ```
/// use dashboard_core::diagnostics::obd::{Capabilities, Support};
/// let result = Capabilities::new(0x7EF, 8).and_then(|mut caps| {
///     caps.record_page(0x7EF, 8, 0, 0x8000_0000)?;
///     Ok((caps.supported(1), caps.supported(0x42)))
/// });
/// assert_eq!(
///     result,
///     Ok((Support::Supported, Support::Unsupported)),
///     "no continuation page"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capabilities {
    /// Standard OBD response identifier in 0x7E8..=0x7EF.
    ecu: u16,
    /// Caller-owned transaction/session generation; no numeric value is reserved here.
    epoch: u64,
    /// Big-endian decoded bitmaps for bases 0x00, 0x20 and 0x40; None means absent.
    pages: [Option<u32>; 3],
}
impl Capabilities {
    /// Returns empty evidence bound to `ecu` in 0x7E8..=0x7EF and opaque `epoch`,
    /// or Source for an identifier outside that responder range.
    ///
    /// # Errors
    ///
    /// Returns [`CapabilityError::Source`] for an address outside the responder range.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::obd::{Capabilities, CapabilityError};
    /// assert_eq!(
    ///     Capabilities::new(0x7E8, 0).map(|caps| caps.epoch()),
    ///     Ok(0),
    ///     "opaque zero epoch"
    /// );
    /// assert_eq!(
    ///     Capabilities::new(0x7E7, 0),
    ///     Err(CapabilityError::Source),
    ///     "below response range"
    /// );
    /// ```
    #[inline]
    pub fn new(
        ecu: u16,
        epoch: u64,
    ) -> Result<Self, CapabilityError> {
        if !(0x7E8..=0x7EF).contains(&ecu) {
            return Err(CapabilityError::Source);
        }
        Ok(Self {
            ecu,
            epoch,
            pages: [None; 3],
        })
    }

    /// Returns the fixed eleven-bit responder identifier.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::obd::Capabilities;
    /// let caps = Capabilities::new(0x7EF, 9);
    /// assert!(matches!(caps,Ok(page) if Capabilities::ecu(&page)==0x7EF), "upper responder");
    /// ```
    #[inline]
    #[must_use = "compare the responder before admitting a page"]
    pub const fn ecu(&self) -> u16 { self.ecu }

    /// Returns the caller generation to which all recorded pages belong.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::obd::Capabilities;
    /// let caps = Capabilities::new(0x7E8, u64::MAX);
    /// assert!(matches!(caps,Ok(page) if Capabilities::epoch(&page)==u64::MAX), "no reserved epoch");
    /// ```
    #[inline]
    #[must_use = "compare the captured generation before reusing evidence"]
    pub const fn epoch(&self) -> u64 { self.epoch }

    /// Records `bits` for `base` (0x00/0x20/0x40) from exact `ecu`/`epoch`.
    /// Bit31 advertises base+1 and bit0 base+32. Returns success for first admission
    /// or an identical repeat; wrong source, missing continuation or changed evidence
    /// returns an error without mutation. This does not authorize vehicle requests.
    ///
    /// # Errors
    ///
    /// Reject mismatched responder or epoch, an unknown page base, a missing
    /// continuation bit or an altered repeat. Keep previously admitted bits.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::obd::{Capabilities, CapabilityError};
    /// let result = Capabilities::new(0x7E8, 2).and_then(|mut caps| {
    ///     caps.record_page(0x7E8, 2, 0, 1)?;
    ///     caps.record_page(0x7E8, 2, 0x20, 0)?;
    ///     Capabilities::record_page(&mut caps, 0x7E8, 2, 0x20, 1)
    /// });
    /// assert_eq!(result, Err(CapabilityError::Changed), "page already sealed");
    /// ```
    #[inline]
    pub fn record_page(
        &mut self,
        ecu: u16,
        epoch: u64,
        base: u8,
        bits: u32,
    ) -> Result<(), CapabilityError> {
        if ecu != self.ecu || epoch != self.epoch {
            return Err(CapabilityError::Source);
        }
        let index = match base {
            0 => 0,
            0x20 => 1,
            0x40 => 2,
            _ => return Err(CapabilityError::Page),
        };
        if index > 0 && self.supported(base) != Support::Supported {
            return Err(CapabilityError::Unadvertised);
        }
        let slot = self.pages.get_mut(index).ok_or(CapabilityError::Page)?;
        if slot.is_some_and(|previous| previous != bits) {
            return Err(CapabilityError::Changed);
        }
        *slot = Some(bits);
        Ok(())
    }

    /// Return advertised support for `pid` within this responder and epoch.
    ///
    /// Page zero itself requires a received bitmap. Missing pages remain unknown
    /// unless an earlier continuation bit explicitly rules out subsequent PIDs.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::obd::{Capabilities, Support};
    /// let pair = Capabilities::new(0x7E8, 5).and_then(|mut caps| {
    ///     caps.record_page(0x7E8, 5, 0, 1)?;
    ///     Ok((
    ///         Capabilities::supported(&caps, 0x20),
    ///         Capabilities::supported(&caps, 0x21),
    ///     ))
    /// });
    /// assert_eq!(
    ///     pair,
    ///     Ok((Support::Supported, Support::Unknown)),
    ///     "next page advertised but absent"
    /// );
    /// ```
    #[inline]
    #[must_use = "unknown support is distinct from an explicitly cleared bit"]
    pub fn supported(
        &self,
        pid: u8,
    ) -> Support {
        let Some(position) = pid.checked_sub(1) else {
            return if self.pages[0].is_some() {
                Support::Supported
            } else {
                Support::Unknown
            };
        };
        // Page boundaries describe the previous page's bit0, not shift32 in
        // the next page. A missing continuation bit rules out later pages.
        let page = usize::from(position >> 5_u32);
        for &previous in self.pages.iter().take(page) {
            match previous {
                Some(bits) if bits & 1 == 0 => return Support::Unsupported,
                None => return Support::Unknown,
                _ => {}
            }
        }
        let Some(&Some(bits)) = self.pages.get(page) else {
            return Support::Unknown;
        };
        let offset = position & 31;
        if bits & (0x8000_0000_u32 >> offset) != 0 {
            Support::Supported
        } else {
            Support::Unsupported
        }
    }
}

/// Generic decoder rejection; no quantity is produced on error.
///
/// # Examples
///
/// ```
/// use dashboard_core::diagnostics::obd::{DecodeError, decode};
/// assert_eq!(
///     decode(5, &[80, 0]),
///     Err(DecodeError::Length),
///     "trailing application byte"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeError {
    /// Data width differs from the selected PID's exact width.
    Length,
    /// PID has no reviewed conversion in this restricted decoder.
    UnqualifiedPid,
}
/// Canonical quantity or unbound bitmap; source/freshness admission remains with the caller.
///
/// # Examples
///
/// ```
/// use dashboard_core::diagnostics::obd::{Decoded, decode};
/// assert_eq!(
///     decode(0x20, &[0x80, 0, 0, 1]),
///     Ok(Decoded::Supported {
///         base: 0x20,
///         bits: 0x8000_0001
///     }),
///     "bit order"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Decoded {
    /// Temperature or module voltage decoded into canonical units.
    Quantity(
        /// Celsius or volts, as identified by the quantity variant.
        Quantity,
    ),
    /// Capability page requiring source/epoch admission before use.
    Supported {
        /// Page PID: 0x00, 0x20 or 0x40.
        base: u8,
        /// Big-endian bitmap: bit31 is base+1 and bit0 base+32.
        bits: u32,
    },
}
/// Reviewed Mode 01 data layout, independent of transport and read authority.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Payload {
    /// Four big-endian support bytes starting at the requested page.
    Bitmap,
    /// Single-byte engine coolant temperature.
    Coolant,
    /// Single-byte intake temperature.
    Intake,
    /// Single-byte oil temperature.
    Oil,
    /// Unsigned big-endian module millivolts.
    Voltage,
}

impl Payload {
    /// Return the layout for `pid`, or no layout for an unreviewed conversion.
    /// The synthetic peer and generic decoder share this table. It cannot authorize a request.
    ///
    /// Only reviewed PIDs admit synthetic reads. See
    /// [`synthetic_reads_match_only_the_reviewed_payloads`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/ble/session.rs).
    pub(crate) const fn for_pid(pid: u8) -> Option<Self> {
        match pid {
            0 | 0x20 | 0x40 => Some(Self::Bitmap),
            5 => Some(Self::Coolant),
            0x0F => Some(Self::Intake),
            0x5C => Some(Self::Oil),
            0x42 => Some(Self::Voltage),
            _ => None,
        }
    }

    /// Return the application byte count after the response service and PID echo.
    ///
    /// A voltage reply needs exactly two data bytes. See
    /// [`synthetic_reads_match_only_the_reviewed_payloads`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/ble/session.rs).
    pub(crate) const fn width(self) -> u8 {
        match self {
            Self::Bitmap => 4,
            Self::Coolant | Self::Intake | Self::Oil => 1,
            Self::Voltage => 2,
        }
    }
}

/// Decode Mode 01 application data `bytes` for `pid` after removing the service and PID echo.
///
/// PIDs 05/0F/5C use one byte offset by 40 Celsius degrees (-40 through 215).
/// PID 42 uses a big-endian millivolt word (0 through 65.535 V).
/// Pages 00/20/40 require four bytes. Qualify source and freshness separately.
///
/// # Errors
///
/// Unknown PIDs return [`DecodeError::UnqualifiedPid`] before length checking.
/// Both missing and excess data return [`DecodeError::Length`] for a reviewed PID.
///
/// # Examples
///
/// ```
/// use dashboard_core::diagnostics::obd::{DecodeError, Decoded, decode};
/// use dashboard_core::samples::Quantity;
/// assert_eq!(
///     decode(0x42, &[0x36, 0xB0]),
///     Ok(Decoded::Quantity(Quantity::ModuleVolts(14.0))),
///     "14000 mV"
/// );
/// assert_eq!(
///     decode(0x42, &[0x36]),
///     Err(DecodeError::Length),
///     "missing low byte"
/// );
/// assert_eq!(
///     decode(0xFF, &[]),
///     Err(DecodeError::UnqualifiedPid),
///     "unreviewed PID"
/// );
/// ```
#[inline]
pub fn decode(
    pid: u8,
    bytes: &[u8],
) -> Result<Decoded, DecodeError> {
    let layout = Payload::for_pid(pid).ok_or(DecodeError::UnqualifiedPid)?;
    match (layout, bytes) {
        (Payload::Bitmap, &[high, upper, lower, low]) => {
            Ok(Decoded::Supported {
                base: pid,
                bits: u32::from_be_bytes([high, upper, lower, low]),
            })
        }
        (Payload::Voltage, &[high, low]) => {
            let word = u16::from_be_bytes([high, low]);
            Ok(Decoded::Quantity(Quantity::ModuleVolts(f32::from(word) / 1000.0)))
        }
        (Payload::Coolant, &[raw]) => Ok(Decoded::Quantity(Quantity::CoolantC(f32::from(raw) - 40.0))),
        (Payload::Intake, &[raw]) => Ok(Decoded::Quantity(Quantity::IntakeC(f32::from(raw) - 40.0))),
        (Payload::Oil, &[raw]) => Ok(Decoded::Quantity(Quantity::EngineOilC(f32::from(raw) - 40.0))),
        _ => Err(DecodeError::Length),
    }
}
