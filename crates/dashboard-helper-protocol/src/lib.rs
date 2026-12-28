#![feature(
    marked_unchecked_type_aliases,
    multiple_supertrait_upcastable,
    must_not_suspend,
    non_exhaustive_omitted_patterns_lint,
    strict_provenance_lints,
    supertrait_item_shadowing,
    unqualified_local_imports
)]
#![cfg_attr(doc, feature(rustdoc_missing_doc_code_examples))]
#![cfg_attr(doc, deny(rustdoc::missing_doc_code_examples))]
#![doc(test(attr(deny(warnings))))]
#![deny(clippy::print_stderr, clippy::print_stdout, unsafe_code, unused_crate_dependencies)]
//! Validate Studio and helper messages on the host or in Wasm.
//!
//! [`normalize`] derives the clock recipe and build features from a request.
//! [`encode`] and [`decode`] enforce message bounds and semantic consistency.
//! These operations do not start a build, connect to a helper or access a device.
//!
//! # Examples
//!
//! Round-trip stock settings and reject a message that claims the requested
//! SPI ceiling as its actual divider rate.
//!
//! ```rust
//! use dashboard_helper_protocol::{
//!     BuildOptions,
//!     Error,
//!     NormalizedBuildOptions,
//!     decode,
//!     encode,
//!     normalize,
//! };
//!
//! let stock = normalize(&BuildOptions::default());
//! let wire = stock.and_then(|recipe| encode(&recipe));
//! let restored = wire.and_then(|bytes| decode::<NormalizedBuildOptions>(&bytes));
//! let actual = restored.as_ref().map(|recipe| recipe.clock.actual_spi_hz);
//! assert_eq!(
//!     actual,
//!     Ok(37_500_000_u32),
//!     "stock SPI uses the resolved divider"
//! );
//!
//! let inconsistent = restored.and_then(|mut recipe| {
//!     recipe.clock.actual_spi_hz = recipe.clock.requested_spi_hz;
//!     encode(&recipe)
//! });
//! assert_eq!(
//!     inconsistent,
//!     Err(Error::Schema),
//!     "reject a mismatched derived clock"
//! );
//! ```
extern crate alloc;
pub mod options;
pub use self::options::*;
pub mod bounds;
pub use self::bounds::*;
pub mod jobs;
pub use self::jobs::*;
pub mod requests;
pub use self::requests::*;
pub mod devices;
pub mod setup;
pub use self::devices::*;

pub mod diagnostics;

pub mod flash_history;
pub use self::flash_history::*;
pub mod build_storage;
pub use self::build_storage::*;

#[cfg(test)]
mod tests {
    //! Cross-message checks for retained evidence and exact numeric boundaries.
    use crate::diagnostics::Response;
    use crate::setup::{
        DelegationShape,
        SetupAssignment,
        SetupCommand,
        SetupExecutor,
        SetupFailure,
        SetupLedger,
        SetupPlan,
        SetupStepId,
    };
    use crate::{
        ArtifactId,
        AttemptId,
        BoundedVec,
        DeviceId,
        Error,
        FileId128,
        FirmwareObservation,
        JobId,
        ProjectId,
        RawExit,
        SessionId,
        SetupStage,
        Sha256,
        Text,
        ToolId,
        Wire as _,
        browser_utc_ms,
    };

    /// Both timestamp limbs survive exact conversion and Windows signed exits keep their bits.
    ///
    /// # Panics
    ///
    /// Panics if the Date endpoint is rounded or signed interpretation changes.
    #[test]
    fn exact_exit_and_browser_boundaries() {
        assert_eq!(
            browser_utc_ms(8_639_999_999_999_999).map(f64::to_bits),
            Some(8_639_999_999_999_999.0_f64.to_bits()),
            "last odd millisecond"
        );
        assert_eq!(
            browser_utc_ms(8_640_000_000_000_000).map(f64::to_bits),
            Some(8_640_000_000_000_000.0_f64.to_bits()),
            "inclusive ceiling"
        );
        assert!(browser_utc_ms(8_640_000_000_000_001).is_none(), "past Date range");
        let exit = RawExit {
            windows_u32: 0x8000_0000,
            interpreted_i32: i32::MIN,
        };
        assert_eq!(exit.validate(), Ok(()), "sign bit retained");
        assert_eq!(
            RawExit {
                interpreted_i32: 0,
                ..exit
            }
            .validate(),
            Err(Error::Schema),
            "lost sign bit"
        );
        assert_eq!(
            Response {
                version: 1,
                admitted: 255,
                dropped: 1
            }
            .validate(),
            Err(Error::Schema),
            "reject wrapped event totals"
        );
    }

    /// Check all eight identifier visitors with exact lowercase widths and uppercase rejection.
    ///
    /// # Panics
    ///
    /// Panics on altered UTF-8 limits, accepted noncanonical identifiers or changed diagnostics.
    #[test]
    fn identifier_and_list_admission() {
        let short = format!("\x22{}\x22", "b".repeat(32));
        let long = format!("\x22{}\x22", "f".repeat(64));
        for (valid, upper) in [
            (
                serde_json::from_str::<JobId>(&short).is_ok(),
                serde_json::from_str::<JobId>(&short.to_uppercase()).is_err(),
            ),
            (
                serde_json::from_str::<AttemptId>(&short).is_ok(),
                serde_json::from_str::<AttemptId>(&short.to_uppercase()).is_err(),
            ),
            (
                serde_json::from_str::<SessionId>(&short).is_ok(),
                serde_json::from_str::<SessionId>(&short.to_uppercase()).is_err(),
            ),
            (
                serde_json::from_str::<ProjectId>(&short).is_ok(),
                serde_json::from_str::<ProjectId>(&short.to_uppercase()).is_err(),
            ),
            (
                serde_json::from_str::<DeviceId>(&short).is_ok(),
                serde_json::from_str::<DeviceId>(&short.to_uppercase()).is_err(),
            ),
            (
                serde_json::from_str::<FileId128>(&short).is_ok(),
                serde_json::from_str::<FileId128>(&short.to_uppercase()).is_err(),
            ),
            (
                serde_json::from_str::<ArtifactId>(&long).is_ok(),
                serde_json::from_str::<ArtifactId>(&long.to_uppercase()).is_err(),
            ),
            (
                serde_json::from_str::<Sha256>(&long).is_ok(),
                serde_json::from_str::<Sha256>(&long.to_uppercase()).is_err(),
            ),
        ] {
            assert!(valid && upper, "exact lowercase grammar");
        }
        let parsed = serde_json::from_str::<BoundedVec<Text<2>, 1>>(r#"["ab"]"#);
        assert!(
            matches!(parsed,Ok(values) if values.first().is_some_and(|text|text.len()==2)),
            "exact list and text limits"
        );
        assert!(
            serde_json::from_str::<BoundedVec<Text<2>, 1>>(r#"["ab","c"]"#).is_err(),
            "reject excess item"
        );
        assert!(BoundedVec::<u8, 0>::default().is_empty(), "empty zero-capacity list");
        assert_eq!(Error::InvalidState.to_string(), "InvalidState", "stable error spelling");
    }

    /// A skipped prerequisite and a cancelled attempt expose different bounded tool reasons.
    ///
    /// # Panics
    ///
    /// Panics if setup loses the reason or changes the closed diagnostic.
    #[test]
    fn setup_reason_projection() {
        let step = SetupStepId {
            tool: ToolId::Rustup,
            stage: SetupStage::Check,
            command: SetupCommand::Version,
        };
        let executor = SetupExecutor::OriginalOwner;
        let candidate = SetupPlan::new(vec![SetupAssignment { step, executor }], DelegationShape::Cold);
        for (cancelled, expected) in [(true, "setup interrupted"), (false, "not required")] {
            let reason = candidate.clone().map(SetupLedger::new).and_then(|mut ledger| {
                if cancelled {
                    ledger.stop(SetupFailure::Cancelled);
                } else {
                    ledger.skip_next_unnecessary(executor, step)?;
                }
                ledger
                    .tool_projection(SetupStage::Check)
                    .into_iter()
                    .next()
                    .and_then(|summary| summary.reason)
                    .ok_or(Error::InvalidState)
            });
            assert!(
                matches!(reason,Ok(text) if text.as_str()==expected),
                "closed reason {expected}"
            );
        }
    }

    /// Validate empty storage, descriptor and history reports before checking single attempts.
    ///
    /// # Errors
    ///
    /// Returns the failed wire contract or invalid synthetic identity.
    #[test]
    fn retained_records_do_not_imply_readiness() -> Result<(), Error> {
        use crate::{
            BuildAttemptState,
            BuildAttemptSummary,
            BuildStorage,
            DeviceCapacity,
            DeviceCapacityState,
            DeviceInspection,
            DeviceScanReport,
            FlashAttemptSummary,
            FlashHistory,
            FlashPhase,
            WriteOutcome,
        };
        let session_id = SessionId::new("0".repeat(32))?;
        let inspection = DeviceInspection {
            session_id: session_id.clone(),
            device_id: DeviceId::new("b".repeat(32))?,
            descriptor_sha256: Sha256::new("c".repeat(64))?,
            complete: false,
            facts: None,
            information_sha256: None,
            reason: Text::new("unavailable")?,
            capacity: DeviceCapacity {
                state: DeviceCapacityState::Unverified,
                bytes: None,
                provenance: None,
            },
            flash_ready: false,
        };
        inspection.validate()?;
        DeviceScanReport {
            schema_version: 1,
            session_id,
            complete: true,
            reason: Text::new("")?,
            devices: BoundedVec::default(),
        }
        .validate()?;
        let failed = BuildAttemptSummary {
            attempt_id: AttemptId::new("a".repeat(32))?,
            state: BuildAttemptState::Failed,
            bytes: 16 * 1024 * 1024 * 1024,
            protected: true,
        };
        BuildStorage {
            attempts: BoundedVec::new(vec![failed])?,
            reason: Text::new("protected")?,
        }
        .validate()?;
        let record = FlashAttemptSummary {
            job_id: JobId::new("1".repeat(32))?,
            original_session: None,
            artifact_id: None,
            device_id: None,
            phase: FlashPhase::Unpublished,
            write_outcome: WriteOutcome::Unknown,
            recovery_write_outcome: WriteOutcome::NotStarted,
            exit: None,
            historical_observation: true,
            automatic_resume: false,
            running_firmware_observed: FirmwareObservation::Unobserved,
            hardware_qualified: false,
        };
        let mut history = FlashHistory {
            schema_version: 1,
            attempts: BoundedVec::new(vec![record.clone()])?,
        };
        history.validate()?;
        history.attempts = BoundedVec::new(vec![FlashAttemptSummary {
            automatic_resume: true,
            ..record
        }])?;
        if history.validate() != Err(Error::Schema) {
            return Err(Error::InvalidState);
        }
        Ok(())
    }

    /// Check the first poll and reject duplicate jobs without relying on process state.
    ///
    /// # Errors
    ///
    /// Returns an error for invalid test records or acceptance of the repeated job identity.
    #[test]
    fn initial_poll_and_duplicate_jobs() -> Result<(), Error> {
        use crate::{
            Anomalies,
            EventBatch,
            JobList,
            JobSummary,
            OperationKind,
            ProbeStage,
            StageId,
            StageState,
            StageSummary,
            WriteOutcome,
        };
        let session_id = SessionId::new("a".repeat(32))?;
        let job_id = JobId::new("b".repeat(32))?;
        let stage = StageSummary {
            stage: StageId::Probe(ProbeStage::DeviceDetection),
            state: StageState::Pending,
            reason: None,
            started_ms: None,
            ended_ms: None,
            tools: BoundedVec::default(),
        };
        let job = JobSummary {
            session_id: session_id.clone(),
            job_id: job_id.clone(),
            operation: OperationKind::DeviceScan,
            stages: BoundedVec::new(vec![stage])?,
            cancel_requested: false,
            raw_exit: None,
            write_outcome: WriteOutcome::NotStarted,
            artifact_id: None,
            device_id: None,
            retry_of: None,
            terminal_cause: None,
            final_next: None,
            events_closed: false,
            running_firmware_observed: FirmwareObservation::Unobserved,
            output_incomplete: false,
            output_dropped_chunks: 0,
            output_dropped_bytes: 0,
            anomalies: Anomalies::default(),
            active_setup_step: None,
        };
        EventBatch {
            session_id: session_id.clone(),
            job_id,
            oldest: 1,
            next: 1,
            dropped: 0,
            records: BoundedVec::default(),
            summary: job.clone(),
        }
        .validate()?;
        let jobs = JobList {
            session_id,
            jobs: BoundedVec::new(vec![job.clone(), job])?,
        };
        if jobs.validate() != Err(Error::Schema) {
            return Err(Error::InvalidState);
        }
        Ok(())
    }

    /// Check normalized upload metadata and reject mismatched board acknowledgment.
    ///
    /// # Errors
    ///
    /// Returns the first invalid wire record or unexpected board consent.
    #[test]
    fn project_metadata_and_consent() -> Result<(), Error> {
        use crate::{
            ArtifactSummary,
            BoardAcknowledgement,
            BoardContract,
            BuildOptions,
            FlashRequest,
            ProjectBuildRequest,
            ProjectUploadResponse,
            normalize,
        };
        let digest = Sha256::new("a".repeat(64))?;
        let uploaded = ProjectUploadResponse {
            project_id: ProjectId::new("b".repeat(32))?,
            session_id: SessionId::new("c".repeat(32))?,
            project_sha256: digest.clone(),
            config_sha256: digest.clone(),
            startup_profile_sha256: digest.clone(),
            startup_asset_sha256: digest.clone(),
        };
        uploaded.validate()?;
        let request = ProjectBuildRequest {
            project_id: uploaded.project_id,
            project_sha256: uploaded.project_sha256,
            editor_revision: 5,
            options: BuildOptions::default(),
            retry_of: None,
        };
        request.validate()?;
        let artifact = ArtifactSummary {
            session_id: uploaded.session_id,
            artifact_id: ArtifactId::new("d".repeat(64))?,
            editor_revision: request.editor_revision,
            project_sha256: request.project_sha256,
            config_sha256: uploaded.config_sha256,
            startup_profile_sha256: uploaded.startup_profile_sha256,
            startup_asset_sha256: uploaded.startup_asset_sha256,
            source_sha256: digest.clone(),
            elf_sha256: digest.clone(),
            uf2_sha256: digest.clone(),
            converter_sha256: digest.clone(),
            options: normalize(&request.options)?,
            uf2_bytes: 512,
            hardware_qualified: false,
            flash_ready: false,
        };
        artifact.validate()?;
        let flash = FlashRequest {
            artifact_id: artifact.artifact_id,
            device_id: DeviceId::new("1".repeat(32))?,
            editor_revision: artifact.editor_revision,
            project_sha256: artifact.project_sha256,
            config_sha256: artifact.config_sha256,
            expected_options: request.options,
            retry_of: None,
            board_acknowledgement: BoardAcknowledgement {
                device_id: DeviceId::new("2".repeat(32))?,
                session_id: artifact.session_id,
                information_sha256: digest,
                board: BoardContract::GenuinePico2W,
            },
        };
        if flash.validate() != Err(Error::Schema) {
            return Err(Error::InvalidState);
        }
        Ok(())
    }
}
