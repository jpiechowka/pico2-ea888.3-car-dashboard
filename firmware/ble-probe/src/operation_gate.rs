//! Cross-core operation leases and terminal radio admission.
use core::sync::atomic::{AtomicBool, AtomicU8, Ordering};

/// Host initialization completed; does not prove connection or adapter compatibility.
pub(crate) static RADIO_READY: AtomicBool = AtomicBool::new(false);
/// Latched fatal host/radio condition that stops supervisor feeding.
pub(crate) static RADIO_FATAL: AtomicBool = AtomicBool::new(false);

/// Permanent closure may supersede either live owner before its release.
const TERMINAL: u8 = 3;

/// Excludes connection lifetimes from journal mutation, including each restoration
/// between pages. Scanning is permitted: its permanent bus owner parks separately.
///
/// This guard is independent of UI state and closes queued-request admission races.
pub(crate) struct OperationGate {
    /// Zero is idle, one owns a connection, two owns a mutation, three is terminal.
    owner: AtomicU8,
}
impl OperationGate {
    /// Returns an idle gate. It owns no radio, storage or peripheral resources.
    pub(crate) const fn new() -> Self {
        Self {
            owner: AtomicU8::new(0),
        }
    }

    /// Returns an affine connection lease if idle, otherwise None without effects.
    /// Retain through connect cancellation and acknowledged link cleanup; never
    /// drop merely because an application timeout or close submission occurred.
    pub(crate) fn connection(&self) -> Option<OperationLease<'_>> { self.acquire(1) }

    /// Returns an affine mutation lease if no connection/mutation owns this gate.
    /// Retain across admission, every journal page and owner restoration. None is
    /// an ordinary Busy result; callers must not erase/program before admission.
    pub(crate) fn mutation(&self) -> Option<OperationLease<'_>> { self.acquire(2) }

    /// Permanently rejects new connection/mutation admission until reset, even when
    /// an existing lease is later dropped. Existing owners still perform restoration;
    /// this does not cancel an already admitted synchronous flash operation.
    pub(crate) fn close(&self) { self.owner.store(TERMINAL, Ordering::Release); }

    /// Claims idle state for private nonzero `owner`, returning its unique lease.
    /// Acquire/Release ordering makes admission/release coherent across both cores.
    fn acquire(
        &self,
        owner: u8,
    ) -> Option<OperationLease<'_>> {
        self.owner
            .compare_exchange(0, owner, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| OperationLease { gate: self, owner })
    }
}
/// Unique operation permission; no Clone/Copy or public constructor is provided.
#[must_use = "retain until acknowledged cleanup or full mutation restoration"]
pub(crate) struct OperationLease<'gate> {
    /// Gate whose unique nonzero owner is released by Drop.
    gate: &'gate OperationGate,
    /// Exact live owner state; Drop may clear only this state, never terminal closure.
    owner: u8,
}
impl Drop for OperationLease<'_> {
    /// Releases the sole owner's live gate after caller-established terminal conditions.
    /// A fatal closure remains terminal after release, including cancellation drops.
    ///
    /// The token does not perform link or flash cleanup. Only terminal closure may replace its owner.
    ///
    /// # Panics
    /// Detects an impossible owner change while the unique token is held.
    fn drop(&mut self) {
        if let Err(owner) = self
            .gate
            .owner
            .compare_exchange(self.owner, 0, Ordering::AcqRel, Ordering::Acquire)
        {
            assert!(matches!(owner, TERMINAL), "operation owner mismatch");
        }
    }
}
/// Core0 radio/storage admission, also coherent with core1 intent publication.
pub(crate) static OPERATION_GATE: OperationGate = OperationGate::new();

/// Closes future operation admission and latches unhealthy radio state synchronously.
/// Call before dropping unconfirmed radio work or awaiting terminal event capacity.
///
/// A held lease cannot reopen admission; supervisor observes fatal without queue progress.
pub(crate) fn latch_radio_fault() {
    OPERATION_GATE.close();
    RADIO_FATAL.store(true, Ordering::Release);
    RADIO_READY.store(false, Ordering::Release);
}
