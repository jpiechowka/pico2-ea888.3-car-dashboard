//! Git-based Ruff and strict Mypy coverage of remaining research and vendor scripts.
//! Use the selected CI interpreter without executing a local inventory script.
use alloc::collections::BTreeSet;
use core::time::Duration;
use std::env;
use std::ffi::{OsStr, OsString};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf, absolute};
use std::process::{Command, ExitCode};

use dashboard_runner::{Options, run_bounded};

use crate::{event, files, log, output};

/// Maximum bytes accepted from the complete NUL-delimited Git listing.
const LIST_LIMIT: usize = 4 * 1024 * 1024;
/// Supported checks. Choose an interpreter explicitly to bind CI to its hash-locked environment.
const USAGE: &str =
    "usage: dashboard-tools check-python lint|format|mypy|list [--platform win32|linux] [--python PATH]";

/// Return distinct absolute trusted file names from Git's `listing` relative to `root`.
/// Leading hyphens are safe because only absolute paths are passed to the tools.
///
/// Traversal, truncation and the 4096-entry boundary are checked before tool invocation.
/// See [`check_python::tests::invalid_inventory`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/check_python.rs).
///
/// # Errors
/// Return an inventory, UTF-8, path, link, file type or containment violation.
fn source_paths(
    root: &Path,
    listing: &[u8],
) -> Result<BTreeSet<PathBuf>, String> {
    if listing.len() > LIST_LIMIT {
        return Err("oversized Python inventory".into());
    }
    let bytes = listing.strip_suffix(&[0]).ok_or("invalid Python inventory")?;
    let text = str::from_utf8(bytes).map_err(|error| error.to_string())?;
    let absolute = absolute(root).map_err(|error| error.to_string())?;
    let canonical = absolute.canonicalize().map_err(|error| error.to_string())?;
    let mut files = BTreeSet::new();
    for (index, name) in text.split('\0').enumerate() {
        if index >= 4096 {
            return Err("Python inventory exceeds 4096 entries".into());
        }
        if name.contains(['\\', ':'])
            || name.chars().any(char::is_control)
            || name.split('/').any(|part| matches!(part, "" | "." | ".."))
            || Path::new(name).extension() != Some(OsStr::new("py"))
        {
            return Err("invalid Python source path".into());
        }
        let path = absolute.join(name);
        if !path.symlink_metadata().is_ok_and(|entry| entry.is_file())
            || !path
                .canonicalize()
                .is_ok_and(|resolved| resolved.starts_with(&canonical))
        {
            return Err(format!("Python source missing or outside the repository: {name}"));
        }
        let _added = files.insert(path);
    }
    Ok(files)
}

/// Parsed CLI before any file enumeration or interpreter launch.
struct Mode<'args> {
    /// One supported action, including `list` which never invokes a Python interpreter.
    tool: &'args str,
    /// Optional Mypy platform override. The other actions retain their platform-independent behavior.
    platform: Option<&'args str>,
    /// Optional executable including its directory, without extra arguments.
    python: Option<&'args OsStr>,
}

impl<'args> Mode<'args> {
    /// Return one validated action from `args`.
    ///
    /// Only the documented platform names and nonduplicated options are accepted.
    /// See [`check_python::tests::dispatch`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/check_python.rs).
    ///
    /// # Errors
    /// Return a usage diagnostic on missing or duplicated options.
    fn parse(args: &'args [OsString]) -> Result<Self, String> {
        let mut words = args.iter();
        let Some(tool @ ("mypy" | "lint" | "format" | "list")) = words.next().and_then(|word| word.to_str()) else {
            return Err(USAGE.into());
        };
        let mut mode = Self {
            tool,
            platform: None,
            python: None,
        };
        while let Some(key) = words.next() {
            let value = words.next().filter(|arg| !arg.is_empty()).ok_or(USAGE)?;
            match key.to_str() {
                Some("--platform") if mode.platform.is_none() && (value == "win32" || value == "linux") => {
                    mode.platform = value.to_str();
                }
                Some("--python") if mode.python.is_none() => mode.python = Some(value),
                _ => return Err(USAGE.into()),
            }
        }
        Ok(mode)
    }

    /// Return the selected module invocation rooted at `root`, keeping the executable separate from its arguments.
    ///
    /// The selected interpreter stays separate from module arguments and strict Mypy flags.
    /// See [`check_python::tests::dispatch`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/check_python.rs).
    ///
    /// # Errors
    /// Reject an empty interpreter setting and any action that cannot run a quality tool.
    fn command(
        &self,
        root: &Path,
    ) -> Result<Command, String> {
        let interpreter = self
            .python
            .map(OsStr::to_owned)
            .or_else(|| env::var_os("PYTHON"))
            .unwrap_or_else(|| OsString::from("python"));
        if interpreter.is_empty() {
            return Err("empty Python interpreter setting".into());
        }
        let mut child = Command::new(interpreter);
        let _module = child.current_dir(root).arg("-m");
        match self.tool {
            "mypy" => {
                let _strict = child.args(["mypy", "--strict", "--follow-imports=normal"]);
                if let Some(target) = self.platform {
                    let _platform = child.args(["--platform", target]);
                }
            }
            "lint" => {
                let _lint = child.args(["ruff", "check"]);
            }
            "format" => {
                let _format = child.args(["ruff", "format", "--check"]);
            }
            _ => return Err(USAGE.into()),
        }
        Ok(child)
    }
}

/// Return all `paths` under `root` as LF-delimited relative POSIX names without a trailing newline.
///
/// A leading dash and a nested path containing spaces survive the relative listing.
/// See [`check_python::tests::coverage`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/check_python.rs).
///
/// # Errors
/// Return an unexpected path or encoding failure before exposing a partial list.
fn list(
    root: &Path,
    paths: &BTreeSet<PathBuf>,
) -> Result<String, String> {
    let mut names = Vec::new();
    for path in paths {
        let name = path
            .strip_prefix(root)
            .ok()
            .and_then(Path::to_str)
            .ok_or("invalid listed path")?;
        names.push(name.replace('\\', "/"));
    }
    Ok(names.join("\n"))
}

/// Check remaining research and imported scripts selected by `args`. Return the quality tool's portable status.
///
/// Invalid actions are rejected before Git enumeration or Python startup.
/// See [`check_python::tests::dispatch`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/check_python.rs).
///
/// # Errors
/// Return enumeration, inventory, interruption, stream, deadline or process errors.
pub(crate) fn run(args: &[OsString]) -> Result<ExitCode, String> {
    let mode = Mode::parse(args)?;
    let root = env::current_dir().map_err(|error| error.to_string())?;
    let _verified = files::repo(&root)?;
    let _subscription = dashboard_runner::cancellation()?;
    let listing = run_bounded(
        Command::new("git").current_dir(&root).args([
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
            "--",
            "*.py",
        ]),
        Options {
            timeout: Duration::from_secs(15),
            stdout_limit: LIST_LIMIT,
            stderr_limit: 0x0001_0000,
            ..Options::default()
        },
    )
    .map_err(|error| format!("Python inventory: {error}"))?;
    if !listing.status.success() {
        return Err(format!("cannot inventory Python sources, {}", listing.status));
    }
    let paths = source_paths(&root, &listing.stdout)?;
    event(
        "check-python",
        "inventory",
        format_args!("action={} sources={}", mode.tool, paths.len()),
    )?;
    if mode.tool == "list" {
        output(list(&root, &paths)?.as_bytes())?;
        return Ok(ExitCode::SUCCESS);
    }
    let report = run_bounded(
        mode.command(&root)?.args(&paths),
        Options {
            timeout: Duration::from_secs(600),
            stdout_limit: 8 * 1024 * 1024,
            stderr_limit: 1024 * 1024,
            ..Options::default()
        },
    )
    .map_err(|error| format!("Python quality check: {error}"))?;
    let mut target = io::stdout().lock();
    target
        .write_all(&report.stdout)
        .and_then(|()| target.flush())
        .map_err(|error| format!("stdout: {error}"))?;
    if report.status.success() {
        event(
            "check-python",
            "complete",
            format_args!("action={} checked={}", mode.tool, paths.len()),
        )?;
        Ok(ExitCode::SUCCESS)
    } else {
        log::failure("check-python", &format!("{} {}", mode.tool, report.status))?;
        Ok(report
            .status
            .code()
            .and_then(|code| u8::try_from(code).ok())
            .map_or(ExitCode::FAILURE, ExitCode::from))
    }
}

#[cfg(test)]
mod tests {
    //! Git inventory and argument dispatch without a Python runtime.
    use alloc::collections::BTreeSet;
    use std::ffi::{OsStr, OsString};
    use std::fs;
    use std::path::Path;

    use super::{LIST_LIMIT, Mode, list, run, source_paths};
    use crate::checks::{Checked as _, check, check_eq};

    /// Verify tracking status, directory depth and option-like names cannot omit a real file.
    ///
    /// # Errors
    /// Return any staging, listing, duplicate handling or absolute path error.
    #[test]
    fn coverage() -> Result<(), String> {
        let repo = tempfile::tempdir().checked()?;
        let root = repo.path();
        let names = [
            "new.py",
            "vendor/generate.py",
            "tests/test_case.py",
            "-option.py",
            "research/space here.py",
        ];
        let expected = names.map(|name| root.join(name)).into_iter().collect::<BTreeSet<_>>();
        for path in &expected {
            fs::create_dir_all(path.parent().checked()?).checked()?;
            fs::write(path, []).checked()?;
        }
        let listing = format!("{}\0new.py\0", names.join("\0"));
        let selected = source_paths(root, listing.as_bytes())?;
        check_eq!(selected, expected);
        check_eq!(
            list(root, &selected)?,
            "-option.py\nnew.py\nresearch/space here.py\ntests/test_case.py\nvendor/generate.py"
        );
        check!(selected.iter().all(|path| path.is_absolute()));
        repo.close().checked()
    }

    /// Reject malformed records, truncated, untrusted or oversized input before launching any module.
    ///
    /// # Errors
    /// Return a staging error or an admitted invalid listing.
    #[test]
    fn invalid_inventory() -> Result<(), String> {
        let repo = tempfile::tempdir().checked()?;
        let root = repo.path();
        fs::write(root.join("a.py"), []).checked()?;
        for listing in [
            b"".as_slice(),
            b"a.py",
            b"\0",
            b"../a.py\0",
            b"/a.py\0",
            b"a//b.py\0",
            b"./a.py\0",
            b"a\\b.py\0",
            b"C:/a.py\0",
            b"a\n.py\0",
            b"missing.py\0",
            b"a.rs\0",
            b"\xff.py\0",
            b"a.py\0\0",
        ] {
            check!(source_paths(root, listing).is_err(), "admitted {listing:?}");
        }
        check!(source_paths(root, &b"a.py\0".repeat(4097)).is_err());
        check!(source_paths(root, &vec![0; LIST_LIMIT.saturating_add(1)]).is_err());
        check_eq!(
            source_paths(root, &b"a.py\0".repeat(4096))?,
            BTreeSet::from([root.join("a.py")])
        );
        repo.close().checked()
    }

    /// Resolve explicit interpreter paths without shell parsing and preserve strict Mypy and Ruff command variants.
    ///
    /// # Errors
    /// Return accepted malformed arguments or a changed invocation.
    #[test]
    fn dispatch() -> Result<(), String> {
        for words in [
            "",
            "mypy --platform darwin",
            "lint --python",
            "format --platform linux --platform linux",
            "mypy --python one --python two",
            "unknown",
        ] {
            let args = words.split_whitespace().map(OsString::from).collect::<Vec<_>>();
            check!(Mode::parse(&args).is_err());
            check!(run(&args).err().checked()?.contains("usage"));
        }
        for (tool, arguments) in [
            (
                "mypy",
                vec![
                    "-m",
                    "mypy",
                    "--strict",
                    "--follow-imports=normal",
                    "--platform",
                    "win32",
                ],
            ),
            ("lint", vec!["-m", "ruff", "check"]),
            ("format", vec!["-m", "ruff", "format", "--check"]),
        ] {
            let args = [tool, "--platform", "win32", "--python", "path with spaces/python"].map(OsString::from);
            let command = Mode::parse(&args)?.command(Path::new("."))?;
            check_eq!(command.get_program(), OsStr::new("path with spaces/python"));
            check_eq!(command.get_args().collect::<Vec<_>>(), arguments);
        }
        Ok(())
    }
}
