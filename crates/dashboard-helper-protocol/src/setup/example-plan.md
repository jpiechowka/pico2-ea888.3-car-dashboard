
# Examples

Assign a version check once. A duplicate tuple makes the plan invalid.

```rust
use dashboard_helper_protocol::{ToolId,SetupStage,setup::{SetupCommand,SetupStepId}};
use dashboard_helper_protocol::setup::{SetupPlan,SetupAssignment,SetupExecutor,DelegationShape};

let step=SetupStepId{tool:ToolId::Rustup,stage:SetupStage::Check,command:SetupCommand::Version};
let assignment=SetupAssignment{step,executor:SetupExecutor::OriginalOwner};
let plan=SetupPlan::new(vec![assignment],DelegationShape::Cold);
assert!(matches!(plan, Ok(order) if SetupPlan::entries(&order)==[assignment] && SetupPlan::shape(&order)==DelegationShape::Cold),"one local assignment");
assert!(SetupPlan::new(vec![assignment,assignment],DelegationShape::Cold).is_err(),"duplicate work");
```
