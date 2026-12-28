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
#![deny(clippy::print_stderr, clippy::print_stdout, unsafe_code)]
//! Immutable config/project admission regressions; invalid defaults fail fixture setup.

/// Shared checked fixture diagnostics for fallible setup and comparisons.
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
#[cfg(test)]
pub mod checks;

#[cfg(test)]
mod tests {
    //! Exercise the public helper API with deterministic fixtures.
    use dashboard_config::startup::StartupProfile;
    use dashboard_config_tools::hex_bytes;
    use dashboard_config_tools::project::{ExportMode, Project};
    use dashboard_helper_protocol::{
        BuildOptions,
        BuildRequest,
        PROJECT_UPLOAD_BYTES,
        ProjectBuildRequest,
        SessionId,
        Sha256,
        Text,
    };
    use studio_helper::build_input::{AcceptedInput, UploadedProject, digest};

    use super::checks::{Checked as _, check, check_eq};
    /// Returns a default binary-config build request with matching SHA256 and stock options.
    ///
    /// # Errors
    /// Report invalid configuration, encoding or request fields.
    fn request() -> Result<BuildRequest, String> {
        let config = dashboard_config::validate(dashboard_config::default_config()).checked()?;
        let mut buf = vec![0; dashboard_config::MAX_FILE_BYTES];
        let bytes = dashboard_config::encode(&config, &mut buf).checked()?;
        Ok(BuildRequest {
            editor_revision: 1,
            config_sha256: Sha256::new(digest(bytes)).checked()?,
            eav_hex: Text::new(hex_bytes(bytes)).checked()?,
            options: BuildOptions::default(),
            retry_of: None,
        })
    }
    #[test]
    /// A matching digest cannot admit malformed codec bytes, and valid bytes cannot bypass digest identity.
    ///
    /// # Errors
    /// Return an error for fixture failure or invalid defaults or mistaken digest and codec admission.
    fn digest_and_codec_are_both_required() -> Result<(), String> {
        let good = request()?;
        check!(AcceptedInput::from_request(&good).is_ok());
        let mut bad = good;
        bad.config_sha256 = Sha256::new("0".repeat(64)).checked()?;
        check!(AcceptedInput::from_request(&bad).is_err());
        let raw = b"not a configuration";
        bad.config_sha256 = Sha256::new(digest(raw)).checked()?;
        bad.eav_hex = Text::new(hex_bytes(raw)).checked()?;
        check!(AcceptedInput::from_request(&bad).is_err());
        Ok(())
    }

    /// Returns the default project encoded without original source bytes.
    ///
    /// # Errors
    /// Report invalid defaults, project creation or export failure.
    fn project_bytes() -> Result<Vec<u8>, String> {
        let config = dashboard_config::validate(dashboard_config::default_config()).checked()?;
        Project::new(&config, StartupProfile::default(), None)
            .checked()?
            .encode(ExportMode::ConvertedOnly)
            .checked()
    }
    #[test]
    /// Equal uploads receive distinct IDs; session, token, digest and upload-size mismatches deny build authority.
    ///
    /// # Errors
    /// Return an error for fixture failure or a reused token or accepted stale project identity.
    fn project_tokens_are_unique_session_bound_and_digest_bound() -> Result<(), String> {
        let session = SessionId::new("1".repeat(32)).checked()?;
        let first = UploadedProject::admit(session.clone(), project_bytes()?).checked()?;
        let second = UploadedProject::admit(session.clone(), project_bytes()?).checked()?;
        check!(
            first.response().project_id != second.response().project_id,
            "fresh token for repeated upload"
        );
        check_eq!(first.response().project_sha256, second.response().project_sha256);
        let mut request = ProjectBuildRequest {
            editor_revision: 42,
            project_id: first.response().project_id.clone(),
            project_sha256: first.response().project_sha256.clone(),
            options: BuildOptions::default(),
            retry_of: None,
        };
        check!(first.accepted(&session, &request).is_ok());
        check!(
            first
                .accepted(&SessionId::new("2".repeat(32)).checked()?, &request)
                .is_err()
        );
        request.project_id = second.response().project_id.clone();
        check!(first.accepted(&session, &request).is_err());
        request.project_id = first.response().project_id.clone();
        request.project_sha256 = Sha256::new("0".repeat(64)).checked()?;
        check!(first.accepted(&session, &request).is_err());
        check!(UploadedProject::admit(session, vec![0; PROJECT_UPLOAD_BYTES + 1]).is_err());
        Ok(())
    }
}
