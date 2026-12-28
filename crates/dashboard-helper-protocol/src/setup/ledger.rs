//! Finite ordered setup execution and projections; no processes or external effects are performed here.
use super::{
    Debug,
    DelegationShape,
    SetupContinuationResult,
    SetupExecutor,
    SetupFailure,
    SetupRole,
    SetupStageOutcome,
    SetupStepId,
    SetupStepOutcome,
};
use crate::{Error, SETUP_STAGES, SetupStage, StageState, TOOLS, Text, ToolSummary, Wire as _};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// One admitted tuple and the only executor permitted to start it.
#[cfg_attr(doc, doc = include_str!("example-plan.md"))]
pub struct SetupAssignment {
    /// Allowlisted tool/stage/command identity.
    pub step: SetupStepId,
    /// Original owner or retained peer association.
    pub executor: SetupExecutor,
}
/// Private immutable finite ordering. The Setup owner supplies dependency-valid policies.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(doc, doc = include_str!("example-plan.md"))]
pub struct SetupPlan {
    /// One through 82 distinct tuples in owner-selected dependency order.
    entries: Vec<SetupAssignment>,
    /// Peer topology admitted for this attempt.
    shape: DelegationShape,
}
impl SetupPlan {
    /// Return an immutable plan from `entries` and `shape`, rejecting empty/oversized/duplicate/illegal tuples.
    /// Cold plans forbid Peer1; any Peer1 requires a Peer0 assignment. The caller must validate real dependency
    /// ordering and executable authority: membership alone does not supply either.
    ///
    /// # Errors
    ///
    /// Returns `Bounds` outside 1 through 82 assignments, or `Schema` for an illegal, duplicate or unassignable step.
    #[inline]
    #[cfg_attr(doc, doc = include_str!("example-plan.md"))]
    pub fn new(
        entries: Vec<SetupAssignment>,
        shape: DelegationShape,
    ) -> Result<Self, Error> {
        if entries.is_empty() || entries.len() > 82 {
            return Err(Error::Bounds);
        }
        for (i, assignment) in entries.iter().enumerate() {
            assignment.step.validate()?;
            if entries.iter().take(i).any(|prior| prior.step == assignment.step)
                || (shape == DelegationShape::Cold && assignment.executor == SetupExecutor::Peer1)
            {
                return Err(Error::Schema);
            }
        }
        if entries
            .iter()
            .any(|assignment| assignment.executor == SetupExecutor::Peer1)
            && !entries
                .iter()
                .any(|assignment| assignment.executor == SetupExecutor::Peer0)
        {
            return Err(Error::Schema);
        }
        Ok(Self { entries, shape })
    }

    /// Return the borrowed execution order; callers cannot mutate an admitted plan.
    #[inline]
    #[must_use = "The admitted execution order determines the next legal step"]
    #[cfg_attr(doc, doc = include_str!("example-plan.md"))]
    pub fn entries(&self) -> &[SetupAssignment] { &self.entries }

    /// Return the admitted peer topology.
    #[inline]
    #[must_use = "Peer registration depends on the admitted topology"]
    #[cfg_attr(doc, doc = include_str!("example-plan.md"))]
    pub const fn shape(&self) -> DelegationShape { self.shape }
}
#[derive(Clone, Debug, PartialEq, Eq)]
/// Single ordered setup owner: at most one active step and one finish-receipt barrier.
#[cfg_attr(doc, doc = include_str!("example-active.md"))]
pub struct SetupLedger {
    /// Immutable tuple/executor assignment.
    plan: SetupPlan,
    /// Evidence indexed one-for-one with plan entries; completed records survive stop/rejection.
    outcomes: Vec<SetupStepOutcome>,
    /// Running step index, retained on stop until an explicit completion boundary.
    active: Option<usize>,
    /// Completed peer step awaiting owner acknowledgement; blocks all executors.
    receipt: Option<SetupStepId>,
    /// First stop cause, overridden only by `OwnershipCleanupFatal`.
    stop: Option<SetupFailure>,
}
impl SetupLedger {
    /// Return a new owner of `plan` with Pending outcomes, no active work/receipt and no stop latch.
    #[inline]
    #[must_use = "Keep the owner to retain setup progress"]
    #[cfg_attr(doc, doc = include_str!("example-active.md"))]
    pub fn new(plan: SetupPlan) -> Self {
        let outcomes = plan
            .entries
            .iter()
            .map(|assignment| {
                SetupStepOutcome {
                    step: assignment.step,
                    state: StageState::Pending,
                    failure: None,
                    raw_exit: None,
                    elapsed_ms: 0,
                    output_incomplete: false,
                }
            })
            .collect();
        Self {
            plan,
            outcomes,
            active: None,
            receipt: None,
            stop: None,
        }
    }

    /// Return the next unfinished index for `executor`/`step`, without mutation.
    /// Reject active work, receipt barriers, stop latches or mismatched order; return Closed after all entries finish.
    ///
    /// # Errors
    ///
    /// Returns `Closed` when finished or `InvalidState` for blocked or out-of-order work.
    ///
    /// A completed peer step blocks admission until its matching receipt in
    /// [`private_peer_requires_receipt_before_any_next_command`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-helper-protocol/tests/setup.rs).
    fn next(
        &self,
        executor: SetupExecutor,
        step: SetupStepId,
    ) -> Result<usize, Error> {
        if self.active.is_some() || self.receipt.is_some() || self.stop.is_some() {
            return Err(Error::InvalidState);
        }
        let i = self
            .outcomes
            .iter()
            .position(|outcome| !outcome.state.terminal())
            .ok_or(Error::Closed)?;
        if self.plan.entries.get(i) != Some(&SetupAssignment { step, executor }) {
            return Err(Error::InvalidState);
        }
        Ok(i)
    }

    /// Mark the exact next `step` assigned to `executor` Running; return success or leave state unchanged on error.
    ///
    /// # Errors
    ///
    /// Returns `Closed` when complete or `InvalidState` for a blocked or mismatched assignment.
    #[inline]
    #[cfg_attr(doc, doc = include_str!("example-active.md"))]
    pub fn start_next(
        &mut self,
        executor: SetupExecutor,
        step: SetupStepId,
    ) -> Result<(), Error> {
        let i = self.next(executor, step)?;
        self.outcomes.get_mut(i).ok_or(Error::InvalidState)?.state = StageState::Running;
        self.active = Some(i);
        Ok(())
    }

    /// Commit validated terminal `outcome` for the active step; return an error without mutation on mismatch.
    /// Only Succeeded/Failed/Cancelled complete active work. A prior stop forbids success; a failure cause stops
    /// pending entries but preserves completed facts. Peer callers separately install a receipt barrier.
    ///
    /// # Errors
    ///
    /// Rejects invalid outcomes, missing or different active steps, and success after a stop.
    #[inline]
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_helper_protocol::setup::{
    ///     DelegationShape,
    ///     SetupAssignment,
    ///     SetupCommand,
    ///     SetupExecutor,
    ///     SetupLedger,
    ///     SetupPlan,
    ///     SetupStepId,
    ///     SetupStepOutcome,
    /// };
    /// use dashboard_helper_protocol::{SetupStage, StageState, ToolId};
    ///
    /// let step = SetupStepId {
    ///     tool: ToolId::Rustup,
    ///     stage: SetupStage::Check,
    ///     command: SetupCommand::Version,
    /// };
    /// let assignment = SetupAssignment {
    ///     step,
    ///     executor: SetupExecutor::OriginalOwner,
    /// };
    /// let plan = SetupPlan::new(vec![assignment], DelegationShape::Cold);
    /// let initial = plan.map(SetupLedger::new);
    /// let finished = initial.and_then(|mut ledger| {
    ///     let record = SetupStepOutcome {
    ///         step,
    ///         state: StageState::Succeeded,
    ///         failure: None,
    ///         raw_exit: None,
    ///         elapsed_ms: 5,
    ///         output_incomplete: false,
    ///     };
    ///     SetupLedger::start_next(&mut ledger, assignment.executor, step)?;
    ///     SetupLedger::finish_active(&mut ledger, record)?;
    ///     Ok((
    ///         SetupLedger::active(&ledger),
    ///         SetupLedger::finish_active(&mut ledger, record),
    ///     ))
    /// });
    /// assert!(
    ///     matches!(finished, Ok((None, Err(_)))),
    ///     "completion consumes the active step"
    /// );
    /// ```
    pub fn finish_active(
        &mut self,
        outcome: SetupStepOutcome,
    ) -> Result<(), Error> {
        outcome.validate()?;
        let i = self.active.ok_or(Error::InvalidState)?;
        let active = self.outcomes.get_mut(i).ok_or(Error::InvalidState)?;
        if outcome.step != active.step
            || !matches!(
                outcome.state,
                StageState::Succeeded | StageState::Failed | StageState::Cancelled
            )
            || (self.stop.is_some() && outcome.state == StageState::Succeeded)
        {
            return Err(Error::InvalidState);
        }
        let failure = outcome.failure;
        *active = outcome;
        self.active = None;
        if let Some(cause) = failure {
            self.stop(cause);
        }
        Ok(())
    }

    /// Mark the next `step` for `executor` Skipped without failure; return an error without mutation if blocked.
    /// Caller must establish that this prerequisite is unnecessary; this ledger does not inspect tools.
    ///
    /// # Errors
    ///
    /// Returns `Closed` when finished or `InvalidState` if the assignment cannot start next.
    #[inline]
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_helper_protocol::setup::{
    ///     DelegationShape,
    ///     SetupAssignment,
    ///     SetupCommand,
    ///     SetupExecutor,
    ///     SetupLedger,
    ///     SetupPlan,
    ///     SetupStepId,
    /// };
    /// use dashboard_helper_protocol::{SetupStage, ToolId};
    ///
    /// let step = SetupStepId {
    ///     tool: ToolId::Rustup,
    ///     stage: SetupStage::Check,
    ///     command: SetupCommand::Version,
    /// };
    /// let assignment = SetupAssignment {
    ///     step,
    ///     executor: SetupExecutor::OriginalOwner,
    /// };
    /// let plan = SetupPlan::new(vec![assignment], DelegationShape::Cold);
    /// let initial = plan.map(SetupLedger::new);
    /// let skipped = initial.and_then(|mut ledger| {
    ///     SetupLedger::skip_next_unnecessary(&mut ledger, assignment.executor, step)?;
    ///     Ok(SetupLedger::skip_next_unnecessary(
    ///         &mut ledger,
    ///         assignment.executor,
    ///         step,
    ///     ))
    /// });
    /// assert!(matches!(skipped, Ok(Err(_))), "nothing left to skip");
    /// ```
    pub fn skip_next_unnecessary(
        &mut self,
        executor: SetupExecutor,
        step: SetupStepId,
    ) -> Result<(), Error> {
        let i = self.next(executor, step)?;
        self.outcomes.get_mut(i).ok_or(Error::InvalidState)?.state = StageState::Skipped;
        Ok(())
    }

    /// Latch `cause` and skip currently Pending entries with the retained cause.
    /// Preserve Running/completed records and any receipt; only `OwnershipCleanupFatal` overrides an earlier cause.
    #[inline]
    #[cfg_attr(doc, doc = include_str!("example-stop.md"))]
    pub fn stop(
        &mut self,
        cause: SetupFailure,
    ) {
        if self.stop.is_none() || cause == SetupFailure::OwnershipCleanupFatal {
            self.stop = Some(cause);
        }
        for outcome in &mut self.outcomes {
            if outcome.state == StageState::Pending {
                outcome.state = StageState::Skipped;
                outcome.failure = self.stop;
            }
        }
    }

    /// Hold global admission for completed `step`; private transcript code calls this once after valid completion.
    ///
    /// A completed peer step blocks admission until its matching receipt in
    /// [`private_peer_requires_receipt_before_any_next_command`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-helper-protocol/tests/setup.rs).
    pub(super) const fn hold_receipt(
        &mut self,
        step: SetupStepId,
    ) {
        self.receipt = Some(step);
    }

    /// Return success and release the barrier only for matching `step`; errors preserve the outstanding receipt.
    ///
    /// # Errors
    ///
    /// Returns `InvalidState` for a missing receipt or another tuple.
    ///
    /// A completed peer step blocks admission until its matching receipt in
    /// [`private_peer_requires_receipt_before_any_next_command`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-helper-protocol/tests/setup.rs).
    pub(super) fn acknowledge_receipt(
        &mut self,
        step: SetupStepId,
    ) -> Result<(), Error> {
        if self.receipt != Some(step) {
            return Err(Error::InvalidState);
        }
        self.receipt = None;
        Ok(())
    }

    /// Return all five stage summaries from current step evidence, including pending/running work.
    #[inline]
    #[must_use = "The projection does not update client state"]
    #[cfg_attr(doc, doc = include_str!("example-projection.md"))]
    pub fn projection(&self) -> [SetupStageOutcome; 5] { aggregate(&self.outcomes) }

    /// Return the active tuple, or None after completion/before start; stop alone does not clear it.
    #[inline]
    #[must_use = "Stopping a ledger does not clear an active step"]
    #[cfg_attr(doc, doc = include_str!("example-active.md"))]
    pub fn active(&self) -> Option<SetupStepId> { self.active.and_then(|i| self.outcomes.get(i)).map(|item| item.step) }

    /// Return immutable evidence in execution-plan order.
    #[inline]
    #[must_use = "Inspect outcomes before reporting completed work"]
    #[cfg_attr(doc, doc = include_str!("example-projection.md"))]
    pub fn outcomes(&self) -> &[SetupStepOutcome] { &self.outcomes }

    /// Return the retained stop cause; None does not imply every step has completed.
    #[inline]
    #[must_use = "Use the retained cause when reporting an interruption"]
    #[cfg_attr(doc, doc = include_str!("example-stop.md"))]
    pub const fn stop_cause(&self) -> Option<SetupFailure> { self.stop }

    /// Return cloned evidence assigned to `executor`, preserving plan order and including unfinished entries.
    #[inline]
    #[must_use = "Compare the assigned evidence with the peer result"]
    #[cfg_attr(doc, doc = include_str!("example-projection.md"))]
    pub fn assigned_outcomes(
        &self,
        executor: SetupExecutor,
    ) -> Vec<SetupStepOutcome> {
        self.outcomes
            .iter()
            .zip(&self.plan.entries)
            .filter(|pair| pair.1.executor == executor)
            .map(|pair| *pair.0)
            .collect()
    }

    /// Return success only when structurally valid `result` has the expected role and exact assigned outcomes.
    /// Attempt/context/action/process checks belong to the lease owner; result validation never mutates this ledger.
    ///
    /// # Errors
    ///
    /// Reject malformed results, mismatched roles or evidence, and slot one in a Cold plan.
    /// The topology check precedes comparison even if the submitted step list is empty.
    #[inline]
    #[cfg_attr(doc,doc=include_str!("example-result.md"))]
    pub fn validate_result(
        &self,
        result: &SetupContinuationResult,
    ) -> Result<(), Error> {
        result.validate()?;
        let (executor, role) = match (self.plan.shape, result.peer_slot) {
            (DelegationShape::Cold, 0) => (SetupExecutor::Peer0, SetupRole::Continuation),
            (DelegationShape::Native, 0) => (SetupExecutor::Peer0, SetupRole::Bootstrap),
            (DelegationShape::Native, 1) => (SetupExecutor::Peer1, SetupRole::Continuation),
            (DelegationShape::Cold, 1) => return Err(Error::InvalidState),
            (_, 2..) => return Err(Error::Schema),
        };
        if result.role != role || self.assigned_outcomes(executor).as_slice() != result.step_outcomes.as_ref() {
            return Err(Error::InvalidState);
        }
        Ok(())
    }

    /// Return stable tool-order summaries for `stage`, omitting tools with no assigned entries in that stage.
    /// Interrupted groups retain a generic cause marker; this projection contains no command output.
    #[inline]
    #[must_use = "The returned summaries are not stored in the ledger"]
    #[cfg_attr(doc, doc = include_str!("example-stop.md"))]
    pub fn tool_projection(
        &self,
        stage: SetupStage,
    ) -> Vec<ToolSummary> {
        TOOLS
            .into_iter()
            .filter_map(|tool| {
                let group: Vec<_> = self
                    .outcomes
                    .iter()
                    .filter(|outcome| outcome.step.stage == stage && outcome.step.tool == tool)
                    .copied()
                    .collect();
                if group.is_empty() {
                    return None;
                }
                let (status, failure) = bucket(&group);
                Some(ToolSummary {
                    tool,
                    state: status,
                    reason: (status == StageState::Skipped || failure.is_some())
                        .then(|| Text::setup_reason(failure.is_some())),
                })
            })
            .collect()
    }
}
/// Return aggregate state/cause for `outcomes`: unfinished work wins, then Failed, Cancelled and skipped causes.
///
/// Empty/all-skipped groups are Skipped. Failure selection prefers the first Failed cause, then first Cancelled,
/// then first caused Skipped record; successful execution is not inferred from an empty group.
///
/// Cancellation preserves the running stage until completion in
/// [`stop_retains_active_until_boundary_and_skips_with_truthful_cause`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-helper-protocol/tests/setup.rs).
fn bucket(outcomes: &[SetupStepOutcome]) -> (StageState, Option<SetupFailure>) {
    let failure = outcomes
        .iter()
        .find(|outcome| outcome.state == StageState::Failed)
        .and_then(|outcome| outcome.failure)
        .or_else(|| {
            outcomes
                .iter()
                .find(|outcome| outcome.state == StageState::Cancelled)
                .and_then(|outcome| outcome.failure)
        })
        .or_else(|| {
            outcomes.iter().find_map(|outcome| {
                if outcome.state == StageState::Skipped {
                    outcome.failure
                } else {
                    None
                }
            })
        });
    let executed = outcomes.iter().any(|outcome| {
        matches!(
            outcome.state,
            StageState::Running | StageState::Succeeded | StageState::Failed | StageState::Cancelled
        )
    });
    if outcomes
        .iter()
        .any(|outcome| matches!(outcome.state, StageState::Pending | StageState::Running))
    {
        return (
            if executed {
                StageState::Running
            } else {
                StageState::Pending
            },
            failure,
        );
    }
    if outcomes.iter().all(|outcome| outcome.state == StageState::Skipped) {
        return (StageState::Skipped, failure);
    }
    if outcomes.iter().any(|outcome| outcome.state == StageState::Failed) {
        return (StageState::Failed, failure);
    }
    if outcomes.iter().any(|outcome| outcome.state == StageState::Cancelled) {
        return (StageState::Cancelled, failure);
    }
    if let Some(cause) = failure {
        return (
            if cause == SetupFailure::Cancelled {
                StageState::Cancelled
            } else {
                StageState::Failed
            },
            Some(cause),
        );
    }
    (StageState::Succeeded, None)
}
/// Return the five fixed stage projections of `outcomes`; does not validate tuples, duplicates or ordering.
#[inline]
#[must_use = "Use the stage summaries to check result consistency"]
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::setup::{SetupStageOutcome, aggregate};
/// use dashboard_helper_protocol::{SetupStage, StageState};
/// let projected = aggregate(&[]);
/// assert_eq!(
///     projected.first(),
///     Some(&SetupStageOutcome {
///         stage: SetupStage::Check,
///         state: StageState::Skipped,
///         failure: None
///     }),
///     "unassigned stage"
/// );
/// ```
pub fn aggregate(outcomes: &[SetupStepOutcome]) -> [SetupStageOutcome; 5] {
    SETUP_STAGES.map(|stage| {
        let group: Vec<_> = outcomes
            .iter()
            .filter(|outcome| outcome.step.stage == stage)
            .copied()
            .collect();
        let (state, failure) = bucket(&group);
        SetupStageOutcome { stage, state, failure }
    })
}

#[cfg(test)]
mod tests {
    //! Check the result validator independently of peer registration and OS ownership.
    use super::{
        DelegationShape,
        SetupAssignment,
        SetupContinuationResult,
        SetupExecutor,
        SetupFailure,
        SetupLedger,
        SetupPlan,
        SetupRole,
        aggregate,
    };
    use crate::setup::{
        SetupAction,
        SetupInputContext,
        SetupInternalClosure,
        SetupPublication,
        SetupResultState,
        SetupTreeState,
        SetupWorkerState,
        setup_steps,
    };
    use crate::{AttemptId, BoundedVec, Error, Sha256};

    /// Return cancellation evidence for `ledger` and the proposed `slot` and `role`.
    ///
    /// An absent assignment deliberately has no outcomes. The stage projection
    /// matches the submitted evidence so only the topology distinguishes a
    /// forbidden Cold continuation in slot one from a legitimate empty result.
    ///
    /// # Errors
    ///
    /// Return invalid fixture identifiers or an oversized set of assigned steps.
    fn cancelled_result(
        ledger: &SetupLedger,
        slot: u8,
        role: SetupRole,
    ) -> Result<SetupContinuationResult, Error> {
        let digest = Sha256::new("a".repeat(64))?;
        let executor = if slot == 0 {
            SetupExecutor::Peer0
        } else {
            SetupExecutor::Peer1
        };
        let assigned = ledger.assigned_outcomes(executor);
        Ok(SetupContinuationResult {
            schema_version: 1,
            attempt_id: AttemptId::new("c".repeat(32))?,
            action: SetupAction::MissingRequired,
            role,
            peer_slot: slot,
            context: SetupInputContext {
                workspace_sha256: digest.clone(),
                context_sha256: digest.clone(),
                report_sha256: digest.clone(),
                source_sha256: digest.clone(),
                tool_manifest_sha256: digest.clone(),
                compiler_spec_sha256: digest.clone(),
                root_lock_sha256: digest.clone(),
                firmware_lock_sha256: digest.clone(),
                helper_lock_sha256: digest.clone(),
                options_sha256: digest,
            },
            native_exe_sha256: None,
            resolved_tools_sha256: None,
            compiler_identity_sha256: None,
            stage_outcomes: aggregate(&assigned),
            step_outcomes: BoundedVec::new(assigned)?,
            terminal: SetupResultState::Cancelled,
            failure: Some(SetupFailure::Cancelled),
            publication: SetupPublication::NotPublishable,
            closure: SetupInternalClosure {
                tree: SetupTreeState::Empty,
                workers: SetupWorkerState::Joined,
                output_incomplete: false,
                observed_discarded_chunks: 0,
                observed_discarded_bytes: 0,
                counter_overflow: false,
            },
        })
    }

    /// Check that validating `result` against `ledger` returns `expected` without altering either input.
    ///
    /// # Panics
    ///
    /// Any wrong status or mutation of the cancelled ledger or peer evidence fails the test.
    fn check_result(
        ledger: &SetupLedger,
        result: &SetupContinuationResult,
        expected: Result<(), Error>,
    ) {
        let before = ledger.clone();
        let original = result.clone();
        let observed = ledger.validate_result(result);
        assert_eq!(ledger, &before, "result checks must preserve the ledger");
        assert_eq!(result, &original, "result checks must preserve evidence");
        assert_eq!(
            observed, expected,
            "shape {:?}, slot {}, role {:?}",
            ledger.plan.shape, result.peer_slot, result.role
        );
    }

    /// Return success after checking every slot and both roles in Cold and Native plans.
    ///
    /// # Errors
    ///
    /// Propagate invalid fixture assignments, context or result construction.
    ///
    /// # Panics
    ///
    /// Incorrect rejection, acceptance or mutation fails the test.
    #[test]
    fn result_topology_and_outcome_checks_preserve_evidence() -> Result<(), Error> {
        let [first, second] = setup_steps().first_chunk::<2>().copied().ok_or(Error::Bounds)?;
        for shape in [DelegationShape::Cold, DelegationShape::Native] {
            // The owner may have no work for a legitimate peer. Empty evidence
            // alone cannot decide whether a slot belongs to the plan.
            let mut local = SetupLedger::new(SetupPlan::new(
                vec![SetupAssignment {
                    step: first,
                    executor: SetupExecutor::OriginalOwner,
                }],
                shape,
            )?);
            local.stop(SetupFailure::Cancelled);
            let mut work = vec![SetupAssignment {
                step: first,
                executor: SetupExecutor::Peer0,
            }];
            if shape == DelegationShape::Native {
                work.push(SetupAssignment {
                    step: second,
                    executor: SetupExecutor::Peer1,
                });
            }
            let mut ledger = SetupLedger::new(SetupPlan::new(work, shape)?);
            ledger.stop(SetupFailure::Cancelled);
            for slot in 0..=u8::MAX {
                for role in [SetupRole::Bootstrap, SetupRole::Continuation] {
                    let result = cancelled_result(&ledger, slot, role)?;
                    let expected = match (shape, slot, role) {
                        (DelegationShape::Cold, 0, SetupRole::Continuation)
                        | (DelegationShape::Native, 0, SetupRole::Bootstrap)
                        | (DelegationShape::Native, 1, SetupRole::Continuation) => Ok(()),
                        (DelegationShape::Cold, 0, SetupRole::Bootstrap)
                        | (DelegationShape::Native, 0, SetupRole::Continuation)
                        | (DelegationShape::Cold, 1, SetupRole::Continuation) => Err(Error::InvalidState),
                        (_, 1, SetupRole::Bootstrap) | (_, 2.., _) => Err(Error::Schema),
                    };
                    check_result(&ledger, &result, expected);
                    let empty = cancelled_result(&local, slot, role)?;
                    check_result(&local, &empty, expected);
                    if expected.is_ok() {
                        let missing = SetupContinuationResult {
                            step_outcomes: BoundedVec::default(),
                            stage_outcomes: aggregate(&[]),
                            ..result
                        };
                        check_result(&ledger, &missing, Err(Error::InvalidState));
                    }
                }
            }
        }
        Ok(())
    }
}
