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
//! Immutable config/project admission regressions; fixture construction panics on invalid defaults.

use dashboard_helper_protocol::*;
use studio_helper::build_input::*;
/// Returns a default binary-config build request with matching SHA256 and stock options.
fn request() -> BuildRequest {
    let config = dashboard_config::validate(dashboard_config::default_config()).unwrap();
    let mut buf = vec![0; dashboard_config::MAX_FILE_BYTES];
    let bytes = dashboard_config::encode(&config, &mut buf).unwrap();
    BuildRequest {
        editor_revision: 1,
        config_sha256: Sha256::new(digest(bytes)).unwrap(),
        eav_hex: Text::new(bytes.iter().map(|b| format!("{b:02x}")).collect::<String>()).unwrap(),
        options: BuildOptions::default(),
        retry_of: None,
    }
}
#[test]
/// A matching digest cannot admit malformed codec bytes, and valid bytes cannot bypass digest identity.
fn digest_and_codec_are_both_required() {
    let good = request();
    assert!(AcceptedInput::from_request(&good).is_ok());
    let mut bad = good.clone();
    bad.config_sha256 = Sha256::new("0".repeat(64)).unwrap();
    assert!(AcceptedInput::from_request(&bad).is_err());
    let raw = b"not a configuration";
    bad.config_sha256 = Sha256::new(digest(raw)).unwrap();
    bad.eav_hex = Text::new(raw.iter().map(|b| format!("{b:02x}")).collect::<String>()).unwrap();
    assert!(AcceptedInput::from_request(&bad).is_err());
}

/// Returns the default project encoded without original source bytes; fixture failures panic.
fn project_bytes() -> Vec<u8> {
    let config = dashboard_config::validate(dashboard_config::default_config()).unwrap();
    dashboard_config_tools::project::Project::new(&config, Default::default(), None)
        .unwrap()
        .encode(dashboard_config_tools::project::ExportMode::ConvertedOnly)
        .unwrap()
}
#[test]
/// Equal uploads receive distinct IDs; session, token, digest and upload-size mismatches deny build authority.
fn project_tokens_are_unique_session_bound_and_digest_bound() {
    let session = SessionId::new("1".repeat(32)).unwrap();
    let a = UploadedProject::admit(session.clone(), project_bytes()).unwrap();
    let b = UploadedProject::admit(session.clone(), project_bytes()).unwrap();
    assert_ne!(a.response.project_id, b.response.project_id);
    assert_eq!(a.response.project_sha256, b.response.project_sha256);
    let mut request = ProjectBuildRequest {
        editor_revision: 42,
        project_id: a.response.project_id.clone(),
        project_sha256: a.response.project_sha256.clone(),
        options: BuildOptions::default(),
        retry_of: None,
    };
    assert!(a.accepted(&session, &request).is_ok());
    assert!(a.accepted(&SessionId::new("2".repeat(32)).unwrap(), &request).is_err());
    request.project_id = b.response.project_id;
    assert!(a.accepted(&session, &request).is_err());
    request.project_id = a.response.project_id.clone();
    request.project_sha256 = Sha256::new("0".repeat(64)).unwrap();
    assert!(a.accepted(&session, &request).is_err());
    assert!(UploadedProject::admit(session, vec![0; PROJECT_UPLOAD_BYTES + 1]).is_err());
}
