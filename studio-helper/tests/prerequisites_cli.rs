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
    /// An isolated repository and empty child PATH must report every missing native tool.
    ///
    /// The child alone sees a redirected installer root and empty PATH. No
    /// developer tools are discovered, installed or launched by this check.
    ///
    /// # Errors
    /// Return fixture, cleanup, process, parsing or readiness discrepancies.
    #[cfg(windows)]
    #[test]
    fn missing_tools_are_individually_reported() -> Result<(), String> {
        use std::fs::{self, DirBuilder};
        use std::time::{SystemTime, UNIX_EPOCH};

        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).checked()?.as_nanos();
        let repo = temp_dir().join(format!("studio-tools-{}-{stamp}", id()));
        let helper = repo.join("studio-helper");
        let editor = repo.join("configurator");
        let manifest = helper.join("Cargo.toml");
        let trunk = editor.join("Trunk.toml");
        let toolchain = repo.join("rust-toolchain.toml");
        for directory in [&repo, &helper, &editor] {
            DirBuilder::new().recursive(false).create(directory).checked()?;
        }
        fs::write(&manifest, b"").checked()?;
        fs::write(&trunk, b"").checked()?;
        fs::write(&toolchain, b"[toolchain]\nchannel = \"nightly-2026-12-27\"\n").checked()?;
        let result = Command::new(env!("CARGO_BIN_EXE_studio-helper"))
            .args(["check", "--json", "--repo"])
            .arg(&repo)
            .env("PATH", "")
            .env("ProgramFiles(x86)", &repo)
            .current_dir(&repo)
            .output();
        for file in [manifest, trunk, toolchain] {
            fs::remove_file(file).checked()?;
        }
        for directory in [helper, editor, repo] {
            fs::remove_dir(directory).checked()?;
        }
        let output = result.checked()?;
        check_eq!(output.status.code(), Some(4_i32));
        let report: Value = from_slice(&output.stdout).checked()?;
        check_eq!(report.get("ready").and_then(Value::as_bool), Some(false));
        check_eq!(
            report.get("selected_toolchain").and_then(Value::as_str),
            Some("nightly-2026-12-27")
        );
        let rows = report.get("checks").and_then(Value::as_array).checked()?;
        let row = |name: &str| {
            rows.iter()
                .find(|item| item.get("id").and_then(Value::as_str) == Some(name))
        };
        let host = row("host").checked()?.get("status").and_then(Value::as_str).checked()?;
        check!(matches!(host, "passed" | "unsupported"));
        for tool in [
            "rustup",
            "dashboard_tools",
            "trunk",
            "wasm_bindgen",
            "wasm_opt",
            "picotool",
            "msvc",
            "windows_sdk",
        ] {
            if host == "passed" {
                let item = row(tool).checked()?;
                check_eq!(
                    item.get("status").and_then(Value::as_str),
                    Some("missing"),
                    "tool {tool}"
                );
                check_eq!(item.get("required").and_then(Value::as_bool), Some(true), "tool {tool}");
            } else {
                check!(row(tool).is_none(), "unsupported host ran {tool}");
            }
        }
        check!(
            row("python").is_none(),
            "installation no longer depends on a Python runtime"
        );
        check_eq!(
            row("device_access").checked()?.get("status").and_then(Value::as_str),
            Some("not_checked")
        );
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
