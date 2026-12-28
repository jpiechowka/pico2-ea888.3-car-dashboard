//! Internal buffered UART software operations, shared with host regression tests.
//!
//! Reader/writer ownership is supplied by the enclosing single-owner driver.
use core::sync::atomic::{AtomicU8, Ordering};
use core::task::{Context, Poll};

use embassy_hal_internal::atomic_ring_buffer::{Reader, RingBuffer, Writer};
use embassy_sync::waitqueue::AtomicWaker;

/// Claim a UART IRQ on exactly one core while either buffered half is alive.
///
/// The caller holds the same critical section across ring initialization and
/// interrupt enable; Drop releases the claim only after disabling the last IRQ.
/// `owner` stores zero for unclaimed or core+1; `core` must be 0 or 1. `_cs`
/// proves the caller's critical section.
///
/// # Panics
/// An invalid core or another owner fails before updating the IRQ claim.
pub(super) fn claim_irq_core(
    owner: &AtomicU8,
    core: u8,
    _cs: critical_section::CriticalSection<'_>,
) {
    assert!(core <= 1, "invalid UART IRQ core");
    let claim = core.strict_add(1);
    let previous = owner.load(Ordering::Relaxed);
    assert!(
        previous == 0 || previous == claim,
        "UART IRQ already owned by another core"
    );
    owner.store(claim, Ordering::Release);
}

/// ORs `bits` into sticky `errors` under a critical section, preserving prior
/// receive faults even when IRQ and consumer observations interleave.
pub(super) fn latch_error(
    errors: &AtomicU8,
    bits: u8,
) {
    critical_section::with(|_| {
        errors.store(errors.load(Ordering::Relaxed) | bits, Ordering::Release);
    });
}

/// Removes `amount` bytes from `reader`'s current contiguous span.
///
/// # Panics
/// Rejects an oversized count before advancing the exclusive RX endpoint.
pub(super) fn consume_rx(
    reader: &mut Reader<'_>,
    amount: usize,
) {
    assert!(amount <= reader.pop_slice().len(), "consume exceeds contiguous RX data");
    reader.pop_done(amount);
}

/// Copies the longest common extent of `input` and `out` and returns its byte count.
///
/// Empty spans leave the ring position unchanged. Both slices are exclusively
/// separated by the reader or writer lease for the duration of this call.
#[inline]
fn copy_prefix(
    out: &mut [u8],
    input: &[u8],
) -> usize {
    let count = input.len().min(out.len());
    let (destination, _) = out.split_at_mut(count);
    let (source, _) = input.split_at(count);
    destination.copy_from_slice(source);
    count
}

/// Copies a contiguous prefix from `reader` into `out`, observing sticky `errors`
/// before and after `rearm`.
///
/// Returns Ready(0) for empty output, Ready(Err(bits))
/// for a fault, Pending only when no bytes were copied, or the copied count.
///
/// A fault racing the copy may consume/copy bytes before returning Err; callers
/// must invalidate protocol state. `rearm` must atomically preserve sticky masking.
pub(super) fn try_read(
    reader: &mut Reader<'_>,
    errors: &AtomicU8,
    out: &mut [u8],
    rearm: impl FnOnce(),
) -> Poll<Result<usize, u8>> {
    if out.is_empty() {
        return Poll::Ready(Ok(0));
    }
    let error = errors.load(Ordering::Acquire);
    if error != 0 {
        return Poll::Ready(Err(error));
    }
    let n = reader.pop(|data| copy_prefix(out, data));
    // Rearm even on Pending. The caller atomically rechecks the sticky fault
    // before enabling interrupts, so a concurrently latched fault stays closed.
    rearm();
    let after_rearm = errors.load(Ordering::Acquire);
    if after_rearm != 0 {
        Poll::Ready(Err(after_rearm))
    } else if n == 0 {
        Poll::Pending
    } else {
        Poll::Ready(Ok(n))
    }
}

/// Registers `cx` with `waker`, then reads from `reader` into `out` using `errors`
/// and `rearm` as in [`try_read`].
///
/// Returns the same poll result and retains no slice
/// references; Pending copied zero bytes and can be dropped safely by the owner.
pub(super) fn poll_read(
    reader: &mut Reader<'_>,
    errors: &AtomicU8,
    waker: &AtomicWaker,
    cx: &Context<'_>,
    out: &mut [u8],
    rearm: impl FnOnce(),
) -> Poll<Result<usize, u8>> {
    waker.register(cx.waker());
    try_read(reader, errors, out, rearm)
}

/// Registers `cx` with `waker` and queues a prefix of `input` through `writer`,
/// invoking `pend` to kick TX.
///
/// Returns Ready(0) for empty input without registration,
/// a copied count, or Pending with no copied bytes; retains no caller slice.
pub(super) fn poll_write(
    writer: &mut Writer<'_>,
    waker: &AtomicWaker,
    cx: &Context<'_>,
    input: &[u8],
    pend: impl FnOnce(),
) -> Poll<usize> {
    if input.is_empty() {
        return Poll::Ready(0);
    }
    waker.register(cx.waker());
    try_write(writer, input, pend)
}

/// Copies a contiguous prefix of `input` into `writer` and calls `pend`, including
/// when the ring is full.
///
/// Returns the copied count or Pending if none fit; empty
/// input returns Ready(0) without a kick. Acceptance is not physical transmission.
pub(super) fn try_write(
    writer: &mut Writer<'_>,
    input: &[u8],
    pend: impl FnOnce(),
) -> Poll<usize> {
    if input.is_empty() {
        return Poll::Ready(0);
    }
    let n = writer.push(|data| copy_prefix(data, input));
    pend(); // A full ring needs a manual drain kick too.
    if n == 0 { Poll::Pending } else { Poll::Ready(n) }
}

/// Registers `cx` with `waker` and returns Ready only when software `ring` is
/// empty. Otherwise calls `pend` and returns Pending.
///
/// The hardware FIFO/shifter
/// may still contain bytes and must be checked by the enclosing UART owner.
pub(super) fn poll_flush(
    ring: &RingBuffer,
    waker: &AtomicWaker,
    cx: &Context<'_>,
    pend: impl FnOnce(),
) -> Poll<()> {
    waker.register(cx.waker());
    if ring.is_empty() {
        Poll::Ready(())
    } else {
        pend();
        Poll::Pending
    }
}

/// Offers up to `budget` bytes from `reader` to `put`, removing only bytes it
/// accepts. Returns the consumed count; false stops work without losing that byte.
///
/// May cross the ring's wrap boundary but never exceeds the caller's IRQ budget.
pub(super) fn drain_tx(
    reader: &mut Reader<'_>,
    budget: usize,
    mut put: impl FnMut(u8) -> bool,
) -> usize {
    let mut total = 0_usize;
    while total < budget {
        let span = reader.pop_slice();
        let limit = span.len().min(budget.abs_diff(total));
        let written = span.iter().take(limit).take_while(|&&byte| put(byte)).count();
        if written == 0 {
            break;
        }
        reader.pop_done(written);
        // Bounded by the remaining budget. Only cross a wrap after a full span.
        total = total.strict_add(written);
        if written < limit {
            // TXFF stopped this IRQ. Do not retry the refused byte here.
            // The caller rechecks FIFO space and re-pends any queued tail.
            break;
        }
    }
    total
}

/// Reads at most `budget` bytes into `writer`'s contiguous free span via `get`.
///
/// Returns bytes published. An existing `errors` latch skips all work. `None`
/// stops normally, while Err bits are latched and preserve any accepted prefix.
/// The caller decides whether to re-pend for remaining hardware FIFO bytes.
pub(super) fn fill_rx(
    writer: &mut Writer<'_>,
    errors: &AtomicU8,
    budget: usize,
    mut get: impl FnMut() -> Option<Result<u8, u8>>,
) -> usize {
    if errors.load(Ordering::Acquire) != 0 {
        return 0;
    }
    let mut count = 0_usize;
    for slot in writer.push_slice().iter_mut().take(budget) {
        match get() {
            None => break,
            Some(Err(error)) => {
                latch_error(errors, error);
                break;
            }
            Some(Ok(byte)) => {
                *slot = byte;
                count = count.strict_add(1);
            }
        }
    }
    if count != 0 {
        writer.push_done(count);
    }
    count
}

#[cfg(test)]
/// Native regression for nonblocking TX admission and ring reuse.
mod tests {
    #[test]
    /// Verifies bounded prefix acceptance, full-ring Pending and TX kicks, empty
    /// writes without kicks, and recovery after a complete drain.
    ///
    /// # Panics
    /// Fails if queue order, accepted byte count or interrupt kicks change.
    fn nonblocking_write_preserves_full_ring_and_recovers_after_drain() {
        use super::*;
        let mut bytes = [0_u8; 2];
        let ring = RingBuffer::new();
        // SAFETY: local bytes stay exclusively owned until deinit. No endpoints exist yet.
        unsafe {
            ring.init(bytes.as_mut_ptr(), bytes.len());
        }
        // SAFETY: initialized above and this is the only writer.
        let mut writer = unsafe { ring.writer() };
        let mut kicks = 0_u8;
        assert_eq!(
            try_write(&mut writer, &[1, 2, 3], || kicks = kicks.strict_add(1)),
            Poll::Ready(2)
        );
        assert_eq!(
            try_write(&mut writer, &[3], || kicks = kicks.strict_add(1)),
            Poll::Pending
        );
        assert_eq!(
            try_write(&mut writer, &[], || kicks = kicks.strict_add(1)),
            Poll::Ready(0)
        );
        assert_eq!(kicks, 2);
        // SAFETY: initialized above and this is the only reader.
        let mut reader = unsafe { ring.reader() };
        assert_eq!(reader.pop_slice(), &[1, 2]);
        reader.pop_done(2);
        assert_eq!(
            try_write(&mut writer, &[3], || kicks = kicks.strict_add(1)),
            Poll::Ready(1)
        );
        assert_eq!(reader.pop_slice(), &[3]);
        reader.pop_done(1);
        // SAFETY: both endpoints have reached their last use and no other thread can access this ring.
        unsafe {
            ring.deinit();
        }
    }
}
