//! Fixed, read-only prerequisite probes. Version evidence is not build/flash admission.
//!
//! # Examples
//!
//! ```
//! use std::path::Path;
//!
//! use studio_helper::prerequisites::check;
//!
//! let report = check(Path::new(""));
//!
//! assert_eq!(
//!     report
//!         .pointer("/checks/0/id")
//!         .and_then(serde_json::Value::as_str),
//!     Some("repository"),
//!     "stop at an invalid root"
//! );
//! ```
use std::ffi::{OsStr, OsString};
use std::io::{self, Error, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::{env, fs};

use serde_json::{Value, json};

use super::host::host;
use super::process::{ProcessContext, cleanup_failed};
use super::terminal;
/// Returns the canonical first absolute-PATH file named `name`, or None for absence/canonicalization failure.
///
/// An empty child PATH yields a missing rustup row in
/// [`missing_tools_are_individually_reported`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/tests/prerequisites_cli.rs).
fn find(name: &str) -> Option<PathBuf> { find_on_path(&env::var_os("PATH").unwrap_or_default(), name) }
/// Returns the canonical first file named `name` in absolute entries of PATH value `path`.
/// Relative entries/directories are skipped; canonicalization failure for the first matching file returns None.
///
/// A relative directory cannot shadow an absolute executable in
/// [`python_selection_supports_fallback_and_preserves_absolute_path_priority`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/prerequisites.rs).
fn find_on_path(
    path: &OsStr,
    name: &str,
) -> Option<PathBuf> {
    env::split_paths(path)
        .filter(|directory| directory.is_absolute())
        .map(|directory| directory.join(name))
        .find(|executable| executable.is_file())?
        .canonicalize()
        .ok()
}
/// Returns absolute-PATH python.exe, falling back to python3.exe only when that search fails; None means neither
/// resolved.
///
/// The Windows version fixture starts the selected Python interpreter in
/// [`exact_version_passes_and_wrong_version_fails`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/prerequisites.rs).
pub(super) fn python_executable() -> Option<PathBuf> { python_on_path(&env::var_os("PATH").unwrap_or_default()) }
/// Returns the canonical Python executable from PATH value `path`, searching all python.exe candidates before
/// python3.exe. None means no file could be resolved; this does not execute or validate Python.
///
/// The executable named `python.exe` outranks an earlier `python3.exe` in
/// [`python_selection_supports_fallback_and_preserves_absolute_path_priority`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/prerequisites.rs).
fn python_on_path(path: &OsStr) -> Option<PathBuf> {
    find_on_path(path, "python.exe").or_else(|| find_on_path(path, "python3.exe"))
}
/// Runs fixed executable `path` with `args` in `repo` under owned `process` supervision.
///
/// Returns trimmed stdout for exit zero; returns supervisor/cancellation/timeout/output or nonzero-exit diagnostics
/// otherwise. The caller restricts arguments to read-only probes; no shell interpolation occurs here.
///
/// An empty executable path fails before process creation in
/// [`failed_component_probes_are_all_reported`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/prerequisites.rs).
///
/// # Errors
/// Report supervision failures and nonzero or unavailable exit statuses.
fn probe(
    process: &mut ProcessContext,
    path: &Path,
    args: &[&str],
    repo: &Path,
) -> Result<String, String> {
    let output = process.run(path, args, repo)?;
    if output.code != Some(0_i32) {
        let status = output
            .code
            .map_or_else(|| "None".to_owned(), |code| format!("Some({code})"));
        return Err(format!("probe exited {status}: {}", output.stderr.trim()));
    }
    Ok(output.stdout.trim().to_owned())
}
/// Appends a prerequisite row to `rows`: stable `id`, `status`, observed `evidence`, corrective `setup` text and
/// `required` gate.
///
/// Inputs are private report construction values; this does not validate or execute setup
/// instructions.
///
/// A missing executable produces one required failure row in
/// [`missing_version_is_reported`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/prerequisites.rs).
fn row(
    rows: &mut Vec<Value>,
    id: &str,
    status: &str,
    evidence: String,
    setup: &str,
    required: bool,
) {
    rows.push(Value::Object(
        [
            ("id".to_owned(), Value::from(id)),
            ("stage".to_owned(), Value::from("prerequisites")),
            ("status".to_owned(), Value::from(status)),
            ("evidence".to_owned(), Value::String(evidence)),
            ("setup".to_owned(), Value::from(setup)),
            ("required".to_owned(), Value::Bool(required)),
        ]
        .into_iter()
        .collect(),
    ));
}

/// Exact version contract for one executable in the managed tool directory.
#[derive(Clone, Copy)]
struct Version<'spec> {
    /// Stable check identifier.
    id: &'spec str,
    /// Fixed read-only command arguments.
    args: &'spec [&'spec str],
    /// Required complete trimmed line.
    expected: &'spec str,
    /// Corrective message for missing, incompatible or failed probes.
    setup: &'spec str,
}

/// Append a required row to `rows` for `spec`. A missing `path` performs
/// no command. Otherwise use `process` to check that version in `repo`.
///
/// A suffixed older version fails the Windows exact-line check in
/// [`exact_version_passes_and_wrong_version_fails`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/prerequisites.rs).
fn version(
    process: &mut ProcessContext,
    rows: &mut Vec<Value>,
    spec: Version<'_>,
    path: Option<&Path>,
    repo: &Path,
) {
    let Version {
        id,
        args,
        expected,
        setup,
    } = spec;
    let Some(executable) = path else {
        row(
            rows,
            id,
            "missing",
            "Executable not found at the configured location".into(),
            setup,
            true,
        );
        return;
    };
    match probe(process, executable, args, repo) {
        Ok(observed) if observed.lines().any(|line| line.trim() == expected) => {
            row(
                rows,
                id,
                "passed",
                format!("{}: {observed}", executable.display()),
                "",
                true,
            );
        }
        Ok(observed) => {
            row(
                rows,
                id,
                "incompatible",
                format!("{}: expected {expected}; observed {observed}", executable.display()),
                setup,
                true,
            );
        }
        Err(error) => row(rows, id, "failed", error, setup, true),
    }
}

/// Return the only channel declared by `repo` in `rust-toolchain.toml`.
///
/// This checks the same ASCII date shape as the launcher, without calendar
/// validation or interpreting general TOML expressions. `nightly_requires_ascii_date_positions`
/// rejects extra hyphens, and `channel_declarations_are_unique` rejects duplicate pins.
///
/// A second assignment fails even when both quoted values match in
/// [`channel_declarations_are_unique`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/prerequisites.rs).
///
/// # Errors
/// Reject read failures, missing or duplicate channel assignments and malformed pins.
fn channel(repo: &Path) -> Result<String, String> {
    let text = fs::read_to_string(repo.join("rust-toolchain.toml")).map_err(|error| error.to_string())?;
    let mut declarations = text.lines().map(str::trim).filter(|line| {
        line.split_once('=')
            .is_some_and(|(key, _)| matches!(key.trim(), "channel" | "\"channel\"" | "'channel'"))
    });
    let selected = declarations.next().ok_or("No exact channel in rust-toolchain.toml")?;
    if declarations.next().is_some() {
        return Err("Duplicate channel in rust-toolchain.toml".into());
    }
    let value = selected
        .strip_prefix("channel = \"")
        .and_then(|quoted| quoted.strip_suffix('"'))
        .ok_or("No exact channel in rust-toolchain.toml")?;
    let date = value
        .strip_prefix("nightly-")
        .ok_or("Expected a dated nightly channel")?;
    if date.len() != 10
        || !date.bytes().enumerate().all(|(index, byte)| {
            match index {
                4 | 7 => byte == b'-',
                _ => byte.is_ascii_digit(),
            }
        })
    {
        return Err("Expected a dated nightly channel".into());
    }
    Ok(value.to_owned())
}
/// Returns read-only installed-tool evidence for `repo` using a fresh process context; failures appear in the JSON
/// report.
///
/// Canonicalizes the repository, probes native tools only on the supported host, and performs no
/// downloads/builds/USB commands. Report readiness covers installed versions only, not host linking, image admission or
/// device access.
///
/// # Examples
///
/// ```
/// use std::path::Path;
///
/// use studio_helper::prerequisites::check;
///
/// let report = check(Path::new(""));
///
/// assert_eq!(
///     report.get("ready").and_then(serde_json::Value::as_bool),
///     Some(false),
///     "an absent repository cannot qualify tools"
/// );
/// ```
#[inline]
#[must_use = "inspect readiness and each prerequisite row"]
pub fn check(repo: &Path) -> Value { check_with_process(&mut ProcessContext::default(), repo) }
/// Returns prerequisite JSON for `repo`, supervising fixed version/help probes through `process`.
///
/// Invalid repository/channel yields an early not-ready report. Later failures accumulate required rows.
/// A non-Unicode canonical path invalidates the report because JSON cannot identify its repository.
/// Cancellation/cleanup faults become probe failures, not an interrupted report. Tool/setup suggestions are text only
/// and are never executed.
///
/// A nonexistent absolute root returns a not-ready report before probing in
/// [`invalid_repository_is_not_ready`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/tests/prerequisites_cli.rs).
pub(super) fn check_with_process(
    process: &mut ProcessContext,
    repo: &Path,
) -> Value {
    let mut rows = Vec::new();
    let root = match repo.canonicalize() {
        Ok(candidate)
            if candidate.join("studio-helper/Cargo.toml").is_file()
                && candidate.join("configurator/Trunk.toml").is_file() =>
        {
            candidate
        }
        _ => {
            return json!({"schema_version":1_u8,"ready":false,"checks":[{"id":"repository","status":"missing","required":true,"evidence":"Pass --repo with an existing Studio repository"}]});
        }
    };
    let selected = match channel(&root) {
        Ok(observed) => observed,
        Err(error) => {
            return json!({"schema_version":1_u8,"ready":false,"checks":[{"id":"toolchain","status":"incompatible","required":true,"evidence":error}]});
        }
    };
    let (native, host_evidence) = host();
    row(
        &mut rows,
        "host",
        if native { "passed" } else { "unsupported" },
        host_evidence,
        "Use Windows 10/11 x64 for native checks; browser editing/export is independent",
        true,
    );
    if native {
        rust_tools(process, &mut rows, &root, &selected);
        python_version(process, &mut rows, &root);
        managed_tools(process, &mut rows, &root);
        windows_tools(process, &mut rows, &root);
    }
    for (id, message) in [
        ("host_link", "Actual MSVC host linking is checked during compilation"),
        (
            "llvm_arm_fixture",
            "Exact Cortex-M33/FPU decoder fixture remains the firmware/scripts/llvm_stack.py build-validation \
             adapter's responsibility",
        ),
        (
            "wasm_pipeline",
            "Trunk/wasm-bindgen/optimizer compatibility is checked by the explicit Studio build",
        ),
        (
            "device_access",
            "USB has not been enumerated or accessed; no flash readiness is asserted",
        ),
    ] {
        row(&mut rows, id, "not_checked", message.into(), "", false);
    }
    report_for(&root, &selected, rows)
}

/// Return the final evidence for canonical `root`, dated `selected` channel and ordered `rows`.
///
/// Never publish a lossy path or evidence tied to an ambiguous repository.
/// `non_unicode_root` exercises the unsupported Windows surrogate case.
///
/// A missing required tool prevents a ready report in
/// [`missing_tools_are_individually_reported`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/tests/prerequisites_cli.rs).
fn report_for(
    root: &Path,
    selected: &str,
    rows: Vec<Value>,
) -> Value {
    let Some(repository) = root.to_str() else {
        return json!({"schema_version":1_u8,"ready":false,"checks":[{"id":"repository","status":"incompatible","required":true,"evidence":"Repository path cannot be represented in UTF-8"}]});
    };
    let ready = rows.iter().all(|item| {
        item.get("required") == Some(&Value::Bool(false))
            || item.get("status").and_then(Value::as_str) == Some("passed")
    });
    Value::Object(
        [
            ("schema_version".to_owned(), Value::from(1_u8)),
            ("operation".to_owned(), Value::from("prerequisite_check")),
            ("ready".to_owned(), Value::Bool(ready)),
            (
                "readiness_scope".to_owned(),
                Value::from("installed_tool_versions_only"),
            ),
            ("native_build_flash_available".to_owned(), Value::Bool(cfg!(windows))),
            (
                "native_build_flash_scope".to_owned(),
                Value::from("adapter_routes_only_not_image_admission"),
            ),
            ("repository".to_owned(), Value::from(repository)),
            ("selected_toolchain".to_owned(), Value::from(selected)),
            ("checks".to_owned(), Value::Array(rows)),
        ]
        .into_iter()
        .collect(),
    )
}

/// Append Rust host, target and LLVM evidence to `rows` for `selected`.
/// Only `process` runs commands, using `repo` as the working directory.
///
/// An empty child PATH prevents rustup discovery on supported Windows in
/// [`missing_tools_are_individually_reported`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/tests/prerequisites_cli.rs).
fn rust_tools(
    process: &mut ProcessContext,
    rows: &mut Vec<Value>,
    repo: &Path,
    selected: &str,
) {
    let manager = find("rustup.exe");
    let rust_setup = format!(
        "rustup toolchain install {selected} --profile minimal --component llvm-tools-preview --component rustfmt \
         --component clippy --target thumbv8m.main-none-eabihf --target wasm32-unknown-unknown"
    );
    if let Some(rustup) = manager {
        let mut sysroot = None;
        for tool in ["rustc", "cargo"] {
            match probe(process, &rustup, &["which", "--toolchain", selected, tool], repo).and_then(|line| {
                let candidate = PathBuf::from(line);
                if candidate.is_absolute() && candidate.is_file() {
                    Ok(candidate)
                } else {
                    Err("rustup returned no installed absolute executable".into())
                }
            }) {
                Ok(path) => {
                    match probe(process, &path, &["--version", "--verbose"], repo) {
                        Ok(observed)
                            if tool == "cargo"
                                || observed.lines().any(|line| line == "host: x86_64-pc-windows-msvc") =>
                        {
                            row(
                                rows,
                                tool,
                                "passed",
                                format!("{}: {observed}", path.display()),
                                "",
                                true,
                            );
                        }
                        Ok(observed) => row(rows, tool, "incompatible", observed, &rust_setup, true),
                        Err(error) => row(rows, tool, "failed", error, &rust_setup, true),
                    }
                    if tool == "rustc" {
                        sysroot = probe(process, &path, &["--print", "sysroot"], repo)
                            .ok()
                            .map(PathBuf::from);
                    }
                }
                Err(error) => row(rows, tool, "missing", error, &rust_setup, true),
            }
        }
        installed_components(process, rows, repo, &rustup, selected, &rust_setup);
        if let Some(root) = sysroot.filter(|directory| directory.is_absolute()) {
            let llvm = root.join("lib/rustlib/x86_64-pc-windows-msvc/bin/llvm-objdump.exe");
            match probe(process, &llvm, &["--version"], repo) {
                Ok(observed) if observed.contains("arm") && observed.contains("thumb") => {
                    row(
                        rows,
                        "llvm_objdump",
                        "passed",
                        format!("{}: {observed}", llvm.display()),
                        "",
                        true,
                    );
                }
                Ok(observed) => row(rows, "llvm_objdump", "incompatible", observed, &rust_setup, true),
                Err(error) => row(rows, "llvm_objdump", "missing", error, &rust_setup, true),
            }
        } else {
            row(
                rows,
                "llvm_objdump",
                "missing",
                "Selected sysroot could not be resolved".into(),
                &rust_setup,
                true,
            );
        }
    } else {
        row(
            rows,
            "rustup",
            "missing",
            "rustup.exe not found on PATH".into(),
            "Install Rust using https://rustup.rs then run the displayed pinned toolchain setup",
            true,
        );
    }
}

/// Append target and component rows to `rows` from `rustup` and `selected`.
/// Use `process` in `repo` and include `rust_setup` for each missing item.
///
/// An unavailable manager leaves three failed checks in
/// [`failed_component_probes_are_all_reported`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/prerequisites.rs).
fn installed_components(
    process: &mut ProcessContext,
    rows: &mut Vec<Value>,
    repo: &Path,
    rustup: &Path,
    selected: &str,
    rust_setup: &str,
) {
    for (id, args, expected) in [
        (
            "arm_target",
            vec!["target", "list", "--installed", "--toolchain", selected],
            "thumbv8m.main-none-eabihf",
        ),
        (
            "wasm_target",
            vec!["target", "list", "--installed", "--toolchain", selected],
            "wasm32-unknown-unknown",
        ),
        (
            "llvm_component",
            vec!["component", "list", "--installed", "--toolchain", selected],
            "llvm-tools-x86_64-pc-windows-msvc",
        ),
    ] {
        match probe(process, rustup, &args, repo) {
            Ok(observed) if observed.lines().any(|line| line == expected) => {
                row(rows, id, "passed", expected.into(), "", true);
            }
            Ok(observed) => {
                row(
                    rows,
                    id,
                    "missing",
                    format!("Expected {expected}; installed: {observed}"),
                    rust_setup,
                    true,
                );
            }
            Err(error) => row(rows, id, "failed", error, rust_setup, true),
        }
    }
}

/// Check the preferred absolute Python executable under `process` in `repo`.
/// Append one required import/version result to `rows`.
///
/// An empty child PATH leaves the required Python check missing in
/// [`missing_tools_are_individually_reported`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/tests/prerequisites_cli.rs).
fn python_version(
    process: &mut ProcessContext,
    rows: &mut Vec<Value>,
    repo: &Path,
) {
    let python = python_executable();
    match python {
        Some(candidate) => {
            match probe(
                process,
                &candidate,
                &[
                    "-I",
                    "-B",
                    "-c",
                    "import sys,tomllib,json,hashlib,struct,subprocess; print(sys.version); sys.exit(0 if \
                     sys.version_info >= (3,11) else 1)",
                ],
                repo,
            ) {
                Ok(observed) => {
                    row(
                        rows,
                        "python",
                        "passed",
                        format!("{}: {observed}", candidate.display()),
                        "",
                        true,
                    );
                }
                Err(error) => {
                    row(
                        rows,
                        "python",
                        "failed",
                        error,
                        "Install Python >=3.11 from python.org and add it to PATH",
                        true,
                    );
                }
            }
        }
        None => {
            row(
                rows,
                "python",
                "missing",
                "Python executable not found".into(),
                "Install Python >=3.11 from python.org and add it to PATH",
                true,
            );
        }
    }
}

/// Run exact managed version and help queries through `process` at `repo`.
/// Append the results in tool order to `rows`. No device is enumerated.
///
/// An empty tool directory leaves the editor and converter unavailable in
/// [`missing_tools_are_individually_reported`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/tests/prerequisites_cli.rs).
fn managed_tools(
    process: &mut ProcessContext,
    rows: &mut Vec<Value>,
    repo: &Path,
) {
    let tools = repo.join("target/configurator-tools/bin");
    for (id, file, expected) in [
        ("trunk", "trunk.exe", "trunk 0.22.3"),
        ("wasm_bindgen", "wasm-bindgen.exe", "wasm-bindgen 0.2.131"),
    ] {
        let path = tools.join(file);
        version(
            process,
            rows,
            Version {
                id,
                args: &["--version"],
                expected,
                setup: "Run configurator/Studio.ps1 -Setup to install pinned editor tools",
            },
            path.is_file().then_some(path.as_path()),
            repo,
        );
    }
    let optimizer = tools.join("wasm-opt.exe");
    version(
        process,
        rows,
        Version {
            id: "wasm_opt",
            args: &["--version"],
            expected: "wasm-opt version 134 (version_134.a)",
            setup: "Run configurator/Studio.ps1 -Setup to install pinned Binaryen version_134.a",
        },
        optimizer.is_file().then_some(optimizer.as_path()),
        repo,
    );
    let picotool = repo.join("target/configurator-tools/bin/picotool.exe");
    version(
        process,
        rows,
        Version {
            id: "picotool",
            args: &["version", "-s"],
            expected: "2.3.1",
            setup: "Run configurator/Studio.ps1 -Setup to install pinned official picotool 2.3.1",
        },
        picotool.is_file().then_some(picotool.as_path()),
        repo,
    );
    if picotool.is_file() {
        match probe(process, &picotool, &["help", "load"], repo) {
            Ok(observed) if observed.contains("--ignore-partitions") => {
                row(
                    rows,
                    "picotool_load_help",
                    "passed",
                    "load help advertises --ignore-partitions; no USB access attempted".into(),
                    "",
                    true,
                );
            }
            Ok(observed) => {
                row(
                    rows,
                    "picotool_load_help",
                    "incompatible",
                    observed,
                    "Use the official USB-enabled picotool 2.3.1 build",
                    true,
                );
            }
            Err(error) => {
                row(
                    rows,
                    "picotool_load_help",
                    "failed",
                    error,
                    "Use official picotool 2.3.1",
                    true,
                );
            }
        }
    }
}

/// Append Visual Studio registration and SDK library checks to `rows`.
/// Use `process` at `repo` only for the fixed installer query.
///
/// A redirected installer root has neither the compiler locator nor SDK in
/// [`missing_tools_are_individually_reported`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/tests/prerequisites_cli.rs).
fn windows_tools(
    process: &mut ProcessContext,
    rows: &mut Vec<Value>,
    repo: &Path,
) {
    let vswhere = env::var_os("ProgramFiles(x86)")
        .map(PathBuf::from)
        .map(|candidate| candidate.join("Microsoft Visual Studio/Installer/vswhere.exe"));
    match vswhere.filter(|candidate| candidate.is_file()) {
        Some(candidate) => {
            match probe(
                process,
                &candidate,
                &[
                    "-latest",
                    "-products",
                    "*",
                    "-requires",
                    "Microsoft.VisualStudio.Component.VC.Tools.x86.x64",
                    "-property",
                    "installationPath",
                ],
                repo,
            ) {
                Ok(observed) if !observed.is_empty() => {
                    row(
                        rows,
                        "msvc",
                        "passed",
                        format!("Visual Studio C++ x64/x86 tools registered at {observed}; host link not exercised"),
                        "",
                        true,
                    );
                }
                _ => {
                    row(
                        rows,
                        "msvc",
                        "missing",
                        "No registered Visual Studio C++ toolset".into(),
                        "Install Visual Studio Build Tools Desktop development with C++, including Windows SDK",
                        true,
                    );
                }
            }
        }
        None => {
            row(
                rows,
                "msvc",
                "missing",
                "Visual Studio installer discovery tool not found".into(),
                "Install Visual Studio Build Tools Desktop development with C++, including Windows SDK",
                true,
            );
        }
    }
    let sdk = env::var_os("ProgramFiles(x86)")
        .map(PathBuf::from)
        .map(|candidate| candidate.join("Windows Kits/10/Lib"));
    let sdk_present = sdk
        .and_then(|candidate| fs::read_dir(candidate).ok())
        .is_some_and(|entries| {
            entries.filter_map(Result::ok).any(|entry| {
                entry.path().join("um/x64/kernel32.lib").is_file() && entry.path().join("ucrt/x64/ucrt.lib").is_file()
            })
        });
    row(
        rows,
        "windows_sdk",
        if sdk_present { "passed" } else { "missing" },
        "Checked Windows Kits/10/Lib for x64 kernel32.lib and ucrt.lib".into(),
        "Install the Windows SDK through Visual Studio Build Tools",
        true,
    );
}

/// Report command usage or prerequisite evidence for `args` excluding the program name.
///
/// Return 0 for help or readiness, 2 for usage, 4 for unavailable checks or
/// output failure and 70 when process cleanup failed.
///
/// A supplied repository must be absolute. Unknown or repeated options are
/// rejected before any probe. Tool checks never build, install or access USB.
///
/// # Examples
///
/// ```
/// use std::ffi::OsString;
///
/// use studio_helper::prerequisites::cli;
///
/// let usage = cli(["check", "--repo", "relative"].map(OsString::from));
/// assert_eq!(usage, 2_i32, "reject a relative repository before probing");
/// ```
#[inline]
pub fn cli<Args>(args: Args) -> i32
where
    Args: IntoIterator<Item = OsString>,
{
    match execute(args, &mut io::stdout(), &mut io::stderr()) {
        Ok(code) => code,
        Err(failure) => {
            terminal::event(true, "prerequisite output", &failure.error.to_string());
            failure.status
        }
    }
}

/// A failed write cannot turn a missing check into a successful report.
struct OutputFailure {
    /// Usage and process-cleanup results retain their original severity.
    status: i32,
    /// Stream or report serialization failure.
    error: Error,
}

/// Write `message` to `errors` and return usage status 2.
///
/// A closed stderr still gives an unknown command status 2 in
/// [`report_failure`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/prerequisites.rs).
///
/// # Errors
/// Return the diagnostic write failure together with status 2.
fn usage<Writer>(
    errors: &mut Writer,
    message: &str,
) -> Result<i32, OutputFailure>
where
    Writer: Write,
{
    writeln!(errors, "{message}").map_err(|error| OutputFailure { status: 2, error })?;
    Ok(2)
}

/// Parse `args` into an optional explicit repository and output mode.
/// Send help/results to `output` and usage errors to `errors`. Return the command status.
///
/// Duplicate output flags fail before any tool probe in
/// [`strict_cli`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/prerequisites.rs).
///
/// # Errors
/// Return the failed stream operation and its nonzero status.
fn execute<Args, Out, ErrOut>(
    args: Args,
    output: &mut Out,
    errors: &mut ErrOut,
) -> Result<i32, OutputFailure>
where
    Args: IntoIterator<Item = OsString>,
    Out: Write,
    ErrOut: Write,
{
    let mut options = args.into_iter();
    let command = options.next();
    if command.as_deref().is_some_and(|name| name == "--help" || name == "-h") && options.next().is_none() {
        writeln!(
            output,
            "studio-helper check [--json] [--repo <absolute repository>]\nRead-only tool checks. Exit 0: installed \
             prerequisites pass; 4: missing/incompatible; 2: usage. No builds, downloads or USB access."
        )
        .and_then(|()| output.flush())
        .map_err(|error| OutputFailure { status: 4, error })?;
        return Ok(0);
    }
    if command.as_deref() != Some(OsStr::new("check")) {
        return usage(
            errors,
            "Usage: studio-helper check [--json] [--repo <absolute repository>]",
        );
    }
    let mut repository = None;
    let mut json_output = false;
    while let Some(option) = options.next() {
        if option == "--json" && !json_output {
            json_output = true;
        } else if option == "--repo" && repository.is_none() {
            let Some(name) = options.next() else {
                return usage(errors, "Unknown or duplicate check option");
            };
            let path = PathBuf::from(name);
            if !path.is_absolute() {
                return usage(errors, "--repo must be absolute");
            }
            repository = Some(path);
        } else {
            return usage(errors, "Unknown or duplicate check option");
        }
    }
    let repo = repository
        .map_or_else(env::current_dir, Ok)
        .map_err(|error| OutputFailure { status: 4, error })?;
    let report = check(&repo);
    let written = write_report(output, &report, json_output).and_then(|()| output.flush());
    let fatal = cleanup_failed();
    written.map_err(|error| {
        OutputFailure {
            status: if fatal { 70 } else { 4 },
            error,
        }
    })?;
    Ok(if fatal {
        70
    } else if report.get("ready").and_then(Value::as_bool) == Some(true) {
        0
    } else {
        4
    })
}

/// Write `report` to `output` in pretty JSON when `json_output` is true,
/// otherwise use the legacy line format. Return success after the final newline.
///
/// An incomplete check row produces an invalid-data error in
/// [`report_failure`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/codex/strict-nightly/studio-helper/src/native/prerequisites.rs).
///
/// # Errors
/// Reject malformed rows, serialization errors or partial writes.
fn write_report<Writer>(
    output: &mut Writer,
    report: &Value,
    json_output: bool,
) -> io::Result<()>
where
    Writer: Write,
{
    if json_output {
        serde_json::to_writer_pretty(&mut *output, report)?;
        return writeln!(output);
    }
    writeln!(output, "Studio prerequisite check (read-only)")?;
    if let Some(pin) = report.get("selected_toolchain").and_then(Value::as_str) {
        writeln!(output, "Selected toolchain: {pin}")?;
    }
    let checks = report
        .get("checks")
        .and_then(Value::as_array)
        .ok_or_else(|| Error::new(ErrorKind::InvalidData, "Missing prerequisite checks"))?;
    for item in checks {
        let field = |key: &str| {
            item.get(key)
                .and_then(Value::as_str)
                .ok_or_else(|| Error::new(ErrorKind::InvalidData, format!("Invalid prerequisite field {key}")))
        };
        let status = field("status")?;
        writeln!(output, "[{status}] {}: {}", field("id")?, field("evidence")?)?;
        if let Some(setup) = item
            .get("setup")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            && status != "passed"
        {
            writeln!(output, "  Setup: {setup}")?;
        }
    }
    writeln!(
        output,
        "This check covers installed tools only. Builds validate artifacts; Flash separately requires device \
         inspection and board acknowledgement."
    )
}
#[cfg(test)]
/// Executable selection, exact-version classification and CLI rejection regressions.
mod tests {
    use core::sync::atomic::{AtomicUsize, Ordering};
    use std::env::temp_dir;
    use std::process::id;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::super::file_locks::create_exclusive;
    #[cfg(windows)]
    use super::python_executable;
    use super::{
        OsStr,
        OsString,
        Path,
        ProcessContext,
        Value,
        Version,
        channel,
        cli,
        env,
        execute,
        fs,
        python_on_path,
        version,
        write_report,
    };
    use crate::fixture_checks::{Checked as _, check, check_eq};

    /// Return the channel parsing result for an isolated `text` toolchain specification.
    ///
    /// # Errors
    /// Return fixture I/O and parser diagnostics. Files are removed before the result is checked.
    fn channel_file(text: &str) -> Result<Result<String, String>, String> {
        /// Separate concurrent fixture names on hosts with a coarse clock.
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = temp_dir().join(format!(
            "studio-channel-{}-{}-{}",
            id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
            SystemTime::now().duration_since(UNIX_EPOCH).checked()?.as_nanos()
        ));
        create_exclusive(&path).checked()?;
        let pin = path.join("rust-toolchain.toml");
        fs::write(&pin, text).checked()?;
        let result = channel(&path);
        fs::remove_file(pin).checked()?;
        fs::remove_dir(path).checked()?;
        Ok(result)
    }

    /// Admit only ASCII digits in each date component.
    ///
    /// # Errors
    /// Return an error if punctuation replaces digits or separators move within the pin.
    #[test]
    fn nightly_requires_ascii_date_positions() -> Result<(), String> {
        let valid = channel_file("[toolchain]\r\nchannel = \"nightly-2026-12-27\"\r\n")??;
        check_eq!(valid, "nightly-2026-12-27");
        for bad in [
            "nightly-2026--2-27",
            "nightly-2026122720",
            "nightly-2-26-12-27",
            "nightly-2026-12-2-",
            "nightly-2026-1-227",
            "nightly-2026-12-27x",
            "nightly-2026-12-2\u{ff11}",
        ] {
            check!(
                channel_file(&format!("[toolchain]\nchannel = \"{bad}\"\n"))?.is_err(),
                "accepted {bad}"
            );
        }
        Ok(())
    }

    /// Reject a duplicate assignment even if its value matches.
    ///
    /// # Errors
    /// Return an error if a second declaration can override or shadow the selected channel.
    #[test]
    fn channel_declarations_are_unique() -> Result<(), String> {
        let pin = "channel = \"nightly-2026-12-27\"";
        for extra in [
            pin,
            "channel = \"nightly-2026-12-28\"",
            "channel=\"stable\"",
            "channel = 1",
        ] {
            check!(
                channel_file(&format!("[toolchain]\n{pin}\n{extra}"))?.is_err(),
                "accepted duplicate {extra}"
            );
        }
        check_eq!(
            channel_file(&format!("[toolchain]\n# {pin}\n{pin}"))??,
            "nightly-2026-12-27"
        );
        Ok(())
    }
    #[test]
    /// Relative PATH entries/directories are ignored and python.exe globally outranks the python3.exe fallback.
    ///
    /// # Errors
    /// Return a failed operation or a violated assertion with its location.
    fn python_selection_supports_fallback_and_preserves_absolute_path_priority() -> Result<(), String> {
        let root = temp_dir().join(format!(
            "studio-python-selection-{}-{}",
            id(),
            SystemTime::now().duration_since(UNIX_EPOCH).checked()?.as_nanos()
        ));
        let first = root.join("first");
        let second = root.join("second");
        fs::create_dir_all(&first).checked()?;
        fs::create_dir_all(&second).checked()?;
        let path = env::join_paths([Path::new("relative-entry"), &first, &second]).checked()?;
        check!(python_on_path(&path).is_none());
        check!(python_on_path(OsStr::new("")).is_none());
        create_exclusive(&first.join("python.exe")).checked()?;
        fs::write(first.join("python3.exe"), b"selection fixture only").checked()?;
        check_eq!(
            python_on_path(&path),
            Some(first.join("python3.exe").canonicalize().checked()?)
        );
        fs::write(second.join("python.exe"), b"preferred executable").checked()?;
        check_eq!(
            python_on_path(&path),
            Some(second.join("python.exe").canonicalize().checked()?)
        );
        fs::remove_dir(first.join("python.exe")).checked()?;
        fs::write(first.join("python.exe"), b"earlier executable").checked()?;
        check_eq!(
            python_on_path(&path),
            Some(first.join("python.exe").canonicalize().checked()?)
        );
        check!(root.starts_with(temp_dir()));
        fs::remove_dir_all(root).checked()?;
        Ok(())
    }

    /// Failure to start rustup must retain both target checks and the LLVM component check.
    ///
    /// # Errors
    /// Return fixture or row mismatches if the unavailable executable hides a check.
    #[test]
    fn failed_component_probes_are_all_reported() -> Result<(), String> {
        let mut rows = Vec::new();
        // An empty executable path cannot select any installed tool.
        super::installed_components(
            &mut ProcessContext::default(),
            &mut rows,
            &env::current_dir().checked()?,
            Path::new(""),
            "nightly-2026-12-27",
            "install selected toolchain",
        );
        let expected = ["arm_target", "wasm_target", "llvm_component"];
        check_eq!(rows.len(), expected.len());
        for (item, name) in rows.iter().zip(expected) {
            check_eq!(item.get("id").and_then(Value::as_str), Some(name));
            check_eq!(item.get("status").and_then(Value::as_str), Some("failed"));
            check_eq!(item.get("required").and_then(Value::as_bool), Some(true));
            check_eq!(
                item.get("setup").and_then(Value::as_str),
                Some("install selected toolchain")
            );
        }
        Ok(())
    }
    /// Missing executable yields a required missing row without starting a process.
    ///
    /// # Errors
    /// Return a failed operation or a violated assertion with its location.
    #[test]
    fn missing_version_is_reported() -> Result<(), String> {
        let mut rows = Vec::new();
        version(
            &mut ProcessContext::default(),
            &mut rows,
            Version {
                id: "missing",
                args: &[],
                expected: "wanted",
                setup: "install",
            },
            None,
            Path::new("C:/"),
        );
        check_eq!(
            rows.first().and_then(|item| item.get("status")).and_then(Value::as_str),
            Some("missing")
        );
        Ok(())
    }
    #[cfg(windows)]
    #[test]
    /// Real supervised Python output passes only the exact pinned version line, rejecting a suffixed older version.
    ///
    /// # Errors
    /// Return a failed operation or a violated assertion with its location.
    fn exact_version_passes_and_wrong_version_fails() -> Result<(), String> {
        let process = &mut ProcessContext::default();
        let python = python_executable().checked()?;
        let repo = env::current_dir().checked()?;
        for (observed, expected_status) in [("2.3.1", "passed"), ("2.2.0-a4", "incompatible")] {
            let script = format!("print('{observed}')");
            let mut rows = Vec::new();
            version(
                process,
                &mut rows,
                Version {
                    id: "fixture",
                    args: &["-I", "-c", &script],
                    expected: "2.3.1",
                    setup: "install pinned version",
                },
                Some(&python),
                &repo,
            );
            check_eq!(
                rows.first().and_then(|item| item.get("status")).and_then(Value::as_str),
                Some(expected_status)
            );
        }
        Ok(())
    }
    #[test]
    /// Relative explicit repositories and duplicate JSON flags are usage errors before native probes.
    ///
    /// # Errors
    /// Return a failed operation or a violated assertion with its location.
    fn strict_cli() -> Result<(), String> {
        check_eq!(cli(["check", "--repo", "relative"].map(OsString::from)), 2_i32);
        check_eq!(cli(["check", "--json", "--json"].map(OsString::from)), 2_i32);
        Ok(())
    }

    /// Broken streams retain nonzero statuses and malformed check rows fail human display.
    ///
    /// # Errors
    /// Return a failure if reporting masks a write or field error.
    #[test]
    fn report_failure() -> Result<(), String> {
        let mut buffer = Vec::new();
        let mut closed: &mut [u8] = &mut [];
        let help = execute(["-h"].map(OsString::from), &mut closed, &mut buffer);
        check_eq!(help.err().checked()?.status, 4_i32);
        let invalid = execute(["unknown"].map(OsString::from), &mut buffer, &mut closed);
        check_eq!(invalid.err().checked()?.status, 2_i32);
        check!(buffer.is_empty());
        let incomplete = serde_json::json!({"checks":[{"status":"missing"}]});
        check_eq!(
            write_report(&mut buffer, &incomplete, false).err().checked()?.kind(),
            super::ErrorKind::InvalidData
        );
        Ok(())
    }

    /// An unpaired surrogate cannot identify a repository in JSON.
    ///
    /// # Errors
    /// Return an error if the report claims readiness or loses the incompatible path diagnosis.
    #[cfg(windows)]
    #[test]
    fn non_unicode_root() -> Result<(), String> {
        use std::os::windows::ffi::OsStringExt as _;
        let root = OsString::from_wide(&[0xD800]);
        let report = super::report_for(Path::new(&root), "nightly-2026-12-27", Vec::new());
        check_eq!(report.get("ready").and_then(Value::as_bool), Some(false));
        check_eq!(
            report.pointer("/checks/0/id").and_then(Value::as_str),
            Some("repository")
        );
        check_eq!(
            report.pointer("/checks/0/status").and_then(Value::as_str),
            Some("incompatible")
        );
        check!(report.get("repository").is_none());
        Ok(())
    }
}
