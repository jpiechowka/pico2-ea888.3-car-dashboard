//! Recognize two matched, reviewed first-boot source pairs.
//!
//! This deliberately small grammar never expands macros and cannot prove ownership or compiler input closure.
//! Only simple [cooked strings](https://doc.rust-lang.org/reference/tokens.html)
//! and line comments may hide delimiters in this subset.
use regex::Regex;

/// Reviewed current executor dispatch, including the busy failure path.
const CURRENT: &str = include_str!("current-main.json");
/// Reviewed current private configuration and one-time initialization.
const PRIVATE: &str = include_str!("current-private.json");
/// Historical pre-migration executor dispatch for replay.
const LEGACY: &str = include_str!("legacy-main.json");
/// Private module paired exclusively with the historical entry point.
const ORIGINAL: &str = include_str!("legacy-private.json");

/// Return borrowed tokens for the entire bounded `text`. Literal and comment bodies
/// cannot supply declaration fragments. Match one anchored token per iteration.
///
/// The anchored `lexer` accepts only reviewed literal forms.
///
/// Test inputs cover legacy pairs, altered reasons and concealed declarations. See
/// [`source_context::tests::boot_declarations`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/source_context/tests.rs).
///
/// # Errors
/// Return a lexical error for unsupported or incomplete constructs, including raw
/// identifiers, block comments, character literals and unknown escape sequences.
fn tokens<'src>(
    text: &'src str,
    lexer: &Regex,
) -> Result<Vec<&'src str>, String> {
    if text.is_empty()
        || text.len() > super::SOURCE_CAP
        || text.chars().any(|ch| ch < ' ' && !matches!(ch, '\n' | '\t' | '\r'))
    {
        return Err("unsupported source control byte or extent".into());
    }
    let mut rest = text;
    let mut words = Vec::new();
    while !rest.is_empty() {
        let word = lexer.find(rest).ok_or("unsupported boot source token")?.as_str();
        rest = rest.strip_prefix(word).ok_or("boot source token position")?;
        if word.starts_with("//") || word.trim().is_empty() {
            continue;
        }
        if matches!(word, "/*" | "*/" | "'" | "\"")
            || (word.starts_with('\'') && rest.starts_with('\''))
            || (matches!(word, "r" | "br" | "cr") && rest.starts_with('#'))
            || (rest.starts_with('"')
                && word.starts_with(|ch: char| ch == '_' || ch.is_alphabetic())
                && !matches!(word, "b" | "c"))
        {
            return Err("unsupported source comment, lifetime or string prefix".into());
        }
        words.push(word);
    }
    Ok(words)
}

/// Return the position immediately following a unique top-level `part` in `all`.
///
/// Test inputs cover legacy pairs, altered reasons and concealed declarations. See
/// [`source_context::tests::boot_declarations`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/source_context/tests.rs).
///
/// # Errors
/// Reject nesting, mismatched delimiters, extra visibility, attributes or duplicates.
fn declaration(
    all: &[&str],
    part: &[&str],
) -> Result<usize, String> {
    if part.is_empty() {
        return Err("empty reviewed declaration".into());
    }
    let mut hits = all
        .windows(part.len())
        .enumerate()
        .filter(|&(_, window)| window == part);
    let Some((at, _)) = hits.next() else {
        return Err("reviewed boot declaration missing".into());
    };
    let prefix = all.get(..at).ok_or("inconsistent boot declaration offset")?;
    if hits.next().is_some() || !matches!(prefix.last(), None | Some(&";" | &"}")) {
        return Err("ambiguous or prefixed boot declaration".into());
    }
    let mut closers = Vec::new();
    for &word in prefix {
        match word {
            "(" => closers.push(")"),
            "[" => closers.push("]"),
            "{" => closers.push("}"),
            ")" | "]" | "}" if closers.pop() != Some(word) => return Err("unbalanced boot source".into()),
            _ => {}
        }
    }
    if !closers.is_empty() {
        return Err("nested boot declaration".into());
    }
    at.checked_add(part.len())
        .ok_or_else(|| "boot position overflow".into())
}

/// Return the exact reviewed tokens stored as JSON `data`, without lexing the reference with the candidate lexer.
///
/// Test inputs cover legacy pairs, altered reasons and concealed declarations. See
/// [`source_context::tests::boot_declarations`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/source_context/tests.rs).
///
/// # Errors
/// Return a contract error for a malformed or empty reference.
fn reviewed_tokens(data: &str) -> Result<Vec<String>, String> {
    let values: Vec<String> = serde_json::from_str(data).map_err(|error| format!("reviewed boot tokens: {error}"))?;
    if values.is_empty() || values.iter().any(String::is_empty) {
        return Err("empty reviewed token sequence".into());
    }
    Ok(values)
}

/// Return success for a reviewed combination of `entry` entrypoint and `config` module.
/// Frozen JSON arrays contain data only. Compare complete tokens, including the reviewed reason strings.
///
/// Test inputs cover legacy pairs, altered reasons and concealed declarations. See
/// [`source_context::tests::boot_declarations`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/source_context/tests.rs).
///
/// # Errors
/// Reject altered attributes, unmatched versions, ambiguous dispatch or suffix changes.
pub(super) fn recognize(
    entry: &str,
    config: &str,
) -> Result<(), String> {
    let lexer =
        Regex::new(r#"^(?://[^\n]*|\s+|/\*|\*/|"(?:[^"\\]|\\[nrt0\\'"])*"|'?[A-Za-z_][A-Za-z0-9_]*|[0-9]+|::|->|.)"#)
            .map_err(|error| format!("boot lexer: {error}"))?;
    let main = tokens(entry, &lexer)?;
    let private = tokens(config, &lexer)?;
    let _module = declaration(&main, &["mod", "view_config", ";"])?;
    if main.windows(2).filter(|pair| *pair == ["fn", "main"]).count() != 1 {
        return Err("ambiguous boot entrypoint".into());
    }
    let legacy = private == reviewed_tokens(ORIGINAL)?;
    let (reviewed, imports) = if legacy {
        (LEGACY, "use embassy_executor::{Executor, Spawner};")
    } else if private == reviewed_tokens(PRIVATE)? {
        (
            CURRENT,
            "use embassy_executor::{Executor, SpawnError, SpawnToken, Spawner};",
        )
    } else {
        return Err("unreviewed private configuration initializer".into());
    };
    let _imports = declaration(&main, &tokens(imports, &lexer)?)?;
    if main.windows(2).filter(|pair| *pair == ["fn", "spawn_owner"]).count() != usize::from(!legacy) {
        return Err("unexpected boot task launcher count".into());
    }
    let reference = reviewed_tokens(reviewed)?;
    let stop = declaration(&main, &reference.iter().map(String::as_str).collect::<Vec<_>>())?;
    match main.get(stop).copied() {
        None
        | Some(
            "#" | "async" | "fn" | "pub" | "use" | "mod" | "const" | "static" | "unsafe" | "impl" | "struct" | "enum",
        ) => Ok(()),
        _ => Err("unreviewed boot suffix".into()),
    }
}
