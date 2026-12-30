//! Pinned child invocation and exact rustfmt projection of de-hidden documentation.
use core::time::Duration;
use std::path::Path;

use dashboard_runner::Options;
use serde_json::{Value, json};

use super::{ARM, BTreeMap, MAX_BYTES, PIN, PathBuf, path_text, sha};
use crate::quality_fixtures::{execute, inherited, json_lines};

/// Per-selector execution context. Changes apply only to supervised children.
pub(super) struct Tools {
    /// Checkout root that owns the formatting configuration.
    pub root: PathBuf,
    /// Working directory for Cargo and rustdoc.
    pub cwd: PathBuf,
    /// Parent environment before selector-specific additions.
    pub env: BTreeMap<String, String>,
    /// Commands with statuses and input digests, including failed attempts.
    pub commands: Vec<Value>,
    /// Effective directory and manifest seen by each real snippet compiler in the workspace regression.
    #[cfg(test)]
    pub snippet_locations: Vec<(PathBuf, Option<String>)>,
}

impl Tools {
    /// Return a fresh command history at workspace `cwd`, using source policies from `root`.
    ///
    /// Provider diagnostics require the workspace directory while package-relative examples retain their own
    /// manifest. See
    /// [`provider_workspace_and_package_inputs`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests/runtime.rs).
    ///
    /// # Errors
    /// Return invalid environment encodings.
    pub(super) fn new(
        root: &Path,
        cwd: &Path,
    ) -> Result<Self, String> {
        Ok(Self {
            root: root.to_owned(),
            cwd: cwd.to_owned(),
            env: inherited()?,
            commands: Vec::new(),
            #[cfg(test)]
            snippet_locations: Vec::new(),
        })
    }

    /// Return the effective documentation flags for `target`, preserving existing options. Set `testing` for libtest.
    ///
    /// Formatting must cover hidden imports in the same example that libtest executes. See
    /// [`discovery_format_execution_and_baseline`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests/runtime.rs).
    pub(super) fn flags(
        &self,
        target: &str,
        testing: bool,
    ) -> BTreeMap<String, String> {
        let mut values = self.env.clone();
        let (key, separator) = if values.contains_key("CARGO_ENCODED_RUSTDOCFLAGS") {
            ("CARGO_ENCODED_RUSTDOCFLAGS", "\u{1f}")
        } else {
            ("RUSTDOCFLAGS", " ")
        };
        let mut flags = Vec::new();
        if let Some(current) = self.env.get(key).filter(|text| !text.is_empty()) {
            flags.push(current.as_str());
        }
        flags.push("-Dwarnings");
        if target == ARM {
            flags.push("-Ctarget-cpu=cortex-m33");
        }
        if testing {
            flags.extend([
                "-Zunstable-options",
                "--display-doctest-warnings",
                "--doctest-build-arg=-Dwarnings",
            ]);
        }
        values.extend([(key.to_owned(), flags.join(separator))]);
        values
    }

    /// Run `args` under optional child `env` and `cwd`, forwarding `source` via stdin when present.
    /// Return stdout on success, or stderr only for an `expected` compiler failure.
    ///
    /// Provider diagnostics require the workspace directory while package-relative examples retain their own
    /// manifest. See
    /// [`provider_workspace_and_package_inputs`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests/runtime.rs).
    ///
    /// # Errors
    /// Return launcher, timeout, output, terminal status, UTF-8 and unexpected diagnostic failures.
    /// Retain the last 4,096 diagnostic characters in the private receipt on a status mismatch.
    pub(super) fn run(
        &mut self,
        mut args: Vec<String>,
        env: Option<&BTreeMap<String, String>>,
        cwd: Option<&Path>,
        source: Option<&str>,
        expected: bool,
    ) -> Result<String, String> {
        if args
            .first()
            .is_some_and(|action| matches!(action.as_str(), "cargo" | "rustdoc" | "rustfmt"))
        {
            args.insert(1, format!("+{PIN}"));
        }
        #[cfg(test)]
        if source.is_some() && args.last().is_some_and(|last| last == "-") {
            self.snippet_locations.push((
                cwd.unwrap_or(&self.cwd).to_owned(),
                env.unwrap_or(&self.env).get("CARGO_MANIFEST_DIR").cloned(),
            ));
        }
        let result = execute(
            &args,
            cwd.unwrap_or(&self.cwd),
            env.unwrap_or(&self.env),
            Options {
                timeout: Duration::from_mins(15),
                stdout_limit: MAX_BYTES,
                stderr_limit: MAX_BYTES,
                input: source.map(str::as_bytes),
                cancelled: None,
            },
        )?;
        let mut receipt = json!({"args":args,"status":result.status.code()});
        if let Some(input) = source {
            receipt
                .as_object_mut()
                .ok_or("invalid command receipt")?
                .extend([("stdin_sha256".into(), Value::String(sha(input.as_bytes())))]);
        }
        self.commands.push(receipt);
        let stdout = String::from_utf8(result.stdout).map_err(|error| format!("verification stdout UTF-8: {error}"))?;
        let stderr = String::from_utf8(result.stderr).map_err(|error| format!("verification stderr UTF-8: {error}"))?;
        if expected && result.status.code().is_some_and(|code| code != 0_i32) {
            return Ok(stderr);
        }
        if !result.status.success() || expected || matcher!(r"(?m)^\s*warning(?:\[.*?\])?:")?.is_match(&stderr) {
            let tail: String = stdout
                .chars()
                .chain(stderr.chars())
                .rev()
                .take(4096)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            self.commands
                .last_mut()
                .and_then(Value::as_object_mut)
                .ok_or("missing receipt")?
                .extend([("diagnostic_tail".into(), Value::String(tail.clone()))]);
            return Err(format!(
                "invalid documentation command status {} or diagnostics\n{tail}",
                result.status
            ));
        }
        Ok(stdout)
    }

    /// Run the Cargo subcommand `args` with `env`, returning each complete JSON event object.
    ///
    /// Formatting must cover hidden imports in the same example that libtest executes. See
    /// [`discovery_format_execution_and_baseline`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests/runtime.rs).
    ///
    /// # Errors
    /// Return process, status, encoding and malformed-event failures.
    pub(super) fn cargo(
        &mut self,
        mut args: Vec<String>,
        env: &BTreeMap<String, String>,
    ) -> Result<Vec<Value>, String> {
        args.insert(0, "cargo".into());
        json_lines(&self.run(args, Some(env), None, None, false)?)
    }

    /// Run pinned rustfmt on exact de-hidden `snippets` for the supplied `edition`, returning format status.
    ///
    /// Formatting must cover hidden imports in the same example that libtest executes. See
    /// [`discovery_format_execution_and_baseline`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests/runtime.rs).
    ///
    /// # Errors
    /// Reject command or newline-normalized line differences, reporting the owning example.
    pub(super) fn formatting(
        &mut self,
        snippets: &[(String, String)],
        edition: &str,
    ) -> Result<(), String> {
        if snippets.is_empty() {
            return Ok(());
        }
        let mut owners = Vec::new();
        let mut lines = Vec::new();
        for snippet in snippets {
            lines.push("//! ```rust".to_owned());
            for line in snippet.1.split('\n') {
                lines.push(if line.is_empty() {
                    "//!".into()
                } else {
                    format!("//! {line}")
                });
            }
            lines.extend(["//! ```".to_owned(), "//!".to_owned()]);
            owners.resize(lines.len(), &snippet.0);
        }
        let (last, body) = lines.split_last().ok_or("missing snippet text")?;
        if last != "//!" {
            return Err("invalid formatting boundary".into());
        }
        let source = format!("{}\n", body.join("\n"));
        let config = self.root.join("rustfmt.toml");
        let args = [
            "rustfmt",
            "--edition",
            edition,
            "--config-path",
            path_text(&config)?,
            "--emit",
            "stdout",
        ]
        .map(str::to_owned)
        .to_vec();
        let formatted = self.run(args, None, None, Some(&source), false)?;
        let mut actual = formatted.lines();
        for (index, original) in body.iter().enumerate() {
            if actual.next() != Some(original.as_str()) {
                return Err(format!(
                    "{}: Rust documentation formatting differs",
                    owners.get(index).ok_or("missing snippet owner")?
                ));
            }
        }
        if actual.next().is_some() {
            return Err(format!(
                "{}: formatter added unexpected lines",
                owners.last().ok_or("missing final owner")?
            ));
        }
        Ok(())
    }
}
