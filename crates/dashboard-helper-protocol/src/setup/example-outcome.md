
# Examples

A failed step requires a cause. A successful step cannot carry one.

```rust
use dashboard_helper_protocol::setup::{SetupCommand, SetupStepId, SetupStepOutcome};
use dashboard_helper_protocol::{SetupStage, StageState, ToolId};

let step = SetupStepId {
    tool: ToolId::Rustup,
    stage: SetupStage::Check,
    command: SetupCommand::Version,
};
let done = SetupStepOutcome {
    step,
    state: StageState::Succeeded,
    failure: None,
    raw_exit: None,
    elapsed_ms: 5,
    output_incomplete: false,
};
assert_eq!(done.validate(), Ok(()), "completed without failure");
let failed = SetupStepOutcome {
    state: StageState::Failed,
    ..done
};
assert!(failed.validate().is_err(), "failed steps need a cause");
```
