# Examples

A stage failure produces one bounded summary. A sink with no remaining sequence identities must reject publication.

```rust
use dashboard_configurator::events::{
    EventCode,
    EventError,
    EventInput,
    EventSink,
    EventStore,
    RecordOutcome,
};
use dashboard_configurator::resources::{HostSummary, record_host_summary};
/// A closed sink whose sequence space has been consumed.
struct Full;
impl EventSink for Full {
    /// Reject this `input` because no fresh sequence remains.
    fn record(
        &mut self,
        input: EventInput<'_>,
    ) -> Result<RecordOutcome, EventError> {
        EventCode::new(input.code).map(|_| ())?;
        Err(EventError::SequenceExhausted)
    }
}
let mut store = EventStore::default();
let summary = HostSummary::StageFailed;
assert_eq!(
    record_host_summary(&mut store, summary, Some("job 7"), 10, None)
        .map(|receipt| receipt.seq.get()),
    Ok(1),
    "one summary"
);
assert_eq!(
    record_host_summary(&mut Full, summary, None, 11, None),
    Err(EventError::SequenceExhausted),
    "forward rejection"
);
```
