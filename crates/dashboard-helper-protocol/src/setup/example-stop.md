
# Examples

Cancelling pending work retains a cause and reports the interruption in the tool summary.

```rust
use dashboard_helper_protocol::setup::{
    DelegationShape,SetupPlan,SetupAssignment,SetupStepId,SetupExecutor,SetupCommand,SetupLedger,SetupFailure,
};
use dashboard_helper_protocol::{ToolId,SetupStage};


let step=SetupStepId{tool:ToolId::Rustup,stage:SetupStage::Check,command:SetupCommand::Version};
let assignment=SetupAssignment{step,executor:SetupExecutor::OriginalOwner};
let plan=SetupPlan::new(vec![assignment],DelegationShape::Cold);
let stopped=plan.map(|order|{
    let mut ledger=SetupLedger::new(order);
    let before=SetupLedger::stop_cause(&ledger);
    SetupLedger::stop(&mut ledger,SetupFailure::Cancelled);
    let tools=SetupLedger::tool_projection(&ledger,SetupStage::Check);
    let reason=tools.first().and_then(|tool|tool.reason.clone());
    (before,SetupLedger::stop_cause(&ledger),reason)
});
assert!(matches!(stopped,Ok((None,Some(SetupFailure::Cancelled),Some(reason))) if reason.as_str()=="setup interrupted"),"cancellation is visible");
```
