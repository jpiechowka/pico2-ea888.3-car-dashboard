//! Typed read-service requests and response echo checking before payload decoding.
use super::{CanFrame, FrameError};

/// Only non-mutating diagnostic services. No arbitrary service byte, session
/// change, security access, actuator control or ECU write constructor.
///
/// # Examples
///
/// ```
/// use dashboard_core::diagnostics::request::Request;
/// assert_eq!(
///     Request::ReadDid(0xF190).service(),
///     0x22,
///     "read service only"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    /// OBD current-data service 01; available constructor does not qualify a PID.
    Obd(
        /// Requested one-byte PID.
        u8,
    ),
    /// UDS `ReadDataByIdentifier` service 22; no manufacturer DID enabled implicitly.
    ReadDid(
        /// Requested 16-bit DID, serialized most significant byte first.
        u16,
    ),
}
/// Response framing mismatch before any service-specific data-width validation.
///
/// # Examples
///
/// ```
/// use dashboard_core::diagnostics::request::{ReplyError, Request};
/// assert_eq!(
///     Request::Obd(5).reply(&[0x41, 6]),
///     Err(ReplyError::Identifier),
///     "foreign PID"
/// );
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplyError {
    /// Missing positive prefix or negative reply not exactly three bytes.
    Length,
    /// Positive/negative service echo does not match the request.
    Service,
    /// Positive PID/DID echo differs from the requested identifier.
    Identifier,
}
/// Matched response kind. Only a separate exact-width decoder can produce a sample.
///
/// # Examples
///
/// ```
/// use dashboard_core::diagnostics::request::{Reply, Request};
/// let negative = [0x7F, 1, 0x31];
/// assert_eq!(
///     Request::Obd(5).reply(&negative),
///     Ok(Reply::Negative(&negative)),
///     "full NRC record"
/// );
/// ```
#[derive(Debug, PartialEq, Eq)]
pub enum Reply<'payload> {
    /// Matched positive service and PID/DID prefix.
    Positive(
        /// Borrowed remaining payload, possibly empty and still unvalidated.
        &'payload [u8],
    ),
    /// Matched negative response other than response-pending.
    Negative(
        /// Exact matched [0x7F, echoed service, negative response code] record.
        &'payload [u8; 3],
    ),
    /// NRC 0x78; the owning client must bound retries and the absolute deadline.
    Pending,
}
impl Request {
    /// Returns service byte 0x01 for OBD or 0x22 for `ReadDataByIdentifier`.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::request::Request;
    /// assert_eq!(
    ///     Request::Obd(0xFF).service(),
    ///     1,
    ///     "PID does not affect service"
    /// );
    /// ```
    #[inline]
    #[must_use = "the service byte identifies matching positive and negative replies"]
    pub const fn service(self) -> u8 {
        match self {
            Self::Obd(_) => 1,
            Self::ReadDid(_) => 0x22,
        }
    }

    /// Returns an eight-byte zero-padded ISO-TP single frame addressed to standard
    /// CAN `id`, or identifier error. Does not send the request or qualify its route.
    ///
    /// # Errors
    ///
    /// Returns [`FrameError::Identifier`] when `id` exceeds 0x7FF.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::FrameError;
    /// use dashboard_core::diagnostics::request::Request;
    /// let request = Request::ReadDid(0xF190);
    /// assert_eq!(
    ///     request
    ///         .frame(0x7E0)
    ///         .as_ref()
    ///         .map(dashboard_core::diagnostics::CanFrame::data),
    ///     Ok([3, 0x22, 0xF1, 0x90, 0, 0, 0, 0].as_slice()),
    ///     "big-endian DID"
    /// );
    /// assert_eq!(
    ///     request.frame(0x800),
    ///     Err(FrameError::Identifier),
    ///     "standard CAN only"
    /// );
    /// ```
    #[inline]
    pub fn frame(
        self,
        id: u16,
    ) -> Result<CanFrame, FrameError> {
        let data = match self {
            Self::Obd(pid) => [2, 1, pid, 0, 0, 0, 0, 0],
            Self::ReadDid(did) => {
                let [hi, lo] = did.to_be_bytes();
                [3, 0x22, hi, lo, 0, 0, 0, 0]
            }
        };
        CanFrame::new(id, &data)
    }

    /// Matches reassembled service payload `bytes` to this request and returns
    /// positive borrowed data, a borrowed negative record or Pending. Returns prefix/echo
    /// errors; positive data width remains the decoder's responsibility. Negative
    /// replies must be exactly three bytes; arbitrary positive trailing data is retained.
    ///
    /// # Errors
    ///
    /// Returns [`ReplyError`] for truncated prefixes, wrong service or identifier,
    /// and negative records shorter or longer than three bytes.
    ///
    /// # Examples
    ///
    /// ```
    /// use dashboard_core::diagnostics::request::{Reply, ReplyError, Request};
    /// let request = Request::ReadDid(0xF190);
    /// assert_eq!(
    ///     request.reply(&[0x62, 0xF1, 0x90]),
    ///     Ok(Reply::Positive(&[])),
    ///     "empty data"
    /// );
    /// assert_eq!(
    ///     request.reply(&[0x62, 0xF1]),
    ///     Err(ReplyError::Length),
    ///     "missing low byte"
    /// );
    /// assert_eq!(
    ///     request.reply(&[0x7F, 0x22, 0x78]),
    ///     Ok(Reply::Pending),
    ///     "NRC 0x78"
    /// );
    /// ```
    #[inline]
    pub fn reply(
        self,
        bytes: &[u8],
    ) -> Result<Reply<'_>, ReplyError> {
        let Some((&service, body)) = bytes.split_first() else {
            return Err(ReplyError::Length);
        };
        if service == 0x7F {
            let Ok(record) = <&[u8; 3]>::try_from(bytes) else {
                return Err(ReplyError::Length);
            };
            if record[1] != self.service() {
                return Err(ReplyError::Service);
            }
            return Ok(if record[2] == 0x78 {
                Reply::Pending
            } else {
                Reply::Negative(record)
            });
        }
        // Both admitted services have bit 6 clear. A positive reply sets it.
        if service != self.service() | 0x40 {
            return Err(ReplyError::Service);
        }
        let data = match self {
            Self::Obd(pid) => confirmed_data(body, [pid]),
            Self::ReadDid(did) => confirmed_data(body, did.to_be_bytes()),
        }?;
        Ok(Reply::Positive(data))
    }
}

/// Strips the one-byte PID or two-byte DID `identifier` from the reply `body`.
/// A missing low DID byte fails length checking even if the high byte differs.
///
/// A matching two-byte DID echo is removed before publication. See
/// [`segmented_publication_survives_receiver_reuse`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/crates/dashboard-core/src/diagnostics/client.rs).
///
/// # Errors
///
/// Returns [`ReplyError::Length`] for incomplete echoes and [`ReplyError::Identifier`]
/// for complete but different echoes.
fn confirmed_data<const N: usize>(
    body: &[u8],
    identifier: [u8; N],
) -> Result<&[u8], ReplyError> {
    let (echo, data) = body.split_at_checked(N).ok_or(ReplyError::Length)?;
    if echo != identifier {
        return Err(ReplyError::Identifier);
    }
    Ok(data)
}
