//! Compact host faults for the bounded dashboard log.
use core::fmt;

use trouble_host::{BleHostError, Error};

/// Borrowed host-runner outcome formatted without losing hardware/decode detail.
pub(crate) struct RunnerFault<'outcome, E>(
    /// Runner return or failure retained for bounded log formatting.
    pub &'outcome Result<(), BleHostError<E>>,
);
impl<E> fmt::Display for RunnerFault<'_, E>
where
    E: fmt::Debug,
{
    /// Writes this outcome into `f`, preserving HCI hardware/decode details;
    /// returns the formatter result without changing radio or host state.
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        match *self.0 {
            Err(BleHostError::BleHost(Error::HardwareError(code))) => write!(f, "BLE HCI hardware 0x{code:02X}"),
            Err(BleHostError::BleHost(Error::HciDecode(reason))) => {
                f.write_str("BLE HCI decode ")?;
                fmt::Debug::fmt(&reason, f)
            }
            _ => {
                f.write_str("BLE HCI stopped: ")?;
                fmt::Debug::fmt(self.0, f)
            }
        }
    }
}
