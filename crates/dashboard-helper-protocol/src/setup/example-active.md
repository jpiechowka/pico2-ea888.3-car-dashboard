
# Examples

The ledger starts idle. Starting the same step twice fails and preserves the active work.

```rust
use dashboard_helper_protocol::setup::{
    DelegationShape,
    SetupAssignment,
    SetupCommand,
    SetupExecutor,
    SetupLedger,
    SetupPlan,
    SetupStepId,
};
use dashboard_helper_protocol::{Error, SetupStage, ToolId};

let step = SetupStepId {
    tool: ToolId::Rustup,
    stage: SetupStage::Check,
    command: SetupCommand::Version,
};
let assignment = SetupAssignment {
    step,
    executor: SetupExecutor::OriginalOwner,
};
let plan = SetupPlan::new(vec![assignment], DelegationShape::Cold);
let initial = plan.and_then(|order| {
    let mut ledger = SetupLedger::new(order);
    let before = SetupLedger::active(&ledger);
    SetupLedger::start_next(&mut ledger, assignment.executor, step)?;
    let duplicate = SetupLedger::start_next(&mut ledger, assignment.executor, step);
    Ok((before, duplicate, SetupLedger::active(&ledger)))
});
assert_eq!(
    initial,
    Ok((None, Err(Error::InvalidState), Some(step))),
    "a rejected duplicate leaves the original work active"
);
```
