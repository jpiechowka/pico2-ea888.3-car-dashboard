//! Preserve Criterion's deferred drop and batch storage. Each concrete setup and
//! output type must have an unused representation for the failure marker.
/// Validate the result of one fallible `operation` before Criterion records the output.
///
/// Return the successful output in a present slot for Criterion to observe and drop.
/// The absent case fails the assertion before any timing sample is recorded.
///
/// # Panics
/// Failed setup or an iteration identifies the innermost rejected fixture operation.
#[inline]
#[track_caller]
pub(super) fn batched<Value, Operation>(operation: Operation) -> Option<Value>
where
    Operation: FnOnce() -> Result<Value, String>,
{
    const {
        assert!(size_of::<Value>() == size_of::<Option<Value>>(), "batched output size");
        assert!(
            align_of::<Value>() == align_of::<Option<Value>>(),
            "batched output alignment"
        );
    }
    let outcome = operation();
    assert_eq!(outcome.as_ref().err(), None, "benchmark fixture rejected");
    outcome.ok()
}
