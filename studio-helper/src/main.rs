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
#![deny(unsafe_code)]
//! Native helper dispatcher for bounded prerequisite checks and explicit serving.

use std::env;
use std::ffi::OsString;
use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;

use studio_helper::{devices, prerequisites, server};

/// Return the descriptor, server or prerequisite status for the OS arguments.
///
/// The private descriptor child accepts no additional flags. Serving by itself
/// never authorizes a device write. Unrepresentable child codes fail closed.
///
/// A relative repository argument reaches usage rejection in
/// [`relative_repository_is_usage_error_on_every_host`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/tests/prerequisites_cli.rs).
fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let code = match args.split_first() {
        Some((command, rest)) if rest.is_empty() && command == "--internal-device-descriptors" => {
            devices::enumerate_child()
        }
        Some((command, rest)) if command == "serve" => {
            // stderr is the only diagnostic stream. Its failure must not mask
            // the command status or contaminate machine-readable stdout.
            return match serve(rest, &mut io::stderr()) {
                Ok(status) => status,
                Err((status, _write_failure)) => status,
            };
        }
        _ => prerequisites::cli(args),
    };
    u8::try_from(code).map_or(ExitCode::FAILURE, ExitCode::from)
}

/// Parse `args` after `serve` and return the server status. Write failures to `errors`.
///
/// An omitted repository uses the current directory for standalone serving only.
/// Combined serving requires `--with-editor --repo <absolute path>`.
/// Syntax errors return 2, cleanup failures 70 and other failures 1.
///
/// A relative path returns status 2 before binding a listener in
/// [`serve_status`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/main.rs).
///
/// # Errors
/// Return the command status paired with the failure to write its diagnostic.
fn serve<Writer>(
    args: &[OsString],
    errors: &mut Writer,
) -> Result<ExitCode, (ExitCode, io::Error)>
where
    Writer: Write,
{
    let (editor, remaining) = match args.split_first() {
        Some((flag, rest)) if flag == "--with-editor" => (true, rest),
        _ => (false, args),
    };
    let mut options = remaining.iter();
    let repo = match (options.next(), options.next(), options.next()) {
        (None, None, None) if !editor => {
            match env::current_dir() {
                Ok(repo) => repo,
                Err(error) => return report(errors, &error.to_string(), 1),
            }
        }
        (Some(flag), Some(path), None) if flag == "--repo" && Path::new(path).is_absolute() => path.into(),
        _ if editor => {
            return report(
                errors,
                "Usage: studio-helper serve --with-editor --repo <absolute repository>",
                2,
            );
        }
        _ => return report(errors, "Usage: studio-helper serve [--repo <absolute repository>]", 2),
    };
    let result = if editor {
        server::serve_with_editor(repo)
    } else {
        server::serve(repo)
    };
    match result {
        Ok(()) => Ok(ExitCode::SUCCESS),
        Err(error) => report(errors, &error, if error.starts_with("cleanup fatal:") { 70 } else { 1 }),
    }
}

/// Write `message` to `errors` and return the original failure `status`.
///
/// A closed diagnostic writer preserves fatal status 70 in
/// [`serve_status`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/studio-helper/src/main.rs).
///
/// # Errors
/// Return the original status and write error when stderr is unavailable.
fn report<Writer>(
    errors: &mut Writer,
    message: &str,
    status: u8,
) -> Result<ExitCode, (ExitCode, io::Error)>
where
    Writer: Write,
{
    let code = ExitCode::from(status);
    writeln!(errors, "{message}").map_err(|error| (code, error))?;
    Ok(code)
}

#[cfg(test)]
/// Dispatcher examples without starting the server or enumerating devices.
mod tests {
    use std::io::ErrorKind;

    use super::{ExitCode, OsString, report, serve};
    /// A relative repository prints usage, and a broken stderr retains the fatal status.
    ///
    /// # Errors
    /// Return the first unexpected usage message, exit status or diagnostic failure.
    #[test]
    fn serve_status() -> Result<(), &'static str> {
        let mut output = Vec::new();
        let code = serve(&["--repo", "relative"].map(OsString::from), &mut output);
        if !matches!(code, Ok(status) if status == ExitCode::from(2)) {
            return Err("relative repository must fail before serving");
        }
        if output != b"Usage: studio-helper serve [--repo <absolute repository>]\n" {
            return Err("usage changed");
        }
        for args in [
            vec!["--with-editor"],
            vec!["--with-editor", "--repo", "relative"],
            vec!["--with-editor", "--port", "80"],
        ] {
            output.clear();
            let result = serve(&args.into_iter().map(OsString::from).collect::<Vec<_>>(), &mut output);
            if !matches!(result, Ok(status) if status == ExitCode::from(2))
                || !output.starts_with(b"Usage: studio-helper serve --with-editor --repo")
            {
                return Err("combined mode requires a fixed invocation and absolute root");
            }
        }
        let mut closed: &mut [u8] = &mut [];
        let result = report(&mut closed, "cleanup fatal: fixture", 70);
        match result {
            Err((status, error)) if status == ExitCode::from(70) && error.kind() == ErrorKind::WriteZero => Ok(()),
            _ => Err("lost fatal cleanup status or stderr failure"),
        }
    }
}
