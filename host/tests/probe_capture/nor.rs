//! Four-slot NOR model. Erase, programming and read fault cuts share the journal's operation order.
use core::future::poll_fn;
use core::num::TryFromIntError;
use core::task::Poll;

use dashboard_core::discovery::capture_store::{FLASH_OFFSET, JOURNAL_BYTES, PAGE_BYTES, SECTOR_BYTES, Storage};

/// Keep simulated interruptions distinct from unrepresentable host addresses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FlashError {
    /// Read stopped before touching its destination.
    Read,
    /// Sector erase stopped after the injected prefix.
    Erase,
    /// Page programming stopped after the injected prefix.
    Program,
    /// The supplied address did not fit the host index.
    Address(
        /// Original conversion failure for the offset or journal-relative index.
        TryFromIntError,
    ),
}

/// Independent byte reservation with injected I/O cuts and optional silent write failures.
#[derive(Clone)]
pub(crate) struct Flash {
    /// Entire journal, including erased padding and both copies of every slot.
    pub bytes: Vec<u8>,
    /// Read, erase and program attempts since the last counter reset.
    pub calls: usize,
    /// Zero-based operation index to interrupt, or none for an uninterrupted sequence.
    pub fail_at: Option<usize>,
    /// Erase and program attempts, including failed and silent writes.
    pub writes: usize,
    /// Maximum bytes affected by a failed mutation, clamped to its actual length.
    pub tear: usize,
    /// Acknowledge a successful erase without changing storage.
    pub silent_erase: bool,
    /// Acknowledge a successful program without changing storage.
    pub silent_program: bool,
}

impl Flash {
    /// Returns erased storage with zero counters and no fault injection.
    pub(crate) fn new() -> Self {
        Self {
            bytes: vec![255; JOURNAL_BYTES],
            calls: 0,
            fail_at: None,
            writes: 0,
            tear: 0,
            silent_erase: false,
            silent_program: false,
        }
    }

    /// Checks the absolute byte `offset` against the requested operation `alignment`.
    ///
    /// # Panics
    /// Misaligned write or erase requests must fail even during fault injection.
    fn verify_alignment(
        offset: usize,
        alignment: usize,
    ) {
        assert!(
            offset.is_multiple_of(alignment),
            "unaligned flash operation at {offset}"
        );
    }

    /// Records one attempted operation at absolute byte `offset`. Returns its entire mutable range
    /// of `length` bytes and whether the operation was interrupted. Reads require one-byte `alignment`.
    ///
    /// # Errors
    /// Reports an address that cannot fit the host index.
    ///
    /// # Panics
    /// An unaligned or out-of-range request or counter overflow breaks the test contract
    /// even when the caller expects an injected I/O failure.
    fn operation(
        &mut self,
        offset: u32,
        length: usize,
        alignment: usize,
    ) -> Result<(&mut [u8], bool), FlashError> {
        let start = usize::try_from(offset.strict_sub(FLASH_OFFSET)).map_err(FlashError::Address)?;
        Self::verify_alignment(usize::try_from(offset).map_err(FlashError::Address)?, alignment);
        let failed = self.fail_at == Some(self.calls);
        self.calls = self.calls.strict_add(1);
        let window = self.bytes.split_at_mut(start).1.split_at_mut(length).0;
        Ok((window, failed))
    }
}
impl Storage for Flash {
    /// A simulated interruption, or a host address conversion error.
    type Error = FlashError;

    /// Returns a future that copies up to one page from absolute `offset` into `bytes` at first poll.
    ///
    /// # Errors
    /// An invalid host index or injected read failure leaves the destination untouched.
    ///
    /// # Panics
    /// Oversized reads, invalid offsets or exhausted counters fail the test.
    fn read(
        &mut self,
        offset: u32,
        bytes: &mut [u8],
    ) -> impl Future<Output = Result<(), FlashError>> {
        poll_fn(move |_| {
            assert!(bytes.len() <= PAGE_BYTES, "journal read exceeds one page");
            let (source, failed) = self.operation(offset, bytes.len(), 1)?;
            if failed {
                return Poll::Ready(Err(FlashError::Read));
            }
            bytes.copy_from_slice(source);
            Poll::Ready(Ok(()))
        })
    }

    /// Returns a future that erases one sector at absolute `offset` on first poll.
    /// Silent erase mode acknowledges success without changing the sector.
    ///
    /// # Errors
    /// Reports a host address conversion failure or an injected erase fault after the configured prefix.
    ///
    /// # Panics
    /// Misalignment, invalid offsets or exhausted counters fail the test.
    fn erase_sector(
        &mut self,
        offset: u32,
    ) -> impl Future<Output = Result<(), FlashError>> {
        poll_fn(move |_| {
            self.writes = self.writes.strict_add(1);
            let silent = self.silent_erase;
            let torn = self.tear.min(SECTOR_BYTES);
            let (sector, failed) = self.operation(offset, SECTOR_BYTES, SECTOR_BYTES)?;
            if failed {
                sector.split_at_mut(torn).0.fill(255);
                return Poll::Ready(Err(FlashError::Erase));
            }
            if !silent {
                sector.fill(255);
            }
            Poll::Ready(Ok(()))
        })
    }

    /// Returns a future that clears NOR bits from `bytes` at absolute `offset` on first poll.
    /// Silent programming acknowledges success without changing the page.
    ///
    /// # Errors
    /// Reports a host address conversion failure or a program fault after applying the configured prefix.
    ///
    /// # Panics
    /// Misalignment, invalid offsets, counter overflow and attempts to set cleared bits fail the test.
    fn program_page(
        &mut self,
        offset: u32,
        bytes: &[u8; PAGE_BYTES],
    ) -> impl Future<Output = Result<(), FlashError>> {
        poll_fn(move |_| {
            self.writes = self.writes.strict_add(1);
            let silent = self.silent_program;
            let torn = self.tear.min(PAGE_BYTES);
            let (page, failed) = self.operation(offset, PAGE_BYTES, PAGE_BYTES)?;
            if silent && !failed {
                return Poll::Ready(Ok(()));
            }
            let length = if failed { torn } else { PAGE_BYTES };
            for (old, &new) in page.iter_mut().take(length).zip(bytes) {
                assert_eq!(*old & new, new, "program tried to set a zero bit");
                *old &= new;
            }
            Poll::Ready(if failed { Err(FlashError::Program) } else { Ok(()) })
        })
    }
}
