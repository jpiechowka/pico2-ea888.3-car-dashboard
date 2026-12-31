//! Audit lint levels, inactive code, emitted source, documentation and inherited build settings.
//! The Rust scanner retains macro bodies without executing generators or expanding procedural macros.
use std::ffi::OsString;
use std::path::Path;

use crate::{event, files, log};

/// Cache each fixed matcher separately, returning its construction error to the caller.
///
/// The mutation corpus exercises the matchers across multiple source formats.
/// See [`suppressions::tests::corpus`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
macro_rules! regex {
    ($expression:literal) => {{
        /// Compiled once, including a failed construction.
        static COMPILED: std::sync::OnceLock<Result<regex::Regex, String>> = std::sync::OnceLock::new();
        COMPILED
            .get_or_init(|| regex::Regex::new($expression).map_err(|error| error.to_string()))
            .as_ref()
            .map_err(Clone::clone)
    }};
}

mod config;
mod flags;
pub mod inventory;
pub mod lexer;
pub mod markdown;
mod python;
pub mod registry;
mod syntax;
#[cfg(test)]
mod tests;

pub(crate) use self::inventory::audit;
pub(crate) use self::lexer::lex;
pub(crate) use self::registry::continuity::compare as continuity;

/// Return source, language and starting line for each block of `text`, counted from `first_line`.
///
/// Quoted fences and indented examples keep their original first lines.
/// See [`suppressions::tests::tokens_and_examples`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
///
/// # Errors
/// Reject an unfinished fence.
pub(crate) fn examples(
    text: &str,
    first_line: usize,
) -> Result<Vec<(String, String, usize)>, String> {
    markdown::parse(text, first_line)
}

/// Return true for a raw Rust suffix on `name`, preserving the registry's exact spelling.
///
/// An untracked nested Rust file receives the same checks as a tracked owner.
/// See [`suppressions::tests::untracked_mutation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
fn is_rust(name: &str) -> bool { name.rsplit_once('.').is_some_and(|(_, ext)| ext == "rs") }

/// Inclusive per-file input maximum, in bytes before BOM stripping and newline normalization.
pub(crate) const SOURCE_LIMIT: usize = 4 * 1024 * 1024;
/// Exact unique section header required by the reviewed site register.
const REGISTRY: &str = "Approved Clippy exceptions: reviewed sites only";
/// Only this finding may be closed by a reviewed exact site.
pub(crate) const EXPECT_ERROR: &str = "forbidden expect attribute (no registered Clippy exceptions for this site)";

/// One diagnostic with an original source position, prior to registry review.
#[derive(Clone, Debug)]
pub(crate) struct Issue {
    /// One-based line number, or one for settings whose parser does not expose a source line.
    pub line: usize,
    /// Public violation message, omitting raw argument values and credentials.
    pub message: String,
}

impl Issue {
    /// Return a failure at `line` with public `message`.
    ///
    /// A disabled branch still reports the exact line of its prohibited attribute.
    /// See [`suppressions::tests::corpus`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
    fn new<Message>(
        line: usize,
        message: Message,
    ) -> Self
    where
        Message: Into<String>,
    {
        Self {
            line,
            message: message.into(),
        }
    }
}

/// Return bounded UTF-8 data from `path` with any UTF-8 BOM removed and CRLF normalized to LF.
///
/// The owner comparison checks the same reviewed file with either LF or CRLF.
/// See [`suppressions::tests::reviewed_owners`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
///
/// # Errors
/// Return read, file type, size or UTF-8 failures.
fn read(path: &Path) -> Result<String, String> {
    let bytes = files::read(path, SOURCE_LIMIT, "suppression source")?;
    let text =
        str::from_utf8(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes)).map_err(|error| error.to_string())?;
    Ok(text.replace("\r\n", "\n"))
}

/// Dispatch `text` at `path` and return source-positioned findings without granting any waivers.
///
/// The same corpus checks diagnostics, locations and clean controls across languages.
/// See [`suppressions::tests::corpus`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
///
/// # Errors
/// Return input, parser or matcher errors.
pub(crate) fn inspect(
    path: &Path,
    text: &str,
) -> Result<Vec<Issue>, String> {
    let base = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("missing policy filename")?;
    let name = base.to_lowercase();
    let mut issues = Vec::new();
    if base == "LINT_POLICY.md" {
        if text.lines().filter(|&line| line == REGISTRY).count() != 1
            || regex!("(?i)Approved Clippy exceptions")?.find_iter(text).count() != 1
        {
            issues.push(Issue::new(1, "expected exactly one reviewed exception registry"));
        }
        for (index, line) in text.lines().enumerate() {
            if regex!(r"(?i)\bCLIPPY-FP\b")?.is_match(line) {
                issues.push(Issue::new(index.saturating_add(1), "stale Clippy exception record"));
            }
        }
    }
    let ext = name.rsplit_once('.').map(|(_, suffix)| suffix);
    let findings = if matches!(ext, Some("rs" | "inc")) || name.contains(".rs.") {
        syntax::inspect(text, matches!(name.as_str(), "build.rs" | "build_support.rs"), false)?
    } else if [".md", ".mdx", ".markdown"].iter().any(|suffix| name.ends_with(suffix)) {
        markdown::inspect(text, 1)?
    } else if ext == Some("py") {
        python::inspect(text)?
    } else if ext == Some("toml") || name == "config" {
        config::inspect(&name, text)?
    } else {
        flags::script(text)?
    };
    issues.extend(findings);
    Ok(issues)
}

/// Return unreviewed finding messages in Rust `text`. `nested` restricts recursion inside documentation examples.
///
/// Inactive attributes and generated Rust are checked without expansion.
/// See [`suppressions::tests::corpus`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
///
/// # Errors
/// Reject malformed fragments, comments and examples.
pub(crate) fn rust(
    text: &str,
    nested: bool,
) -> Result<Vec<String>, String> {
    Ok(syntax::inspect(text, false, nested)?
        .into_iter()
        .map(|issue| issue.message)
        .collect())
}

/// Return exact unreviewed diagnostic messages for an isolated source `name` and `text`.
///
/// The isolated-source API must retain the required finding for every mutation.
/// See [`suppressions::tests::corpus`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
///
/// # Errors
/// Return errors from the selected source parser.
pub(crate) fn source_findings(
    name: &str,
    text: &str,
) -> Result<Vec<String>, String> {
    let base = Path::new(name)
        .file_name()
        .and_then(|part| part.to_str())
        .ok_or("missing policy filename")?;
    if is_rust(base) && !matches!(base, "build.rs" | "build_support.rs") {
        return rust(text, false);
    }
    Ok(inspect(Path::new(name), text)?
        .into_iter()
        .map(|issue| issue.message)
        .collect())
}

/// Check the local checkout, or inspect a single source requested by `args` for mutation testing.
///
/// A direct source check accepts a clean file and rejects its mutated contents.
/// See [`suppressions::tests::untracked_mutation`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
///
/// # Errors
/// Return failures for malformed controls, partial coverage and every unsanctioned finding.
pub(crate) fn run(args: &[OsString]) -> Result<(), String> {
    event(
        "suppressions",
        "start",
        format_args!("source_limit_bytes={SOURCE_LIMIT}"),
    )?;
    let problems = if let Some((flag, rest)) = args.split_first()
        && flag == "--source"
        && rest.len() == 1
    {
        let source = rest.first().ok_or("missing source")?;
        let path = Path::new(source);
        let name = path.file_name().and_then(|item| item.to_str()).ok_or("invalid input")?;
        source_findings(name, &read(path)?)?
    } else if args.is_empty() {
        audit(Path::new("."))?
    } else {
        return Err("usage: dashboard-tools suppressions [--source FILE]".into());
    };
    for problem in &problems {
        log::failure("suppressions", problem)?;
    }
    if !problems.is_empty() {
        return Err(format!("{} suppression audit failures", problems.len()));
    }
    event("suppressions", "complete", format_args!("all selected inputs reviewed"))
}
