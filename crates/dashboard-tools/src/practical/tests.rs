//! Independent tests of option and memory binding before accepting a download.
use serde_json::json;

use super::{options_match, verify_memory};
use crate::checks::check;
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
