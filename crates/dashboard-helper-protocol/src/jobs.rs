//! Bounded operation progress, lifecycle and replay contracts. Validation checks
//! internal coherence; the native job owner enforces transitions and session authorization.
//!
//! # Examples
//!
//! ```rust
//! use dashboard_helper_protocol::{FirmwareStage, OperationKind, StageId};
//! let stages = OperationKind::Flash.layout();
//! assert_eq!(
//!     stages.last(),
//!     Some(&StageId::Firmware(FirmwareStage::Reboot)),
//!     "verification precedes reboot"
//! );
//! assert!(
//!     stages.contains(&StageId::Firmware(FirmwareStage::Verification)),
//!     "readback is mandatory"
//! );
//! ```

use serde::{Deserialize, Serialize};

use crate::{ArtifactId, BoundedVec, DeviceId, Error, JobId, SessionId, Text, Wire, serialized_bound, setup};

/// Admitted operation family, defining its exact ordered stage layout.
///
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::OperationKind;
///
/// let json = serde_json::to_string(&OperationKind::DeviceScan);
/// assert!(matches!(json, Ok(text) if text == r#""device_scan""#), "wire spelling for DeviceScan");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationKind {
    /// Compile and validate an immutable project snapshot.
    Build,
    /// Explicitly transfer, verify and request reboot of a selected device.
    Flash,
    /// Install or validate explicitly requested host prerequisites.
    Setup,
    /// Inspect prerequisites without installing them.
    PrerequisiteCheck,
    /// Enumerate eligible USB descriptors without authorizing a write.
    DeviceScan,
    /// Remove explicitly selected, unprotected owned attempts.
    Cleanup,
}
/// Build/flash stages; each operation uses only its documented ordered subset.
///
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::FirmwareStage;
///
/// let json = serde_json::to_string(&FirmwareStage::DeviceSelection);
/// assert!(matches!(json, Ok(text) if text == r#""device_selection""#), "wire spelling for DeviceSelection");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FirmwareStage {
    /// Establish required host tools and versions.
    Prerequisites,
    /// Freeze and verify project/source inputs.
    Snapshot,
    /// Invoke compilation for the frozen recipe.
    Compilation,
    /// Admit embedded data, program image and UF2 agreement.
    Validation,
    /// Revalidate selected hardware identity and board consent.
    DeviceSelection,
    /// Invoke the explicit device-write operation.
    Transfer,
    /// Read back and compare admitted image bytes/ranges.
    Verification,
    /// Request reboot; application startup is not observed by this stage.
    Reboot,
}
/// Prerequisite setup phase, aggregated across individual tool steps.
///
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::SetupStage;
///
/// let json = serde_json::to_string(&SetupStage::Verify);
/// assert!(matches!(json, Ok(text) if text == r#""verify""#), "wire spelling for Verify");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SetupStage {
    /// Inspect existing tools and determine required actions.
    Check,
    /// Acquire pinned installation content.
    Download,
    /// Verify acquired content before execution/install.
    Verify,
    /// Run the approved installation step.
    Install,
    /// Recheck installed prerequisites and versions.
    Validate,
}
/// Read-only host/device probing phase.
///
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::ProbeStage;
///
/// let json = serde_json::to_string(&ProbeStage::DeviceDetection);
/// assert!(matches!(json, Ok(text) if text == r#""device_detection""#), "wire spelling for DeviceDetection");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProbeStage {
    /// Check current host prerequisites.
    Prerequisites,
    /// Detect candidate USB devices.
    DeviceDetection,
}
/// Explicit owned-file cleanup phase.
///
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::CleanupStage;
///
/// let json = serde_json::to_string(&CleanupStage::Cleanup);
/// assert!(matches!(json, Ok(text) if text == r#""cleanup""#), "wire spelling for Cleanup");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CleanupStage {
    /// Validate ownership/protection and remove selected attempts.
    Cleanup,
}
/// Stage state; only pending/running are nonterminal.
///
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::StageState;
/// assert!(!StageState::Running.terminal(), "running is not final");
/// assert!(StageState::Skipped.terminal(), "skipped is final");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StageState {
    /// Stage has not begun.
    Pending,
    /// Stage currently owns active work.
    Running,
    /// Stage completed its defined checks.
    Succeeded,
    /// Stage failed; reason/exit provides available context.
    Failed,
    /// Cancellation ended the stage.
    Cancelled,
    /// Stage was deliberately omitted; summaries require a reason.
    Skipped,
}
/// Conservative device-write evidence, independent of job success/reboot completion.
///
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::WriteOutcome;
///
/// let json = serde_json::to_string(&WriteOutcome::TransferredUnverified);
/// assert!(matches!(json, Ok(text) if text == r#""transferred_unverified""#), "wire spelling for TransferredUnverified");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WriteOutcome {
    /// No device write was started.
    NotStarted,
    /// Write invocation is active; final bytes are not established.
    InProgress,
    /// Transfer completed but readback has not established equality.
    TransferredUnverified,
    /// Verification stage confirmed admitted bytes at verification time.
    Verified,
    /// Partial effects cannot be determined, including interrupted writes.
    Unknown,
}
/// Event purpose, independent of severity and output stream.
///
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::EventKind;
///
/// let json = serde_json::to_string(&EventKind::Diagnostic);
/// assert!(matches!(json, Ok(text) if text == r#""diagnostic""#), "wire spelling for Diagnostic");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    /// Bounded textual log chunk.
    Log,
    /// Quantified progress update when supported.
    Progress,
    /// Stage lifecycle transition.
    Stage,
    /// Diagnostic context or anomaly.
    Diagnostic,
}
/// Event display severity; no automatic authority follows from a level.
///
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::Level;
///
/// let json = serde_json::to_string(&Level::Warning);
/// assert!(matches!(json, Ok(text) if text == r#""warning""#), "wire spelling for Warning");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    /// Ordinary informational observation.
    Info,
    /// Recoverable or incomplete condition requiring attention.
    Warning,
    /// Failure observation.
    Error,
}
/// Source of an emitted event.
///
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::Source;
///
/// let json = serde_json::to_string(&Source::Stderr);
/// assert!(matches!(json, Ok(text) if text == r#""stderr""#), "wire spelling for Stderr");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// Captured child standard output.
    Stdout,
    /// Captured child standard error; stream alone does not imply failure.
    Stderr,
    /// Helper-generated lifecycle or diagnostic observation.
    Internal,
}
/// Counter unit for a bounded progress observation.
///
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::ProgressUnit;
///
/// let json = serde_json::to_string(&ProgressUnit::Percent);
/// assert!(matches!(json, Ok(text) if text == r#""percent""#), "wire spelling for Percent");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProgressUnit {
    /// Bytes processed, not necessarily persisted or verified.
    Bytes,
    /// Discrete work items.
    Items,
    /// Integer percent with a required total of exactly 100.
    Percent,
}
/// Terminal job reason, distinct from stage-specific state and device-write evidence.
///
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::TerminalCause;
///
/// let json = serde_json::to_string(&TerminalCause::OwnershipCleanupFatal);
/// assert!(matches!(json, Ok(text) if text == r#""ownership_cleanup_fatal""#), "wire spelling for OwnershipCleanupFatal");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TerminalCause {
    /// Every required stage completed successfully under its operation contract.
    Succeeded,
    /// Operation failed without a more specific terminal category.
    Failed,
    /// An acknowledged cancellation request ended the operation.
    Cancelled,
    /// A bounded operation deadline expired.
    Deadline,
    /// Owned process/resource cleanup could not be proven complete.
    OwnershipCleanupFatal,
}
/// Closed prerequisite identity; declaration order is the canonical tool-summary order.
///
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::ToolId;
///
/// let json = serde_json::to_string(&ToolId::RustToolchain);
/// assert!(matches!(json, Ok(text) if text == r#""rust_toolchain""#), "wire spelling for RustToolchain");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolId {
    /// Rust toolchain manager executable.
    Rustup,
    /// Repository-pinned Rust compiler/toolchain.
    RustToolchain,
    /// Rust source formatter component.
    Rustfmt,
    /// Rust lint component.
    Clippy,
    /// Compiler-matched Rust library sources.
    RustSrc,
    /// Compiler-matched LLVM utilities component.
    LlvmTools,
    /// Cortex-M33 hard-float Thumb standard-library target.
    ThumbTarget,
    /// Browser Wasm standard-library target.
    WasmTarget,
    /// Legacy v1 interpreter identifier. Native readiness no longer probes Python.
    Python,
    /// Windows C/C++ linker and SDK prerequisites.
    MsvcSdk,
    /// Rust/Wasm web asset build tool.
    Trunk,
    /// Matching Wasm binding generator executable.
    WasmBindgen,
    /// Wasm optimizer/tooling prerequisite.
    Binaryen,
    /// Raspberry Pi boot-ROM inspection/transfer utility.
    Picotool,
    /// Required cached Cargo dependency material.
    CargoCache,
    /// Native Studio helper executable.
    NativeHelper,
}
/// All sixteen v1 transcript identities in canonical summary order, including legacy rows.
pub const TOOLS: [ToolId; 16] = [
    ToolId::Rustup,
    ToolId::RustToolchain,
    ToolId::Rustfmt,
    ToolId::Clippy,
    ToolId::RustSrc,
    ToolId::LlvmTools,
    ToolId::ThumbTarget,
    ToolId::WasmTarget,
    ToolId::Python,
    ToolId::MsvcSdk,
    ToolId::Trunk,
    ToolId::WasmBindgen,
    ToolId::Binaryen,
    ToolId::Picotool,
    ToolId::CargoCache,
    ToolId::NativeHelper,
];
/// Aggregate setup phase order, distinct from each tool's executable step sequence.
pub const SETUP_STAGES: [SetupStage; 5] = [
    SetupStage::Check,
    SetupStage::Download,
    SetupStage::Verify,
    SetupStage::Install,
    SetupStage::Validate,
];
/// Namespaced stage identifier; Serde carries explicit `scope` and `name` fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "scope", content = "name", rename_all = "snake_case", deny_unknown_fields)]
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::{FirmwareStage, OperationKind, StageId};
/// let stages = OperationKind::Flash.layout();
/// assert_eq!(
///     stages.last(),
///     Some(&StageId::Firmware(FirmwareStage::Reboot)),
///     "verification precedes reboot"
/// );
/// assert!(
///     stages.contains(&StageId::Firmware(FirmwareStage::Verification)),
///     "readback is mandatory"
/// );
/// ```
pub enum StageId {
    /// Build or flash stage.
    Firmware(
        /// Exact firmware phase.
        FirmwareStage,
    ),
    /// Host prerequisite setup stage.
    Setup(
        /// Exact setup phase.
        SetupStage,
    ),
    /// Read-only prerequisite/device scan stage.
    Probe(
        /// Exact inspection phase.
        ProbeStage,
    ),
    /// Owned-file cleanup stage.
    Cleanup(
        /// Exact cleanup phase.
        CleanupStage,
    ),
}
impl OperationKind {
    /// Return the required ordered stage IDs; repeated calls allocate independent small vectors.
    #[inline]
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_helper_protocol::{FirmwareStage, OperationKind, StageId};
    /// let stages = OperationKind::Flash.layout();
    /// assert_eq!(
    ///     stages.last(),
    ///     Some(&StageId::Firmware(FirmwareStage::Reboot)),
    ///     "verification precedes reboot"
    /// );
    /// assert!(
    ///     stages.contains(&StageId::Firmware(FirmwareStage::Verification)),
    ///     "readback is mandatory"
    /// );
    /// ```
    pub fn layout(self) -> Vec<StageId> {
        use FirmwareStage::{
            Compilation,
            DeviceSelection,
            Prerequisites,
            Reboot,
            Snapshot,
            Transfer,
            Validation,
            Verification,
        };
        match self {
            Self::Build => {
                [Prerequisites, Snapshot, Compilation, Validation]
                    .map(StageId::Firmware)
                    .to_vec()
            }
            Self::Flash => {
                [
                    Prerequisites,
                    Validation,
                    DeviceSelection,
                    Transfer,
                    Verification,
                    Reboot,
                ]
                .map(StageId::Firmware)
                .to_vec()
            }
            Self::Setup => SETUP_STAGES.map(StageId::Setup).to_vec(),
            Self::PrerequisiteCheck => vec![StageId::Probe(ProbeStage::Prerequisites)],
            Self::DeviceScan => vec![StageId::Probe(ProbeStage::DeviceDetection)],
            Self::Cleanup => vec![StageId::Cleanup(CleanupStage::Cleanup)],
        }
    }
}
impl StageState {
    /// Return true for succeeded, failed, cancelled or skipped; pending/running remain nonterminal.
    #[inline]
    #[must_use = "Use terminal state to decide whether work remains"]
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_helper_protocol::StageState;
    /// assert!(!StageState::Running.terminal(), "running is not final");
    /// assert!(StageState::Skipped.terminal(), "skipped is final");
    /// ```
    pub const fn terminal(self) -> bool { !matches!(self, Self::Pending | Self::Running) }
}
/// Stage-scoped progress with a known nonzero total; unavailable progress is represented by `None` upstream.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::{Error, Progress, ProgressUnit};
/// let percent = Progress {
///     completed: 99,
///     total: 100,
///     unit: ProgressUnit::Percent,
/// };
/// assert_eq!(percent.validate(), Ok(()), "ninety-nine percent");
/// let invalid = Progress {
///     total: 99,
///     ..percent
/// };
/// assert_eq!(
///     invalid.validate(),
///     Err(Error::Schema),
///     "percent always uses a hundred"
/// );
/// ```
pub struct Progress {
    /// Completed count, inclusive range zero through `total`.
    pub completed: u64,
    /// Nonzero expected count; exactly 100 for percent units.
    pub total: u64,
    /// Meaning shared by both counters.
    pub unit: ProgressUnit,
}
impl Progress {
    /// Return success for ordered counters and valid percent denominator; otherwise `Schema`.
    ///
    /// # Errors
    ///
    /// Rejects zero totals, completed counts above total and percent totals other than 100.
    #[inline]
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_helper_protocol::{Error, Progress, ProgressUnit};
    /// let percent = Progress {
    ///     completed: 99,
    ///     total: 100,
    ///     unit: ProgressUnit::Percent,
    /// };
    /// assert_eq!(percent.validate(), Ok(()), "ninety-nine percent");
    /// let invalid = Progress {
    ///     total: 99,
    ///     ..percent
    /// };
    /// assert_eq!(
    ///     invalid.validate(),
    ///     Err(Error::Schema),
    ///     "percent always uses a hundred"
    /// );
    /// ```
    pub fn validate(&self) -> Result<(), Error> {
        if self.total == 0 || self.completed > self.total || (self.unit == ProgressUnit::Percent && self.total != 100) {
            Err(Error::Schema)
        } else {
            Ok(())
        }
    }
}
/// Bounded job event; sequence is assigned by its owner, and JSON escaping counts toward the byte cap.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::{
///     Error,
///     Event,
///     EventKind,
///     Level,
///     ProbeStage,
///     Source,
///     StageId,
///     Text,
///     Wire as _,
/// };
/// let checked = Text::new("scan").and_then(|text| {
///     let event = Event {
///         sequence: 0,
///         utc_ms: None,
///         elapsed_ms: 0,
///         stage: StageId::Probe(ProbeStage::DeviceDetection),
///         kind: EventKind::Stage,
///         level: Level::Info,
///         source: Source::Internal,
///         text,
///         progress: None,
///         tool: None,
///         setup_step: None,
///     };
///     event.validate()
/// });
/// assert_eq!(checked, Err(Error::Schema), "zero is reserved");
/// ```
pub struct Event {
    /// Strictly positive job sequence below `u64::MAX`; zero/MAX are not event IDs.
    pub sequence: u64,
    /// Optional observed milliseconds since Unix epoch; `None` preserves unavailable wall time.
    pub utc_ms: Option<u64>,
    /// Monotonic elapsed milliseconds relative to the job's origin, as published by its owner.
    pub elapsed_ms: u64,
    /// Owning stage; batch validation requires membership in the operation layout.
    pub stage: StageId,
    /// Log/progress/stage/diagnostic purpose.
    pub kind: EventKind,
    /// Display severity independent of child output stream.
    pub level: Level,
    /// Child stream or internal source.
    pub source: Source,
    /// At most 1,024 UTF-8 text bytes; the stricter full-event cap may allow fewer.
    pub text: Text<1024>,
    /// Quantified progress if a meaningful nonzero total is available.
    pub progress: Option<Progress>,
    /// Optional setup tool; forbidden on non-setup stages.
    pub tool: Option<ToolId>,
    /// Exact setup step, when known; must agree with `stage` and `tool`.
    pub setup_step: Option<setup::SetupStepId>,
}
impl Wire for Event {
    /// Entire event JSON cap, including text escaping and envelope fields.
    const MAX_BYTES: usize = 1024;

    /// Return success for sequence, optional progress/setup bindings and serialized size invariants.
    /// Ordering relative to other events is validated by [`EventBatch`].
    #[inline]
    /// JSON escapes count toward the event cap in
    /// [`serialized_event_limit_includes_envelope_and_escapes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-helper-protocol/tests/wire.rs).
    fn validate(&self) -> Result<(), Error> {
        if self.sequence == 0
            || self.sequence == u64::MAX
            || (self.tool.is_some() && !matches!(self.stage, StageId::Setup(_)))
        {
            return Err(Error::Schema);
        }
        if let Some(progress) = self.progress {
            progress.validate()?;
        }
        if let Some(step) = self.setup_step {
            step.validate()?;
            if self.stage != StageId::Setup(step.stage) || self.tool != Some(step.tool) {
                return Err(Error::Schema);
            }
        }
        serialized_bound(self, Self::MAX_BYTES)
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// One setup tool's state within an aggregate setup stage.
///
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::{StageState, ToolId, ToolSummary};
/// let tool = ToolSummary {
///     tool: ToolId::Rustup,
///     state: StageState::Pending,
///     reason: None,
/// };
/// assert!(!tool.state.terminal(), "pending inspection");
/// ```
pub struct ToolSummary {
    /// Closed tool identity; enclosing summaries require strict canonical order.
    pub tool: ToolId,
    /// Observed tool-step state in this aggregate phase.
    pub state: StageState,
    /// Optional bounded diagnostic/skip explanation.
    pub reason: Option<Text<512>>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// Stage lifecycle snapshot; timestamps are job-relative milliseconds and may be unavailable.
///
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::{BoundedVec, ProbeStage, StageId, StageState, StageSummary};
/// let stage = StageSummary {
///     stage: StageId::Probe(ProbeStage::DeviceDetection),
///     state: StageState::Pending,
///     reason: None,
///     started_ms: None,
///     ended_ms: None,
///     tools: BoundedVec::default(),
/// };
/// assert!(
///     stage.started_ms.is_none(),
///     "pending detection has no start time"
/// );
/// ```
pub struct StageSummary {
    /// Exact position identity in the operation's required layout.
    pub stage: StageId,
    /// Current or terminal state.
    pub state: StageState,
    /// Explanation; enclosing validation requires one for skipped stages.
    pub reason: Option<Text<512>>,
    /// Job-relative start time when observed; `None` does not mean zero.
    pub started_ms: Option<u64>,
    /// Job-relative end time when observed; must not precede a present start time.
    pub ended_ms: Option<u64>,
    /// Setup-only tool summaries, unique and ordered by [`ToolId`].
    pub tools: BoundedVec<ToolSummary, 16>,
}
/// Sticky job accounting status for the `utc_unavailable` anomaly flag.
///
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::UtcAvailability;
/// assert_eq!(
///     UtcAvailability::from(false),
///     UtcAvailability::Available,
///     "legacy false"
/// );
/// assert!(bool::from(UtcAvailability::Unavailable), "legacy true");
/// assert_eq!(
///     UtcAvailability::default(),
///     UtcAvailability::Available,
///     "default policy"
/// );
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "bool", into = "bool")]
pub enum UtcAvailability {
    /// No unavailable UTC timestamp has been recorded. This does not imply a sample exists.
    #[default]
    Available,
    /// At least one requested UTC timestamp was unavailable or unrepresentable.
    Unavailable,
}

impl From<bool> for UtcAvailability {
    /// Return the `UtcAvailability` variant for wire flag `value`.
    /// Both flag values decode to the same variants as Serde in
    /// [`typed_policy_wire_is_strictly_boolean`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-helper-protocol/tests/wire.rs).
    #[inline]
    fn from(value: bool) -> Self { if value { Self::Unavailable } else { Self::Available } }
}

impl From<UtcAvailability> for bool {
    /// Return the wire boolean for `value`.
    /// Both variants round-trip without changing their JSON spelling in
    /// [`typed_policy_wire_is_strictly_boolean`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-helper-protocol/tests/wire.rs).
    #[inline]
    fn from(value: UtcAvailability) -> Self { matches!(value, UtcAvailability::Unavailable) }
}

/// Application execution evidence encoded by `running_firmware_observed`.
///
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::FirmwareObservation;
/// assert_eq!(
///     FirmwareObservation::from(false),
///     FirmwareObservation::Unobserved,
///     "legacy false"
/// );
/// assert!(bool::from(FirmwareObservation::Observed), "legacy true");
/// assert_eq!(
///     FirmwareObservation::default(),
///     FirmwareObservation::Unobserved,
///     "default policy"
/// );
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "bool", into = "bool")]
pub enum FirmwareObservation {
    /// No application execution was observed. This is the only admissible value in this protocol.
    #[default]
    Unobserved,
    /// Application execution is claimed. Both live and historical summary validators reject it.
    Observed,
}

impl From<bool> for FirmwareObservation {
    /// Return the `FirmwareObservation` variant for wire flag `value`.
    /// Both flag values decode to the same variants as Serde in
    /// [`typed_policy_wire_is_strictly_boolean`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-helper-protocol/tests/wire.rs).
    #[inline]
    fn from(value: bool) -> Self { if value { Self::Observed } else { Self::Unobserved } }
}

impl From<FirmwareObservation> for bool {
    /// Return the wire boolean for `value`.
    /// Both variants round-trip without changing their JSON spelling in
    /// [`typed_policy_wire_is_strictly_boolean`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-helper-protocol/tests/wire.rs).
    #[inline]
    fn from(value: FirmwareObservation) -> Self { matches!(value, FirmwareObservation::Observed) }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// Sticky accounting anomalies reported by the job owner; all-false is the initial state.
///
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::Anomalies;
/// let observed = Anomalies::default();
/// assert!(
///     !observed.counter_overflow,
///     "initial counters have not overflowed"
/// );
/// ```
pub struct Anomalies {
    /// A requested UTC timestamp could not be obtained or represented.
    pub utc_unavailable: UtcAvailability,
    /// Elapsed-time observation could not follow the expected monotonic accounting.
    pub elapsed_anomaly: bool,
    /// An accounting counter could not advance without overflow.
    pub counter_overflow: bool,
    /// Event numbering reached its reserved terminal boundary.
    pub event_sequence_exhausted: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// One Windows process exit code represented as the same 32 bits in unsigned/signed form.
///
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::{Error, RawExit};
/// let exit = RawExit {
///     windows_u32: u32::MAX,
///     interpreted_i32: -1,
/// };
/// assert_eq!(exit.validate(), Ok(()), "all bits set");
/// let invalid = RawExit {
///     interpreted_i32: 1,
///     ..exit
/// };
/// assert_eq!(invalid.validate(), Err(Error::Schema), "changed bits");
/// ```
pub struct RawExit {
    /// Original unsigned process exit bits, including NTSTATUS-style failures.
    pub windows_u32: u32,
    /// Two's-complement signed interpretation of exactly `windows_u32`.
    pub interpreted_i32: i32,
}
impl RawExit {
    /// Return success only when both representations have identical bits.
    ///
    /// # Errors
    ///
    /// Returns `Schema` if the signed interpretation changes any original bit.
    #[inline]
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_helper_protocol::{Error, RawExit};
    /// let exit = RawExit {
    ///     windows_u32: u32::MAX,
    ///     interpreted_i32: -1,
    /// };
    /// assert_eq!(exit.validate(), Ok(()), "all bits set");
    /// let invalid = RawExit {
    ///     interpreted_i32: 1,
    ///     ..exit
    /// };
    /// assert_eq!(invalid.validate(), Err(Error::Schema), "changed bits");
    /// ```
    pub const fn validate(self) -> Result<(), Error> {
        if self.interpreted_i32 == self.windows_u32.cast_signed() {
            Ok(())
        } else {
            Err(Error::Schema)
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// Authoritative in-session job snapshot with bounded stages and conservative write evidence.
/// A closed stream fixes `final_next`; success additionally requires operation-specific stage/artifact checks.
///
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::{
///     Anomalies,
///     BoundedVec,
///     FirmwareObservation,
///     JobId,
///     JobSummary,
///     OperationKind,
///     ProbeStage,
///     SessionId,
///     StageId,
///     StageState,
///     StageSummary,
///     Wire as _,
///     WriteOutcome,
/// };
/// let stage = StageSummary {
///     stage: StageId::Probe(ProbeStage::DeviceDetection),
///     state: StageState::Pending,
///     reason: None,
///     started_ms: None,
///     ended_ms: None,
///     tools: BoundedVec::default(),
/// };
/// let checked = SessionId::new("a".repeat(32)).and_then(|session_id| {
///     let job = JobSummary {
///         session_id,
///         job_id: JobId::new("b".repeat(32))?,
///         operation: OperationKind::DeviceScan,
///         stages: BoundedVec::new(vec![stage])?,
///         cancel_requested: false,
///         raw_exit: None,
///         write_outcome: WriteOutcome::NotStarted,
///         artifact_id: None,
///         device_id: None,
///         retry_of: None,
///         terminal_cause: None,
///         final_next: None,
///         events_closed: false,
///         running_firmware_observed: FirmwareObservation::Unobserved,
///         output_incomplete: false,
///         output_dropped_chunks: 0,
///         output_dropped_bytes: 0,
///         anomalies: Anomalies::default(),
///         active_setup_step: None,
///     };
///     job.validate()
/// });
/// assert_eq!(checked, Ok(()), "a pending scan has one detection stage");
/// ```
pub struct JobSummary {
    /// Session owning this job; historical copies do not authorize operations.
    pub session_id: SessionId,
    /// Unique identity within the owning session.
    pub job_id: JobId,
    /// Operation defining the exact stage list and success criteria.
    pub operation: OperationKind,
    /// At most eight stage summaries in exactly [`OperationKind::layout`] order.
    pub stages: BoundedVec<StageSummary, 8>,
    /// Cancellation has been requested; this does not imply immediate child/process cleanup.
    pub cancel_requested: bool,
    /// Last relevant child exit observation, if available.
    pub raw_exit: Option<RawExit>,
    /// Flash write evidence; non-flash operations must retain `NotStarted`.
    pub write_outcome: WriteOutcome,
    /// Admitted artifact; required for successful builds, not inferred from files on disk.
    pub artifact_id: Option<ArtifactId>,
    /// Selected device identity if this job has one.
    pub device_id: Option<DeviceId>,
    /// Explicitly retried prior job correlation, without automatic-resume authority.
    pub retry_of: Option<JobId>,
    /// Terminal reason when established; required for a closed event stream.
    pub terminal_cause: Option<TerminalCause>,
    /// Fixed exclusive event-sequence upper bound after closure; never zero.
    pub final_next: Option<u64>,
    /// No further events can be published; exactly equivalent to `final_next.is_some()`.
    pub events_closed: bool,
    /// Must remain false: transfer/reboot tooling does not observe application execution.
    pub running_firmware_observed: FirmwareObservation,
    /// Captured child output is incomplete; successful stages do not erase this evidence.
    pub output_incomplete: bool,
    /// Chunks lost during output ingress or exhausted event sequencing; excludes ordinary event eviction.
    pub output_dropped_chunks: u64,
    /// Number of output bytes discarded, independent of retained event count.
    pub output_dropped_bytes: u64,
    /// Clock/counter anomalies retained for interpretation of reported numbers.
    pub anomalies: Anomalies,
    /// Exact currently running setup step; forbidden outside active setup jobs.
    pub active_setup_step: Option<setup::SetupStepId>,
}
impl Wire for JobSummary {
    /// Complete job-summary JSON cap in bytes.
    const MAX_BYTES: usize = 0x0001_0000;

    /// Return success for layout, lifecycle, timing, setup-step and conservative write/result invariants.
    /// Non-setup jobs allow at most one running stage. Closed jobs require terminal stages;
    /// successful builds require an artifact and successful flashes require verified bytes.
    /// This validates start snapshot, not the entire transition history or the truth of external observations.
    #[inline]
    /// An empty first poll is valid and duplicate job identities fail in
    /// [`initial_poll_and_duplicate_jobs`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-helper-protocol/src/lib.rs).
    fn validate(&self) -> Result<(), Error> {
        if self.operation.layout() != self.stages.iter().map(|stage| stage.stage).collect::<Vec<_>>()
            || self.running_firmware_observed == FirmwareObservation::Observed
        {
            return Err(Error::Schema);
        }
        if self.events_closed != self.final_next.is_some()
            || self.final_next == Some(0)
            || (self.events_closed
                && (self.terminal_cause.is_none() || self.stages.iter().any(|stage| !stage.state.terminal())))
        {
            return Err(Error::Schema);
        }
        if self.operation != OperationKind::Setup
            && self
                .stages
                .iter()
                .filter(|stage| stage.state == StageState::Running)
                .count()
                > 1
        {
            return Err(Error::Schema);
        }
        if let Some(step) = self.active_setup_step {
            step.validate()?;
            if self.operation != OperationKind::Setup
                || self.events_closed
                || !self.stages.iter().any(|stage| {
                    stage.stage == StageId::Setup(step.stage)
                        && stage.state == StageState::Running
                        && stage
                            .tools
                            .iter()
                            .any(|tool| tool.tool == step.tool && tool.state == StageState::Running)
                })
            {
                return Err(Error::Schema);
            }
        }
        for stage in self.stages.iter() {
            if !matches!(stage.stage, StageId::Setup(_)) && !stage.tools.is_empty() {
                return Err(Error::Schema);
            }
            if stage
                .tools
                .array_windows::<2>()
                .any(|pair| pair[0].tool >= pair[1].tool)
            {
                return Err(Error::Schema);
            }
            if stage.state == StageState::Skipped && stage.reason.is_none() {
                return Err(Error::Schema);
            }
            if let (Some(start), Some(end)) = (stage.started_ms, stage.ended_ms)
                && start > end
            {
                return Err(Error::Schema);
            }
        }
        if let Some(exit) = self.raw_exit {
            exit.validate()?;
        }
        if self.operation != OperationKind::Flash && self.write_outcome != WriteOutcome::NotStarted {
            return Err(Error::Schema);
        }
        if self.terminal_cause == Some(TerminalCause::Succeeded)
            && (!self.events_closed
                || self.cancel_requested
                || self.stages.iter().any(|stage| {
                    stage.state != StageState::Succeeded
                        && !(self.operation == OperationKind::Setup && stage.state == StageState::Skipped)
                })
                || (self.operation == OperationKind::Build && self.artifact_id.is_none())
                || (self.operation == OperationKind::Flash && self.write_outcome != WriteOutcome::Verified))
        {
            return Err(Error::Schema);
        }
        if self.terminal_cause == Some(TerminalCause::Cancelled) && !self.cancel_requested {
            return Err(Error::Schema);
        }
        if self.write_outcome == WriteOutcome::Verified
            && !self.stages.iter().any(|stage| {
                stage.stage == StageId::Firmware(FirmwareStage::Verification) && stage.state == StageState::Succeeded
            })
        {
            return Err(Error::Schema);
        }
        if self.write_outcome == WriteOutcome::TransferredUnverified
            && !self.stages.iter().any(|stage| {
                stage.stage == StageId::Firmware(FirmwareStage::Transfer) && stage.state == StageState::Succeeded
            })
        {
            return Err(Error::Schema);
        }
        serialized_bound(self, Self::MAX_BYTES)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// Cursor and batch limit for replaying retained job events.
///
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::{Error, PollRequest};
/// let page = PollRequest {
///     after: 0,
///     limit: 128,
/// };
/// assert_eq!(page.validate(), Ok(()), "maximum page");
/// assert_eq!(
///     PollRequest { limit: 129, ..page }.validate(),
///     Err(Error::Bounds),
///     "one over"
/// );
/// ```
pub struct PollRequest {
    /// Last sequence already received; zero requests from the beginning of retained history.
    pub after: u64,
    /// Maximum requested records, inclusive range 1 through 128.
    pub limit: u16,
}
impl PollRequest {
    /// Return success for a bounded batch count; cursor availability is resolved by the job owner.
    ///
    /// # Errors
    ///
    /// Returns `Bounds` when the requested page size is outside 1 through 128.
    #[inline]
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_helper_protocol::{Error, PollRequest};
    /// let page = PollRequest {
    ///     after: 0,
    ///     limit: 128,
    /// };
    /// assert_eq!(page.validate(), Ok(()), "maximum page");
    /// assert_eq!(
    ///     PollRequest { limit: 129, ..page }.validate(),
    ///     Err(Error::Bounds),
    ///     "one over"
    /// );
    /// ```
    pub fn validate(self) -> Result<(), Error> {
        if (1..=128).contains(&self.limit) {
            Ok(())
        } else {
            Err(Error::Bounds)
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// Retained event window plus one coherent job summary; gaps may exist because retention is bounded.
///
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::{
///     Anomalies,
///     BoundedVec,
///     EventBatch,
///     FirmwareObservation,
///     JobId,
///     JobSummary,
///     OperationKind,
///     ProbeStage,
///     SessionId,
///     StageId,
///     StageState,
///     StageSummary,
///     Wire as _,
///     WriteOutcome,
/// };
/// let stage = StageSummary {
///     stage: StageId::Probe(ProbeStage::DeviceDetection),
///     state: StageState::Pending,
///     reason: None,
///     started_ms: None,
///     ended_ms: None,
///     tools: BoundedVec::default(),
/// };
/// let checked = SessionId::new("a".repeat(32)).and_then(|session_id| {
///     let job = JobSummary {
///         session_id,
///         job_id: JobId::new("b".repeat(32))?,
///         operation: OperationKind::DeviceScan,
///         stages: BoundedVec::new(vec![stage])?,
///         cancel_requested: false,
///         raw_exit: None,
///         write_outcome: WriteOutcome::NotStarted,
///         artifact_id: None,
///         device_id: None,
///         retry_of: None,
///         terminal_cause: None,
///         final_next: None,
///         events_closed: false,
///         running_firmware_observed: FirmwareObservation::Unobserved,
///         output_incomplete: false,
///         output_dropped_chunks: 0,
///         output_dropped_bytes: 0,
///         anomalies: Anomalies::default(),
///         active_setup_step: None,
///     };
///     let page = EventBatch {
///         session_id: job.session_id.clone(),
///         job_id: job.job_id.clone(),
///         oldest: 1,
///         next: 1,
///         dropped: 0,
///         records: BoundedVec::default(),
///         summary: job,
///     };
///     page.validate()
/// });
/// assert_eq!(checked, Ok(()), "an empty first page starts at one");
/// ```
pub struct EventBatch {
    /// Owning session, required to match the summary.
    pub session_id: SessionId,
    /// Owning job, required to match the summary.
    pub job_id: JobId,
    /// First retained sequence or the next sequence when the retained window is empty; nonzero.
    pub oldest: u64,
    /// Exclusive upper sequence bound; equals `summary.final_next` once closed.
    pub next: u64,
    /// Number of previously emitted events dropped from bounded retention.
    pub dropped: u64,
    /// At most 128 events in strictly increasing sequence, each within `[oldest, next)`.
    pub records: BoundedVec<Event, 128>,
    /// Job state corresponding to this response and its cursor bounds.
    pub summary: JobSummary,
}
impl Wire for EventBatch {
    /// Complete batch JSON cap in bytes, including the summary.
    const MAX_BYTES: usize = 0x0004_0000;

    /// Return success for summary/identity/cursor coherence, ordered event membership and byte bounds.
    /// Missing sequences are allowed; no contiguity or external timestamp validity is inferred.
    #[inline]
    /// An empty first poll is valid and duplicate job identities fail in
    /// [`initial_poll_and_duplicate_jobs`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-helper-protocol/src/lib.rs).
    fn validate(&self) -> Result<(), Error> {
        self.summary.validate()?;
        if self.session_id != self.summary.session_id
            || self.job_id != self.summary.job_id
            || self.oldest == 0
            || self.oldest > self.next
            || (self.summary.events_closed && self.summary.final_next != Some(self.next))
        {
            return Err(Error::Schema);
        }
        let mut prev = None;
        for event in self.records.iter() {
            event.validate()?;
            if event.sequence < self.oldest
                || event.sequence >= self.next
                || prev.is_some_and(|previous| previous >= event.sequence)
                || !self.summary.operation.layout().contains(&event.stage)
            {
                return Err(Error::Schema);
            }
            prev = Some(event.sequence);
        }
        serialized_bound(self, Self::MAX_BYTES)
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// At most sixteen current-session jobs, each appearing once.
///
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::{BoundedVec, JobList, SessionId, Wire as _};
/// let admitted = SessionId::new("a".repeat(32)).and_then(|session_id| {
///     JobList {
///         session_id,
///         jobs: BoundedVec::default(),
///     }
///     .validate()
/// });
/// assert_eq!(admitted, Ok(()), "a new session may have no jobs");
/// ```
pub struct JobList {
    /// Session to which every contained summary must belong.
    pub session_id: SessionId,
    /// Unique job summaries; order is producer-defined, not validated as chronological.
    pub jobs: BoundedVec<JobSummary, 16>,
}
impl Wire for JobList {
    /// Aggregate JSON cap allowing sixteen maximal summaries plus envelope overhead.
    const MAX_BYTES: usize = 16 * 0x0001_0000 + 1024;

    /// Return success for individually valid summaries, matching sessions, unique job IDs and byte cap.
    #[inline]
    /// An empty first poll is valid and duplicate job identities fail in
    /// [`initial_poll_and_duplicate_jobs`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-helper-protocol/src/lib.rs).
    fn validate(&self) -> Result<(), Error> {
        for (i, j) in self.jobs.iter().enumerate() {
            j.validate()?;
            if j.session_id != self.session_id || self.jobs.iter().take(i).any(|other| other.job_id == j.job_id) {
                return Err(Error::Schema);
            }
        }
        serialized_bound(self, Self::MAX_BYTES)
    }
}
/// Return `value` milliseconds since Unix epoch as `f64` only within JavaScript Date's positive range.
///
/// The admitted maximum is below 2^53, so conversion is exact. The actual constructed Date must still
/// have finite `getTime()`; this helper neither constructs a Date nor observes the host clock.
#[inline]
#[must_use = "A missing value cannot be displayed as epoch zero"]
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::browser_utc_ms;
/// assert_eq!(
///     browser_utc_ms(0x0001_0000_0001).map(f64::to_bits),
///     Some(4_294_967_297.0_f64.to_bits()),
///     "preserve both limbs"
/// );
/// assert!(
///     browser_utc_ms(8_640_000_000_000_001).is_none(),
///     "past the Date limit"
/// );
/// ```
pub fn browser_utc_ms(value: u64) -> Option<f64> {
    if value > 8_640_000_000_000_000 {
        return None;
    }
    // Both limbs and the sum fit exactly into the 53-bit significand.
    let [low, high] = value.to_le_bytes().as_chunks::<4>().0.first_chunk::<2>().copied()?;
    Some(f64::from(u32::from_le_bytes(high)).mul_add(4_294_967_296.0, f64::from(u32::from_le_bytes(low))))
}
