//! Initialization/publication ordering shared by the interrupt executor and host regressions.

use core::cell::Cell;

/// Runs `initialize` once and publishes `started`; the caller must exclude concurrent starts/readers.
///
/// The callback must fully initialize storage before returning. The caller supplies cross-core
/// exclusion and memory barriers.
/// If the callback panics, readiness remains false, but its own partially modified state is not rolled back.
///
/// # Panics
/// A duplicate start fails before invoking the callback. A callback panic propagates without publication.
pub(crate) fn initialize_once(
    started: &Cell<bool>,
    initialize: impl FnOnce(),
) {
    assert!(
        !started.get(),
        "InterruptExecutor::start() called multiple times on the same executor."
    );
    initialize();
    started.set(true);
}

#[cfg(test)]
/// Publication must not admit readers while the initializer still owns uninitialized storage.
mod tests {
    // The parent HAL is no_std. Only this test module links the host panic runtime.
    extern crate std as test_std;
    use core::panic::AssertUnwindSafe;

    use self::test_std::panic::catch_unwind;
    use super::{Cell, initialize_once};

    /// A reader observing the flag during initialization must not be told storage is ready.
    ///
    /// # Panics
    /// Readiness published before the write or missing afterward fails this test.
    #[test]
    fn readiness_is_published_only_after_storage_initialization() {
        let started = Cell::new(false);
        let storage = Cell::new(None);
        initialize_once(&started, || {
            assert!(!started.get(), "reader could access uninitialized executor storage");
            storage.set(Some(42_u8));
        });
        assert!(started.get());
        assert_eq!(storage.get(), Some(42_u8));
    }

    /// A second start must fail before replacing the first executor's live state.
    ///
    /// # Panics
    /// A duplicate must unwind before the first stored value changes.
    #[test]
    fn duplicate_start_cannot_run_initializer() {
        let started = Cell::new(false);
        let initialized = Cell::new(0_u8);
        initialize_once(&started, || initialized.set(1));
        assert!(
            catch_unwind(AssertUnwindSafe(|| {
                initialize_once(&started, || initialized.set(2));
            }))
            .is_err()
        );
        assert_eq!(initialized.get(), 1);
        assert!(started.get());
    }

    /// Failed initialization does not publish readiness or pretend to undo callback effects.
    ///
    /// # Panics
    /// The nested start must unwind and leave the outer storage modified but unpublished.
    #[test]
    fn initializer_panic_retains_unpublished_partial_state() {
        let started = Cell::new(false);
        let storage = Cell::new(None);
        assert!(
            catch_unwind(AssertUnwindSafe(|| {
                initialize_once(&started, || {
                    storage.set(Some(42_u8));
                    // A nested dependency is already running. Its duplicate-start
                    // assertion interrupts the outer initializer after the write.
                    initialize_once(&Cell::new(true), || storage.set(None));
                });
            }))
            .is_err()
        );
        assert!(!started.get());
        assert_eq!(storage.get(), Some(42_u8));
    }
}
