
# Examples

Before execution the owner sees the assigned pending step in the first stage.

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
use dashboard_helper_protocol::{SetupStage, StageState, ToolId};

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
let initial = plan.map(SetupLedger::new);
let pending = initial.map(|ledger| {
    let mine = SetupLedger::assigned_outcomes(&ledger, assignment.executor);
    (
        SetupLedger::outcomes(&ledger) == mine,
        SetupLedger::projection(&ledger)
            .first()
            .map(|stage| stage.state),
    )
});
assert_eq!(
    pending,
    Ok((true, Some(StageState::Pending))),
    "pending local check"
);
```
