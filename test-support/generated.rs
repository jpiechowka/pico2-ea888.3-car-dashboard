//! Failure-only context for bounded generated tests in the separate workspaces.
use std::io::{self, Write, stderr};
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
    /// Return a silent guard for family `name`, generator `seed` and case `index`.
    ///
    /// [`retained_case_identity`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/test-support/generated.rs)
    /// preserves a zero-based index independently of the seed.
    pub(super) const fn new(
        name: &'static str,
        seed: u64,
        index: usize,
    ) -> Self {
        Self { name, seed, index }
    }

    /// Return success without writing to `output` unless `unwinding` is true.
    ///
    /// A failing case prints its seed in hexadecimal and index in decimal in
    /// [`retained_case_identity`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/test-support/generated.rs).
    ///
    /// # Errors
    /// Returns the first output error, possibly after a partial diagnostic.
    fn report(
        &self,
        mut output: impl Write,
        unwinding: bool,
    ) -> io::Result<()> {
        if unwinding {
            writeln!(
                output,
                "generated case: {} seed={:#x} index={}",
                self.name, self.seed, self.index
            )?;
        }
        Ok(())
    }
}
impl Drop for Case {
    /// Emit the retained label, seed and index to stderr only during panic unwinding.
    ///
    /// The ordinary completion path in
    /// [`retained_case_identity`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/test-support/generated.rs)
    /// leaves an empty diagnostic buffer.
    ///
    /// # Panics
    /// Like the original stderr reporter, an output failure while unwinding is fatal.
    fn drop(&mut self) {
        if panicking() {
            let status = self.report(stderr().lock(), true);
            assert!(status.is_ok(), "failed to write generated-case diagnostic: {status:?}");
        }
    }
}

/// Exercise diagnostic content and error propagation without causing a double panic.
#[cfg(test)]
mod tests {
    use super::Case;

    /// Return success for silent completion, exact failure text and a rejected short write.
    ///
    /// # Errors
    /// Returns an output failure or an unexpected diagnostic.
    #[test]
    fn retained_case_identity() -> Result<(), String> {
        let case = Case::new("frame", 0xFE, 0);
        let mut bytes = Vec::new();
        case.report(&mut bytes, false).map_err(|error| error.to_string())?;
        if !bytes.is_empty() {
            return Err("diagnostic emitted outside panic".into());
        }
        case.report(&mut bytes, true).map_err(|error| error.to_string())?;
        if bytes != b"generated case: frame seed=0xfe index=0\n" {
            return Err(format!("unexpected failure details {bytes:?}"));
        }
        if case.report(&mut [0_u8; 3][..], true).is_ok() {
            return Err("accepted an incomplete diagnostic".into());
        }
        Ok(())
    }
}
