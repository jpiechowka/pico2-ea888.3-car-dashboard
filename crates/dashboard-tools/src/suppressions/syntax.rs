//! Inspect Rust attributes, inactive macros, joined literals and documentation without expansion.
use alloc::collections::BTreeSet;

use super::lexer::Token;
use super::{EXPECT_ERROR, Issue, flags, lex, markdown};

/// Return true when `word` is a lint level that can weaken the build.
///
/// Inactive attributes remain visible to the lint-level check.
/// See [`suppressions::tests::corpus`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
fn forbidden(word: &str) -> bool { matches!(word, "allow" | "warn" | "expect") }

/// Return a bounded slice of `words` starting at `offset`, empty past the end.
///
/// The mutation cases include shortened and malformed attribute bodies.
/// See [`suppressions::tests::corpus`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
fn tail<'source>(
    words: &'source [&'source str],
    offset: usize,
) -> &'source [&'source str] {
    words.get(offset..).unwrap_or_default()
}

/// Return true for a Clippy-specific predicate in `words` at `index`, including the original literal in `token`.
///
/// Clippy-only conditions must fail even inside an inactive branch.
/// See [`suppressions::tests::corpus`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
fn predicate(
    words: &[&str],
    index: usize,
    token: &Token,
) -> bool {
    let here = tail(words, index);
    here.first() == Some(&"clippy") && here.get(1) != Some(&":")
        || (words.get(index.saturating_sub(2)..index) == Some(&["feature", "="][..]) && token.text == "cargo-clippy")
}

/// Only whole source-level attribute forwarding is transparent to this pass.
struct Forwarded<'input> {
    /// Macro names declared as a complete meta token.
    meta: BTreeSet<&'input str>,
    /// Macro names declared as repeated token trees inside one attribute.
    tokens: BTreeSet<&'input str>,
}

impl<'input> Forwarded<'input> {
    /// Return all eligible macro metavariables in `words`.
    ///
    /// The macro cases distinguish forwarding a complete attribute from inventing a name.
    /// See [`suppressions::tests::corpus`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
    fn collect(words: &[&'input str]) -> Self {
        let mut meta = BTreeSet::new();
        let mut tokens = BTreeSet::new();
        for window in words.windows(7) {
            if let &["#", "[", "$", name, ":", "meta", "]"] = window {
                let _first = meta.insert(name);
            }
        }
        for window in words.windows(11) {
            if let &["#", "[", "$", "(", "$", name, ":", "tt", ")", "*", "]"] = window {
                let _first = tokens.insert(name);
            }
        }
        Self { meta, tokens }
    }

    /// Return whether the exact `body` forms a known whole attribute forwarding construct.
    ///
    /// A computed attribute cannot acquire permission from unrelated macro tokens.
    /// See [`suppressions::tests::corpus`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
    fn permits(
        &self,
        body: &[&str],
    ) -> bool {
        matches!(body.len(), 2 | 4) && body.get(1).is_some_and(|name| self.meta.contains(name))
            || matches!(body.len(), 6 | 8)
                && body.get(3).is_some_and(|name| self.tokens.contains(name))
                && body.ends_with(&[")", "*"])
    }
}

/// Return the violation for `token` at `index` in attribute `body` under the known `forwarded` meta patterns.
///
/// Each mutation requires the expected violation at the original line.
/// See [`suppressions::tests::corpus`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
fn reason(
    body: &[&str],
    index: usize,
    token: &Token,
    forwarded: &Forwarded<'_>,
) -> Option<String> {
    let word = token.word();
    let part = tail(body, index);
    let initial = body.first().copied()?;
    let after_comma = index > 0 && body.get(index.saturating_sub(1)) == Some(&",");
    let message = if forbidden(word) && (index == 0 || part.get(1) == Some(&"(")) {
        if word != "expect" {
            return Some(format!("forbidden {word} attribute"));
        }
        EXPECT_ERROR
    } else if matches!(initial, "cfg" | "cfg_attr") && predicate(body, index, token) {
        "Clippy-only cfg predicate"
    } else if word == "rustfmt_skip" || part.starts_with(&["rustfmt", ":", ":", "skip"]) {
        "formatting skip"
    } else if word == "ignore" && (index == 0 || after_comma) {
        "ignored test"
    } else if word == "hidden" && body.get(..index)?.contains(&"doc") {
        "hidden documentation"
    } else if word == "$" && (index == 0 || initial == "cfg_attr" && after_comma) && !forwarded.permits(body) {
        "computed attribute name"
    } else {
        return None;
    };
    Some(message.to_owned())
}

/// Return any Clippy-specific `tokens` in a cfg macro at `start`, using `words` with masked string data.
///
/// A Clippy-specific conditional expression cannot bypass source review.
/// See [`suppressions::tests::corpus`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
fn cfg_expression(
    tokens: &[Token],
    words: &[&str],
    start: usize,
) -> Option<Issue> {
    let mut depth = 1_usize;
    for (index, token) in tokens.iter().enumerate().skip(start) {
        if token.word() == "(" {
            depth = depth.saturating_add(1);
        }
        if token.word() == ")" {
            depth = depth.saturating_sub(1);
        }
        if depth == 0 {
            break;
        }
        if predicate(words, index, token) {
            return Some(Issue::new(token.line, "Clippy-only cfg expression"));
        }
    }
    None
}

/// Return all level changes and exclusions in `tokens`, including attributes inside inactive macro bodies.
///
/// Inactive, generated and nested meta items all reach the attribute scanner.
/// See [`suppressions::tests::corpus`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
///
/// # Errors
/// Return an unterminated attribute or internal position mismatch.
pub(super) fn attributes(tokens: &[Token]) -> Result<Vec<Issue>, String> {
    let words: Vec<_> = tokens.iter().map(Token::word).collect();
    let forwarded = Forwarded::collect(&words);
    let mut issues = Vec::new();
    let mut depth = 0_usize;
    let mut macro_depth = 0_usize;
    let mut body = 0_usize;
    let mut opened = 0_usize;
    for (index, token) in tokens.iter().enumerate() {
        let word = token.word();
        let part = tail(&words, index);
        if part.starts_with(&["#", "["]) || part.starts_with(&["#", "!", "["]) {
            opened = token.line;
            body = index.saturating_add(if part.get(1) == Some(&"!") { 3 } else { 2 });
            depth = 1;
            continue;
        }
        if depth == 0 {
            let previous = index.checked_sub(1).and_then(|offset| words.get(offset)).copied();
            if matches!(word, "(" | "[" | "{") && (macro_depth > 0 || previous == Some("!")) {
                macro_depth = macro_depth.saturating_add(1);
            }
            if matches!(word, ")" | "]" | "}") {
                macro_depth = macro_depth.saturating_sub(1);
            }
            if macro_depth > 0
                && forbidden(word)
                && part.get(1) == Some(&"(")
                && !matches!(previous, Some("." | ":" | "fn" | "$"))
            {
                issues.push(Issue::new(token.line, format!("forbidden {word} meta argument")));
            }
            if part.starts_with(&["cfg", "!", "("])
                && let Some(problem) = cfg_expression(tokens, &words, index.saturating_add(3))
            {
                issues.push(problem);
            }
            continue;
        }
        if index < body {
            continue;
        }
        if word == "[" {
            depth = depth.saturating_add(1);
        }
        if word != "]" {
            continue;
        }
        depth = depth.saturating_sub(1);
        if depth == 0 {
            let contents = words.get(body..index).ok_or("attribute bounds")?;
            for (position, item) in tokens.get(body..index).ok_or("attribute contents")?.iter().enumerate() {
                if let Some(message) = reason(contents, position, item, &forwarded) {
                    issues.push(Issue::new(item.line, message));
                }
            }
        }
    }
    if depth != 0 {
        return Err(format!("unterminated Rust attribute at line {opened}"));
    }
    Ok(issues)
}

/// Return the number of tokens consumed and the folded literal for a static concat macro in `tokens`.
///
/// Concatenated source fragments must not hide an emitted attribute.
/// See [`suppressions::tests::corpus`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
fn concat(tokens: &[Token]) -> Option<(usize, Token)> {
    let head = tokens.first()?;
    if head.kind != "ident" || head.text != "concat" || tokens.get(1)?.text != "!" || tokens.get(2)?.text != "(" {
        return None;
    }
    let mut text = String::new();
    for (index, item) in tokens.iter().enumerate().skip(3) {
        if item.kind == "literal" {
            text.push_str(&item.text);
            continue;
        }
        if item.text == ")" {
            return Some((
                index.saturating_add(1),
                Token {
                    kind: "literal",
                    raw_ident: false,
                    text,
                    line: head.line,
                },
            ));
        }
        if item.text != "," {
            return None;
        }
    }
    None
}

/// Return the token count and source-mapped document for a literal doc attribute in `tokens`.
///
/// An explicit documentation attribute receives the same checks as a comment.
/// See [`suppressions::tests::corpus`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
fn doc(tokens: &[Token]) -> Option<(usize, Token)> {
    if tokens.first()?.word() != "#" {
        return None;
    }
    let start = if tokens.get(1)?.text == "!" { 2_usize } else { 1 };
    let body = tokens.get(start..)?;
    let value = body.get(3)?;
    if body.first()?.text == "["
        && body.get(1)?.text == "doc"
        && body.get(2)?.text == "="
        && value.kind == "literal"
        && body.get(4)?.text == "]"
    {
        return Some((
            start.saturating_add(5),
            Token {
                kind: "doc",
                raw_ident: false,
                text: value.text.clone(),
                line: value.line,
            },
        ));
    }
    None
}

/// Return the sequence after applying `group` to each prefix of `tokens`, retaining unmatched tokens exactly.
///
/// Split generated literals are rejoined before inspecting their contents.
/// See [`suppressions::tests::corpus`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
///
/// # Errors
/// Reject an invalid grouping length.
fn fold(
    tokens: Vec<Token>,
    group: fn(&[Token]) -> Option<(usize, Token)>,
) -> Result<Vec<Token>, String> {
    let mut pending = tokens.into_iter();
    let mut output = Vec::new();
    while !pending.as_slice().is_empty() {
        if let Some((count, item)) = group(pending.as_slice()) {
            let _last = pending
                .nth(count.checked_sub(1).ok_or("empty token group")?)
                .ok_or("invalid token group")?;
            output.push(item);
        } else {
            output.push(pending.next().ok_or("missing token")?);
        }
    }
    Ok(output)
}

/// Return violations in literal `text` at `line`, marking generated diagnostics without recursively expanding data.
///
/// An emitted lint attribute remains a violation inside a generator string.
/// See [`suppressions::tests::corpus`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
///
/// # Errors
/// Reject malformed generated Rust.
pub(super) fn template(
    text: &str,
    line: usize,
) -> Result<Vec<Issue>, String> {
    if text.contains('#') && regex!("allow|expect|warn|ignore|rustfmt|clippy|hidden")?.is_match(text) {
        let mut issues = inspect(text, false, true)?;
        for issue in &mut issues {
            issue.line = issue.line.saturating_add(line.saturating_sub(1));
            issue.message.insert_str(0, "generated ");
        }
        Ok(issues)
    } else {
        Ok(Vec::new())
    }
}

/// Return the violations in `source`, with `generator` checking every text template and `nested` restricting recursion.
///
/// The Rust fixtures cover direct attributes, nested documentation and generator inputs.
/// See [`suppressions::tests::corpus`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
///
/// # Errors
/// Reject malformed Rust, generator literals and documentation fences.
pub(super) fn inspect(
    source: &str,
    generator: bool,
    nested: bool,
) -> Result<Vec<Issue>, String> {
    let mut issues = Vec::new();
    let mut tokens = Vec::new();
    let mut docs = Vec::new();
    let mut start = 1;
    for item in fold(fold(lex(source)?, concat)?, doc)? {
        if item.kind == "doc" {
            if !nested {
                if docs.is_empty() {
                    start = item.line;
                }
                docs.push(item.text.strip_prefix(' ').unwrap_or(&item.text).to_owned());
            }
        } else {
            if !docs.is_empty() {
                issues.extend(markdown::inspect(&docs.join("\n"), start)?);
                docs.clear();
            }
            tokens.push(item);
        }
    }
    if !docs.is_empty() {
        issues.extend(markdown::inspect(&docs.join("\n"), start)?);
    }
    issues.extend(attributes(&tokens)?);
    if nested {
        return Ok(issues);
    }
    let words: Vec<_> = tokens.iter().map(Token::word).collect();
    let emitted = generator
        || words.contains(&"TokenStream")
        || words.contains(&"write")
            && tokens
                .iter()
                .any(|token| token.kind == "literal" && super::is_rust(&token.text));
    for (index, token) in tokens.iter().enumerate().filter(|&(_, item)| item.kind == "literal") {
        let previous = words.get(index.saturating_sub(16)..index).ok_or("literal offset")?;
        if previous.ends_with(&["doc", "="]) {
            issues.extend(markdown::inspect(&token.text, token.line)?);
        }
        if emitted
            || previous.iter().any(|&item| {
                matches!(
                    item,
                    "write" | "write_all" | "writeln" | "push_str" | "format" | "concat" | "parse"
                )
            })
        {
            issues.extend(template(&token.text, token.line)?);
        }
        issues.extend(flags::findings(&token.text, token.line)?);
    }
    Ok(issues)
}
