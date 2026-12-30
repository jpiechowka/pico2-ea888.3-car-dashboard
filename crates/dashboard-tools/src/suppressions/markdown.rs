//! Extract fenced, quoted and indented examples with intact hidden setup lines.
use super::{Issue, flags, syntax};

/// Return the optional opening fence and trimmed language tag for `line`, ignoring quotation prefixes.
///
/// A fenced Rust example in a quote keeps its language tag.
/// See [`suppressions::tests::tokens_and_examples`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
fn marker(line: &str) -> Option<(&str, &str)> {
    let mut current = line.trim_start();
    while let Some(quoted) = current.strip_prefix('>') {
        current = quoted.trim_start();
    }
    let delimiter = current.chars().next()?;
    if !matches!(delimiter, '`' | '~') {
        return None;
    }
    let tail = current.trim_start_matches(delimiter);
    let count = current.len().saturating_sub(tail.len());
    if count < 3 {
        return None;
    }
    Some((current.get(..count)?, tail.trim()))
}

/// Return blocks in `text` as source, language string, and first code line counted from `first_line`.
///
/// One source combines a quoted fence with a separate indented example.
/// See [`suppressions::tests::tokens_and_examples`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
///
/// # Errors
/// Return the opening line of any unclosed Markdown fence.
pub(super) fn parse(
    text: &str,
    first_line: usize,
) -> Result<Vec<(String, String, usize)>, String> {
    let mut found = Vec::new();
    let mut fence = "";
    let mut info = "";
    let mut block = Vec::new();
    let mut start = first_line;
    for (offset, raw) in text.lines().enumerate() {
        let line = first_line.saturating_add(offset);
        let tag = marker(raw);
        if !fence.is_empty() {
            if tag.is_some_and(|(delimiter, language)| delimiter.starts_with(fence) && language.is_empty()) {
                found.push((block.join("\n"), info.to_owned(), start));
                fence = "";
                block.clear();
            } else {
                let content = raw
                    .trim_start()
                    .strip_prefix('>')
                    .map_or(raw, |rest| rest.strip_prefix(' ').unwrap_or(rest));
                block.push(content);
            }
        } else if let Some((delimiter, language)) = tag {
            if !block.is_empty() {
                found.push((block.join("\n"), String::new(), start));
                block.clear();
            }
            fence = delimiter;
            info = language;
            start = line.saturating_add(1);
        } else {
            if raw.starts_with("    ") || raw.starts_with('\t') || !block.is_empty() && raw.trim().is_empty() {
                if block.is_empty() {
                    start = line;
                }
                block.push(raw);
                continue;
            }
            if !block.is_empty() {
                found.push((block.join("\n"), String::new(), start));
                block.clear();
            }
        }
    }
    if !fence.is_empty() {
        return Err(format!("unclosed Markdown fence at line {}", start.saturating_sub(1)));
    }
    if !block.is_empty() {
        found.push((block.join("\n"), String::new(), start));
    }
    Ok(found)
}

/// Return visible Rust source from `line` as compiled by rustdoc, including de-hidden lines.
///
/// Hidden rustdoc lines must pass the same lint checks as displayed examples.
/// See [`suppressions::tests::corpus`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
fn dehide(line: &str) -> String {
    let code = line.trim_start_matches([' ', '\t']);
    let (indent, _) = line.split_at(line.len().saturating_sub(code.len()));
    let body = code
        .strip_prefix("# ")
        .or_else(|| code.strip_prefix('#').filter(|suffix| suffix.starts_with('#')))
        .unwrap_or(code);
    format!("{indent}{body}")
}

/// Return violations in `text` with one-based offsets relative to `first_line`.
///
/// The documentation controls distinguish executable Rust from other fence languages.
/// See [`suppressions::tests::corpus`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
///
/// # Errors
/// Reject malformed examples or an invalid, embedded Rust fragment.
pub(super) fn inspect(
    text: &str,
    first_line: usize,
) -> Result<Vec<Issue>, String> {
    let mut found = Vec::new();
    for (source, info, start) in super::examples(text, first_line)? {
        if info.is_empty()
            || regex!(r"\b(rs|rust|compile_fail|should_panic|no_run|ignore(?:-[\w-]+)?|edition\d+|standalone_crate)\b")?
                .is_match(&info)
        {
            if regex!(r"\bignore\b")?.is_match(&info) {
                found.push(Issue::new(start.saturating_sub(1), "ignored doctest"));
            }
            if regex!(r"#|\b(?:allow|expect|warn|clippy)\b")?.is_match(&source) {
                let code = source.split('\n').map(dehide).collect::<Vec<_>>().join("\n");
                let mut problems = syntax::inspect(&code, false, true)?;
                for issue in &mut problems {
                    issue.line = issue.line.saturating_add(start.saturating_sub(1));
                }
                found.extend(problems);
            }
            continue;
        }
        if matches!(
            info.as_str(),
            "bash" | "sh" | "shell" | "powershell" | "pwsh" | "cmd" | "console" | "toml" | "yaml" | "yml"
        ) {
            found.extend(flags::findings(&source, start)?);
        }
    }
    Ok(found)
}
