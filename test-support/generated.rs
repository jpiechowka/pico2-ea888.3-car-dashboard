//! Failure-only context for bounded generated tests in the separate workspaces.
use std::io::{Write as _, stderr};
use std::thread::panicking;

/// Scope guard printing reproducible case context only during panic unwinding.
/// In panic-abort builds Drop does not run; ordinary success emits no output.
pub(super) struct Case {
    /// Static generated-test family label, without private input payloads.
    name: &'static str,
    /// Deterministic generator seed printed in hexadecimal.
    seed: u64,
    /// Zero-based generated input index.
    index: usize,
}
impl Case {
    /// Return a guard for family `name`, generator `seed` and case `index`; performs no generation or logging yet.
    pub(super) const fn new(
        name: &'static str,
        seed: u64,
        index: usize,
    ) -> Self {
        Self { name, seed, index }
    }
}
impl Drop for Case {
    /// Emit the retained label/seed/index to stderr only while unwinding an active test panic.
    ///
    /// # Panics
    /// Like the original stderr reporter, an output failure while unwinding is fatal.
    fn drop(&mut self) {
        if panicking() {
            let status = writeln!(
                stderr().lock(),
                "generated case: {} seed={:#x} index={}",
                self.name,
                self.seed,
                self.index
            );
            assert!(status.is_ok(), "failed to write generated-case diagnostic: {status:?}");
        }
    }
}
