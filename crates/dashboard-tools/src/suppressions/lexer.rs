//! Rust lexer for inactive branches, macro bodies and literal generator templates.
//! Full syntax validation is a separate compiler gate.
use regex::Regex;

/// A semantic token, with whitespace and ordinary comments omitted.
#[derive(Clone, Debug)]
pub(crate) struct Token {
    /// Identifier, punctuation, character, decoded string literal or documentation.
    pub kind: &'static str,
    /// True for a source identifier spelled with `r#`. Only unprefixed keywords introduce imports.
    pub raw_ident: bool,
    /// Text including character delimiters, excluding string delimiters and raw identifier prefixes.
    pub text: String,
    /// One-based source line before any multiline content.
    pub line: usize,
}

impl Token {
    /// Return the syntax word, masking all string payloads before attribute matching.
    ///
    /// An apparent attribute inside inert string data must stay masked.
    /// See [`suppressions::tests::corpus`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
    pub(crate) fn word(&self) -> &str { if self.kind == "literal" { "\"\"" } else { &self.text } }
}

/// Return a UTF-8 suffix of `source` starting at `offset` bytes.
///
/// The lexer advances across comments, a raw identifier and a raw byte string.
/// See [`suppressions::tests::tokens_and_examples`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
///
/// # Errors
/// Reject invalid boundaries detected while processing a token.
fn suffix(
    source: &str,
    offset: usize,
) -> Result<&str, String> {
    source.get(offset..).ok_or_else(|| "invalid token boundary".into())
}

/// Return an ordinary decoded Rust string from `text` without its delimiters.
///
/// Escaped generated source must not hide an attribute from the scanner.
/// See [`suppressions::tests::corpus`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
///
/// # Errors
/// Reject invalid Unicode escape values and impossible token boundaries.
fn unescape(text: &str) -> Result<String, String> {
    if !text.contains('\\') {
        return Ok(text.to_owned());
    }
    let pattern = regex!(r"\\(?:u\{([a-fA-F0-9_]+)\}|x([a-fA-F0-9]{2})|\n\s*|(.))")?;
    let mut decoded = String::new();
    let mut end = 0;
    for capture in pattern.captures_iter(text) {
        let span = capture.get(0).ok_or("missing escape")?;
        decoded.push_str(text.get(end..span.start()).ok_or("invalid escape range")?);
        if let Some(value) = capture.get(1).or_else(|| capture.get(2)) {
            let code = u32::from_str_radix(&value.as_str().replace('_', ""), 16).map_err(|error| error.to_string())?;
            decoded.push(char::from_u32(code).ok_or("invalid Unicode escape")?);
        } else {
            let literal = capture.get(3).map_or("", |item| item.as_str());
            decoded.push_str(match literal {
                "n" => "\n",
                "r" => "\r",
                "t" => "\t",
                "0" => "\0",
                other => other,
            });
        }
        end = span.end();
    }
    decoded.push_str(suffix(text, end)?);
    Ok(decoded)
}

/// Return the consumed byte count and optional documentation for a nested block `source` starting on `line`.
///
/// The comment cases distinguish inert text from an unterminated block.
/// See [`suppressions::tests::corpus`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
///
/// # Errors
/// Reject unfinished comments and invalid delimiters.
fn block(
    source: &str,
    line: usize,
) -> Result<(usize, Option<Token>), String> {
    let mut depth = 1_usize;
    for delimiter in regex!(r"/\*|\*/")?.find_iter(suffix(source, 2)?) {
        depth = if delimiter.as_str() == "/*" {
            depth.saturating_add(1)
        } else {
            depth.saturating_sub(1)
        };
        if depth == 0 {
            let end = delimiter.end().saturating_add(2);
            let doc = source.starts_with("/*!")
                || (source.starts_with("/**") && !source.starts_with("/***") && !source.starts_with("/**/"));
            let token = if doc {
                let body = source
                    .get(3..end.saturating_sub(2))
                    .ok_or("invalid block documentation")?;
                Some(Token {
                    kind: "doc",
                    raw_ident: false,
                    text: regex!(r"(?m)^[ \t]*\* ?")?.replace_all(body, "").into_owned(),
                    line,
                })
            } else {
                None
            };
            return Ok((end, token));
        }
    }
    Err(format!("unterminated Rust block comment at line {line}"))
}

/// Return decoded string content and the number of bytes consumed by a string starting at `source` on `line`.
/// `prefix` includes the opening quote and any byte or raw prefix.
///
/// A raw byte string keeps its content while dropping the hash delimiters.
/// See [`suppressions::tests::tokens_and_examples`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
///
/// # Errors
/// Reject malformed escapes, missing closing delimiters and invalid offsets.
fn string(
    source: &str,
    prefix: &str,
    line: usize,
) -> Result<(usize, String), String> {
    let body = suffix(source, prefix.len())?;
    if prefix.contains('r') {
        let closing = format!("\"{}", "#".repeat(prefix.matches('#').count()));
        let index = body
            .find(&closing)
            .ok_or_else(|| format!("unterminated Rust raw string at line {line}"))?;
        let (text, _) = body.split_at(index);
        return Ok((
            index.saturating_add(prefix.len()).saturating_add(closing.len()),
            text.to_owned(),
        ));
    }
    for delimiter in regex!(r#"\\[\s\S]|""#)?.find_iter(body) {
        if delimiter.as_str() == "\"" {
            let (text, _) = body.split_at(delimiter.start());
            return Ok((delimiter.end().saturating_add(prefix.len()), unescape(text)?));
        }
    }
    Err(format!("unterminated Rust string at line {line}"))
}

/// Return the length of the initial matching token and any relevant contents for `source` at `line`.
/// `pattern` recognizes string prefixes, complete character literals and identifiers.
///
/// A raw identifier retains its name without the source prefix.
/// See [`suppressions::tests::tokens_and_examples`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
///
/// # Errors
/// Reject empty input, unterminated strings or invalid nested comments.
fn next(
    source: &str,
    line: usize,
    pattern: &Regex,
) -> Result<(usize, Option<Token>), String> {
    if source.starts_with("//") {
        let (comment, _) = source.split_once('\n').unwrap_or((source, ""));
        let body = comment
            .strip_prefix("//!")
            .or_else(|| comment.strip_prefix("///").filter(|text| !text.starts_with('/')));
        return Ok((
            comment.len(),
            body.map(|text| {
                Token {
                    kind: "doc",
                    raw_ident: false,
                    text: text.to_owned(),
                    line,
                }
            }),
        ));
    }
    if source.starts_with("/*") {
        return block(source, line);
    }
    let first = source.chars().next().ok_or("missing Rust token")?;
    if let Some(matched) = pattern.find(source) {
        let value = matched.as_str();
        if value.ends_with('"') {
            let (count, text) = string(source, value, line)?;
            return Ok((
                count,
                Some(Token {
                    kind: "literal",
                    raw_ident: false,
                    text,
                    line,
                }),
            ));
        }
        let kind = if value.ends_with('\'') { "char" } else { "ident" };
        let text = value.strip_prefix("r#").unwrap_or(value).to_owned();
        let raw_ident = kind == "ident" && value.starts_with("r#");
        return Ok((
            value.len(),
            Some(Token {
                kind,
                raw_ident,
                text,
                line,
            }),
        ));
    }
    Ok((
        first.len_utf8(),
        Some(Token {
            kind: "punct",
            raw_ident: false,
            text: first.to_string(),
            line,
        }),
    ))
}

/// Return the tokens of `source` up to an optional single attribute boundary selected by `one_attribute`.
///
/// The token stream keeps source line numbers after skipped comments.
/// See [`suppressions::tests::tokens_and_examples`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
///
/// # Errors
/// Reject malformed strings, invalid offsets or unfinished block comments.
pub(super) fn scan(
    source: &str,
    one_attribute: bool,
) -> Result<Vec<Token>, String> {
    let pattern = regex!(
        r#"\A(?:(?:br|cr|r)\#*"|[bc]?"|b?'(?:\\(?:x[0-9a-fA-F]{2}|u\{[a-fA-F0-9_]+\}|.)|[^\\'\n])'|(?:r\#)?[^\W\d]\w*)"#
    )?;
    let mut tokens = Vec::new();
    let mut rest = source;
    let mut line = 1_usize;
    let mut depth = 0_usize;
    while !rest.is_empty() {
        let trimmed =
            rest.trim_start_matches(|scalar: char| scalar.is_whitespace() || matches!(scalar, '\u{200E}' | '\u{200F}'));
        let whitespace = rest.len().saturating_sub(trimmed.len());
        line = line.saturating_add(rest.split_at(whitespace).0.matches('\n').count());
        if trimmed.is_empty() {
            break;
        }
        let (length, token) = next(trimmed, line, pattern)?;
        let (consumed, remaining) = trimmed.split_at_checked(length).ok_or("token out of bounds")?;
        line = line.saturating_add(consumed.matches('\n').count());
        rest = remaining;
        if let Some(item) = token {
            let opening = one_attribute && item.word() == "[";
            let closing = one_attribute && item.word() == "]";
            tokens.push(item);
            if opening {
                depth = depth.saturating_add(1);
            }
            if closing {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    break;
                }
            }
        }
    }
    Ok(tokens)
}

/// Return all Rust tokens for `text`, preserving one-based source line numbers and documentation.
///
/// A doc comment stays visible while an ordinary line comment disappears.
/// See [`suppressions::tests::tokens_and_examples`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
///
/// # Errors
/// Reject unterminated comments or strings and invalid Unicode escapes.
pub(crate) fn lex(text: &str) -> Result<Vec<Token>, String> { scan(text, false) }
