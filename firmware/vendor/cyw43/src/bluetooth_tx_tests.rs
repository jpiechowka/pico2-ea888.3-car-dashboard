//! Byte-exact TX and real SPI backplane framing with no radio or hardware I/O.
extern crate std;

use core::pin::pin;
use core::task::{Context, Waker};
use std::vec::Vec;

use super::*;
use crate::regression_tests::MockBus;
use crate::spi::SpiBus;
use bt_hci::data::{AclBroadcastFlag, AclPacket, AclPacketBoundary};
use bt_hci::param::ConnHandle;
use bt_hci_transport::Transport;
use embassy_futures::block_on;

/// Claims the largest accepted payload but attempts one more byte after filling the slot.
struct Overrun;

impl PacketToController for Overrun {
    /// Set a different HCI indicator from the valid Reset packet used for recovery.
    const KIND: PacketKind = PacketKind::AclData;

    /// Return the reported payload length excluding the three-byte prefix and HCI indicator.
    fn size(&self) -> usize {
        BT_HCI_MTU - 4
    }

    /// Fill `writer` with a visible prefix and return the result of the extra byte.
    ///
    /// # Errors
    /// Forward the first write error, leaving any accepted prefix in the destination.
    fn write_hci<W: embedded_io::Write>(&self, mut writer: W) -> Result<(), W::Error> {
        writer.write_all(&[0xA5; BT_HCI_MTU - 4])?;
        writer.write_all(&[0x5A])
    }

    /// Fill asynchronous `writer` with the same prefix and return the extra byte's result.
    ///
    /// # Errors
    /// A failed or canceled write can leave a partially filled destination.
    async fn write_hci_async<W: embedded_io_async::Write>(&self, mut writer: W) -> Result<(), W::Error> {
        writer.write_all(&[0xA5; BT_HCI_MTU - 4]).await?;
        writer.write_all(&[0x5A]).await
    }
}

/// A failed serializer must leave the slot unpublished and reusable with clean padding.
///
/// # Errors
/// Return an unexpected retry error or a missing queue entry after a successful retry.
#[test]
fn serialization_failure_reuses_unpublished_slot_and_clears_stale_padding() -> Result<(), Error> {
    let mut state = BtState::new();
    let (mut runner, driver) = new(&mut state);
    assert!(matches!(
        block_on(driver.write(&Overrun)),
        Err(Error::Io(ErrorKind::Other))
    ));
    assert!(runner.tx_chan.try_receive().is_none());
    assert_eq!(runner.h2b_write_pointer, 0);
    assert!(!driver.test_faulted());

    block_on(driver.write(&bt_hci::cmd::controller_baseband::Reset::new()))?;
    assert_eq!(runner.tx_chan.len(), 1);
    let slot = runner.tx_chan.try_receive().ok_or(Error::Io(ErrorKind::InvalidData))?;
    assert_eq!(slot.len, 4);
    assert_eq!(slot.buf[7], 0xA5, "the failed prefix occupied this same slot");
    let mut bus = MockBus::default();
    block_on(runner.hci_write(&mut bus));
    assert_eq!(bus.patch_writes, [(0, std::vec![3, 0, 0, 1, 3, 12, 0, 0])]);
    assert_eq!(runner.h2b_write_pointer, 8);
    assert_eq!(runner.tx_chan.len(), 0);
    assert!(!driver.test_faulted());
    Ok(())
}

/// Queue one actual Reset or ACL packet in `driver` and return independent ring bytes.
/// `length` excludes the HCI indicator. For lengths below three, shorten the queued
/// Reset in `runner` to exercise transport framing only, never a valid HCI command.
///
/// # Errors
/// Propagate oversize rejection or an absent TX slot.
fn queue(driver: &BtDriver<'_>, runner: &mut BtRunner<'_>, length: usize) -> Result<Vec<u8>, Error> {
    let [low, high] = u16::try_from(length)
        .map_err(|_| Error::Io(ErrorKind::InvalidInput))?
        .to_le_bytes();
    let mut record = std::vec![low, high, 0];
    if length <= 3 {
        block_on(driver.write(&bt_hci::cmd::controller_baseband::Reset::new()))?;
        record.extend_from_slice(&[1, 3, 12, 0][..1 + length]);
        let slot = runner.tx_chan.try_receive().ok_or(Error::Io(ErrorKind::InvalidData))?;
        assert_eq!(slot.len, 4);
        slot.len = 1 + length;
    } else {
        let data: Vec<u8> = (1..=251).cycle().take(length - 4).collect();
        let acl = AclPacket::new(
            ConnHandle::new(0),
            AclPacketBoundary::FirstNonFlushable,
            AclBroadcastFlag::PointToPoint,
            &data,
        );
        block_on(driver.write(&acl))?;
        record.extend_from_slice(&[2, 0, 0]);
        record.extend_from_slice(
            &u16::try_from(data.len())
                .map_err(|_| Error::Io(ErrorKind::InvalidInput))?
                .to_le_bytes(),
        );
        record.extend_from_slice(&data);
    }
    record.resize(record.len().next_multiple_of(4), 0);
    Ok(record)
}

/// Every payload length, padding residue and ring split must produce the original wire bytes.
/// Poisoned storage exposes any stale padding. First oversized ACL must leave the queue empty.
///
/// # Errors
/// Return an unexpected serialization, queue or length error.
#[test]
fn all_tx_lengths_preserve_indicator_length_padding_and_wrap() -> Result<(), Error> {
    for start in [0_u32, 4088, 4092] {
        for length in 0..=BT_HCI_MTU - 4 {
            let mut state = BtState::new();
            state.tx[0].buf.fill(0xA5);
            let (mut runner, driver) = new(&mut state);
            let expected = queue(&driver, &mut runner, length)?;
            runner.h2b_write_pointer = start;
            let mut bus = MockBus {
                pointer: start,
                ..MockBus::default()
            };
            block_on(runner.hci_write(&mut bus));
            let mut cursor = start;
            let mut actual = Vec::new();
            for (addr, data) in bus.patch_writes {
                assert_eq!(addr, cursor, "length={length}, start={start}");
                let count = u32::try_from(data.len()).map_err(|_| Error::Io(ErrorKind::InvalidData))?;
                assert!(addr + count <= 4096);
                cursor = (cursor + count) % 4096;
                actual.extend_from_slice(&data);
            }
            assert_eq!(actual, expected, "length={length}, start={start}");
            assert_eq!(runner.h2b_write_pointer, cursor);
            assert_eq!(runner.tx_chan.len(), 0);
            assert!(!driver.test_faulted());
        }
    }
    let mut state = BtState::new();
    let (mut runner, driver) = new(&mut state);
    assert!(matches!(
        queue(&driver, &mut runner, BT_HCI_MTU - 3),
        Err(Error::Io(ErrorKind::InvalidInput))
    ));
    assert_eq!(runner.tx_chan.len(), 0);
    Ok(())
}

/// One word short retains the packet and permits RX, exact capacity submits once.
/// A malformed peer cursor thereafter latches failure and prevents replay.
///
/// # Errors
/// Return an unexpected queue, serialization or receive error.
#[test]
fn tx_gap_backpressure_rx_retry_and_terminal_latch() -> Result<(), Error> {
    for bad in [1, 4095, 4096, u32::MAX] {
        let mut state = BtState::new();
        let (mut runner, driver) = new(&mut state);
        let mut bus = MockBus::ring(0, &[&[4, 0xFF, 1, 0x33]]);
        runner.addr = bus.base;
        let expected = queue(&driver, &mut runner, 4)?;
        assert_eq!(bus.pointer, 8);
        for _ in 0..3 {
            block_on(runner.hci_write(&mut bus));
            assert_eq!(runner.tx_chan.len(), 1);
            assert_eq!(runner.h2b_write_pointer, 0);
            assert!(bus.patch_writes.is_empty());
        }
        block_on(runner.handle_irq(&mut bus));
        let mut rx = [0; 259];
        let response = block_on(driver.read::<bt_hci::ControllerToHostPacket<'_>>(&mut rx))?;
        assert!(matches!(response, bt_hci::ControllerToHostPacket::Event(event) if event.data == [0x33]));
        assert_eq!(bus.acknowledged, Some(8));
        bus.pointer = 12;
        block_on(runner.hci_write(&mut bus));
        assert_eq!(runner.tx_chan.len(), 0);
        assert_eq!(runner.h2b_write_pointer, 8);
        assert_eq!(
            bus.patch_writes
                .iter()
                .flat_map(|(_, data)| data.iter().copied())
                .collect::<Vec<_>>(),
            expected
        );
        let committed = bus.patch_writes.len();
        assert_eq!(queue(&driver, &mut runner, 4)?, expected);
        bus.pointer = bad;
        block_on(runner.hci_write(&mut bus));
        assert!(driver.test_faulted());
        assert_eq!(runner.tx_chan.len(), 0);
        assert_eq!(runner.h2b_write_pointer, 8);
        assert_eq!(bus.patch_writes.len(), committed);
        let final_count = bus.writes;
        bus.pointer = 0;
        block_on(runner.hci_write(&mut bus));
        assert_eq!(bus.writes, final_count);
        assert!(matches!(
            queue(&driver, &mut runner, 4),
            Err(Error::Io(ErrorKind::BrokenPipe))
        ));
    }
    Ok(())
}

/// Power changes would be unexpected during an ordinary TX.
struct Power<'a>(
    /// Set on either power transition.
    &'a Cell<bool>,
);
impl embedded_hal_1::digital::ErrorType for Power<'_> {
    /// Software observation only.
    type Error = Infallible;
}
impl embedded_hal_1::digital::OutputPin for Power<'_> {
    /// Record any attempt to power down and return success.
    fn set_low(&mut self) -> Result<(), Infallible> {
        self.0.set(true);
        Ok(())
    }
    /// Record any attempt to power up and return success.
    fn set_high(&mut self) -> Result<(), Infallible> {
        self.0.set(true);
        Ok(())
    }
}

/// One actual backplane transaction after reconstructing the 32 KiB window.
#[derive(Debug, PartialEq, Eq)]
enum Write {
    /// Absolute register address and 32-bit value.
    Register(
        /// Absolute backplane byte address.
        u32,
        /// Register contents after the write.
        u32,
    ),
    /// Absolute starting address and initialized bytes.
    Payload(
        /// Absolute backplane byte address.
        u32,
        /// Bytes after the SPI command word, in wire order.
        Vec<u8>,
    ),
}

/// SPI responder tracing bus command order. Every write yields before completing.
struct Trace<'a> {
    /// Window reconstructed from the high, middle and low register writes.
    window: u32,
    /// Current host-control register.
    host: u32,
    /// Absolute address of the TX read cursor.
    consumer: u32,
    /// Initial read position, equal to the producer on an empty ring.
    start: u32,
    /// Transactions received before hardware completion.
    writes: &'a RefCell<Vec<Write>>,
}

impl SpiBusCyw43 for Trace<'_> {
    /// Decode actual production SPI command and payload `words`, returning a clear status.
    async fn cmd_write(&mut self, words: &[u32]) -> u32 {
        let command = words[0];
        assert_eq!(command >> 28, 0xD);
        let reg = (command >> 11) & 0x1_FFFF;
        let count = command & 0x7FF;
        let address = self.window | (reg & 0x7FFF);
        if (0x1000A..=0x1000C).contains(&reg) {
            assert_eq!(count, 1);
            let shift = (reg - 0x10009) * 8;
            self.window = (self.window & !(0xFF << shift)) | (words[1] << shift);
        } else if reg & 0x8000 != 0 {
            assert_eq!(count, 4);
            if address == HOST_CTRL_REG_ADDR {
                self.host = words[1];
            }
            self.writes.borrow_mut().push(Write::Register(address, words[1]));
        } else {
            assert!((4..=64).contains(&count));
            assert!(reg + count <= 0x8000, "backplane transfer crosses a window");
            let bytes: Vec<_> = words[1..].iter().flat_map(|word| word.to_le_bytes()).collect();
            assert_eq!(u32::try_from(bytes.len()), Ok(count));
            self.writes.borrow_mut().push(Write::Payload(address, bytes));
        }
        yield_now().await;
        0
    }

    /// Fill the second word of `read` with the register selected by `command` and return a clear status.
    async fn cmd_read(&mut self, command: u32, read: &mut [u32]) -> u32 {
        let address = self.window | ((command >> 11) & 0x7FFF);
        assert_eq!(command >> 28, 5);
        read[1] = match address {
            HOST_CTRL_REG_ADDR => self.host,
            BT_CTRL_REG_ADDR => BTSDIO_REG_BT_AWAKE_BITMASK,
            cursor => {
                assert_eq!(cursor, self.consumer);
                self.start
            }
        };
        0
    }
}

/// Return the real GSPI payload command count for `length` HCI bytes at ring `base` and offset `start`.
/// Verify bytes, retained queue through every pending DMA stand-in, cursor publication and final toggle.
///
/// # Errors
/// Propagate a failed queue write or lost transport owner.
fn trace_tx(base: u32, start: u32, length: usize) -> Result<usize, Error> {
    let mut state = BtState::new();
    let (mut runner, driver) = new(&mut state);
    let expected = queue(&driver, &mut runner, length)?;
    runner.addr = base;
    runner.h2b_write_pointer = start;
    let writes = RefCell::new(Vec::new());
    let powered = Cell::new(false);
    let trace = Trace {
        window: 0,
        host: 0,
        consumer: base + 0x2004,
        start,
        writes: &writes,
    };
    let mut bus = SpiBus::new(Power(&powered), trace);
    {
        let mut operation = pin!(runner.hci_write(&mut bus));
        let mut cx = Context::from_waker(Waker::noop());
        let mut polls = 0;
        while operation.as_mut().poll(&mut cx).is_pending() {
            polls += 1;
            assert!(polls <= 64, "unexpected retry");
            let tx = driver.tx.try_lock().map_err(|_| Error::Io(ErrorKind::Other))?;
            assert_eq!(tx.len(), 1, "premature queue release");
        }
    }
    assert!(!powered.get());
    assert_eq!(runner.tx_chan.len(), 0);
    let writes = writes.borrow();
    let [wake, bulk @ .., cursor, interrupt] = writes.as_slice() else {
        return Err(Error::Io(ErrorKind::InvalidData));
    };
    assert_eq!(*wake, Write::Register(HOST_CTRL_REG_ADDR, 1 << 17));
    let mut offset = start;
    let mut payload = Vec::new();
    for transaction in bulk {
        let Write::Payload(address, bytes) = transaction else {
            return Err(Error::Io(ErrorKind::InvalidData));
        };
        assert_eq!(*address, base + offset);
        offset += u32::try_from(bytes.len()).map_err(|_| Error::Io(ErrorKind::InvalidData))?;
        assert!(offset <= 4096);
        offset %= 4096;
        payload.extend_from_slice(bytes);
    }
    assert_eq!(payload, expected);
    assert_eq!(*cursor, Write::Register(base + 0x2000, offset));
    assert_eq!(*interrupt, Write::Register(HOST_CTRL_REG_ADDR, (1 << 17) | 2));
    Ok(bulk.len())
}

/// Check the actual number of GSPI envelopes at both chunk and window boundaries.
///
/// # Errors
/// Return any transport or observation failure from a scripted transaction.
#[test]
fn tx_spi_envelopes_respect_chunks_ring_wrap_and_backplane_windows() -> Result<(), Error> {
    let cases = [
        (0x18_0000, 0, 1),
        (0x18_0000, 0, 3),
        (0x18_0000, 0, 60),
        (0x18_0000, 0, 61),
        (0x18_0000, 0, 64),
        (0x18_0000, 0, 65),
        (0x18_0000, 4088, 60),
        (0x18_0000, 4092, 60),
        (0x18_7FE0, 0, 60),
        (0x18_7FFC, 0, 60),
        (0x18_7FFC, 0, 65),
    ];
    let actual = cases
        .into_iter()
        .map(|(base, start, len)| trace_tx(base, start, len))
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(actual, [1, 1, 1, 2, 2, 2, 2, 2, 2, 2, 3]);
    Ok(())
}
