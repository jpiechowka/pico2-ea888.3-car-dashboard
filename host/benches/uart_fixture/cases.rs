//! Lifetime-bound backing storage for the real Embassy single-reader/single-writer ring.
use core::marker::PhantomData;

use embassy_hal_internal::atomic_ring_buffer::{Reader, RingBuffer, Writer};

/// Keeps exclusive access to the borrowed bytes until all endpoints are released
/// and the ring is deinitialized, including during unwinding.
pub(super) struct Fixture<'storage> {
    /// Initialized exactly once with the exclusive storage represented below.
    ring: RingBuffer,
    /// The HAL erases this lifetime when it stores the raw pointer.
    storage: PhantomData<&'storage mut [u8]>,
}

impl<'storage> Fixture<'storage> {
    /// Returns a software UART fixture borrowing `bytes` exclusively without transferring ownership.
    ///
    /// # Panics
    ///
    /// Empty storage cannot represent a writable ring.
    pub(super) fn new(bytes: &'storage mut [u8]) -> Self {
        assert!(!bytes.is_empty(), "nonempty ring storage");
        let ring = RingBuffer::new();
        // SAFETY: this new ring is unpublished. The exclusive 'storage borrow
        // covers the full slice through deinitialization in Drop.
        unsafe {
            ring.init(bytes.as_mut_ptr(), bytes.len());
        }
        Self {
            ring,
            storage: PhantomData,
        }
    }

    /// Returns the shared status view and sole reader and writer. The mutable
    /// borrow rules out a second pair and deinitialization while either is used.
    pub(super) fn split(&mut self) -> (&RingBuffer, Reader<'_>, Writer<'_>) {
        // SAFETY: only new creates this initialized fixture. The exclusive
        // borrow prevents competing endpoints until these are released.
        let reader = unsafe { self.ring.reader() };
        // SAFETY: the same exclusive borrow reserves the only writer independently of the reader.
        let writer = unsafe { self.ring.writer() };
        (&self.ring, reader, writer)
    }
}

impl Drop for Fixture<'_> {
    /// Release the erased pointer before the caller can reuse the original bytes.
    fn drop(&mut self) {
        // SAFETY: the unique drop borrow excludes every split endpoint.
        unsafe {
            self.ring.deinit();
        }
    }
}
