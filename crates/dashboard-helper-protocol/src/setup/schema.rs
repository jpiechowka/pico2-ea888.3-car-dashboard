//! Private setup transcript schemas and bounded framing; these pure values do not authenticate OS peers.
use SetupStage::{Check, Download, Install, Validate, Verify};
use ToolId::{
    Binaryen,
    CargoCache,
    Clippy,
    LlvmTools,
    MsvcSdk,
    NativeHelper,
    Picotool,
    Python,
    RustSrc,
    RustToolchain,
    Rustfmt,
    Rustup,
    ThumbTarget,
    Trunk,
    WasmBindgen,
    WasmTarget,
};
use serde::{Deserialize, Serialize, de};

use self::SetupCommand::{
    AcquirePinned,
    BuildNativeHelper,
    CacheConfigurator,
    CacheFirmware,
    CacheHelper,
    CacheHost,
    CacheInventory,
    CacheRoot,
    CargoVersion,
    ComponentPresent,
    DiscoverMsvcSdk,
    FetchConfigurator,
    FetchFirmware,
    FetchHelper,
    FetchHost,
    FetchRoot,
    HelpLoad,
    HelpPartition,
    HelpReboot,
    HelpUf2,
    HelpVerify,
    HostLinkSmoke,
    InstallComponent,
    InstallPinned,
    InstallTarget,
    InstallToolchain,
    InstalledIdentity,
    NativeIdentity,
    RustcVerbose,
    StdlibImports,
    StudioBuildSmoke,
    TargetPresent,
    VerifyPinned,
    Version,
    VersionFull,
    VersionShort,
    WhereCargo,
    WhereRustc,
};
use crate::{
    AttemptId,
    BoundedVec,
    Error,
    FileId128,
    SetupStage,
    Sha256,
    StageState,
    Text,
    ToolId,
    Wire,
    decode,
    encode,
    exact_hex,
    serialized_bound,
};

/// Explicit setup intent; does not itself grant installation or process authority.
///
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::setup::SetupAction;
///
/// let json = serde_json::to_string(&SetupAction::MissingRequired);
/// assert!(matches!(json, Ok(text) if text == r#""missing_required""#), "wire spelling for MissingRequired");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SetupAction {
    /// Fill missing required prerequisites.
    MissingRequired,
    /// Reconcile prerequisites to the repository's pinned versions.
    UpdatePinned,
}
/// Role of one retained private peer association.
///
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::setup::SetupRole;
///
/// let json = serde_json::to_string(&SetupRole::Continuation);
/// assert!(matches!(json, Ok(text) if text == r#""continuation""#), "wire spelling for Continuation");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SetupRole {
    /// Native setup bootstrap allowed one continuation handoff.
    Bootstrap,
    /// Setup continuation with no further delegation.
    Continuation,
}
/// Peer-requested retirement reason; abnormal closure stops the ledger before acknowledgement.
///
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::setup::SetupCloseDisposition;
///
/// let json = serde_json::to_string(&SetupCloseDisposition::CleanupFatal);
/// assert!(matches!(json, Ok(text) if text == r#""cleanup_fatal""#), "wire spelling for CleanupFatal");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SetupCloseDisposition {
    /// Result receipt completed; this alone does not publish an executable.
    Completed,
    /// Command/setup failure.
    Failed,
    /// Explicit cancellation.
    Cancelled,
    /// Process ownership cleanup could not be established.
    CleanupFatal,
}
/// Closed setup failure vocabulary, without command output or private capability material.
///
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::setup::SetupFailure;
///
/// let json = serde_json::to_string(&SetupFailure::OwnerLost);
/// assert!(matches!(json, Ok(text) if text == r#""owner_lost""#), "wire spelling for OwnerLost");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SetupFailure {
    /// Unsupported or inconsistent message schema.
    InvalidSchema,
    /// Record, byte or collection limit exceeded.
    BoundsExceeded,
    /// Attempt/input context differs from the admitted one.
    ContextMismatch,
    /// Process/image identity differs from the bound peer.
    PeerMismatch,
    /// Private nonce differs from the bound association.
    NonceMismatch,
    /// Duplicate or out-of-order transcript input.
    Replay,
    /// Owning process/lease disappeared.
    OwnerLost,
    /// Transition is invalid for the current transcript or ledger state.
    InvalidState,
    /// Cancellation was requested.
    Cancelled,
    /// A bounded operation or handshake deadline expired.
    Deadline,
    /// Required prerequisite is unavailable.
    PrerequisiteUnavailable,
    /// Pinned bytes/identity failed integrity admission.
    IntegrityMismatch,
    /// An admitted command failed.
    CommandFailed,
    /// Captured output was incomplete.
    OutputIncomplete,
    /// Owned process/worker cleanup failed; overrides earlier ledger stop causes.
    OwnershipCleanupFatal,
}
/// Native owner's observation of its owned process tree, not a statement about all system processes.
///
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::setup::SetupTreeState;
///
/// let json = serde_json::to_string(&SetupTreeState::NotEmpty);
/// assert!(matches!(json, Ok(text) if text == r#""not_empty""#), "wire spelling for NotEmpty");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SetupTreeState {
    /// No owned descendants remain.
    Empty,
    /// Owned descendants are known to remain.
    NotEmpty,
    /// Tree emptiness could not be established.
    Unknown,
}
/// Whether every associated capture/transport worker has joined.
///
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::setup::SetupWorkerState;
///
/// let json = serde_json::to_string(&SetupWorkerState::Unjoined);
/// assert!(matches!(json, Ok(text) if text == r#""unjoined""#), "wire spelling for Unjoined");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SetupWorkerState {
    /// Workers have joined.
    Joined,
    /// At least one worker has not joined.
    Unjoined,
}
/// Terminal continuation report classification; publication remains separately gated.
///
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::setup::SetupResultState;
///
/// let json = serde_json::to_string(&SetupResultState::CleanupFatal);
/// assert!(matches!(json, Ok(text) if text == r#""cleanup_fatal""#), "wire spelling for CleanupFatal");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SetupResultState {
    /// Assigned outcomes succeeded/skipped and required identities/cleanup observations are present.
    Succeeded,
    /// Setup failed.
    Failed,
    /// Setup was cancelled.
    Cancelled,
    /// Cleanup is fatal or unresolved; nonterminal step evidence may remain.
    CleanupFatal,
}
/// Requested publication disposition, not proof that any executable has been replaced or restarted.
///
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::setup::SetupPublication;
///
/// let json = serde_json::to_string(&SetupPublication::PendingRestart);
/// assert!(matches!(json, Ok(text) if text == r#""pending_restart""#), "wire spelling for PendingRestart");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SetupPublication {
    /// No installation change awaits publication.
    NoChange,
    /// Verified output awaits owner-controlled publication.
    PendingPublication,
    /// Published tooling needs an explicit restart before use.
    PendingRestart,
    /// Result cannot be published.
    NotPublishable,
}
/// Owner of a planned step; the ledger permits only its next assigned executor.
///
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::setup::SetupExecutor;
///
/// let json = serde_json::to_string(&SetupExecutor::OriginalOwner);
/// assert!(matches!(json, Ok(text) if text == r#""original_owner""#), "wire spelling for OriginalOwner");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SetupExecutor {
    /// Original setup owner executes locally.
    OriginalOwner,
    /// First retained peer association.
    Peer0,
    /// One continuation association, available only to native delegation.
    Peer1,
}
/// Maximum private-peer topology admitted for one setup attempt.
///
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::setup::DelegationShape;
///
/// let json = serde_json::to_string(&DelegationShape::Cold);
/// assert!(matches!(json, Ok(text) if text == r#""cold""#), "wire spelling for Cold");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DelegationShape {
    /// Original owner plus one continuation; no peer1.
    Cold,
    /// Original owner, bootstrap peer0 and at most one continuation peer1.
    Native,
}
/// Closed semantic command catalogue; actual executable/arguments belong to the native setup adapter.
///
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::setup::SetupCommand;
///
/// let json = serde_json::to_string(&SetupCommand::HostLinkSmoke);
/// assert!(matches!(json, Ok(text) if text == r#""host_link_smoke""#), "wire spelling for HostLinkSmoke");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SetupCommand {
    /// Query the selected tool's normal version output.
    Version,
    /// Acquire an archive pinned by the repository manifest.
    AcquirePinned,
    /// Verify acquired bytes against their pin.
    VerifyPinned,
    /// Install the verified pinned artifact.
    InstallPinned,
    /// Query verbose rustc identity.
    RustcVerbose,
    /// Query Cargo identity.
    CargoVersion,
    /// Resolve rustc executable candidates.
    WhereRustc,
    /// Resolve Cargo executable candidates.
    WhereCargo,
    /// Install the exact pinned Rust toolchain.
    InstallToolchain,
    /// Check a required rustup component.
    ComponentPresent,
    /// Install a required rustup component.
    InstallComponent,
    /// Check a required cross-compilation target.
    TargetPresent,
    /// Install a required cross-compilation target.
    InstallTarget,
    /// Legacy v1 import probe. Retained for decoding existing setup records.
    StdlibImports,
    /// Discover the required MSVC compiler and Windows SDK.
    DiscoverMsvcSdk,
    /// Compile/link a native prerequisite smoke target.
    HostLinkSmoke,
    /// Build a Studio prerequisite smoke target.
    StudioBuildSmoke,
    /// Check installed executable content/version identity.
    InstalledIdentity,
    /// Query picotool's short version form.
    VersionShort,
    /// Query picotool's full version form.
    VersionFull,
    /// Inspect load command help without loading a device.
    HelpLoad,
    /// Inspect verify command help without reading a device.
    HelpVerify,
    /// Inspect reboot command help without rebooting a device.
    HelpReboot,
    /// Inspect partition command help without changing a device.
    HelpPartition,
    /// Inspect UF2 command help.
    HelpUf2,
    /// Inspect Cargo dependency cache state.
    CacheInventory,
    /// Fetch locked root-workspace dependencies.
    FetchRoot,
    /// Fetch locked firmware dependencies.
    FetchFirmware,
    /// Fetch locked native-helper dependencies.
    FetchHelper,
    /// Fetch locked configurator dependencies.
    FetchConfigurator,
    /// Fetch locked host-test dependencies.
    FetchHost,
    /// Validate the root dependency cache.
    CacheRoot,
    /// Validate the firmware dependency cache.
    CacheFirmware,
    /// Validate the native-helper dependency cache.
    CacheHelper,
    /// Validate the configurator dependency cache.
    CacheConfigurator,
    /// Validate the host-test dependency cache.
    CacheHost,
    /// Build the selected native-helper executable.
    BuildNativeHelper,
    /// Query and validate the newly built native-helper identity.
    NativeIdentity,
}
/// Exact secret spelling. Debug output is redacted. Serialize only through the private codec.
#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::setup::Nonce;
/// let spelling="0".repeat(64);
/// let token=Nonce::new(&spelling);
/// assert!(matches!(token,Ok(value) if Nonce::expose_for_redactor(&value)==spelling),"exact redaction target");
/// assert!(Nonce::new("not-a-nonce").is_err(),"reject short secrets");
/// ```
pub struct Nonce(
    /// Exactly 64 lowercase hex bytes; secrecy depends on callers keeping private frames out of logs.
    Text<64>,
);
impl Nonce {
    /// Return a nonce preserving exact `value`; reject anything outside the 64-byte lowercase SHA-256 grammar.
    /// Syntax validation does not establish randomness, freshness or authority.
    ///
    /// # Errors
    ///
    /// Returns `Schema` unless the nonce has exactly 64 lowercase hexadecimal digits.
    #[inline]
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_helper_protocol::setup::Nonce;
    /// let spelling="0".repeat(64);
    /// let token=Nonce::new(&spelling);
    /// assert!(matches!(token,Ok(value) if Nonce::expose_for_redactor(&value)==spelling),"exact redaction target");
    /// assert!(Nonce::new("not-a-nonce").is_err(),"reject short secrets");
    /// ```
    pub fn new(value: &str) -> Result<Self, Error> {
        if !exact_hex::<64>(value) {
            return Err(Error::Schema);
        }
        Ok(Self(Text::new(value)?))
    }

    /// Return the borrowed secret spelling for redaction; callers must not log it.
    #[inline]
    #[must_use = "Pass this secret only to the private redactor"]
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_helper_protocol::setup::Nonce;
    /// let spelling="0".repeat(64);
    /// let token=Nonce::new(&spelling);
    /// assert!(matches!(token,Ok(value) if Nonce::expose_for_redactor(&value)==spelling),"exact redaction target");
    /// assert!(Nonce::new("not-a-nonce").is_err(),"reject short secrets");
    /// ```
    pub fn expose_for_redactor(&self) -> &str { self.0.as_str() }
}
impl<'de> Deserialize<'de> for Nonce {
    /// Deserialize from `deserializer` and return a grammar-validated nonce or serde error, without lossy
    /// normalization.
    #[inline]
    /// Uppercase digits in a 64-byte spelling are invalid in
    /// [`nonce_requires_exactly_sixty_four_lowercase_hex_digits`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-helper-protocol/tests/setup.rs).
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = Text::<64>::deserialize(deserializer)?;
        Self::new(value.as_str()).map_err(de::Error::custom)
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// Immutable input digests bound to an attempt; equality checks do not recompute or authenticate the inputs.
#[cfg_attr(doc,doc=include_str!("example-register.md"))]
pub struct SetupInputContext {
    /// Selected workspace identity digest.
    pub workspace_sha256: Sha256,
    /// Digest of the admitted aggregate setup context.
    pub context_sha256: Sha256,
    /// Prerequisite report digest used to derive the plan.
    pub report_sha256: Sha256,
    /// Selected source-tree identity digest.
    pub source_sha256: Sha256,
    /// Pinned tool manifest digest.
    pub tool_manifest_sha256: Sha256,
    /// Required compiler specification digest.
    pub compiler_spec_sha256: Sha256,
    /// Root Cargo.lock digest.
    pub root_lock_sha256: Sha256,
    /// Firmware Cargo.lock digest.
    pub firmware_lock_sha256: Sha256,
    /// Native-helper Cargo.lock digest.
    pub helper_lock_sha256: Sha256,
    /// Canonical setup-option digest.
    pub options_sha256: Sha256,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// Process and executable identity to compare with independent OS observations; PID alone is insufficient.
#[cfg_attr(doc,doc=include_str!("example-register.md"))]
pub struct SetupPeerIdentity {
    /// Nonzero operating-system process identifier.
    pub pid: u32,
    /// Process creation time as [FILETIME](https://learn.microsoft.com/en-us/windows/win32/api/minwinbase/ns-minwinbase-filetime)
    /// ticks of 100 ns since 1601-01-01 UTC; preserves identity across PID reuse.
    pub creation_filetime_100ns: u64,
    /// SHA-256 of the bound executable bytes.
    pub image_sha256: Sha256,
    /// Executable filesystem volume identity, not a USB serial.
    pub image_volume_serial: u64,
    /// Executable's 128-bit file identity on that volume.
    pub image_file_id: FileId128,
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// Private one-peer admission envelope containing a secret nonce. Debug output omits all fields.
#[cfg_attr(doc,doc=include_str!("example-register.md"))]
pub struct SetupLeaseEnvelope {
    /// Private schema revision; only 1 is admitted.
    pub schema_version: u16,
    /// Owner's setup-attempt identity, never reusable for another attempt.
    pub attempt_id: AttemptId,
    /// Explicit setup action bound across continuation.
    pub action: SetupAction,
    /// Expected bootstrap/continuation role.
    pub role: SetupRole,
    /// Retained association index 0 or 1; index 1 must be a continuation.
    pub peer_slot: u8,
    /// Exact accepted setup inputs.
    pub context: SetupInputContext,
    /// Original owner's externally observed process/image identity.
    pub owner: SetupPeerIdentity,
    /// Executable digest expected for this peer.
    pub expected_peer_image_sha256: Sha256,
    /// Per-association secret, distinct from a delegated parent's nonce.
    pub nonce: Nonce,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// Exact admitted tool/stage/command tuple; enum membership alone does not make every combination legal.
///
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::setup::{SetupCommand, SetupStepId};
/// use dashboard_helper_protocol::{SetupStage, ToolId};
/// let step = SetupStepId {
///     tool: ToolId::Rustup,
///     stage: SetupStage::Check,
///     command: SetupCommand::Version,
/// };
/// assert_eq!(step.validate(), Ok(()), "version checks are admitted");
/// let illegal = SetupStepId {
///     stage: SetupStage::Download,
///     ..step
/// };
/// assert!(
///     illegal.validate().is_err(),
///     "download cannot run a version query"
/// );
/// ```
pub struct SetupStepId {
    /// Tool whose prerequisite is being handled.
    pub tool: ToolId,
    /// Setup stage containing this command.
    pub stage: SetupStage,
    /// Closed command selector, not free-form shell input.
    pub command: SetupCommand,
}
/// Number of distinct admitted tuples returned by [`setup_steps`].
pub const SETUP_STEP_COUNT: usize = 82;
/// Return the complete 82-tuple allowlist in stable order; it is not a dependency-valid execution plan.
/// A native owner selects/orders a subset and assigns executors before constructing a ledger.
#[inline]
#[must_use = "The catalogue does not execute setup steps"]
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::setup::{SETUP_STEP_COUNT, setup_steps};
/// let steps = setup_steps();
/// assert_eq!(steps.len(), SETUP_STEP_COUNT, "complete tuple catalogue");
/// assert!(
///     steps.iter().all(|step| step.validate().is_ok()),
///     "every tuple is admitted"
/// );
/// ```
pub fn setup_steps() -> Vec<SetupStepId> {
    let mut steps = Vec::with_capacity(SETUP_STEP_COUNT);
    let mut add = |tool, stage, commands: &[SetupCommand]| {
        for &command in commands {
            steps.push(SetupStepId { tool, stage, command });
        }
    };
    for tool in [Rustup, Trunk, WasmBindgen, Binaryen] {
        add(tool, Check, &[Version]);
        add(tool, Download, &[AcquirePinned]);
        add(tool, Verify, &[VerifyPinned]);
        add(tool, Install, &[InstallPinned]);
        add(tool, Validate, &[Version]);
    }
    add(Trunk, Validate, &[StudioBuildSmoke]);
    for stage in [Check, Validate] {
        add(
            RustToolchain,
            stage,
            &[WhereRustc, WhereCargo, RustcVerbose, CargoVersion],
        );
    }
    add(RustToolchain, Install, &[InstallToolchain]);
    for tool in [Rustfmt, Clippy, RustSrc, LlvmTools] {
        add(tool, Check, &[ComponentPresent]);
        add(tool, Install, &[InstallComponent]);
        add(tool, Validate, &[ComponentPresent]);
    }
    for tool in [ThumbTarget, WasmTarget] {
        add(tool, Check, &[TargetPresent]);
        add(tool, Install, &[InstallTarget]);
        add(tool, Validate, &[TargetPresent]);
    }
    // A v1 transcript can still contain these events. Current Studio setup uses Rust.
    for stage in [Check, Validate] {
        add(Python, stage, &[Version, StdlibImports]);
    }
    add(Python, Download, &[AcquirePinned]);
    add(Python, Verify, &[VerifyPinned]);
    add(Python, Install, &[InstallPinned]);
    add(MsvcSdk, Check, &[DiscoverMsvcSdk]);
    add(MsvcSdk, Validate, &[HostLinkSmoke]);
    add(Picotool, Check, &[InstalledIdentity]);
    add(Picotool, Download, &[AcquirePinned]);
    add(Picotool, Verify, &[VerifyPinned]);
    add(Picotool, Install, &[InstallPinned]);
    add(
        Picotool,
        Validate,
        &[
            VersionShort,
            VersionFull,
            HelpLoad,
            HelpVerify,
            HelpReboot,
            HelpPartition,
            HelpUf2,
        ],
    );
    add(CargoCache, Check, &[CacheInventory]);
    add(
        CargoCache,
        Install,
        &[FetchRoot, FetchFirmware, FetchHelper, FetchConfigurator, FetchHost],
    );
    add(
        CargoCache,
        Validate,
        &[CacheRoot, CacheFirmware, CacheHelper, CacheConfigurator, CacheHost],
    );
    add(NativeHelper, Check, &[InstalledIdentity]);
    add(NativeHelper, Install, &[BuildNativeHelper]);
    add(NativeHelper, Validate, &[NativeIdentity]);
    steps
}
impl SetupStepId {
    /// Return success only when this exact tuple occurs in the closed allowlist; otherwise `Schema`.
    ///
    /// # Errors
    ///
    /// Rejects tuples absent from the closed setup catalogue.
    #[inline]
    /// # Examples
    ///
    /// ```rust
    /// use dashboard_helper_protocol::setup::{SetupCommand, SetupStepId};
    /// use dashboard_helper_protocol::{SetupStage, ToolId};
    /// let step = SetupStepId {
    ///     tool: ToolId::Rustup,
    ///     stage: SetupStage::Check,
    ///     command: SetupCommand::Version,
    /// };
    /// assert_eq!(step.validate(), Ok(()), "version checks are admitted");
    /// let illegal = SetupStepId {
    ///     stage: SetupStage::Download,
    ///     ..step
    /// };
    /// assert!(
    ///     illegal.validate().is_err(),
    ///     "download cannot run a version query"
    /// );
    /// ```
    pub fn validate(self) -> Result<(), Error> {
        if setup_steps().contains(&self) {
            Ok(())
        } else {
            Err(Error::Schema)
        }
    }
}
/// Raw Windows exit bits plus their checked signed interpretation, shared with ordinary job stages.
pub use crate::RawExit as SetupRawExit;
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// One step's evidence; validation admits pending/running records for retained cleanup-failure reports.
#[cfg_attr(doc, doc = include_str!("example-outcome.md"))]
pub struct SetupStepOutcome {
    /// Exact admitted step tuple.
    pub step: SetupStepId,
    /// Lifecycle state; a successful outcome cannot carry a failure cause.
    pub state: StageState,
    /// Required for Failed/Cancelled, optional for interrupted Skipped records.
    pub failure: Option<SetupFailure>,
    /// Process exit observation if available; absence is not exit code zero.
    pub raw_exit: Option<SetupRawExit>,
    /// Elapsed milliseconds supplied by the owner; this schema does not measure time.
    pub elapsed_ms: u64,
    /// Some process output was lost; command success alone does not repair it.
    pub output_incomplete: bool,
}
impl SetupStepOutcome {
    /// Return success for an admitted tuple, consistent raw exit/failure state and at most 512 JSON bytes.
    /// Executor assignment, ordering and terminal-state requirements are checked by the ledger/result owner.
    ///
    /// # Errors
    ///
    /// Rejects unsupported steps, inconsistent state and failure evidence, or invalid exit bits.
    #[inline]
    #[cfg_attr(doc, doc = include_str!("example-outcome.md"))]
    pub fn validate(&self) -> Result<(), Error> {
        self.step.validate()?;
        if let Some(exit) = self.raw_exit {
            exit.validate()?;
        }
        if self.state == StageState::Succeeded && self.failure.is_some() {
            return Err(Error::Schema);
        }
        if matches!(self.state, StageState::Failed | StageState::Cancelled) && self.failure.is_none() {
            return Err(Error::Schema);
        }
        serialized_bound(self, 512)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// Projection of ordered step evidence into one of five public setup stages.
///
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
pub struct SetupStageOutcome {
    /// Stage being summarized; array order is checked against [`crate::SETUP_STAGES`].
    pub stage: SetupStage,
    /// Aggregate state; unfinished work prevents a stage from becoming terminal.
    pub state: StageState,
    /// First applicable failure/cancellation/skipped cause retained by aggregation.
    pub failure: Option<SetupFailure>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// Native cleanup/output observations; pure validation cannot verify process-tree or worker reality.
///
/// # Examples
///
/// ```rust
/// use dashboard_helper_protocol::setup::{
///     SetupInternalClosure,
///     SetupTreeState,
///     SetupWorkerState,
/// };
/// let closure = SetupInternalClosure {
///     tree: SetupTreeState::Unknown,
///     workers: SetupWorkerState::Joined,
///     output_incomplete: true,
///     observed_discarded_chunks: 2,
///     observed_discarded_bytes: 9,
///     counter_overflow: false,
/// };
/// assert_ne!(
///     closure.tree,
///     SetupTreeState::Empty,
///     "joined workers cannot prove an empty process tree"
/// );
/// ```
pub struct SetupInternalClosure {
    /// Owned descendant-tree emptiness observation.
    pub tree: SetupTreeState,
    /// Capture/transport worker join observation.
    pub workers: SetupWorkerState,
    /// True when output evidence is incomplete, independent of command exit success.
    pub output_incomplete: bool,
    /// Count of known discarded output chunks; uncertainty remains represented separately.
    pub observed_discarded_chunks: u64,
    /// Count of known discarded output bytes.
    pub observed_discarded_bytes: u64,
    /// A counter could not represent the complete count; maximum is not an exact total.
    pub counter_overflow: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// Bounded continuation evidence; acceptance also needs exact owner ledger/context comparison and real cleanup checks.
#[cfg_attr(doc,doc=include_str!("example-result.md"))]
pub struct SetupContinuationResult {
    /// Private result revision; only 1 is admitted.
    pub schema_version: u16,
    /// Original setup attempt whose evidence is reported.
    pub attempt_id: AttemptId,
    /// Action inherited from that attempt.
    pub action: SetupAction,
    /// Peer role inherited from its admission envelope.
    pub role: SetupRole,
    /// Association 0 or 1; second peer must be a continuation.
    pub peer_slot: u8,
    /// Exact immutable input bindings.
    pub context: SetupInputContext,
    /// Produced native executable digest; required for success, not proof of publication.
    pub native_exe_sha256: Option<Sha256>,
    /// Resolved tool-set digest; required for successful continuation roles.
    pub resolved_tools_sha256: Option<Sha256>,
    /// Resolved compiler identity digest; required for success.
    pub compiler_identity_sha256: Option<Sha256>,
    /// Five-stage projection; must equal aggregation of the reported steps exactly.
    pub stage_outcomes: [SetupStageOutcome; 5],
    /// At most 82 unique admitted step outcomes, later compared with the peer's assigned ledger slice.
    pub step_outcomes: BoundedVec<SetupStepOutcome, 82>,
    /// Result classification; only `CleanupFatal` may retain nonterminal steps.
    pub terminal: SetupResultState,
    /// Optional failure cause; forbidden for successful results.
    pub failure: Option<SetupFailure>,
    /// Independent cleanup/output facts; success requires empty owned tree and joined workers.
    pub closure: SetupInternalClosure,
    /// Desired publication disposition; validated owner policy must decide actual effects.
    pub publication: SetupPublication,
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "data", rename_all = "snake_case", deny_unknown_fields)]
/// Closed bidirectional private transcript; structural decoding alone does not authorize transitions.
#[cfg_attr(doc, doc = include_str!("example-frame.md"))]
pub enum SetupLeaseMessage {
    /// Peer proves possession of its nonce and reports the externally bound identity.
    Hello {
        /// Exact secret from the admission envelope.
        nonce: Nonce,
        /// Must match the independent expected process/image observation.
        peer: SetupPeerIdentity,
    },
    /// Owner acknowledges the exact association secret.
    HelloAck {
        /// Original envelope nonce; no replacement or normalization.
        nonce: Nonce,
    },
    /// Peer requests the next step; execution waits for owner acknowledgement.
    AdmitStep {
        /// Exact next tuple assigned to this peer.
        step: SetupStepId,
    },
    /// Owner atomically marks the requested step Running.
    StepAdmitted {
        /// Tuple matching the outstanding admission request.
        step: SetupStepId,
    },
    /// Peer reports completion, holding the global receipt barrier until owner acknowledgement.
    StepFinished {
        /// Valid terminal evidence for the active step.
        outcome: SetupStepOutcome,
    },
    /// Owner releases the receipt barrier for the completed step.
    StepReceived {
        /// Tuple matching the outstanding receipt.
        step: SetupStepId,
    },
    /// Bootstrap requests its sole continuation image binding.
    PrepareContinuation {
        /// Expected continuation executable digest.
        image_sha256: Sha256,
    },
    /// Owner allocates the continuation association.
    ContinuationPrepared {
        /// Exactly 1; no third peer or slot recycling.
        peer_slot: u8,
        /// New secret distinct from the bootstrap nonce.
        nonce: Nonce,
    },
    /// Bootstrap supplies the prepared continuation's process/image identity.
    RegisterContinuation {
        /// Identity whose image must match preparation.
        peer: SetupPeerIdentity,
    },
    /// Owner acknowledges the bound continuation identity.
    ContinuationRegistered {
        /// Exactly 1.
        peer_slot: u8,
    },
    /// Peer announces separately transferred result bytes after all assigned steps are terminal.
    ResultReady {
        /// Digest to acknowledge and independently compare with the result bytes.
        result_sha256: Sha256,
        /// Nonzero result length, at most 65536 bytes.
        result_bytes: u32,
    },
    /// Owner acknowledges the announced result digest; actual result admission is separate.
    ResultReceived {
        /// Must match the outstanding `ResultReady` digest.
        result_sha256: Sha256,
    },
    /// Peer retires; Completed requires result receipt, while abnormal closure stops pending work immediately.
    Close {
        /// Retirement reason retained through the acknowledgement.
        disposition: SetupCloseDisposition,
    },
    /// Owner confirms the exact closure disposition.
    Closed {
        /// Must match the pending Close reason.
        disposition: SetupCloseDisposition,
    },
    /// Owner rejects an outstanding handshake; does not interrupt Idle/Executing via this transition.
    Rejected {
        /// Stop cause latched into the ledger.
        failure: SetupFailure,
    },
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// One length-framed control record; attempt, context, peer and sequence are checked again by the transcript.
#[cfg_attr(doc, doc = include_str!("example-frame.md"))]
pub struct SetupLeaseFrame {
    /// Private frame revision; only 1 is admitted.
    pub schema_version: u16,
    /// Owning setup-attempt identity.
    pub attempt_id: AttemptId,
    /// Accepted aggregate setup-context digest.
    pub context_sha256: Sha256,
    /// Retained association index 0 or 1.
    pub peer_slot: u8,
    /// Nonzero sequence 1..=1024 shared across both directions; transcript additionally counts the envelope.
    pub message_no: u16,
    /// Closed typed control payload, potentially containing secrets.
    pub body: SetupLeaseMessage,
}
impl Wire for SetupLeaseEnvelope {
    /// JSON body byte cap; four-byte framing brings the maximum to 4096.
    const MAX_BYTES: usize = 4092;

    /// Return success for revision/slot/role/owner PID and serialized size; real identity is caller-verified.
    #[inline]
    /// The maximal setup transcript fits the private byte caps in
    /// [`private_serialized_maxima_and_full_82_step_transcript_fit_caps`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-helper-protocol/tests/setup.rs).
    fn validate(&self) -> Result<(), Error> {
        if self.schema_version != 1
            || self.peer_slot > 1
            || (self.peer_slot == 1 && self.role != SetupRole::Continuation)
            || self.owner.pid == 0
        {
            return Err(Error::Schema);
        }
        serialized_bound(self, Self::MAX_BYTES)
    }
}
impl Wire for SetupLeaseFrame {
    /// JSON body byte cap before the four-byte little-endian prefix.
    const MAX_BYTES: usize = 4092;

    /// Return success for bounded schema/sequence/body fields; transition order/nonces are checked separately.
    #[inline]
    /// The maximal setup transcript fits the private byte caps in
    /// [`private_serialized_maxima_and_full_82_step_transcript_fit_caps`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-helper-protocol/tests/setup.rs).
    fn validate(&self) -> Result<(), Error> {
        use SetupLeaseMessage::{
            AdmitStep,
            ContinuationPrepared,
            ContinuationRegistered,
            Hello,
            RegisterContinuation,
            ResultReady,
            StepAdmitted,
            StepFinished,
            StepReceived,
        };
        if self.schema_version != 1 || self.peer_slot > 1 || self.message_no == 0 || self.message_no > 1024 {
            return Err(Error::Schema);
        }
        match self.body {
            AdmitStep { step } | StepAdmitted { step } | StepReceived { step } => step.validate()?,
            StepFinished { outcome } => outcome.validate()?,
            Hello {
                peer:
                    SetupPeerIdentity {
                        pid: 0,
                        creation_filetime_100ns: _,
                        image_sha256: _,
                        image_volume_serial: _,
                        image_file_id: _,
                    },
                nonce: _,
            }
            | RegisterContinuation {
                peer:
                    SetupPeerIdentity {
                        pid: 0,
                        creation_filetime_100ns: _,
                        image_sha256: _,
                        image_volume_serial: _,
                        image_file_id: _,
                    },
            } => return Err(Error::Schema),
            ContinuationPrepared { peer_slot, nonce: _ } | ContinuationRegistered { peer_slot } if peer_slot != 1 => {
                return Err(Error::Schema);
            }
            ResultReady {
                result_bytes,
                result_sha256: _,
            } if !(1..=0x0001_0000).contains(&result_bytes) => return Err(Error::Bounds),
            Hello { nonce: _, peer: _ }
            | SetupLeaseMessage::HelloAck { nonce: _ }
            | SetupLeaseMessage::PrepareContinuation { image_sha256: _ }
            | ContinuationPrepared { peer_slot: _, nonce: _ }
            | RegisterContinuation { peer: _ }
            | ContinuationRegistered { peer_slot: _ }
            | ResultReady {
                result_bytes: _,
                result_sha256: _,
            }
            | SetupLeaseMessage::ResultReceived { result_sha256: _ }
            | SetupLeaseMessage::Close { disposition: _ }
            | SetupLeaseMessage::Closed { disposition: _ }
            | SetupLeaseMessage::Rejected { failure: _ } => {}
        }
        serialized_bound(self, Self::MAX_BYTES)
    }
}
impl Wire for SetupContinuationResult {
    /// Result JSON cap; large results use a separate bounded transfer, not a private control frame.
    const MAX_BYTES: usize = 0x0001_0000;

    /// Return success for unique valid outcomes, exact stage aggregation, success identities/cleanup and size.
    /// Does not authenticate digests, validate publication policy or compare the owner's assigned steps.
    #[inline]
    /// The maximal setup transcript fits the private byte caps in
    /// [`private_serialized_maxima_and_full_82_step_transcript_fit_caps`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-helper-protocol/tests/setup.rs).
    fn validate(&self) -> Result<(), Error> {
        if self.schema_version != 1
            || self.peer_slot > 1
            || (self.peer_slot == 1 && self.role != SetupRole::Continuation)
        {
            return Err(Error::Schema);
        }
        for (i, outcome) in self.step_outcomes.iter().enumerate() {
            outcome.validate()?;
            if self
                .step_outcomes
                .iter()
                .take(i)
                .any(|prior| prior.step == outcome.step)
            {
                return Err(Error::Schema);
            }
        }
        if self.stage_outcomes != super::aggregate(&self.step_outcomes) {
            return Err(Error::Schema);
        }
        for stage in &self.stage_outcomes {
            serialized_bound(stage, 256)?;
        }
        if self.terminal == SetupResultState::Succeeded
            && (self.failure.is_some()
                || self.native_exe_sha256.is_none()
                || self.compiler_identity_sha256.is_none()
                || (self.role == SetupRole::Continuation && self.resolved_tools_sha256.is_none())
                || self.closure.tree != SetupTreeState::Empty
                || self.closure.workers != SetupWorkerState::Joined
                || self.step_outcomes.iter().any(|outcome| {
                    !matches!(outcome.state, StageState::Succeeded | StageState::Skipped) || outcome.failure.is_some()
                }))
        {
            return Err(Error::Schema);
        }
        if self.terminal != SetupResultState::CleanupFatal
            && self.step_outcomes.iter().any(|outcome| !outcome.state.terminal())
        {
            return Err(Error::Schema);
        }
        serialized_bound(self, Self::MAX_BYTES)
    }
}
/// Validate/serialize `value` and return a little-endian length prefix plus at most 4092 JSON bytes.
///
/// Serialization allocates before the body-size check; input types must retain their own bounded fields.
/// Errors publish no partial frame. Private nonce-bearing bytes must never enter public logs or HTTP routes.
///
/// # Errors
///
/// Propagates wire validation or encoding failures and rejects bodies over 4092 bytes.
#[inline]
#[cfg_attr(doc, doc = include_str!("example-frame.md"))]
pub fn encode_private<T>(value: &T) -> Result<Vec<u8>, Error>
where
    T: Wire,
{
    let body = encode(value)?;
    if body.len() > 4092 {
        return Err(Error::Bounds);
    }
    let mut frame = u32::try_from(body.len())
        .map_err(|_overflow| Error::Bounds)?
        .to_le_bytes()
        .to_vec();
    frame.extend(body);
    Ok(frame)
}
/// Return a validated `T` from `frame`; reject outer length/prefix mismatch before JSON decoding/allocation.
///
/// Accept at most 4096 total bytes and require exact framing without trailing bytes; propagate codec errors.
///
/// # Errors
///
/// Rejects invalid outer size, a mismatched prefix or a body that fails wire admission.
#[inline]
#[cfg_attr(doc, doc = include_str!("example-frame.md"))]
pub fn decode_private<T>(frame: &[u8]) -> Result<T, Error>
where
    T: Wire,
{
    if frame.len() < 4 || frame.len() > 4096 {
        return Err(Error::Bounds);
    }
    let (prefix, body) = frame.split_first_chunk().ok_or(Error::Bounds)?;
    let length = usize::try_from(u32::from_le_bytes(*prefix)).map_err(|_overflow| Error::Bounds)?;
    if length != body.len() {
        return Err(Error::Bounds);
    }
    decode(body)
}
