//! Fixed native flash adapter. No browser-provided paths, tools, switches or shell.
use std::path::Path;

use dashboard_helper_protocol::{
    DeviceInspection,
    DeviceStatus,
    DeviceSummary,
    Error,
    FirmwareStage,
    FlashRequest,
    JobId,
    RawExit,
    SessionId,
    StageState,
    Wire as _,
    WriteOutcome,
    normalize,
    serial_supported,
};

use super::artifacts::{Artifact, ArtifactLease};
use super::device_inspection::{information_digest, inspect};
use super::flash_intent::Journal;
use super::process::{ProcessContext, cancelled};
use crate::flash_output::{Command, complete};
/// Returns success only when explicit `request` matches `session`, immutable `artifact`, selected `device` and complete
/// `inspection`, including normalized options and board-acknowledgment identity.
///
/// # Errors
/// Schema/state mismatches reject
/// admission. A reported estimate above 4 MiB contradicts the board contract; absent/smaller estimates do not measure
/// capacity. This pure gate does not verify native leases, repeat device inspection or dispatch any command.
///
/// A 4 MiB estimate fits while a single excess byte fails. See
/// [`admission_binds_complete_project_session_options_and_inspection`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/flash.rs).
pub(super) fn admit(
    request: &FlashRequest,
    session: &SessionId,
    artifact: &Artifact,
    device: &DeviceSummary,
    inspection: &DeviceInspection,
) -> Result<(), Error> {
    request.validate()?;
    if artifact.summary.session_id != *session
        || artifact.summary.artifact_id != request.artifact_id
        || artifact.summary.project_sha256 != request.project_sha256
        || artifact.summary.config_sha256 != request.config_sha256
        || artifact.summary.editor_revision != request.editor_revision
        || artifact.summary.options != normalize(&request.expected_options)?
        || device.device_id != request.device_id
        || device.status != DeviceStatus::DescriptorOnly
        || inspection.device_id != device.device_id
        || inspection.descriptor_sha256 != device.descriptor_sha256
        || inspection.session_id != *session
        || !inspection.complete
        || request.board_acknowledgement.session_id != *session
        || inspection.information_sha256.as_ref() != Some(&request.board_acknowledgement.information_sha256)
        || inspection
            .facts
            .as_ref()
            .is_none_or(|facts| facts.flash_size_estimate.is_some_and(|size| size > 0x0040_0000))
    {
        return Err(Error::InvalidState);
    }
    inspection.validate()?;
    // The wire validator checks digest presence and shape. Before opening the
    // journal, bind the original acknowledged bytes again to the cached facts.
    let facts = inspection.facts.as_ref().ok_or(Error::InvalidState)?;
    if information_digest(facts).map_err(|_encoding| Error::InvalidState)?
        != request.board_acknowledgement.information_sha256
        || !device.serial.as_deref().is_some_and(serial_supported)
        || device.vid != 0x2E8A
        || device.pid != 0x000F
    {
        return Err(Error::InvalidState);
    }
    Ok(())
}
/// Re-inspect `device` under `process` in `repo` and `session`.
///
/// Return success only for unchanged admitted
/// descriptor/chip/boot/security/partition facts relative to `inspection`. Content-derived flash estimates may change,
/// but estimates above 4 MiB fail.
///
/// # Errors
/// Return a read, cancellation, capacity or identity failure before subsequent dispatch.
///
/// An ambiguous selection cannot refresh an earlier complete inspection. See
/// [`admission_binds_complete_project_session_options_and_inspection`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/flash.rs).
fn fresh(
    process: &mut ProcessContext,
    repo: &Path,
    session: &SessionId,
    device: &DeviceSummary,
    inspection: &DeviceInspection,
) -> Result<(), String> {
    let observed = inspect(process, repo, session, device);
    cancellation(process)?;
    if !observed.complete || observed.descriptor_sha256 != inspection.descriptor_sha256 {
        return Err("Selected device unavailable or changed during fresh inspection".into());
    }
    let mut before = inspection.facts.clone().ok_or("Missing admitted device facts")?;
    let mut after = observed.facts.ok_or("Missing fresh device facts")?;
    if after.flash_size_estimate.is_some_and(|bytes| bytes > 0x0040_0000) {
        return Err("Flash estimate contradicts acknowledged board capacity".into());
    }
    // Content-derived estimates may change after programming. They are not chip identity.
    before.flash_size_estimate = None;
    after.flash_size_estimate = None;
    if before != after {
        return Err("Selected chip, boot observation, security or partition policy changed".into());
    }
    Ok(())
}
/// Returns success unless cancellation is latched; on cancellation records the cause in `process` and forbids dispatch.
///
/// # Errors
/// Return the cancellation cause and leave dispatch disabled when cancellation is observed.
///
/// An uncancelled attempt still needs a native lease. See
/// [`admission_binds_complete_project_session_options_and_inspection`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/flash.rs).
fn cancellation(process: &mut ProcessContext) -> Result<(), String> {
    if cancelled() {
        process.record_cancellation();
        Err("cancelled: no further command dispatched".into())
    } else {
        Ok(())
    }
}
/// Explicit flash operation failure retaining its last completed process exit observation.
pub(super) struct Failure {
    /// Typed-path diagnostic serialized as bounded job text by the caller.
    pub reason: String,
    /// Last child exit code, if any; not proof of transfer/verification semantics.
    pub exit: Option<RawExit>,
}
/// Borrowed immutable authority for one explicitly requested selected-device flash attempt.
pub(super) struct Operation<'request> {
    /// Canonical repository root for pinned tooling and the private intent journal.
    pub repo: &'request Path,
    /// Current helper session binding all selected authorities.
    pub session: &'request SessionId,
    /// Job identity owning stage state and durable intent.
    pub job: &'request JobId,
    /// Explicit user request with content/options/board acknowledgment binding.
    pub request: &'request FlashRequest,
    /// Immutable checked image with retained native lease.
    pub artifact: &'request Artifact,
    /// Explicit descriptor-only selected USB device.
    pub device: &'request DeviceSummary,
    /// Previously admitted complete read-only BOOTSEL observation.
    pub inspection: &'request DeviceInspection,
}
/// Return both signed interpretation and original bits of a child exit `code`.
///
/// A negative exit retains all four original bytes. See
/// [`fixed_commands_and_signed_exit_are_lossless`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/flash.rs).
const fn raw_exit(code: i32) -> RawExit {
    RawExit {
        windows_u32: code.cast_unsigned(),
        interpreted_i32: code,
    }
}

/// Return the only argument lists for a checked `elf`, requested `command` and admitted `serial`.
/// The caller checks the selector and retains both artifact and converter leases until closure.
///
/// A selector containing a space is kept in one argument. See
/// [`fixed_commands_and_signed_exit_are_lossless`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/flash.rs).
fn arguments<'input>(
    command: Command,
    elf: &'input str,
    serial: &'input str,
) -> Vec<&'input str> {
    let mut args = match command {
        Command::Load => vec!["load", "-u", "--ignore-partitions", elf, "-t", "elf"],
        Command::Verify => vec!["verify", elf, "-t", "elf"],
        Command::Reboot => vec!["reboot", "-a", "-c", "arm"],
    };
    args.extend(["--vid", "0x2e8a", "--pid", "0x000f", "--ser", serial]);
    args
}

impl Operation<'_> {
    /// Verify the frozen artifact, bracket device selection and return the retained lease.
    ///
    /// `process` owns the supervised reads. `transition` publishes each acknowledged
    /// stage. No journal or write is started here.
    ///
    /// # Errors
    /// Return the first cancellation, stale input, tool failure, device change
    /// or rejected transition. Previous transitions remain published.
    ///
    /// An absent native lease stops work before the first stage transition. See
    /// [`admission_binds_complete_project_session_options_and_inspection`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/flash.rs).
    fn preflight(
        &self,
        process: &mut ProcessContext,
        transition: &mut dyn FnMut(FirmwareStage, StageState) -> Result<(), String>,
    ) -> Result<&ArtifactLease, String> {
        cancellation(process)?;
        let lease = self.artifact.verify_lease()?;
        transition(FirmwareStage::Prerequisites, StageState::Succeeded)?;
        transition(FirmwareStage::Validation, StageState::Running)?;
        self.artifact.check_lease()?;
        transition(FirmwareStage::Validation, StageState::Succeeded)?;
        transition(FirmwareStage::DeviceSelection, StageState::Running)?;
        fresh(process, self.repo, self.session, self.device, self.inspection)?;
        cancellation(process)?;
        transition(FirmwareStage::DeviceSelection, StageState::Succeeded)?;
        Ok(lease)
    }
}

/// Execute the selected `operation` under the supervised `process`.
///
/// Publish stage transitions through `transition` and sanitized
/// `(stage, stderr, text)` output through `log`. Callbacks must not panic or block process supervision.
///
/// Returns the final raw exit observation only after exact pinned load, verify and reboot semantics succeed; failures
/// preserve last exit and best-effort publish interrupted intent. A durable armed journal precedes transfer/reboot.
/// Cancellation is checked between commands; a dispatched load defers ordinary cancellation until its process boundary.
///
/// # Errors
/// Return failure on admission, cancellation, changed identity, journal, command or stage failure.
/// Errors after load may leave device flash partially/fully changed; no retry or resume occurs automatically.
///
/// A valid request without a retained native lease produces no child exit or log. See
/// [`admission_binds_complete_project_session_options_and_inspection`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/flash.rs).
pub(super) fn run(
    process: &mut ProcessContext,
    operation: &Operation<'_>,
    transition: &mut dyn FnMut(FirmwareStage, StageState) -> Result<(), String>,
    log: &mut dyn FnMut(FirmwareStage, bool, &str),
) -> Result<Option<RawExit>, Failure> {
    let &Operation {
        repo,
        session,
        job,
        request,
        artifact,
        device,
        inspection,
    } = operation;
    admit(request, session, artifact, device, inspection).map_err(|error| {
        Failure {
            reason: error.to_string(),
            exit: None,
        }
    })?;
    let mut journal = None;
    let mut outcome = WriteOutcome::NotStarted;
    let mut exit = None;
    let mut result = (|| {
        let lease = operation.preflight(process, transition)?;
        let serial = device.serial.as_ref().ok_or("Missing stored serial")?.as_str();
        if !serial_supported(serial) {
            return Err("Invalid stored selector".into());
        }
        let elf = lease.elf().to_str().ok_or("Invalid frozen ELF pathname")?;
        let active = journal.insert(Journal::new(repo, job, session, request)?);
        active.bind_artifact(&artifact.summary, lease.verification_ranges())?;
        active.publish("intent_armed", WriteOutcome::Unknown, None)?;
        for (command, stage) in [
            (Command::Load, FirmwareStage::Transfer),
            (Command::Verify, FirmwareStage::Verification),
            (Command::Reboot, FirmwareStage::Reboot),
        ] {
            cancellation(process)?;
            if command != Command::Load {
                fresh(process, repo, session, device, inspection)?;
                cancellation(process)?;
            }
            artifact.check_lease()?;
            if command == Command::Reboot {
                active.publish("reboot_armed", outcome, exit)?;
            }
            transition(stage, StageState::Running)?;
            if command == Command::Load {
                outcome = WriteOutcome::Unknown;
            }
            let args = arguments(command, elf, serial);
            let output = process.flash(
                lease.converter_path(),
                &args,
                lease.frozen().source_root(),
                command == Command::Load,
                command == Command::Reboot,
                &mut |stderr, text| log(stage, stderr, text),
            )?;
            exit = output.code;
            if !complete(
                command,
                output.code,
                &output.raw_stdout,
                &output.raw_stderr,
                lease.verification_ranges().len(),
            ) {
                return Err(format!(
                    "{stage:?} did not complete the exact pinned command semantics; exit {:?}",
                    output.code
                ));
            }
            // Independent process closure and exact semantics precede each success fact.
            transition(stage, StageState::Succeeded)?;
            outcome = match command {
                Command::Load => WriteOutcome::TransferredUnverified,
                Command::Verify | Command::Reboot => WriteOutcome::Verified,
            };
            active.publish(
                match command {
                    Command::Load => "load_completed",
                    Command::Verify => "verification_confirmed",
                    Command::Reboot => "reboot_completed",
                },
                outcome,
                exit,
            )?;
        }
        Ok(exit.map(raw_exit))
    })();
    if let Err(reason) = result.as_mut()
        && let Some(active) = journal.as_mut()
        && let Err(journal_error) = active.publish("interrupted", outcome, exit)
    {
        reason.push_str("; failed to retain interruption evidence: ");
        reason.push_str(&journal_error);
    }
    result.map_err(|reason| {
        Failure {
            reason,
            exit: exit.map(raw_exit),
        }
    })
}

#[cfg(test)]
mod tests {
    //! Pure request/session/content/device admission checks; fixtures never dispatch hardware commands.
    use dashboard_helper_protocol::{
        ArtifactId,
        ArtifactSummary,
        BoardAcknowledgement,
        BoardContract,
        BootselFacts,
        BuildOptions,
        DeviceCapacity,
        DeviceCapacityState,
        DeviceId,
        Sha256,
        Text,
    };

    use super::*;
    use crate::fixture_checks::{Checked as _, check, check_eq};

    /// Pin the exact tool flags, argument boundaries and raw Windows status bits.
    ///
    /// # Errors
    /// Return a failure if an argument changes or a signed status cannot round-trip.
    #[test]
    fn fixed_commands_and_signed_exit_are_lossless() -> Result<(), String> {
        let selector = ["--vid", "0x2e8a", "--pid", "0x000f", "--ser", "no split"];
        for (command, mut prefix) in [
            (
                Command::Load,
                vec!["load", "-u", "--ignore-partitions", "checked image", "-t", "elf"],
            ),
            (Command::Verify, vec!["verify", "checked image", "-t", "elf"]),
            (Command::Reboot, vec!["reboot", "-a", "-c", "arm"]),
        ] {
            prefix.extend(selector);
            check_eq!(arguments(command, "checked image", "no split"), prefix);
        }
        for code in [i32::MIN, -11_i32, -1_i32, 0_i32, 1_i32, i32::MAX] {
            let raw = raw_exit(code);
            raw.validate().checked()?;
            check_eq!(raw.interpreted_i32, code);
            check_eq!(raw.windows_u32.to_le_bytes(), code.to_le_bytes());
        }
        Ok(())
    }

    /// Return a synthetic artifact for `session` with the supplied fixture `hash`.
    /// Its absent native lease prevents any process dispatch.
    ///
    /// # Errors
    /// Return malformed identifier or option failure.
    fn observed_artifact(
        session: &SessionId,
        hash: &Sha256,
    ) -> Result<Artifact, String> {
        Ok(Artifact {
            summary: ArtifactSummary {
                artifact_id: ArtifactId::new("4".repeat(64)).checked()?,
                session_id: session.clone(),
                editor_revision: 7,
                project_sha256: hash.clone(),
                config_sha256: hash.clone(),
                startup_profile_sha256: hash.clone(),
                startup_asset_sha256: hash.clone(),
                source_sha256: hash.clone(),
                elf_sha256: hash.clone(),
                uf2_sha256: hash.clone(),
                converter_sha256: hash.clone(),
                options: normalize(&BuildOptions::default()).checked()?,
                uf2_bytes: 512,
                hardware_qualified: false,
                flash_ready: false,
            },
            uf2: vec![0; 512].into(),
            lease: None,
        })
    }

    /// Return the admitted boot observations for the offline consent fixture.
    ///
    /// # Errors
    /// Return the first descriptor exceeding its bounded text capacity.
    fn boot_observation() -> Result<BootselFacts, String> {
        Ok(BootselFacts {
            revision: Text::new("A2").checked()?,
            chip_id: Text::new("0x0123456789abcdef").checked()?,
            boot_random: Text::new("01234567:89abcdef:01234567:89abcdef").checked()?,
            available_cpus: Text::new("ARM").checked()?,
            secure_boot: false,
            debug_enabled: true,
            secure_debug_enabled: true,
            unpartitioned_families: Text::new("rp2350-arm-s").checked()?,
            flash_size_estimate: Some(0x0040_0000),
        })
    }

    /// Return success if both refusal paths stop an otherwise valid synthetic request.
    ///
    /// The unleased `artifact` belongs to `session` and `request`. The separate fresh check
    /// marks `device` ambiguous despite its earlier complete `inspection`. Neither can dispatch.
    ///
    /// # Errors
    /// Report failure to stop before transitions, command output or device access.
    fn verify_offline_refusal(
        session: &SessionId,
        request: &FlashRequest,
        artifact: &Artifact,
        device: &DeviceSummary,
        inspection: &DeviceInspection,
    ) -> Result<(), String> {
        let job = JobId::new("5".repeat(32)).checked()?;
        let repo = Path::new("");
        let operation = Operation {
            repo,
            session,
            job: &job,
            request,
            artifact,
            device,
            inspection,
        };
        let mut process = ProcessContext::default();
        let mut transitions = Vec::new();
        let mut logged = false;
        let failure = run(
            &mut process,
            &operation,
            &mut |stage, state| {
                transitions.push((stage, state));
                Ok(())
            },
            &mut |_, _, _| logged = true,
        )
        .err()
        .checked()?;
        check_eq!(failure.reason, "Artifact has no retained native lease");
        check_eq!(failure.exit, None);
        check!(transitions.is_empty() && !logged);
        let mut ambiguous = device.clone();
        ambiguous.status = DeviceStatus::Ambiguous;
        check_eq!(
            fresh(&mut process, repo, session, &ambiguous, inspection),
            Err("Selected device unavailable or changed during fresh inspection".to_owned())
        );
        check_eq!(process.last_failure(), None);
        Ok(())
    }

    /// Recompute consent while changing the estimate so the capacity check stands alone.
    ///
    /// The `session`, `request`, `artifact`, `device` and `inspection` otherwise match.
    ///
    /// # Errors
    /// Return missing facts, digest failure or an incorrect board-limit decision.
    fn capacity_limits(
        session: &SessionId,
        request: &FlashRequest,
        artifact: &Artifact,
        device: &DeviceSummary,
        inspection: &DeviceInspection,
    ) -> Result<(), String> {
        for estimate in [
            None,
            Some(0x0020_0000),
            Some(0x0040_0000),
            Some(0x0040_0001),
            Some(0x0080_0000),
        ] {
            let mut observed = inspection.clone();
            let mut consent = request.clone();
            let facts = observed.facts.as_mut().checked()?;
            facts.flash_size_estimate = estimate;
            let digest = information_digest(facts)?;
            observed.information_sha256 = Some(digest.clone());
            consent.board_acknowledgement.information_sha256 = digest;
            let expected = if estimate.is_some_and(|bytes| bytes > 4 * 1024 * 1024) {
                Err(Error::InvalidState)
            } else {
                Ok(())
            };
            check_eq!(
                admit(&consent, session, artifact, device, &observed),
                expected,
                "estimate {estimate:?}"
            );
        }
        Ok(())
    }

    #[test]
    /// Admission binds project/revision/session/options/inspection and rejects contradictory capacity or incomplete
    /// facts.
    ///
    /// # Errors
    /// Return an invalid fixture or a mismatch in rejection priority or admitted policy.
    fn admission_binds_complete_project_session_options_and_inspection() -> Result<(), String> {
        let session = SessionId::new("1".repeat(32)).checked()?;
        let device_id = DeviceId::new("2".repeat(32)).checked()?;
        let hash = Sha256::new("3".repeat(64)).checked()?;
        let artifact = observed_artifact(&session, &hash)?;
        let capacity = DeviceCapacity {
            state: DeviceCapacityState::Unverified,
            bytes: None,
            provenance: None,
        };
        let device = DeviceSummary {
            device_id: device_id.clone(),
            descriptor_sha256: hash.clone(),
            vid: 0x2E8A,
            pid: 0x000F,
            serial: Some(Text::new("ABC123").checked()?),
            product: None,
            status: DeviceStatus::DescriptorOnly,
            reason: Text::new("observed").checked()?,
            capacity,
            flash_ready: false,
        };
        let mut inspection = DeviceInspection {
            session_id: session.clone(),
            device_id: device_id.clone(),
            descriptor_sha256: hash.clone(),
            complete: true,
            facts: Some(boot_observation()?),
            information_sha256: None,
            reason: Text::new("read").checked()?,
            capacity,
            flash_ready: false,
        };
        let observed = information_digest(inspection.facts.as_ref().checked()?)?;
        inspection.information_sha256 = Some(observed.clone());
        let request = FlashRequest {
            artifact_id: artifact.summary.artifact_id.clone(),
            device_id: device_id.clone(),
            editor_revision: 7,
            project_sha256: hash.clone(),
            config_sha256: hash,
            expected_options: BuildOptions::default(),
            retry_of: None,
            board_acknowledgement: BoardAcknowledgement {
                device_id,
                session_id: session.clone(),
                information_sha256: observed,
                board: BoardContract::GenuinePico2W,
            },
        };
        admit(&request, &session, &artifact, &device, &inspection).checked()?;
        verify_offline_refusal(&session, &request, &artifact, &device, &inspection)?;
        let mut wrong_proof = inspection.clone();
        wrong_proof.facts.as_mut().checked()?.boot_random =
            Text::new("01234567:89abcdef:01234567:89abcdee").checked()?;
        check_eq!(
            admit(&request, &session, &artifact, &device, &wrong_proof),
            Err(Error::InvalidState),
            "changing the facts invalidates the consent digest"
        );
        let mut changed = request.clone();
        changed.project_sha256 = Sha256::new("5".repeat(64)).checked()?;
        check_eq!(
            admit(&changed, &session, &artifact, &device, &inspection),
            Err(Error::InvalidState)
        );
        changed = request.clone();
        changed.editor_revision = 8;
        check_eq!(
            admit(&changed, &session, &artifact, &device, &inspection),
            Err(Error::InvalidState)
        );
        changed = request.clone();
        changed.board_acknowledgement.session_id = SessionId::new("6".repeat(32)).checked()?;
        check_eq!(
            admit(&changed, &session, &artifact, &device, &inspection),
            Err(Error::InvalidState)
        );
        capacity_limits(&session, &request, &artifact, &device, &inspection)?;
        let mut stale = inspection.clone();
        stale.complete = false;
        check_eq!(
            admit(&request, &session, &artifact, &device, &stale),
            Err(Error::InvalidState)
        );
        for selector in [None, Some(Text::new("").checked()?), Some(Text::new("-a").checked()?)] {
            let mut unqualified = device.clone();
            unqualified.serial = selector;
            check_eq!(
                admit(&request, &session, &artifact, &unqualified, &inspection),
                Err(Error::InvalidState)
            );
        }
        Ok(())
    }
}
