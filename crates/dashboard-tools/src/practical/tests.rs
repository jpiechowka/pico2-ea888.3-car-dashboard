//! Independent tests of option and memory binding before accepting a download.
use std::fs;

use serde_json::json;

use super::{options_match, validate, verify_memory};
use crate::checks::{Checked as _, check};
use crate::sha;

/// Preserve the original byte identity as well as semantic JSON equality.
///
/// # Errors
/// Return an unexpected match or rejection.
#[test]
fn identity() -> Result<(), String> {
    let raw = br#"{"normalized":{"selected":false}}"#;
    let options = json!({"selected":false});
    let manifest = json!({"build_options_sha256":sha(raw),"build_options":{"normalized":options}});
    options_match(&manifest, raw, &options)?;
    check!(options_match(&manifest, raw, &json!({"selected":0_u8})).is_err());
    check!(options_match(&manifest, br#"{"normalized": {"selected":false}}"#, &options).is_err());
    let memory = br#"{"status":"pass","hardware":false}"#;
    let expected = json!({"status":"pass","hardware":false});
    let record = json!({"memory_layout":expected,"memory_layout_json_sha256":sha(memory)});
    verify_memory(&record, memory, &expected)?;
    check!(verify_memory(&record, memory, &json!({"status":"pass","hardware":0_u8})).is_err());
    check!(verify_memory(&record, br#"{"hardware":false,"status":"pass"}"#, &expected).is_err());
    check!(
        verify_memory(
            &record,
            br#"{"status":false,"status":"pass","hardware":false}"#,
            &expected
        )
        .is_err()
    );
    Ok(())
}

/// Return any malformed completion record that reaches the ELF reader.
///
/// # Errors
/// Return I/O or schema-order failures.
#[test]
fn incomplete() -> Result<(), String> {
    let dir = tempfile::tempdir().checked()?;
    let root = dir.path();
    for invalid in [
        "{}",
        r#"{"schema":2.0,"image_gate":"practical"}"#,
        r#"{"schema":1,"image_gate":"practical"}"#,
        r#"{"schema":2,"image_gate":"experimental-full"}"#,
        r#"{"schema":2,"image_gate":true}"#,
        r#"{"schema":2,"image_gate":"practical","schema":2}"#,
        "[]",
        "null",
        "true",
    ] {
        fs::write(root.join("manifest.json"), invalid).checked()?;
        let problem = validate(root, root, &root.join("missing")).err().checked()?;
        check!(problem.contains("manifest") || problem.contains("completed schema"));
    }
    dir.close().checked()
}
