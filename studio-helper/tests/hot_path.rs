#![feature(
    marked_unchecked_type_aliases,
    multiple_supertrait_upcastable,
    must_not_suspend,
    non_exhaustive_omitted_patterns_lint,
    strict_provenance_lints,
    supertrait_item_shadowing,
    unqualified_local_imports
)]
#![cfg_attr(doc, feature(rustdoc_missing_doc_code_examples))]
#![cfg_attr(doc, deny(rustdoc::missing_doc_code_examples))]
#![doc(test(attr(deny(warnings))))]
#![deny(clippy::print_stderr, clippy::print_stdout)]
//! Single-test allocation-volume regression for bounded job history ingestion; no timing claims.

/// Shared checked fixture diagnostics for fallible setup and comparisons.
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
#[cfg(test)]
pub mod checks;

#[cfg(test)]
mod tests {
    //! Exercise the public helper API with deterministic fixtures.
    use core::alloc::{GlobalAlloc, Layout};
    use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::alloc::System;

    use dashboard_helper_protocol::*;
    use studio_helper::jobs::JobStore;
    use studio_helper::jobs::logs::LogInput;

    use super::checks::{Checked as _, check, check_eq};
    /// System allocator wrapper counting requested allocation volume for this test binary.
    struct Counting;
    /// Cumulative requested bytes; relaxed ordering is sufficient for this single-test measurement.
    static BYTES: AtomicU64 = AtomicU64::new(0);
    /// A failed conversion or addition invalidates every subsequent measurement.
    static OVERFLOW: AtomicBool = AtomicBool::new(false);

    /// Record `size` requested bytes without allocating or panicking in an allocator callback.
    fn count(size: usize) {
        if BYTES
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |total| {
                total.checked_add(u64::try_from(size).ok()?)
            })
            .is_err()
        {
            OVERFLOW.store(true, Ordering::Relaxed);
        }
    }

    // SAFETY: every allocation operation delegates directly to System with the original
    // layout, pointer and length. Counting does not access the allocation or unwind.
    unsafe impl GlobalAlloc for Counting {
        /// Returns System allocation for `layout`, counting requested bytes even on allocation failure.
        /// # Safety
        /// `layout` must satisfy `GlobalAlloc` allocation preconditions; returned null retains System failure
        /// semantics.
        unsafe fn alloc(
            &self,
            layout: Layout,
        ) -> *mut u8 {
            count(layout.size());
            // SAFETY: the caller provided a valid nonzero allocation layout.
            unsafe { System.alloc(layout) }
        }

        /// Releases `ptr` with its original `layout` through System.
        /// # Safety
        /// `ptr` must be a live System allocation matching `layout`, with no later use.
        unsafe fn dealloc(
            &self,
            ptr: *mut u8,
            layout: Layout,
        ) {
            // SAFETY: the original System allocation and its matching layout are released once.
            unsafe { System.dealloc(ptr, layout) }
        }

        /// Returns System reallocation of `ptr`/`layout` to `new_size` bytes and counts requested new size.
        /// # Safety
        /// `ptr`, `layout` and nonzero `new_size` must meet `GlobalAlloc` reallocation preconditions;
        /// failure retains the old allocation under System semantics.
        unsafe fn realloc(
            &self,
            ptr: *mut u8,
            layout: Layout,
            new_size: usize,
        ) -> *mut u8 {
            count(new_size);
            // SAFETY: the original System pointer, layout and requested size pass through unchanged.
            unsafe { System.realloc(ptr, layout, new_size) }
        }
    }
    /// Installs counting for the entire dedicated test process, including harness allocations.
    #[global_allocator]
    static ALLOC: Counting = Counting;
    #[test]
    /// Full retained/queued history must stay below allocation-volume budgets; escaped and
    /// Unicode fragments round-trip exactly within each serialized event envelope.
    ///
    /// # Errors
    /// Return an error for fixture failure or a counter overflow, budget violation or changed output fragment.
    fn full_history_ingestion_does_not_copy_retained_records() -> Result<(), String> {
        let mut store = JobStore::new(SessionId::new("a".repeat(32)).checked()?);
        let id = JobId::new("b".repeat(32)).checked()?;
        check_eq!(
            store
                .start(id.clone(), OperationKind::DeviceScan, None)
                .checked()?
                .job_id,
            id
        );
        let input = LogInput {
            stage: StageId::Probe(ProbeStage::DeviceDetection),
            source: Source::Stdout,
            text: "x".repeat(256),
            progress: false,
        };
        for _ in 0_u32..1100 {
            store.append(&id, input.clone()).checked()?;
        }
        for _ in 0_u32..256 {
            check_eq!(store.enqueue(&id, input.clone()), Ok(true));
        }
        let before = BYTES.load(Ordering::Relaxed);
        for _ in 0_u32..1000 {
            store.append(&id, input.clone()).checked()?;
        }
        let allocated = BYTES.load(Ordering::Relaxed).checked_sub(before).checked()?;
        check!(!OVERFLOW.load(Ordering::Relaxed), "allocation counter overflowed");
        check!(
            allocated < 32_000_000,
            "1000 appends with 1024 retained and 256 queued records allocated {allocated} bytes"
        );
        for text in [
            "\"".repeat(1024),
            "\\".repeat(1024),
            "\0".repeat(1024),
            "\u{1f980}".repeat(256),
        ] {
            let mut chunk = input.clone();
            chunk.text = text;
            let start = BYTES.load(Ordering::Relaxed);
            for _ in 0_u32..100 {
                store.append(&id, chunk.clone()).checked()?;
            }
            let volume = BYTES.load(Ordering::Relaxed).checked_sub(start).checked()?;
            check!(!OVERFLOW.load(Ordering::Relaxed), "allocation counter overflowed");
            check!(
                volume < 4_000_000,
                "100 maximum chunks starting at U+{:04X} allocated {volume} bytes",
                u32::from(chunk.text.chars().next().checked()?)
            );
            let after = store
                .poll(
                    &id,
                    PollRequest {
                        after: u64::MAX,
                        limit: 1,
                    },
                )
                .checked()?
                .next
                .checked_sub(1)
                .checked()?;
            // A separate append starts at this cursor; every fragment must preserve exact text.
            store.append(&id, chunk.clone()).checked()?;
            let batch = store.poll(&id, PollRequest { after, limit: 128 }).checked()?;
            let mut joined = String::new();
            for event in batch.records.iter() {
                check!(encode(event).checked()?.len() <= 1024, "oversized event");
                joined.push_str(event.text.as_str());
            }
            check_eq!(joined, chunk.text);
        }
        Ok(())
    }
}
