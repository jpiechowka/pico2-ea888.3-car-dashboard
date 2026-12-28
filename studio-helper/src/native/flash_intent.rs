//! Append-only bounded flash observations. Recovery never resumes an operation.
use core::cmp::Ordering;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};

use dashboard_helper_protocol::{
    ArtifactId,
    ArtifactSummary,
    BoundedVec,
    BuildOptions,
    DeviceId,
    FirmwareObservation,
    FlashAttemptSummary,
    FlashHistory,
    FlashPhase,
    FlashRequest,
    JobId,
    RawExit,
    SessionId,
    Sha256,
    Wire as _,
    WriteOutcome,
    normalize,
};
use serde_json::{Value, from_slice, from_value, json, to_value, to_vec};

use super::file_locks::{ancestors, create_exclusive, read_bounded, read_file};
/// Maximum UTF-8 JSON bytes in one durable flash observation.
pub(super) const MAX_RECORD: usize = 0x0001_0000;
/// Maximum immutable published generations per attempt; pending files may coexist with each.
const MAX_GENERATIONS: usize = 8;
/// Maximum recognized published/pending members in one attempt directory.
pub(super) const MAX_ATTEMPT_FILES: usize = MAX_GENERATIONS.strict_mul(2);
/// Returns `(generation, published)` for exact `name` values `0..7.json`/`0..7.pending`, otherwise None.
/// Shared history/cleanup admission rejects alternate spelling, unknown generations and unrelated files.
///
/// A leading zero in 00.json disqualifies the attempt. See
/// [`unknown_history_members_never_fall_back_to_verified`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/flash_intent.rs).
pub(super) fn record_name(name: &str) -> Option<(u8, bool)> {
    let (stem, published) = match name.strip_suffix(".json") {
        Some(value) => (value, true),
        None => (name.strip_suffix(".pending")?, false),
    };
    let &[digit] = stem.as_bytes() else { return None };
    let generation = digit.checked_sub(b'0')?;
    (usize::from(generation) < MAX_GENERATIONS).then_some((generation, published))
}
/// Publication right for the current attempt. Any uncertain publication
/// ends this writer's authority even when the pending name vanishes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Publication {
    /// The writer can append to the last acknowledged nonterminal phase.
    Open(
        /// Previous phase, absent before the first publication.
        Option<FlashPhase>,
    ),
    /// Reboot completion or interruption already closed this attempt.
    Closed,
    /// The caller cannot assume whether a failed write was published.
    Unacknowledged,
}
/// One generated flash-attempt directory with at most eight immutable published observations.
pub(super) struct Journal {
    /// Generated job-ID directory under the repository's private flash-attempt root.
    directory: PathBuf,
    /// Next unpublished generation in `0..=8`; eight means exhausted.
    generation: u8,
    /// One-way publication state, independent of the generation counter.
    publication: Publication,
    /// Immutable request with the last acknowledged phase, or the initial unpublished fields.
    record: Value,
    /// Windows ancestor-directory handles retaining the generated attempt pathname.
    _parents: Vec<File>,
}
/// Returns the private flash-attempt root below `repo` without creating it or admitting arbitrary paths.
///
/// Two distinct job directories share the same history root. See
/// [`legacy_and_current_journals_remain_read_only_history`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/flash_intent.rs).
pub(super) fn root(repo: &Path) -> PathBuf { repo.join("target/studio-helper/flash-attempts") }
impl Journal {
    /// Creates one fresh attempt for `job` in `repo`, binding `session` and explicit `request` as historical evidence.
    ///
    /// Returns a journal with no published generation. Directory/link/open failures or 16 existing attempts reject
    /// creation. Errors can leave newly created empty directories; caller has already admitted the request and owns
    /// operation serialization.
    ///
    /// # Errors
    /// Return a directory, admission, sharing or capacity failure.
    ///
    /// A seventeenth attempt requires prior explicit cleanup. See
    /// [`publication_is_coherent_and_retains_verified_history`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/flash_intent.rs).
    pub(super) fn new(
        repo: &Path,
        job: &JobId,
        session: &SessionId,
        request: &FlashRequest,
    ) -> Result<Self, String> {
        let parent = root(repo);
        // Verify each existing parent before and after creation; no external pathname input.
        for path in [repo.join("target"), repo.join("target/studio-helper"), parent.clone()] {
            if !path.try_exists().map_err(|error| error.to_string())? {
                create_exclusive(&path).map_err(|error| error.to_string())?;
            }
            // Validate each parent now. The journal acquires the complete chain below.
            drop(ancestors(&[path.join("sentinel")])?);
        }
        let existing = fs::read_dir(&parent)
            .map_err(|error| error.to_string())?
            .take(16)
            .try_fold(0_u8, |total, entry| entry.map(|_| total.strict_add(1)))
            .map_err(|error| error.to_string())?;
        if existing == 16 {
            return Err("Flash history full; retain and review prior attempts before cleanup".into());
        }
        let directory = parent.join(job.as_str());
        create_exclusive(&directory).map_err(|error| error.to_string())?;
        let parents = ancestors(&[directory.join("record")])?;
        Ok(Self {
            directory,
            generation: 0,
            publication: Publication::Open(None),
            record: json!({"schema_version":1_u8,"session_id":session,"job_id":job,
            "request":request,"running_firmware_observed":false,"hardware_qualified":false}),
            _parents: parents,
        })
    }

    /// Adds checked `artifact` and half-open flash-address `ranges` to the in-memory record before publication.
    ///
    /// Records 4 MiB as manufacturer/user-confirmed capacity, never measured capacity; does not validate or write here.
    ///
    /// # Errors
    /// Reject a repeated or late binding and return serialization failure before changing any in-memory fields.
    ///
    /// A repeat binding preserves the original ranges. See
    /// [`artifact_binding_precedes_any_publication`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/flash_intent.rs).
    pub(super) fn bind_artifact(
        &mut self,
        artifact: &ArtifactSummary,
        ranges: &[(u32, u32)],
    ) -> Result<(), String> {
        if self.publication != Publication::Open(None) || self.generation != 0 || self.record.get("artifact").is_some()
        {
            return Err("Flash artifact already bound or published".into());
        }
        let summary = to_value(artifact).map_err(|error| error.to_string())?;
        let verified_ranges = to_value(ranges).map_err(|error| error.to_string())?;
        let fields = self.record.as_object_mut().ok_or("Malformed journal intent")?;
        fields.extend([
            ("artifact".to_owned(), summary),
            ("verification_ranges".to_owned(), verified_ranges),
            (
                "verification_scope".to_owned(),
                json!("admitted_elf_payload_and_internal_gaps_at_verification_time"),
            ),
            ("capacity_bytes".to_owned(), json!(0x0040_0000_u64)),
            (
                "capacity_provenance".to_owned(),
                json!("manufacturer4_mb_user_confirmed"),
            ),
        ]);
        Ok(())
    }

    /// Publish one `phase` with its `outcome` and optional signed child `exit`.
    /// Return success only after sync, rename and identical readback.
    ///
    /// An interruption or completed reboot ends the journal. Earlier generations
    /// stay immutable. Failed publication can leave pending or committed evidence.
    ///
    /// # Errors
    /// Reject a closed or exhausted writer or inconsistent phase evidence.
    /// Invalid evidence, a failed write, rename or readback ends this writer without advancing its
    /// acknowledged generation or replacing its last record.
    ///
    /// An interruption closes the writer even when slots remain. See
    /// [`terminal_attempt_cannot_be_reopened`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/flash_intent.rs).
    pub(super) fn publish(
        &mut self,
        phase: &str,
        outcome: WriteOutcome,
        exit: Option<i32>,
    ) -> Result<(), String> {
        let Publication::Open(previous) = self.publication else {
            return Err("Flash journal closed".into());
        };
        if usize::from(self.generation) >= MAX_GENERATIONS {
            return Err("Flash journal generation bound reached".into());
        }
        self.publication = Publication::Unacknowledged;
        let stage: FlashPhase = from_value(json!(phase)).map_err(|error| error.to_string())?;
        validate_phase(stage, outcome, exit)?;
        if previous.is_some_and(|earlier| !progresses(earlier, stage, outcome)) {
            return Err("Flash publication would contradict an earlier phase".into());
        }
        let mut candidate = self.record.clone();
        let fields = candidate.as_object_mut().ok_or("Malformed journal intent")?;
        fields.extend([
            ("phase".to_owned(), json!(phase)),
            ("write_outcome".to_owned(), json!(outcome)),
            ("generation".to_owned(), json!(self.generation)),
            ("raw_exit".to_owned(), json!(exit.map(i32::cast_unsigned))),
            ("interpreted_exit".to_owned(), json!(exit)),
        ]);
        self.commit(&candidate)?;
        self.record = candidate;
        self.generation = self.generation.strict_add(1);
        self.publication = if matches!(stage, FlashPhase::Interrupted | FlashPhase::RebootCompleted) {
            Publication::Closed
        } else {
            Publication::Open(Some(stage))
        };
        Ok(())
    }

    /// Write `candidate` to a fresh pending file, then publish this generation
    /// and compare the exact file bytes before acknowledgment.
    ///
    /// # Errors
    /// Return encoding, bound, file creation, sync, rename or readback failure.
    ///
    /// A failed second rename leaves generation zero intact. See
    /// [`failed_rename_preserves_last_record_and_never_acknowledges_generation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/flash_intent.rs).
    fn commit(
        &self,
        candidate: &Value,
    ) -> Result<(), String> {
        let data = to_vec(candidate).map_err(|error| error.to_string())?;
        if data.len() > MAX_RECORD {
            return Err("Flash record byte bound".into());
        }
        let temporary = self.directory.join(format!("{}.pending", self.generation));
        let published = self.directory.join(format!("{}.json", self.generation));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .map_err(|error| error.to_string())?;
        file.write_all(&data)
            .and_then(|()| file.sync_all())
            .map_err(|error| error.to_string())?;
        drop(file);
        #[cfg(windows)]
        {
            use std::io::Error;
            use std::os::windows::ffi::OsStrExt as _;

            use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_WRITE_THROUGH, MoveFileExW};
            let from: Vec<u16> = temporary.as_os_str().encode_wide().chain(Some(0)).collect();
            let to: Vec<u16> = published.as_os_str().encode_wide().chain(Some(0)).collect();
            // SAFETY: both buffers are live NUL-terminated UTF-16 paths; flags request same-volume durable rename.
            if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_WRITE_THROUGH) } == 0_i32 {
                return Err(Error::last_os_error().to_string());
            }
        }
        #[cfg(not(windows))]
        {
            // A hard-link publication never overwrites an existing generation.
            fs::hard_link(&temporary, &published).map_err(|error| error.to_string())?;
            fs::remove_file(temporary).map_err(|error| error.to_string())?;
        }
        let observed = read_bounded(&read_file(&published)?, MAX_RECORD, "Flash record bound")?;
        if observed != data {
            return Err("Flash publication acknowledgment mismatch".into());
        }

        Ok(())
    }
}
/// Required identity subset after strict validation of the v1 request.
struct HistoricalRequest {
    /// Original selected artifact identity, not a currently retained lease.
    artifact: ArtifactId,
    /// Original selected device identity, not current-device authority.
    device: DeviceId,
    /// Original board-acknowledgment session, checked against the enclosing record.
    session: SessionId,
}
/// Returns historical identities from strict request-shaped `value`, accepting the frozen legacy Pico2 spelling
/// only as history.
///
/// Schema, options, IDs, hashes or acknowledgment mismatch reject the record without creating live
/// consent.
///
/// # Errors
/// Reject unrecognized fields, bad options and mismatched acknowledgments.
///
/// The legacy Pico 2 board token grants no current consent. See
/// [`legacy_and_current_journals_remain_read_only_history`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/flash_intent.rs).
fn historical_request(value: &Value) -> Result<HistoricalRequest, String> {
    /// Returns success only when JSON `value` is an object with exactly `names`; rejects missing and unknown fields.
    ///
    /// # Errors
    /// Reject missing, additional or non-object fields.
    ///
    /// Extra acknowledgment fields are rejected. See
    /// [`legacy_history_rejects_malformed_requests_and_unknown_versions`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/flash_intent.rs).
    fn fields(
        value: &Value,
        names: &[&str],
    ) -> Result<(), String> {
        let object = value.as_object().ok_or("Invalid historical request object")?;
        if object.len() != names.len() || names.iter().any(|name| !object.contains_key(*name)) {
            return Err("Invalid historical request fields".into());
        }
        Ok(())
    }
    fields(
        value,
        &[
            "artifact_id",
            "device_id",
            "editor_revision",
            "project_sha256",
            "config_sha256",
            "expected_options",
            "retry_of",
            "board_acknowledgement",
        ],
    )?;
    let acknowledgement = value
        .get("board_acknowledgement")
        .ok_or("Missing historical board acknowledgement")?;
    fields(
        acknowledgement,
        &["device_id", "session_id", "information_sha256", "board"],
    )?;
    if !matches!(
        acknowledgement.get("board").and_then(Value::as_str),
        Some("genuine_pico2" | "genuine_pico2_w")
    ) {
        return Err("Invalid historical board".into());
    }
    /// Decode the named object member as the supplied type, returning a bounded error on rejection.
    ///
    /// A malformed options object is rejected. See
    /// [`legacy_history_rejects_malformed_requests_and_unknown_versions`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/flash_intent.rs).
    macro_rules! field {
        ($object:expr, $name:literal, $ty:ty) => {{
            let encoded = $object.get($name).ok_or(concat!("Missing historical ", $name))?;
            from_value::<$ty>(encoded.clone()).map_err(|_invalid| concat!("Invalid historical ", $name))?
        }};
    }
    let artifact_id = field!(value, "artifact_id", ArtifactId);
    let device_id = field!(value, "device_id", DeviceId);
    let acknowledged_device = field!(acknowledgement, "device_id", DeviceId);
    let session_id = field!(acknowledgement, "session_id", SessionId);
    /// Return a bounded error for a malformed documentary field without reconstructing consent.
    ///
    /// An invalid retry ID fails history admission. See
    /// [`legacy_history_rejects_malformed_requests_and_unknown_versions`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/flash_intent.rs).
    macro_rules! check_field {
        ($object:expr, $name:literal, $ty:ty) => {{
            let _validated = field!($object, $name, $ty);
        }};
    }
    check_field!(value, "editor_revision", u64);
    check_field!(value, "project_sha256", Sha256);
    check_field!(value, "config_sha256", Sha256);
    check_field!(value, "retry_of", Option<JobId>);
    check_field!(acknowledgement, "information_sha256", Sha256);
    let options = field!(value, "expected_options", BuildOptions);
    let _validated = normalize(&options).map_err(|error| error.to_string())?;
    if acknowledged_device != device_id {
        return Err("Invalid historical device acknowledgement".into());
    }
    Ok(HistoricalRequest {
        artifact: artifact_id,
        device: device_id,
        session: session_id,
    })
}
/// Returns at most 16 historical attempts beneath `repo`, validating every published generation 0..7 and taking
/// the highest numeric generation.
///
/// Recognized pending files must be regular and bounded; their contents are ignored.
/// Missing root returns empty history; unknown/malformed/oversized records, links, identities or filesystem
/// failures fail the whole read instead of falling back to older success. Only explicit Verified remains verified on
/// recovery; other published outcomes become Unknown. No operation is resumed and running firmware/hardware remain
/// unobserved.
///
/// # Errors
/// Reject inaccessible, excessive or contradictory evidence across all attempts.
///
/// A corrupt earlier observation blocks a later success. See
/// [`invalid_older_history_record_is_not_hidden_by_latest`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/flash_intent.rs).
pub(super) fn history(repo: &Path) -> Result<FlashHistory, String> {
    let parent = root(repo);
    let mut result = Vec::new();
    // A dangling link is a present, invalid entry rather than an absent history.
    let present = match fs::symlink_metadata(&parent) {
        Ok(meta) if meta.is_dir() => true,
        Ok(_) => return Err("Invalid flash history root".to_owned()),
        Err(error) if error.kind() == ErrorKind::NotFound => false,
        Err(error) => return Err(error.to_string()),
    };
    if present {
        let _parents = ancestors(&[parent.join("sentinel")])?;
        for entry in fs::read_dir(&parent).map_err(|error| error.to_string())?.take(17) {
            if result.len() == 16 {
                return Err("Flash history bound".into());
            }
            let path = entry.map_err(|error| error.to_string())?.path();
            let job = JobId::new(
                path.file_name()
                    .and_then(|name| name.to_str())
                    .ok_or("Invalid attempt name")?,
            )
            .map_err(|error| error.to_string())?;
            result.push(attempt_history(&path, &job)?);
        }
    }
    let history = FlashHistory {
        schema_version: 1,
        attempts: BoundedVec::new(result).map_err(|error| error.to_string())?,
    };
    history.validate().map_err(|error| error.to_string())?;
    Ok(history)
}
/// Return the latest published observation of `job` inside `path`. Pending
/// contents never advance recovery, even when they form valid JSON.
///
/// # Errors
/// Return the first open or validation failure, even for an older generation.
///
/// A complete pending JSON document cannot supersede committed intent. See
/// [`pending_generation_never_upgrades_recovered_write_outcome`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/flash_intent.rs).
fn attempt_history(
    path: &Path,
    job: &JobId,
) -> Result<FlashAttemptSummary, String> {
    let _hold = ancestors(&[path.join("record")])?;
    let mut latest = None;
    let mut summary = unpublished(job.clone());
    let mut chain = Published::default();
    for (count, item) in fs::read_dir(path)
        .map_err(|error| error.to_string())?
        .take(MAX_ATTEMPT_FILES.strict_add(1))
        .enumerate()
    {
        if count == MAX_ATTEMPT_FILES {
            return Err("Flash member count bound".into());
        }
        let entry = item.map_err(|error| error.to_string())?;
        let (generation, published) = entry
            .file_name()
            .to_str()
            .and_then(record_name)
            .ok_or("Unknown flash member")?;
        // Avoid opening a known FIFO, device or directory before the held-file check.
        let member = entry.path();
        let initial = fs::symlink_metadata(&member).map_err(|error| error.to_string())?;
        if !initial.is_file() {
            return Err("Invalid flash member type or size".to_owned());
        }
        let file = read_file(&member)?;
        let metadata = file.metadata().map_err(|error| error.to_string())?;
        if !metadata.is_file()
            || metadata.len() > u64::try_from(MAX_RECORD).map_err(|_overflow| "Flash record bound")?
        {
            return Err("Invalid flash member type or size".into());
        }
        if published {
            let bytes = read_bounded(&file, MAX_RECORD, "Flash record bound")?;
            let record = chain.decode(&bytes, job, generation)?;
            if latest.is_none_or(|previous| previous < generation) {
                latest = Some(generation);
                summary = record;
            }
        }
    }
    summary.validate().map_err(|error| error.to_string())?;
    Ok(summary)
}

/// Returns empty historical evidence for `job`; it cannot authorize work or imply a write was performed.
///
/// A pending-only attempt has no recovered artifact identity. See
/// [`unpublished_and_pending_only_history_remain_unqualified`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/flash_intent.rs).
const fn unpublished(job: JobId) -> FlashAttemptSummary {
    FlashAttemptSummary {
        job_id: job,
        original_session: None,
        artifact_id: None,
        device_id: None,
        phase: FlashPhase::Unpublished,
        write_outcome: WriteOutcome::NotStarted,
        recovery_write_outcome: WriteOutcome::NotStarted,
        exit: None,
        historical_observation: true,
        automatic_resume: false,
        running_firmware_observed: FirmwareObservation::Unobserved,
        hardware_qualified: false,
    }
}
/// Identity shared by the committed generations of one job. Used during
/// read-only recovery and before any cleanup disposal.
#[derive(Default)]
pub(super) struct Published {
    /// The first decoded immutable request. Directory enumeration is unordered.
    request: Option<Value>,
    /// A sparse table preserves every visible phase and outcome in filename order.
    /// Directory order need not match publication order.
    observed: [Option<(FlashPhase, WriteOutcome)>; MAX_GENERATIONS],
}
impl Published {
    /// Return the historical observation for `bytes`, `job` and `generation`,
    /// preserving the first accepted request for subsequent checks.
    ///
    /// # Errors
    /// Reject malformed records, substituted requests, mismatched identities and reversed progress.
    ///
    /// Enumeration order cannot place a later generation after interruption. See
    /// [`terminal_generation_is_final_in_either_directory_order`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/flash_intent.rs).
    pub(super) fn decode(
        &mut self,
        bytes: &[u8],
        job: &JobId,
        generation: u8,
    ) -> Result<FlashAttemptSummary, String> {
        let value: Value = from_slice(bytes).map_err(|_syntax| "Invalid flash record")?;
        let summary = historical_record(&value, job, generation)?;
        let request = value.get("request").ok_or("Missing historical request")?;
        if self.request.as_ref().is_some_and(|first| first != request) {
            return Err("Historical request changed across generations".into());
        }
        let index = usize::from(generation);
        for (slot, entry) in self.observed.iter().copied().enumerate() {
            let Some((phase, outcome)) = entry else { continue };
            let coherent = match slot.cmp(&index) {
                Ordering::Less => progresses(phase, summary.phase, summary.write_outcome),
                Ordering::Greater => progresses(summary.phase, phase, outcome),
                Ordering::Equal => false,
            };
            if !coherent {
                return Err("Contradictory flash history generations".into());
            }
        }
        *self.observed.get_mut(index).ok_or("Invalid flash generation")? = Some((summary.phase, summary.write_outcome));
        if self.request.is_none() {
            self.request = Some(request.clone());
        }
        Ok(summary)
    }
}

/// Return both representations of the exit in `record`, or `None` for two
/// explicit nulls. Missing keys cannot stand in for absent observations.
///
/// # Errors
/// Reject one-sided observations, wrong types, overflow or mismatched exit bits.
///
/// One explicit null and one absent key are rejected. See
/// [`paired_exit_evidence_is_mandatory`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/flash_intent.rs).
fn exit_pair(record: &Value) -> Result<Option<RawExit>, String> {
    let raw = record.get("raw_exit").ok_or("Missing raw exit")?;
    let signed = record.get("interpreted_exit").ok_or("Missing interpreted exit")?;
    if raw.is_null() && signed.is_null() {
        return Ok(None);
    }
    let exit = RawExit {
        windows_u32: from_value(raw.clone()).map_err(|_invalid| "Invalid raw exit")?,
        interpreted_i32: from_value(signed.clone()).map_err(|_invalid| "Invalid interpreted exit")?,
    };
    exit.validate().map_err(|error| error.to_string())?;
    Ok(Some(exit))
}

/// Return whether a validated `next` phase with `outcome` can follow `previous`.
///
/// Missing records do not imply a failed operation. A later observation may
/// skip phases, but cannot undo a completed transfer, verification or reboot intent.
///
/// Reversed load and verification records fail in either directory order. See
/// [`journal_progress_survives_unordered_sparse_reads`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/flash_intent.rs).
const fn progresses(
    previous: FlashPhase,
    next: FlashPhase,
    outcome: WriteOutcome,
) -> bool {
    match previous {
        FlashPhase::Unpublished | FlashPhase::Interrupted | FlashPhase::RebootCompleted => false,
        FlashPhase::IntentArmed => true,
        FlashPhase::LoadCompleted => matches!(outcome, WriteOutcome::TransferredUnverified | WriteOutcome::Verified),
        FlashPhase::VerificationConfirmed => matches!(outcome, WriteOutcome::Verified),
        FlashPhase::RebootArmed => {
            matches!(outcome, WriteOutcome::Verified)
                && matches!(
                    next,
                    FlashPhase::RebootArmed | FlashPhase::RebootCompleted | FlashPhase::Interrupted
                )
        }
    }
}

/// Return success when `phase` can carry the recorded `outcome` and child `exit`.
///
/// The Windows writer retains the last exit on a failed launch. A confirmed transfer or
/// verification therefore still has an exit even if reboot fails. Only an attempted load
/// with unknown effects can have either form. An interrupted attempt is no longer active.
///
/// # Errors
/// Reject inconsistent phase, write status or exit evidence.
///
/// A failed reboot preserves the original verification result. See
/// [`interrupted_after_verification_preserves_exit_bits`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/flash_intent.rs).
fn validate_phase(
    phase: FlashPhase,
    outcome: WriteOutcome,
    exit: Option<i32>,
) -> Result<(), String> {
    let valid = match phase {
        FlashPhase::Unpublished => false,
        FlashPhase::IntentArmed => outcome == WriteOutcome::Unknown && exit.is_none(),
        FlashPhase::LoadCompleted => outcome == WriteOutcome::TransferredUnverified && exit == Some(0_i32),
        FlashPhase::VerificationConfirmed | FlashPhase::RebootArmed | FlashPhase::RebootCompleted => {
            outcome == WriteOutcome::Verified && exit == Some(0_i32)
        }
        FlashPhase::Interrupted => {
            match outcome {
                WriteOutcome::NotStarted => exit.is_none(),
                WriteOutcome::Unknown => true,
                WriteOutcome::InProgress => false,
                WriteOutcome::TransferredUnverified | WriteOutcome::Verified => exit.is_some(),
            }
        }
    };
    if !valid {
        return Err("Invalid flash phase evidence".into());
    }
    Ok(())
}

/// Decode published `value` bound to directory `job` and filename `generation`.
/// Return a read-only observation, never live consent or an artifact lease.
///
/// # Errors
/// Reject invalid identity, request, qualification, exit or phase evidence.
///
/// A record numbered zero cannot stand in for generation seven. See
/// [`history_generation_is_bound_to_filename`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/flash_intent.rs).
fn historical_record(
    value: &Value,
    job: &JobId,
    generation: u8,
) -> Result<FlashAttemptSummary, String> {
    if value.get("schema_version").and_then(Value::as_u64) != Some(1)
        || value.get("job_id").and_then(Value::as_str) != Some(job.as_str())
        || value.get("generation").and_then(Value::as_u64) != Some(u64::from(generation))
        || usize::from(generation) >= MAX_GENERATIONS
        || value.get("hardware_qualified").and_then(Value::as_bool) != Some(false)
        || value.get("running_firmware_observed").and_then(Value::as_bool) != Some(false)
    {
        return Err("Invalid flash history identity, qualification or generation".into());
    }
    let request = historical_request(value.get("request").ok_or("Missing historical request")?)?;
    let session: SessionId = from_value(value.get("session_id").ok_or("Missing history session")?.clone())
        .map_err(|_invalid| "Invalid history session")?;
    if session != request.session {
        return Err("Invalid historical session acknowledgement".into());
    }
    let mut summary = unpublished(job.clone());
    summary.original_session = Some(session);
    summary.artifact_id = Some(request.artifact);
    summary.device_id = Some(request.device);
    summary.phase = from_value(value.get("phase").ok_or("Missing history phase")?.clone())
        .map_err(|_invalid| "Invalid history phase")?;
    summary.write_outcome = from_value(value.get("write_outcome").ok_or("Missing history outcome")?.clone())
        .map_err(|_invalid| "Invalid history outcome")?;
    summary.exit = exit_pair(value)?;
    validate_phase(
        summary.phase,
        summary.write_outcome,
        summary.exit.map(|status| status.interpreted_i32),
    )?;
    summary.recovery_write_outcome = if summary.write_outcome == WriteOutcome::Verified {
        WriteOutcome::Verified
    } else {
        WriteOutcome::Unknown
    };
    summary.validate().map_err(|error| error.to_string())?;
    Ok(summary)
}
#[cfg(test)]
mod tests {
    //! Durable generation publication and bounded-history fixture checks without hardware operations.
    use std::env::temp_dir;
    use std::fs;
    use std::process::id;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[cfg(windows)]
    use dashboard_helper_protocol::AttemptId;
    use dashboard_helper_protocol::{BoardAcknowledgement, BoardContract};

    use super::{
        ArtifactId,
        BuildOptions,
        DeviceId,
        FlashRequest,
        JobId,
        Journal,
        SessionId,
        Sha256,
        WriteOutcome,
        create_exclusive,
        history,
    };
    #[cfg(windows)]
    use crate::fixture_checks::check;
    use crate::fixture_checks::{Checked as _, check_eq};
    #[test]
    /// Acknowledged generations recover coherently, with history capacity reclaimed only by explicit owned cleanup.
    ///
    /// # Errors
    /// Return the first unexpected fixture failure or violated recovery invariant.
    fn publication_is_coherent_and_retains_verified_history() -> Result<(), String> {
        let repo = temp_dir().join(format!(
            "studio-intent-{}-{}",
            id(),
            SystemTime::now().duration_since(UNIX_EPOCH).checked()?.as_nanos()
        ));
        create_exclusive(&repo).checked()?;
        let job = JobId::new("a".repeat(32)).checked()?;
        let session = SessionId::new("b".repeat(32)).checked()?;
        let device = DeviceId::new("c".repeat(32)).checked()?;
        let hash = Sha256::new("d".repeat(64)).checked()?;
        let request = FlashRequest {
            artifact_id: ArtifactId::new("e".repeat(64)).checked()?,
            device_id: device.clone(),
            editor_revision: 1,
            project_sha256: hash.clone(),
            config_sha256: hash.clone(),
            expected_options: BuildOptions::default(),
            retry_of: None,
            board_acknowledgement: BoardAcknowledgement {
                device_id: device,
                session_id: session.clone(),
                information_sha256: hash,
                board: BoardContract::GenuinePico2W,
            },
        };
        let mut journal = Journal::new(&repo, &job, &session, &request).checked()?;
        journal.publish("intent_armed", WriteOutcome::Unknown, None).checked()?;
        check_eq!(
            history(&repo)
                .checked()?
                .attempts
                .first()
                .checked()?
                .recovery_write_outcome,
            WriteOutcome::Unknown
        );
        journal
            .publish("verification_confirmed", WriteOutcome::Verified, Some(0_i32))
            .checked()?;
        check_eq!(
            history(&repo)
                .checked()?
                .attempts
                .first()
                .checked()?
                .recovery_write_outcome,
            WriteOutcome::Verified
        );
        drop(journal);
        #[cfg(windows)]
        {
            for number in 0_u8..15 {
                let other = JobId::new(format!("{number:032x}")).checked()?;
                drop(Journal::new(&repo, &other, &session, &request).checked()?);
            }
            let next = JobId::new("f".repeat(32)).checked()?;
            check!(Journal::new(&repo, &next, &session, &request).is_err());
            super::super::flash_cleanup::remove(&repo, &AttemptId::new(job.as_str()).checked()?).checked()?;
            drop(Journal::new(&repo, &next, &session, &request).checked()?);
            check_eq!(history(&repo).checked()?.attempts.len(), 16);
        }
        fs::remove_dir_all(repo).checked()?;
        Ok(())
    }
}

#[cfg(test)]
mod recovery_tests {
    //! Frozen legacy/current history, torn publication and conservative recovery regressions.
    use core::sync::atomic::{AtomicUsize, Ordering};
    use std::env::temp_dir;
    use std::fs;
    use std::process::id;
    use std::time::{SystemTime, UNIX_EPOCH};

    use dashboard_helper_protocol::{BoardAcknowledgement, BoardContract, decode};
    use serde_json::from_str;

    use super::{
        ArtifactId,
        BuildOptions,
        DeviceId,
        FirmwareObservation,
        FlashPhase,
        FlashRequest,
        JobId,
        Journal,
        MAX_RECORD,
        PathBuf,
        SessionId,
        Sha256,
        Value,
        WriteOutcome,
        create_exclusive,
        historical_record,
        history,
        json,
        root,
        to_vec,
    };
    use crate::fixture_checks::{Checked as _, check, check_eq};
    /// Frozen historical wire shape; never regenerate using the current Journal/FlashRequest.
    const LEGACY_JOURNAL: &str = include_str!("../../tests/fixtures/flash-journal-v1-pico2.json");
    /// Returns an isolated temporary repository and unpublished journal; caller drops the journal before cleanup.
    ///
    /// # Errors
    /// Return invalid fixture data, clock or filesystem errors.
    fn fixture() -> Result<(PathBuf, Journal), String> {
        /// Process-local suffix preventing collisions among concurrent same-timestamp fixtures.
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let repo = temp_dir().join(format!(
            "studio-journal-recovery-{}-{}-{}",
            id(),
            SystemTime::now().duration_since(UNIX_EPOCH).checked()?.as_nanos(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        create_exclusive(&repo).checked()?;
        let job = JobId::new("a".repeat(32)).checked()?;
        let session = SessionId::new("b".repeat(32)).checked()?;
        let device = DeviceId::new("c".repeat(32)).checked()?;
        let hash = Sha256::new("d".repeat(64)).checked()?;
        let request = FlashRequest {
            artifact_id: ArtifactId::new("e".repeat(64)).checked()?,
            device_id: device.clone(),
            editor_revision: 1,
            project_sha256: hash.clone(),
            config_sha256: hash.clone(),
            expected_options: BuildOptions::default(),
            retry_of: None,
            board_acknowledgement: BoardAcknowledgement {
                device_id: device,
                session_id: session.clone(),
                information_sha256: hash,
                board: BoardContract::GenuinePico2W,
            },
        };
        let journal = Journal::new(&repo, &job, &session, &request).checked()?;
        Ok((repo, journal))
    }
    /// Remove test-owned `repo` only under the private fixture prefix.
    ///
    /// # Errors
    /// Return an error on unexpected paths or failed cleanup.
    fn cleanup(repo: PathBuf) -> Result<(), String> {
        check!(repo.starts_with(temp_dir()));
        check!(
            repo.file_name()
                .checked()?
                .to_str()
                .checked()?
                .starts_with("studio-journal-recovery-")
        );
        fs::remove_dir_all(repo).checked()
    }
    /// Recognized file names do not qualify a directory as a pending observation.
    ///
    /// # Errors
    /// Return a fixture failure or the first malformed entry that was admitted.
    #[test]
    fn history_rejects_non_file_members() -> Result<(), String> {
        let (repo, journal) = fixture()?;
        create_exclusive(&journal.directory.join("0.pending")).checked()?;
        check_eq!(history(&repo), Err("Invalid flash member type or size".to_owned()));
        drop(journal);
        cleanup(repo)
    }

    /// Reject a dangling history symlink on Unix before interpreting absence.
    ///
    /// # Errors
    /// Return a fixture failure or an incorrectly empty report.
    #[cfg(unix)]
    #[test]
    fn dangling_history_root_is_not_missing() -> Result<(), String> {
        use std::os::unix::fs::symlink;
        let (repo, journal) = fixture()?;
        let directory = journal.directory.clone();
        drop(journal);
        fs::remove_dir(directory).checked()?;
        fs::remove_dir(root(&repo)).checked()?;
        check!(history(&repo).checked()?.attempts.is_empty());
        symlink(repo.join("absent"), root(&repo)).checked()?;
        check_eq!(history(&repo), Err("Invalid flash history root".to_owned()));
        cleanup(repo)
    }

    /// Recreate the current v1 wire record from the frozen legacy sample,
    /// changing only its job and board. Check every successful command phase.
    ///
    /// # Errors
    /// Return any byte mismatch, altered identity or inconsistent recovery.
    #[test]
    fn published_bytes_preserve_the_frozen_shape() -> Result<(), String> {
        let (repo, mut journal) = fixture()?;
        let mut expected: Value = from_str(LEGACY_JOURNAL).checked()?;
        *expected.get_mut("job_id").checked()? = json!("a".repeat(32));
        *expected.pointer_mut("/request/board_acknowledgement/board").checked()? = json!("genuine_pico2_w");
        for (generation, (phase, outcome, exit)) in (0_u8..).zip([
            ("intent_armed", WriteOutcome::Unknown, None),
            ("load_completed", WriteOutcome::TransferredUnverified, Some(0_i32)),
            ("verification_confirmed", WriteOutcome::Verified, Some(0_i32)),
            ("reboot_armed", WriteOutcome::Verified, Some(0_i32)),
            ("reboot_completed", WriteOutcome::Verified, Some(0_i32)),
        ]) {
            journal.publish(phase, outcome, exit)?;
            *expected.get_mut("generation").checked()? = json!(generation);
            *expected.get_mut("phase").checked()? = json!(phase);
            *expected.get_mut("write_outcome").checked()? = json!(outcome);
            *expected.get_mut("raw_exit").checked()? = json!(exit);
            *expected.get_mut("interpreted_exit").checked()? = json!(exit);
            check_eq!(
                fs::read(journal.directory.join(format!("{generation}.json"))).checked()?,
                to_vec(&expected).checked()?,
                "v1 publication {phase}"
            );
            let report = history(&repo)?;
            check_eq!(report.attempts.first().checked()?.write_outcome, outcome);
        }
        check!(journal.publish("interrupted", WriteOutcome::Unknown, None).is_err());
        drop(journal);
        cleanup(repo)
    }

    /// Compare a completed Windows command, absence of any exit and a failed reboot against every
    /// possible interruption outcome. A published attempt can never still be in progress.
    ///
    /// # Errors
    /// Return a fixture decoding failure or a mismatched recovery decision.
    #[test]
    fn interrupted_requires_compatible_exit_evidence() -> Result<(), String> {
        let job = JobId::new("f".repeat(32)).checked()?;
        let mut record: Value = from_str(LEGACY_JOURNAL).checked()?;
        *record.get_mut("phase").checked()? = json!("interrupted");
        for (outcome, without_exit, with_exit) in [
            (WriteOutcome::Verified, false, true),
            (WriteOutcome::TransferredUnverified, false, true),
            (WriteOutcome::InProgress, false, false),
            (WriteOutcome::NotStarted, true, false),
            (WriteOutcome::Unknown, true, true),
        ] {
            *record.get_mut("write_outcome").checked()? = json!(outcome);
            for status in [None, Some(0_i32), Some(i32::MIN)] {
                *record.get_mut("raw_exit").checked()? = json!(status.map(i32::cast_unsigned));
                *record.get_mut("interpreted_exit").checked()? = json!(status);
                check_eq!(
                    historical_record(&record, &job, 0).is_ok(),
                    if status.is_some() { with_exit } else { without_exit },
                    "outcome {outcome:?}, exit {status:?}"
                );
            }
        }
        Ok(())
    }

    /// Missing generations are compatible with sparse legacy history, but existing
    /// rows cannot reverse a proven load or verification regardless of directory order.
    ///
    /// # Errors
    /// Return a malformed fixture or unexpected ordering decision.
    #[test]
    fn journal_progress_survives_unordered_sparse_reads() -> Result<(), String> {
        use super::Published;
        let job = JobId::new("f".repeat(32)).checked()?;
        let mut record: Value = from_str(LEGACY_JOURNAL).checked()?;
        for (first, prior, next, outcome, exit, allowed) in [
            (
                "verification_confirmed",
                WriteOutcome::Verified,
                "load_completed",
                WriteOutcome::TransferredUnverified,
                Some(0_i32),
                false,
            ),
            (
                "load_completed",
                WriteOutcome::TransferredUnverified,
                "intent_armed",
                WriteOutcome::Unknown,
                None,
                false,
            ),
            (
                "load_completed",
                WriteOutcome::TransferredUnverified,
                "interrupted",
                WriteOutcome::Unknown,
                None,
                false,
            ),
            (
                "reboot_armed",
                WriteOutcome::Verified,
                "verification_confirmed",
                WriteOutcome::Verified,
                Some(0_i32),
                false,
            ),
            (
                "verification_confirmed",
                WriteOutcome::Verified,
                "interrupted",
                WriteOutcome::TransferredUnverified,
                Some(0_i32),
                false,
            ),
            (
                "load_completed",
                WriteOutcome::TransferredUnverified,
                "interrupted",
                WriteOutcome::Verified,
                Some(0_i32),
                true,
            ),
            (
                "reboot_armed",
                WriteOutcome::Verified,
                "interrupted",
                WriteOutcome::Verified,
                Some(-1_i32),
                true,
            ),
            (
                "verification_confirmed",
                WriteOutcome::Verified,
                "reboot_completed",
                WriteOutcome::Verified,
                Some(0_i32),
                true,
            ),
        ] {
            *record.get_mut("phase").checked()? = json!(first);
            *record.get_mut("generation").checked()? = json!(1_u8);
            *record.get_mut("write_outcome").checked()? = json!(prior);
            *record.get_mut("raw_exit").checked()? = json!(0_u32);
            *record.get_mut("interpreted_exit").checked()? = json!(0_i32);
            let earlier = to_vec(&record).checked()?;
            *record.get_mut("phase").checked()? = json!(next);
            *record.get_mut("generation").checked()? = json!(7_u8);
            *record.get_mut("write_outcome").checked()? = json!(outcome);
            *record.get_mut("raw_exit").checked()? = json!(exit.map(i32::cast_unsigned));
            *record.get_mut("interpreted_exit").checked()? = json!(exit);
            let later = to_vec(&record).checked()?;
            for ((left, start), (right, end)) in
                [((&earlier, 1_u8), (&later, 7_u8)), ((&later, 7_u8), (&earlier, 1_u8))]
            {
                let mut observed = Published::default();
                check!(observed.decode(left, &job, start).is_ok(), "first observed {start}");
                check_eq!(
                    observed.decode(right, &job, end).is_ok(),
                    allowed,
                    "{first} to {next}, {outcome:?}, starting at {start}"
                );
            }
        }
        Ok(())
    }

    /// A rejected publication must leave the acknowledged verification available.
    ///
    /// # Errors
    /// Return a filesystem failure, admission of an earlier phase or change to the recognized attempt.
    #[test]
    fn writer_refuses_to_reverse_verification() -> Result<(), String> {
        let (repo, mut journal) = fixture()?;
        journal.publish("verification_confirmed", WriteOutcome::Verified, Some(0_i32))?;
        let rejected = journal.publish("load_completed", WriteOutcome::TransferredUnverified, Some(0_i32));
        drop(journal);
        let recovered = history(&repo);
        cleanup(repo)?;
        check!(rejected.is_err(), "load cannot follow verification");
        check_eq!(
            recovered?.attempts.first().checked()?.recovery_write_outcome,
            WriteOutcome::Verified
        );
        Ok(())
    }

    /// Recover every nonempty subset of the original five successful publication phases in
    /// reverse directory order. A gap must not require synthetic evidence or grant live authority.
    ///
    /// # Errors
    /// Return missing records, changed exit interpretation or rejected sparse legacy evidence.
    #[test]
    fn legacy_success_subsets_remain_readable() -> Result<(), String> {
        use super::Published;
        let job = JobId::new("f".repeat(32)).checked()?;
        let mut record: Value = from_str(LEGACY_JOURNAL).checked()?;
        for mask in 1_u8..32 {
            let mut observed = Published::default();
            for (bit, generation, phase, outcome, exit) in [
                (16_u8, 4_u8, "reboot_completed", WriteOutcome::Verified, Some(0_i32)),
                (8, 3, "reboot_armed", WriteOutcome::Verified, Some(0_i32)),
                (4, 2, "verification_confirmed", WriteOutcome::Verified, Some(0_i32)),
                (2, 1, "load_completed", WriteOutcome::TransferredUnverified, Some(0_i32)),
                (1, 0, "intent_armed", WriteOutcome::Unknown, None),
            ] {
                if mask & bit == 0 {
                    continue;
                }
                *record.get_mut("generation").checked()? = json!(generation);
                *record.get_mut("phase").checked()? = json!(phase);
                *record.get_mut("write_outcome").checked()? = json!(outcome);
                *record.get_mut("raw_exit").checked()? = json!(exit);
                *record.get_mut("interpreted_exit").checked()? = json!(exit);
                let recovered = observed.decode(&to_vec(&record).checked()?, &job, generation)?;
                check_eq!(recovered.write_outcome, outcome, "mask {mask} phase {phase}");
                check_eq!(recovered.exit.map(|status| status.interpreted_i32), exit);
                check!(!recovered.automatic_resume && recovered.historical_observation);
            }
        }
        Ok(())
    }

    /// An interrupted row without exit evidence must not upgrade a real intent to verified.
    /// Both recovery and cleanup preflight refuse the same contradictory folder before removal.
    ///
    /// # Errors
    /// Return an unexpected disposition or change to an owned fixture file.
    #[cfg(windows)]
    #[test]
    fn contradictory_attempt_cannot_be_recovered_or_removed() -> Result<(), String> {
        use dashboard_helper_protocol::AttemptId;

        use super::super::flash_cleanup::remove;
        let (repo, mut journal) = fixture()?;
        journal.publish("intent_armed", WriteOutcome::Unknown, None)?;
        let directory = journal.directory.clone();
        let mut forged = journal.record.clone();
        drop(journal);
        *forged.get_mut("phase").checked()? = json!("interrupted");
        *forged.get_mut("generation").checked()? = json!(1_u8);
        *forged.get_mut("write_outcome").checked()? = json!(WriteOutcome::Verified);
        let original = fs::read(directory.join("0.json")).checked()?;
        let bytes = to_vec(&forged).checked()?;
        fs::write(directory.join("1.json"), &bytes).checked()?;
        let recovered = history(&repo);
        let removed = remove(&repo, &AttemptId::new("a".repeat(32)).checked()?);
        let earlier = fs::read(directory.join("0.json"));
        let later = fs::read(directory.join("1.json"));
        cleanup(repo)?;
        check!(recovered.is_err() && removed.is_err());
        check_eq!(earlier.checked()?, original);
        check_eq!(later.checked()?, bytes);
        Ok(())
    }

    /// The signed exit and unsigned Windows status preserve the same high bit.
    /// A failed reboot does not erase the earlier verification outcome.
    ///
    /// # Errors
    /// Return mismatched exit bits or a recovered write outcome change.
    #[test]
    fn interrupted_after_verification_preserves_exit_bits() -> Result<(), String> {
        let (repo, mut journal) = fixture()?;
        journal.publish("verification_confirmed", WriteOutcome::Verified, Some(0_i32))?;
        journal.publish("interrupted", WriteOutcome::Verified, Some(i32::MIN))?;
        let report = history(&repo)?;
        let attempt = report.attempts.first().checked()?;
        let exit = attempt.exit.checked()?;
        check_eq!(exit.windows_u32, 0x8000_0000_u32);
        check_eq!(exit.interpreted_i32, i32::MIN);
        check_eq!(attempt.recovery_write_outcome, WriteOutcome::Verified);
        drop(journal);
        cleanup(repo)
    }

    /// A completed or interrupted generation is final regardless of entry order.
    ///
    /// # Errors
    /// Return fixture decoding errors or acceptance of a later generation.
    #[test]
    fn terminal_generation_is_final_in_either_directory_order() -> Result<(), String> {
        use super::Published;
        let mut record: Value = from_str(LEGACY_JOURNAL).checked()?;
        let job = JobId::new("f".repeat(32)).checked()?;
        *record.get_mut("phase").checked()? = json!("interrupted");
        let first = to_vec(&record).checked()?;
        *record.get_mut("generation").checked()? = json!(1_u8);
        let second = to_vec(&record).checked()?;
        for ((earlier, start), (later, end)) in [((&first, 0_u8), (&second, 1_u8)), ((&second, 1_u8), (&first, 0_u8))] {
            let mut observed = Published::default();
            check_eq!(observed.decode(earlier, &job, start)?.phase, FlashPhase::Interrupted);
            check!(observed.decode(later, &job, end).is_err());
        }
        Ok(())
    }

    /// A second binding cannot change the image or admitted verification ranges.
    ///
    /// # Errors
    /// Return fixture creation failure, identity mismatch or unexpected rebinding.
    #[test]
    fn artifact_binding_precedes_any_publication() -> Result<(), String> {
        use super::{ArtifactSummary, normalize};
        let (repo, mut journal) = fixture()?;
        let request: FlashRequest =
            serde_json::from_value(journal.record.get("request").checked()?.clone()).checked()?;
        let hash = Sha256::new("1".repeat(64)).checked()?;
        let summary = ArtifactSummary {
            artifact_id: request.artifact_id,
            session_id: request.board_acknowledgement.session_id,
            editor_revision: request.editor_revision,
            project_sha256: request.project_sha256,
            config_sha256: request.config_sha256,
            startup_profile_sha256: hash.clone(),
            startup_asset_sha256: hash.clone(),
            source_sha256: hash.clone(),
            elf_sha256: hash.clone(),
            uf2_sha256: hash.clone(),
            converter_sha256: hash,
            options: normalize(&request.expected_options).checked()?,
            uf2_bytes: 512,
            hardware_qualified: false,
            flash_ready: false,
        };
        journal.bind_artifact(&summary, &[(0x1000_0000, 0x1000_0100)])?;
        let initial = journal.record.clone();
        check!(journal.bind_artifact(&summary, &[]).is_err());
        check_eq!(journal.record, initial);
        journal.publish("intent_armed", WriteOutcome::Unknown, None)?;
        check!(journal.bind_artifact(&summary, &[]).is_err());
        let published: Value =
            serde_json::from_slice(&fs::read(journal.directory.join("0.json")).checked()?).checked()?;
        check_eq!(published.get("artifact"), Some(&json!(summary)));
        check_eq!(
            published.get("verification_ranges"),
            Some(&json!([[0x1000_0000_u32, 0x1000_0100_u32]]))
        );
        check_eq!(
            published.get("capacity_bytes").and_then(Value::as_u64),
            Some(0x0040_0000)
        );
        check_eq!(
            published.get("capacity_provenance").and_then(Value::as_str),
            Some("manufacturer4_mb_user_confirmed")
        );
        check_eq!(
            published.get("verification_scope").and_then(Value::as_str),
            Some("admitted_elf_payload_and_internal_gaps_at_verification_time")
        );
        drop(journal);
        cleanup(repo)
    }

    #[test]
    /// Both exit fields must exist and be null together or share every bit.
    ///
    /// # Errors
    /// Return any incorrect exit admission, type or signed-bit decision.
    fn paired_exit_evidence_is_mandatory() -> Result<(), String> {
        let original: Value = from_str(LEGACY_JOURNAL).checked()?;
        let job = JobId::new("f".repeat(32)).checked()?;
        let cases = [
            None,
            Some(Value::Null),
            Some(json!(0_i32)),
            Some(json!(-1_i32)),
            Some(json!(u32::MAX)),
            Some(json!("0")),
            Some(json!(false)),
            Some(json!(u64::MAX)),
        ];
        for raw in &cases {
            for signed in &cases {
                let mut record = original.clone();
                *record.get_mut("phase").checked()? = json!("interrupted");
                for (key, field) in [("raw_exit", raw), ("interpreted_exit", signed)] {
                    if let Some(value) = field.as_ref() {
                        record.get_mut(key).checked()?.clone_from(value);
                    } else {
                        check!(record.as_object_mut().checked()?.remove(key).is_some());
                    }
                }
                let allowed = (raw == &Some(Value::Null) && signed == &Some(Value::Null))
                    || (raw == &Some(json!(0_i32)) && signed == &Some(json!(0_i32)))
                    || (raw == &Some(json!(u32::MAX)) && signed == &Some(json!(-1_i32)));
                check_eq!(
                    historical_record(&record, &job, 0).is_ok(),
                    allowed,
                    "raw={raw:?} signed={signed:?}"
                );
            }
        }
        Ok(())
    }

    #[test]
    /// Neither a completed reboot nor an interrupted attempt can publish again.
    ///
    /// # Errors
    /// Return a failure if either terminal phase permits a further write.
    fn terminal_attempt_cannot_be_reopened() -> Result<(), String> {
        for phase in ["interrupted", "reboot_completed"] {
            let (repo, mut journal) = fixture()?;
            journal.publish(phase, WriteOutcome::Verified, Some(0_i32))?;
            let result = journal.publish("interrupted", WriteOutcome::Unknown, None);
            let generation = journal.generation;
            drop(journal);
            cleanup(repo)?;
            check!(result.is_err(), "terminal phase {phase}");
            check_eq!(generation, 1);
        }
        Ok(())
    }

    #[test]
    /// A failed create cannot be retried after the conflicting pending file goes away.
    ///
    /// # Errors
    /// Return an error if failed publication can change the acknowledged state.
    fn publication_failure_consumes_the_writer() -> Result<(), String> {
        let (repo, mut journal) = fixture()?;
        journal.publish("intent_armed", WriteOutcome::Unknown, None)?;
        let acknowledged = journal.record.clone();
        let pending = journal.directory.join("1.pending");
        fs::write(&pending, b"partial").checked()?;
        check!(
            journal
                .publish("verification_confirmed", WriteOutcome::Verified, Some(0_i32))
                .is_err()
        );
        fs::remove_file(pending).checked()?;
        let result = journal.publish("interrupted", WriteOutcome::Unknown, None);
        let last = journal.record.clone();
        drop(journal);
        cleanup(repo)?;
        check!(result.is_err(), "failed writer reopened");
        check_eq!(last, acknowledged, "unpublished edits cannot replace the last receipt");
        Ok(())
    }

    #[test]
    /// A contradictory phase must never promote an armed intent to a verified write.
    ///
    /// # Errors
    /// Return a failure if an armed intent can claim verified bytes.
    fn armed_intent_rejects_a_verified_outcome() -> Result<(), String> {
        let mut record: Value = from_str(LEGACY_JOURNAL).checked()?;
        let job = JobId::new("f".repeat(32)).checked()?;
        *record.get_mut("write_outcome").checked()? = json!("verified");
        check!(historical_record(&record, &job, 0).is_err());
        Ok(())
    }
    #[test]
    /// Frozen legacy consent remains readable historical evidence but cannot deserialize as a current flash request.
    ///
    /// # Errors
    /// Return the first unexpected fixture failure or violated recovery invariant.
    fn legacy_and_current_journals_remain_read_only_history() -> Result<(), String> {
        let (repo, mut journal) = fixture()?;
        journal
            .publish("verification_confirmed", WriteOutcome::Verified, Some(0_i32))
            .checked()?;
        let legacy: Value = from_str(LEGACY_JOURNAL).checked()?;
        let legacy_job = "f".repeat(32);
        let directory = root(&repo).join(&legacy_job);
        create_exclusive(&directory).checked()?;
        fs::write(directory.join("0.json"), LEGACY_JOURNAL).checked()?;
        check!(decode::<FlashRequest>(&to_vec(legacy.get("request").checked()?).checked()?).is_err());
        let recovered = history(&repo).checked()?;
        check_eq!(recovered.attempts.len(), 2);
        for attempt in recovered.attempts.iter() {
            check!(!attempt.automatic_resume);
            check!(!attempt.hardware_qualified);
            check_eq!(
                attempt.running_firmware_observed,
                FirmwareObservation::Unobserved,
                "a historical record cannot prove execution"
            );
            check!(attempt.historical_observation);
            check_eq!(attempt.device_id.as_ref().checked()?.as_str(), "c".repeat(32));
            let expected = if attempt.job_id.as_str() == legacy_job {
                WriteOutcome::Unknown
            } else {
                WriteOutcome::Verified
            };
            check_eq!(attempt.recovery_write_outcome, expected);
        }
        drop(journal);
        cleanup(repo)?;
        Ok(())
    }
    #[test]
    /// Unknown versions, malformed options/identity and extra fields reject historical request admission.
    ///
    /// # Errors
    /// Return the first unexpected fixture failure or violated recovery invariant.
    fn legacy_history_rejects_malformed_requests_and_unknown_versions() -> Result<(), String> {
        let (repo, mut journal) = fixture()?;
        journal.publish("intent_armed", WriteOutcome::Unknown, None).checked()?;
        let path = journal.directory.join("0.json");
        let mut legacy: Value = from_str(LEGACY_JOURNAL).checked()?;
        *legacy.pointer_mut("/job_id").checked()? = json!("a".repeat(32));
        fs::write(&path, to_vec(&legacy).checked()?).checked()?;
        check!(history(&repo).is_ok());
        for change in 0_u8..10 {
            let mut bad = legacy.clone();
            match change {
                0 => *bad.pointer_mut("/schema_version").checked()? = json!(2_u8),
                1 => *bad.pointer_mut("/request/board_acknowledgement/device_id").checked()? = json!("e".repeat(32)),
                2 => *bad.pointer_mut("/request/board_acknowledgement/board").checked()? = json!("unknown"),
                3 => {
                    check!(
                        bad.pointer_mut("/request")
                            .checked()?
                            .as_object_mut()
                            .checked()?
                            .insert("extra".to_owned(), json!(true))
                            .is_none()
                    );
                }
                4 => *bad.pointer_mut("/request/expected_options").checked()? = json!({}),
                5 => *bad.pointer_mut("/request/project_sha256").checked()? = json!("invalid"),
                6 => {
                    check!(
                        bad.pointer_mut("/request/board_acknowledgement")
                            .checked()?
                            .as_object_mut()
                            .checked()?
                            .insert("extra".to_owned(), json!(true))
                            .is_none()
                    );
                }
                7 => *bad.pointer_mut("/request/editor_revision").checked()? = json!(-1_i32),
                8 => *bad.pointer_mut("/request/board_acknowledgement/session_id").checked()? = json!("f".repeat(32)),
                _ => *bad.pointer_mut("/request/retry_of").checked()? = json!("invalid"),
            }
            fs::write(&path, to_vec(&bad).checked()?).checked()?;
            check!(history(&repo).is_err(), "case {change}");
        }
        drop(journal);
        cleanup(repo)?;
        Ok(())
    }
    #[test]
    /// Torn or complete pending bytes cannot upgrade recovered outcome until the generation is actually renamed.
    ///
    /// # Errors
    /// Return the first unexpected fixture failure or violated recovery invariant.
    fn pending_generation_never_upgrades_recovered_write_outcome() -> Result<(), String> {
        let (repo, mut journal) = fixture()?;
        journal.publish("intent_armed", WriteOutcome::Unknown, None).checked()?;
        let published = fs::read(journal.directory.join("0.json")).checked()?;
        let mut verified = journal.record.clone();
        *verified.pointer_mut("/phase").checked()? = json!("verification_confirmed");
        *verified.pointer_mut("/write_outcome").checked()? = json!(WriteOutcome::Verified);
        *verified.pointer_mut("/generation").checked()? = json!(1_u8);
        *verified.pointer_mut("/raw_exit").checked()? = json!(0_u8);
        *verified.pointer_mut("/interpreted_exit").checked()? = json!(0_u8);
        let complete = to_vec(&verified).checked()?;
        // Simulate a torn subsequent write, then a complete but unrenamed write.
        for pending in [b"{\"phase\":".as_slice(), complete.as_slice()] {
            fs::write(journal.directory.join("1.pending"), pending).checked()?;
            let recovered = history(&repo).checked()?;
            check_eq!(
                recovered.attempts.first().checked()?.recovery_write_outcome,
                WriteOutcome::Unknown
            );
            check!(!recovered.attempts.first().checked()?.automatic_resume);
            check_eq!(
                recovered.attempts.first().checked()?.running_firmware_observed,
                FirmwareObservation::Unobserved,
                "recovery cannot certify execution"
            );
            check!(!recovered.attempts.first().checked()?.hardware_qualified);
            check!(
                journal
                    .publish("verification_confirmed", WriteOutcome::Verified, Some(0_i32))
                    .is_err()
            );
            check_eq!(journal.generation, 1);
            check_eq!(fs::read(journal.directory.join("0.json")).checked()?, published);
            check!(!journal.directory.join("1.json").exists());
        }
        drop(journal);
        check_eq!(
            history(&repo)
                .checked()?
                .attempts
                .first()
                .checked()?
                .recovery_write_outcome,
            WriteOutcome::Unknown
        );
        // Prove the completed candidate is admissible once actually published.
        // Otherwise malformed pending data could hide an accidental early read.
        fs::rename(
            root(&repo).join("a".repeat(32)).join("1.pending"),
            root(&repo).join("a".repeat(32)).join("1.json"),
        )
        .checked()?;
        check_eq!(
            history(&repo)
                .checked()?
                .attempts
                .first()
                .checked()?
                .recovery_write_outcome,
            WriteOutcome::Verified
        );
        cleanup(repo)?;
        Ok(())
    }
    #[test]
    /// A corrupt newer published record fails history instead of silently retaining an older verified result.
    ///
    /// # Errors
    /// Return the first unexpected fixture failure or violated recovery invariant.
    fn corrupt_published_generation_fails_history_instead_of_falling_back_to_verified() -> Result<(), String> {
        let (repo, mut journal) = fixture()?;
        journal
            .publish("verification_confirmed", WriteOutcome::Verified, Some(0_i32))
            .checked()?;
        fs::write(journal.directory.join("1.json"), b"{").checked()?;
        check!(history(&repo).is_err());
        fs::write(journal.directory.join("1.json"), vec![b' '; MAX_RECORD + 1]).checked()?;
        check!(history(&repo).is_err());
        drop(journal);
        cleanup(repo)?;
        Ok(())
    }
    #[test]
    /// Foreign members cannot hide behind an older verified record; recognized pending bytes remain non-authoritative.
    ///
    /// # Errors
    /// Return the first unexpected fixture failure or violated recovery invariant.
    fn unknown_history_members_never_fall_back_to_verified() -> Result<(), String> {
        let (repo, mut journal) = fixture()?;
        journal
            .publish("verification_confirmed", WriteOutcome::Verified, Some(0_i32))
            .checked()?;
        check_eq!(
            history(&repo)
                .checked()?
                .attempts
                .first()
                .checked()?
                .recovery_write_outcome,
            WriteOutcome::Verified
        );
        for name in ["8.json", "8.pending", "notes.txt", "00.json", "1.JSON"] {
            let path = journal.directory.join(name);
            fs::write(&path, b"{}").checked()?;
            check!(history(&repo).is_err(), "unknown member {name} was ignored");
            fs::remove_file(path).checked()?;
        }
        let pending = journal.directory.join("1.pending");
        create_exclusive(&pending).checked()?;
        check!(history(&repo).is_err(), "pending directory was ignored");
        fs::remove_dir(&pending).checked()?;
        fs::write(&pending, vec![b'x'; MAX_RECORD + 1]).checked()?;
        check!(history(&repo).is_err(), "oversized pending member was ignored");
        fs::write(&pending, b"{partial").checked()?;
        check_eq!(
            history(&repo)
                .checked()?
                .attempts
                .first()
                .checked()?
                .recovery_write_outcome,
            WriteOutcome::Verified
        );
        drop(journal);
        cleanup(repo)?;
        Ok(())
    }
    #[test]
    /// Every published generation retains valid schema/identity even when a newer verified record exists.
    ///
    /// # Errors
    /// Return the first unexpected fixture failure or violated recovery invariant.
    fn invalid_older_history_record_is_not_hidden_by_latest() -> Result<(), String> {
        let (repo, mut journal) = fixture()?;
        journal.publish("intent_armed", WriteOutcome::Unknown, None).checked()?;
        let first = journal.record.clone();
        journal
            .publish("verification_confirmed", WriteOutcome::Verified, Some(0_i32))
            .checked()?;
        check!(history(&repo).is_ok());
        for change in 0_u8..3 {
            let mut bad = first.clone();
            match change {
                0 => *bad.pointer_mut("/schema_version").checked()? = json!(2_u8),
                1 => *bad.pointer_mut("/job_id").checked()? = json!("f".repeat(32)),
                _ => *bad.pointer_mut("/request/board_acknowledgement/session_id").checked()? = json!("c".repeat(32)),
            }
            fs::write(journal.directory.join("0.json"), to_vec(&bad).checked()?).checked()?;
            check!(history(&repo).is_err(), "invalid earlier record {change} was hidden");
        }
        drop(journal);
        cleanup(repo)?;
        Ok(())
    }
    #[test]
    /// Published generation numbers must match their filename; numeric ordering admits the complete eight-record bound.
    ///
    /// # Errors
    /// Return the first unexpected fixture failure or violated recovery invariant.
    fn history_generation_is_bound_to_filename() -> Result<(), String> {
        let (repo, mut journal) = fixture()?;
        for generation in 0_u8..8 {
            if generation == 7 {
                journal
                    .publish("verification_confirmed", WriteOutcome::Verified, Some(0_i32))
                    .checked()?;
            } else {
                journal.publish("intent_armed", WriteOutcome::Unknown, None).checked()?;
            }
        }
        check_eq!(
            history(&repo)
                .checked()?
                .attempts
                .first()
                .checked()?
                .recovery_write_outcome,
            WriteOutcome::Verified
        );
        let valid = journal.record.clone();
        for generation in [Value::Null, json!(0_u8), json!(8_u8), json!("7")] {
            let mut bad = valid.clone();
            *bad.pointer_mut("/generation").checked()? = generation;
            fs::write(journal.directory.join("7.json"), to_vec(&bad).checked()?).checked()?;
            check!(history(&repo).is_err(), "mismatched generation was admitted");
        }
        drop(journal);
        cleanup(repo)?;
        Ok(())
    }
    #[test]
    /// Empty and pending-only attempts stay unpublished and never create live consent or verified evidence.
    ///
    /// # Errors
    /// Return the first unexpected fixture failure or violated recovery invariant.
    fn unpublished_and_pending_only_history_remain_unqualified() -> Result<(), String> {
        let (repo, journal) = fixture()?;
        for pending in [false, true] {
            if pending {
                fs::write(journal.directory.join("0.pending"), b"{partial").checked()?;
            }
            let result = history(&repo).checked()?;
            let summary = result.attempts.first().checked()?;
            check_eq!(summary.phase, FlashPhase::Unpublished);
            check_eq!(summary.recovery_write_outcome, WriteOutcome::NotStarted);
            check!(
                !summary.automatic_resume
                    && summary.running_firmware_observed == FirmwareObservation::Unobserved
                    && !summary.hardware_qualified
            );
            check!(summary.original_session.is_none() && summary.artifact_id.is_none() && summary.device_id.is_none());
        }
        drop(journal);
        cleanup(repo)?;
        Ok(())
    }
    #[test]
    /// Rename failure retains prior bytes and next generation number while exposing the leftover pending record.
    ///
    /// # Errors
    /// Return the first unexpected fixture failure or violated recovery invariant.
    fn failed_rename_preserves_last_record_and_never_acknowledges_generation() -> Result<(), String> {
        let (repo, mut journal) = fixture()?;
        journal.publish("intent_armed", WriteOutcome::Unknown, None).checked()?;
        let first = fs::read(journal.directory.join("0.json")).checked()?;
        create_exclusive(&journal.directory.join("1.json")).checked()?;
        check!(
            journal
                .publish("verification_confirmed", WriteOutcome::Verified, Some(0_i32))
                .is_err()
        );
        check_eq!(journal.generation, 1);
        check_eq!(fs::read(journal.directory.join("0.json")).checked()?, first);
        check!(journal.directory.join("1.pending").is_file());
        check!(history(&repo).is_err());
        drop(journal);
        cleanup(repo)?;
        Ok(())
    }
}
