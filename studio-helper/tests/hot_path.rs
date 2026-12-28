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

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use dashboard_helper_protocol::*;
use studio_helper::jobs::JobStore;
use studio_helper::jobs::logs::LogInput;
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
    /// Returns System allocation for `l`, counting requested bytes even on allocation failure.
    /// # Safety
    /// `l` must satisfy GlobalAlloc allocation preconditions; returned null retains System failure semantics.
    unsafe fn alloc(
        &self,
        l: Layout,
    ) -> *mut u8 {
        count(l.size());
        // SAFETY: the caller provided a valid nonzero allocation layout.
        unsafe { System.alloc(l) }
    }

    /// Releases `p` with its original `l` through System.
    /// # Safety
    /// `p` must be a live System allocation matching `l`, with no later use.
    unsafe fn dealloc(
        &self,
        p: *mut u8,
        l: Layout,
    ) {
        // SAFETY: the original System allocation and its matching layout are released once.
        unsafe { System.dealloc(p, l) }
    }

    /// Returns System reallocation of `p`/`l` to `n` bytes and counts requested new size.
    /// # Safety
    /// `p`, `l` and nonzero `n` must meet GlobalAlloc reallocation preconditions;
    /// failure retains the old allocation under System semantics.
    unsafe fn realloc(
        &self,
        p: *mut u8,
        l: Layout,
        n: usize,
    ) -> *mut u8 {
        count(n);
        // SAFETY: the original System pointer, layout and requested size pass through unchanged.
        unsafe { System.realloc(p, l, n) }
    }
}
/// Installs counting for the entire dedicated test process, including harness allocations.
#[global_allocator]
static ALLOC: Counting = Counting;
#[test]
/// Full retained/queued history must stay below allocation-volume budgets; escaped and
/// Unicode fragments round-trip exactly within each serialized event envelope.
fn full_history_ingestion_does_not_copy_retained_records() {
    let mut s = JobStore::new(SessionId::new("a".repeat(32)).unwrap());
    let id = JobId::new("b".repeat(32)).unwrap();
    assert_eq!(s.start(id.clone(), OperationKind::DeviceScan, None).unwrap().job_id, id);
    let input = LogInput {
        stage: StageId::Probe(ProbeStage::DeviceDetection),
        source: Source::Stdout,
        text: "x".repeat(256),
        progress: false,
    };
    for _ in 0..1100 {
        s.append(&id, input.clone()).unwrap();
    }
    for _ in 0..256 {
        assert_eq!(s.enqueue(&id, input.clone()), Ok(true));
    }
    let before = BYTES.load(Ordering::Relaxed);
    for _ in 0..1000 {
        s.append(&id, input.clone()).unwrap();
    }
    let allocated = BYTES.load(Ordering::Relaxed) - before;
    assert!(!OVERFLOW.load(Ordering::Relaxed), "allocation counter overflowed");
    println!("1000 appends with 1024 retained and 256 queued records allocated {allocated} bytes");
    assert!(allocated < 32_000_000, "bounded append must not clone retained history");
    for text in [
        "\"".repeat(1024),
        "\\".repeat(1024),
        "\0".repeat(1024),
        "🦀".repeat(256),
    ] {
        let mut input = input.clone();
        input.text = text;
        let before = BYTES.load(Ordering::Relaxed);
        for _ in 0..100 {
            s.append(&id, input.clone()).unwrap();
        }
        let allocated = BYTES.load(Ordering::Relaxed) - before;
        assert!(!OVERFLOW.load(Ordering::Relaxed), "allocation counter overflowed");
        println!(
            "100 maximum chunks starting {:?}: {allocated} cumulative allocated bytes",
            input.text.chars().next()
        );
        assert!(
            allocated < 4_000_000,
            "fitting must not repeatedly serialize shrinking text"
        );
        let after = s
            .poll(
                &id,
                PollRequest {
                    after: u64::MAX,
                    limit: 1,
                },
            )
            .unwrap()
            .next
            - 1;
        // A separate append starts at this cursor; every fragment must preserve exact text.
        s.append(&id, input.clone()).unwrap();
        let batch = s.poll(&id, PollRequest { after, limit: 128 }).unwrap();
        let joined: String = batch
            .records
            .iter()
            .map(|event| {
                assert!(encode(event).unwrap().len() <= 1024);
                event.text.as_str()
            })
            .collect();
        assert_eq!(joined, input.text);
    }
}
