//! Diagnostic options, environment overrides and script templates.
use super::{Issue, lexer, syntax};

/// Return whether `key` names a compiler, wrapper, bootstrap or Clippy configuration override.
///
/// An external bootstrap override is reported by key alone.
/// See [`suppressions::tests::ambient`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
///
/// # Errors
/// Return a pattern construction failure.
pub(super) fn override_key(key: &str) -> Result<bool, String> {
    Ok(regex!(r"(?i)\A(?:RUSTC(?:_WORKSPACE)?_WRAPPER|CARGO_BUILD_RUSTC(?:_WORKSPACE)?_WRAPPER|RUSTC_BOOTSTRAP|CLIPPY_CONF_DIR|RUSTC|RUSTDOC|CARGO_BUILD_RUSTC|CARGO_BUILD_RUSTDOC)\z")?.is_match(key))
}

/// Return whether `scalar` can extend a hyphenated option name.
///
/// The flag controls distinguish options from text embedded in a longer name.
/// See [`suppressions::tests::corpus`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
fn attached(scalar: char) -> bool { scalar == '-' || scalar == '_' || scalar.is_alphanumeric() }

/// Return whether `flag` between `before` and `after` denotes a prohibited override.
///
/// Help output must remain available while real level changes are blocked.
/// See [`suppressions::tests::corpus`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
///
/// # Errors
/// Propagate invalid recognition patterns.
fn rejected(
    before: &str,
    flag: &str,
    after: &str,
) -> Result<bool, String> {
    if before.chars().next_back().is_some_and(attached) {
        return Ok(false);
    }
    if flag.starts_with("--") {
        return Ok(!after.chars().next().is_some_and(attached));
    }
    if flag.ends_with('=') {
        return Ok(regex!(r"\b(?:allow|warn|expect)\s*\(")?.is_match(after.split('\n').next().unwrap_or_default()));
    }
    if flag.ends_with('W') && regex!(r#"^[\s\x1f'",]+help\b"#)?.is_match(after) {
        return Ok(false);
    }
    if flag.ends_with('A') {
        if regex!(r"^(?:lgorithm|ssemblyName|llowFailure)\b")?.is_match(after) {
            return Ok(false);
        }
        let prefix = before.rsplit('\n').next().unwrap_or_default();
        if prefix.contains("llvm-nm") && after.starts_with(" --defined-only") {
            return Ok(false);
        }
    }
    Ok(after.is_empty() || regex!(r#"^[a-z_\x1f\s='"\],]"#)?.is_match(after))
}

/// Return one finding per forbidden flag in `text`, offset to `first_line`.
///
/// An encoded list can contain a forbidden flag after a valid architecture selection.
/// See [`suppressions::tests::ambient`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
///
/// # Errors
/// Return an invalid matcher or byte-boundary failure.
pub(super) fn findings(
    text: &str,
    first_line: usize,
) -> Result<Vec<Issue>, String> {
    let mut issues = Vec::new();
    if !text.contains('-') && !text.contains("crate-attr") {
        return Ok(issues);
    }
    let matcher = regex!(r"--(?:allow|warn|force-warn|cap-lints|exclude|skip)|-[AW]|(?:-Z\s*)?crate-attr\s*=")?;
    for item in matcher.find_iter(text) {
        let (before, _) = text.split_at(item.start());
        let (_, after) = text.split_at(item.end());
        if rejected(before, item.as_str(), after)? {
            issues.push(Issue::new(
                first_line.saturating_add(before.matches('\n').count()),
                format!("forbidden flag {}", item.as_str()),
            ));
        }
    }
    Ok(issues)
}

/// Return findings for `key` and `value`, including encoded flags, without revealing private values.
///
/// Opaque response files and wrapper overrides must fail without disclosing their values.
/// See [`suppressions::tests::ambient`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
///
/// # Errors
/// Return matcher construction errors.
pub(super) fn environment(
    key: &str,
    value: &str,
) -> Result<Vec<String>, String> {
    let mut problems = Vec::new();
    if value.is_empty() {
        return Ok(problems);
    }
    if regex!(r"(?i)\A(?:(?:CARGO_(?:ENCODED|BUILD|TARGET_.+|HOST(?:_.+)?)_)?RUST(?:DOC)?FLAGS|CARGO_ALIAS_.+|CLIPPY_ARGS|CARGO_PROFILE_.+_RUSTFLAGS)\z")?.is_match(key) {
        let flags = if key.eq_ignore_ascii_case("CLIPPY_ARGS") { value.replace("__CLIPPY_HACKERY__", "\u{1F}") } else { value.to_owned() };
        for issue in findings(&flags, 1)? {
            problems.push(format!("{key}: {}", issue.message));
        }
        if regex!(r"(?:^|[\s\x1f])@")?.is_match(&flags) {
            problems.push(format!("{key}: opaque compiler response file"));
        }
    } else if override_key(key)? {
        problems.push(format!("{key}: external tool override"));
    } else if key.eq_ignore_ascii_case("CARGO_BUILD_WARNINGS") && value != "deny" {
        problems.push(format!("{key}: weakened Cargo warnings"));
    } else {
        return Ok(problems);
    }
    Ok(problems)
}

/// Return lint violations in `text` after scanning generated attributes and joining shell continuations.
///
/// The script fixtures cover continued flags and generated attributes.
/// See [`suppressions::tests::corpus`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
///
/// # Errors
/// Reject malformed generated Rust and failed matchers before treating scripts as clean.
pub(super) fn script(text: &str) -> Result<Vec<Issue>, String> {
    let mut issues = Vec::new();
    for attribute in regex!(r"#\s*!?\s*\[")?.find_iter(text) {
        let (before, source) = text.split_at(attribute.start());
        let tokens = lexer::scan(source, true)?;
        if tokens.last().is_some_and(|item| item.word() == "]") {
            for mut issue in syntax::attributes(&tokens)? {
                issue.line = issue.line.saturating_add(before.matches('\n').count());
                issue.message.insert_str(0, "generated ");
                issues.push(issue);
            }
        }
    }
    let lines = regex!(r"[\\`^]\r?\n")?.replace_all(text, "");
    for (index, raw) in lines.lines().enumerate() {
        if raw.trim_start().starts_with('#') {
            continue;
        }
        let line = index.saturating_add(1);
        let command = regex!(r"\s+#(?:\s|$)")?
            .splitn(raw, 2)
            .next()
            .unwrap_or_default()
            .replace("''", "")
            .replace("\"\"", "");
        issues.extend(findings(&command, line)?);
        if regex!(r#"(?:build\.warnings\s*=|CARGO_BUILD_WARNINGS\s*[:=])\s*["']?(?:warn|allow)\b"#)?.is_match(&command)
        {
            issues.push(Issue::new(line, "weakened build.warnings"));
        }
        if regex!(r"\b(?:RUSTC_BOOTSTRAP|RUSTC_(?:WORKSPACE_)?WRAPPER|CLIPPY_CONF_DIR)\s*[:=]")?.is_match(raw) {
            issues.push(Issue::new(line, "unreviewed tool override"));
        }
    }
    Ok(issues)
}
