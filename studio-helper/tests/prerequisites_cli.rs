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
//! CLI exit/report contracts; invokes read-only help/check paths without installing tools.

/// Shared checked fixture diagnostics for fallible setup and comparisons.
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
#[cfg(test)]
pub mod checks;

#[cfg(test)]
mod tests {
    //! Exercise the public helper API with deterministic fixtures.
    use std::env::temp_dir;
    use std::process::{Command, id};

    use serde_json::{Value, from_slice};

    use super::checks::{Checked as _, check, check_eq};
    #[test]
    /// Help succeeds while unsupported --install on check exits with usage status 2.
    ///
    /// # Errors
    /// Return an error for fixture failure or an unexpected help or usage status.
    fn help_and_usage_are_distinct() -> Result<(), String> {
        let exe = env!("CARGO_BIN_EXE_studio-helper");
        let help = Command::new(exe).arg("--help").output().checked()?;
        check!(help.status.success());
        check!(String::from_utf8_lossy(&help.stdout).contains("check"));
        check_eq!(
            Command::new(exe)
                .args(["check", "--install"])
                .status()
                .checked()?
                .code(),
            Some(2_i32)
        );
        Ok(())
    }
    #[test]
    /// A nonexistent absolute repository exits 4 with schema1 ready=false; fixture requires an unused path.
    ///
    /// # Errors
    /// Return an error for fixture failure or a wrong exit code or falsely ready repository report.
    fn invalid_repository_is_not_ready() -> Result<(), String> {
        let missing = temp_dir().join(format!("studio-missing-repository-{}", id()));
        check!(!missing.exists());
        let output = Command::new(env!("CARGO_BIN_EXE_studio-helper"))
            .args(["check", "--json", "--repo"])
            .arg(missing)
            .output()
            .checked()?;
        check_eq!(output.status.code(), Some(4_i32));
        let report: Value = from_slice(&output.stdout).checked()?;
        check_eq!(report.get("ready").and_then(Value::as_bool), Some(false));
        check_eq!(report.get("schema_version").and_then(Value::as_u64), Some(1));
        Ok(())
    }
    #[test]
    /// Relative repository input is rejected as usage before platform prerequisite evaluation.
    ///
    /// # Errors
    /// Return an error for fixture failure or acceptance of a relative repository path.
    fn relative_repository_is_usage_error_on_every_host() -> Result<(), String> {
        let output = Command::new(env!("CARGO_BIN_EXE_studio-helper"))
            .args(["check", "--json", "--repo", "relative-repository"])
            .output()
            .checked()?;
        check_eq!(output.status.code(), Some(2_i32));
        Ok(())
    }
    #[cfg(not(windows))]
    #[test]
    /// Non-Windows checks report unsupported host and ready=false rather than native qualification.
    ///
    /// # Errors
    /// Return an error for fixture failure or unexpected native readiness on an unsupported platform.
    fn unsupported_host_does_not_claim_native_readiness() -> Result<(), String> {
        use std::path::Path;
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).parent().checked()?;
        let output = Command::new(env!("CARGO_BIN_EXE_studio-helper"))
            .args(["check", "--json", "--repo"])
            .arg(repo)
            .output()
            .checked()?;
        check_eq!(output.status.code(), Some(4_i32));
        let report: Value = from_slice(&output.stdout).checked()?;
        check_eq!(report.get("ready").and_then(Value::as_bool), Some(false));
        check!(report.get("checks").checked()?.as_array().checked()?.iter().any(|row| {
            row.get("id").and_then(Value::as_str) == Some("host")
                && row.get("status").and_then(Value::as_str) == Some("unsupported")
        }));
        Ok(())
    }
}
