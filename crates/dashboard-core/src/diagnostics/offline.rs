//! Explicit finite byte-stream replay for the software UART contract.
use core::fmt;
use core::task::{Context, Poll};

use super::{IoError, Port};

/// Offline adapter over a fixed receive transcript and a caller-owned transmit buffer.
///
/// Each poll finishes immediately. Input exhaustion is a sticky receive failure.
/// Output exhaustion and empty operations fail without copying. A discard consumes
/// all remaining input, including any preloaded reply. No automatic replay, timing
/// simulation, wake registration or hardware access occurs.
#[cfg_attr(doc,doc=include_str!("examples/port.md"))]
pub struct OfflinePort<'bytes> {
    /// Unconsumed incoming bytes. An empty slice is end of input.
    receive: &'bytes [u8],
    /// Remaining output capacity after all accepted prefixes.
    transmit: &'bytes mut [u8],
    /// A disconnected adapter rejects flush and discard as well as reads and writes.
    connected: bool,
    /// A read encountered the end of the transcript after the last discard.
    exhausted: bool,
}
impl<'bytes> OfflinePort<'bytes> {
    /// Borrows `receive` and `transmit` for the replay and returns an idle software port.
    /// Empty slices permit one-directional tests. Only successful writes modify caller storage.
    #[cfg_attr(doc,doc=include_str!("examples/port.md"))]
    #[must_use = "Retain the port for the duration of the replay."]
    #[inline]
    pub const fn new(
        receive: &'bytes [u8],
        transmit: &'bytes mut [u8],
    ) -> Self {
        Self {
            receive,
            transmit,
            connected: true,
            exhausted: false,
        }
    }

    /// Returns a disconnected endpoint for testing port failures and recovery without a UART.
    #[cfg_attr(doc,doc=include_str!("examples/receive.md"))]
    #[must_use = "Use the disconnected endpoint to exercise transport failure."]
    #[inline]
    pub const fn disconnected() -> Self {
        Self {
            receive: &[],
            transmit: &mut [],
            connected: false,
            exhausted: false,
        }
    }
}
impl Port for OfflinePort<'_> {
    /// Returns the next prefix in `bytes`, or an error on disconnect, empty destination or EOF.
    /// `_cx` needs no wakeup because the finite transcript never waits for more bytes.
    #[inline]
    fn poll_read(
        &mut self,
        _cx: &mut Context<'_>,
        bytes: &mut [u8],
    ) -> Poll<Result<usize, IoError>> {
        if !self.connected || bytes.is_empty() {
            return Poll::Ready(Err(IoError::Other));
        }
        let count = bytes.len().min(self.receive.len());
        if count == 0 {
            self.exhausted = true;
            return Poll::Ready(Err(IoError::Other));
        }
        let Some(destination) = bytes.get_mut(..count) else {
            return Poll::Ready(Err(IoError::Other));
        };
        let Some(prefix) = self.receive.split_off(..count) else {
            return Poll::Ready(Err(IoError::Other));
        };
        destination.copy_from_slice(prefix);
        Poll::Ready(Ok(count))
    }

    /// Returns the accepted prefix length of `bytes` or an immediate error for empty input,
    /// missing output space or disconnect. No wake registration on `_cx` is needed.
    #[inline]
    fn poll_write(
        &mut self,
        _cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<Result<usize, IoError>> {
        let count = bytes.len().min(self.transmit.len());
        if !self.connected || count == 0 {
            return Poll::Ready(Err(IoError::Other));
        }
        let Some(prefix) = bytes.get(..count) else {
            return Poll::Ready(Err(IoError::Other));
        };
        let Some(destination) = self.transmit.split_off_mut(..count) else {
            return Poll::Ready(Err(IoError::Other));
        };
        destination.copy_from_slice(prefix);
        Poll::Ready(Ok(count))
    }

    /// Returns immediate success for connected output or an error for disconnect.
    /// No deferred write uses the wake context `_cx`.
    #[inline]
    fn poll_flush(
        &mut self,
        _cx: &mut Context<'_>,
    ) -> Poll<Result<(), IoError>> {
        Poll::Ready(if self.connected { Ok(()) } else { Err(IoError::Other) })
    }

    /// Returns false because no hardware transfer can be in flight.
    #[inline]
    fn busy(&self) -> bool { false }

    /// Returns a sticky error after exhaustion or disconnect, otherwise none.
    #[inline]
    fn rx_error(&self) -> Option<IoError> { (!self.connected || self.exhausted).then_some(IoError::Other) }

    /// Discards remaining input and clears exhaustion, returning success while connected.
    ///
    /// # Errors
    /// Returns a port error on a disconnected endpoint.
    #[inline]
    fn discard_rx(&mut self) -> Result<(), IoError> {
        if !self.connected {
            return Err(IoError::Other);
        }
        self.receive = &[];
        self.exhausted = false;
        Ok(())
    }
}
impl fmt::Debug for OfflinePort<'_> {
    /// Writes only connection and capacity information to `f`, omitting transcript bytes.
    ///
    /// # Errors
    /// Returns any formatting error from the sink.
    #[inline]
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        f.debug_struct("OfflinePort")
            .field("connected", &self.connected)
            .field("exhausted", &self.exhausted)
            .field("remaining_input", &self.receive.len())
            .field("remaining_output", &self.transmit.len())
            .finish()
    }
}

#[cfg(test)]
/// Offline prefix ownership and real protocol decoding.
mod tests {
    extern crate alloc;
    use core::task::Waker;

    use self::alloc::format;
    use self::alloc::string::String as Message;
    use super::*;
    use crate::ble::session::fixture_checks::{Checked as _, check, check_eq};
    use crate::diagnostics::CanFrame;
    use crate::diagnostics::longan::Rx12;

    /// A fragmented RX12 record can be decoded after a known boundary. TX14 stops at capacity.
    ///
    /// # Errors
    /// Returns an error for changed bytes, lost progress or a poll that waits at EOF.
    #[test]
    fn finite_replay_accepts_only_available_prefixes() -> Result<(), Message> {
        let mut cx = Context::from_waker(Waker::noop());
        let mut output = [0; 13];
        let input = [0, 0, 7, 0xE8, 1, 2, 3, 4, 5, 6, 7, 8];
        let mut port = OfflinePort::new(&input, &mut output);
        let mut parser = Rx12::new();
        check_eq!(parser.confirm_boundary(), Ok(1));
        let mut chunk = [0; 7];
        let mut record = None;
        check_eq!(port.poll_read(&mut cx, &mut []), Poll::Ready(Err(IoError::Other)));
        for count in [7, 5] {
            check_eq!(port.poll_read(&mut cx, &mut chunk), Poll::Ready(Ok(count)));
            for &byte in chunk.get(..count).checked()? {
                record = parser.push(byte).checked()?;
            }
        }
        let decoded = record.checked()?;
        check_eq!(decoded.id(), 0x7E8);
        check_eq!(decoded.data(), &[1, 2, 3, 4, 5, 6, 7, 8]);
        check_eq!(port.poll_read(&mut cx, &mut chunk), Poll::Ready(Err(IoError::Other)));
        check_eq!(port.rx_error(), Some(IoError::Other));
        port.discard_rx().checked()?;
        check!(port.rx_error().is_none());
        let frame = CanFrame::new(0x7E0, decoded.data()).checked()?.longan_tx().checked()?;
        check_eq!(port.poll_write(&mut cx, &[]), Poll::Ready(Err(IoError::Other)));
        check_eq!(port.poll_write(&mut cx, &frame), Poll::Ready(Ok(13)));
        check_eq!(port.poll_write(&mut cx, &[8]), Poll::Ready(Err(IoError::Other)));
        check_eq!(port.poll_flush(&mut cx), Poll::Ready(Ok(())));
        check!(!port.busy());
        check_eq!(output, [0, 0, 7, 0xE0, 0, 0, 1, 2, 3, 4, 5, 6, 7]);
        Ok(())
    }
}
