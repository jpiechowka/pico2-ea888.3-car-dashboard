//! Visible API observations, receiver provenance and nonvacuous assertion checks.
use alloc::collections::BTreeSet;

use super::{Block, Contract, suppressions};

/// Return Rust words from `source` with the original line numbers, quoting literal values as JSON.
///
/// A quoted or disabled assertion cannot substitute for an observable call. See
/// [`visible_calls_and_assertions`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests.rs).
///
/// # Errors
/// Reject malformed Rust tokens or unrepresentable literal data.
fn tokens(source: &str) -> Result<Vec<(String, usize)>, String> {
    suppressions::lex(source)?
        .into_iter()
        .filter(|token| token.kind != "doc")
        .map(|token| {
            let word = if token.kind == "literal" {
                serde_json::to_string(&token.text).map_err(|error| error.to_string())?
            } else {
                token.text
            };
            Ok((word, token.line))
        })
        .collect()
}

/// Return all non-documentation code words in `source` for direct-import and assertion checks.
///
/// A generic result annotation may precede an assignment, whereas a comparison is never a binding. See
/// [`typed_assignment_and_comparisons`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/inspect.rs).
///
/// # Errors
/// Return lexical or literal encoding errors.
pub(super) fn words(source: &str) -> Result<Vec<String>, String> {
    Ok(tokens(source)?.into_iter().map(|(value, _)| value).collect())
}

/// Split `words` immediately inside a macro into top-level operands, returning borrowed token slices.
///
/// A quoted or disabled assertion cannot substitute for an observable call. See
/// [`visible_calls_and_assertions`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests.rs).
///
/// # Errors
/// Reject unterminated assertions and invalid token extents.
fn arguments<'code>(words: &'code [&'code str]) -> Result<Vec<&'code [&'code str]>, String> {
    let mut operands = Vec::new();
    let mut depth = 0_usize;
    let mut start = 0_usize;
    for (index, &word) in words.iter().enumerate() {
        match word {
            "(" | "[" | "{" => depth = depth.saturating_add(1),
            ")" | "]" | "}" if depth == 0 => {
                if index > start {
                    operands.push(words.get(start..index).ok_or("invalid assertion argument")?);
                }
                return Ok(operands);
            }
            ")" | "]" | "}" => depth = depth.saturating_sub(1),
            "," if depth == 0 => {
                operands.push(words.get(start..index).ok_or("invalid assertion operand")?);
                start = index.saturating_add(1);
            }
            _ => {}
        }
    }
    Err("unterminated assertion".into())
}

/// Return `expression` with redundant outer parentheses and trailing additive/multiplicative identities removed.
///
/// A hidden reassignment or a comparison with an equivalent expression invalidates the observation. See
/// [`reassignments_and_constants`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests.rs).
fn normalized<'code>(expression: &'code [&'code str]) -> &'code [&'code str] {
    let mut remaining = expression;
    while let Some((&first, rest)) = remaining.split_first() {
        let end = remaining.len().saturating_sub(2);
        let tail = remaining.get(end..).unwrap_or_default();
        if tail == ["+", "0"] || tail == ["-", "0"] || tail == ["*", "1"] || tail == ["/", "1"] {
            remaining = remaining.get(..end).unwrap_or_default();
        } else if first == "(" && rest.last() == Some(&")") {
            let body = rest.get(..rest.len().saturating_sub(1)).unwrap_or_default();
            let mut depth = 1_usize;
            for &word in body {
                match word {
                    "(" => depth = depth.saturating_add(1),
                    ")" => depth = depth.saturating_sub(1),
                    _ => {}
                }
                if depth == 0 {
                    return remaining;
                }
            }
            remaining = body;
        } else {
            break;
        }
    }
    remaining
}

/// Return whether `expression` asserts a tautology, literal result or a comparison with itself.
///
/// A hidden reassignment or a comparison with an equivalent expression invalidates the observation. See
/// [`reassignments_and_constants`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests.rs).
fn vacuous(expression: &[&str]) -> bool {
    let words = normalized(expression);
    if words == ["true"] || words == ["false"] {
        return true;
    }
    for (index, pair) in words.windows(2).enumerate() {
        let left = normalized(words.get(..index).unwrap_or_default());
        let right = normalized(words.get(index.saturating_add(2)..).unwrap_or_default());
        if pair == ["|", "|"] {
            if left == ["true"]
                || right == ["true"]
                || left.strip_prefix(&["!"]) == Some(right)
                || right.strip_prefix(&["!"]) == Some(left)
            {
                return true;
            }
            continue;
        }
        if pair == ["&", "&"] {
            if left == ["false"] || right == ["false"] {
                return true;
            }
            continue;
        }
        if pair.last() == Some(&"=")
            && pair.first().is_some_and(|&op| matches!(op, "=" | "!" | "<" | ">"))
            && left == right
        {
            return true;
        }
    }
    false
}

/// Return whether a real assertion in `visible` depends on `observed` words and the requested `markers`.
/// Empty markers permit a normal success demonstration.
///
/// A quoted or disabled assertion cannot substitute for an observable call. See
/// [`visible_calls_and_assertions`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests.rs).
///
/// # Errors
/// Reject invalid macro argument framing.
fn observed_assertion(
    visible: &[&str],
    observed: &BTreeSet<&str>,
    markers: &[&str],
) -> Result<bool, String> {
    for (index, &word) in visible.iter().enumerate() {
        if !matches!(word, "assert" | "assert_eq" | "assert_ne") || visible.get(index.saturating_add(1)) != Some(&"!") {
            continue;
        }
        let args = arguments(
            visible
                .get(index.saturating_add(3)..)
                .ok_or("missing assertion arguments")?,
        )?;
        let Some(&first) = args.first() else {
            continue;
        };
        let second = if word == "assert" {
            if vacuous(first) {
                continue;
            }
            [].as_slice()
        } else {
            let Some(&other) = args.get(1) else {
                continue;
            };
            if normalized(first) == normalized(other)
                || [first, other].into_iter().any(|side| side.len() > 1 && vacuous(side))
            {
                continue;
            }
            other
        };
        let mut expression = first.iter().chain(second);
        if expression.clone().any(|value| observed.contains(value))
            && (markers.is_empty() || expression.any(|token| markers.contains(token)))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Strip one balanced trailing `open` and `close` group from `input`, returning the preceding receiver tokens.
///
/// A method on a different receiver gets no credit even when the right type is imported. See
/// [`receiver_ownership`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests.rs).
fn before_group<'word>(
    input: &'word [&'word str],
    open: &str,
    close: &str,
) -> &'word [&'word str] {
    if !input.ends_with(&[close]) {
        return input;
    }
    let mut depth = 0_usize;
    for (index, &word) in input.iter().enumerate().rev() {
        if word == close {
            depth = depth.saturating_add(1);
        }
        if word == open {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return input.get(..index).unwrap_or_default();
            }
        }
    }
    input
}

/// Check the exact `prefix` of an API occurrence, returning whether it binds to one of the `owners`
/// or the local receiver `bindings`.
///
/// A method on a different receiver gets no credit even when the right type is imported. See
/// [`receiver_ownership`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests.rs).
fn receiver(
    prefix: &[&str],
    owners: &BTreeSet<&str>,
    bindings: &BTreeSet<&str>,
) -> bool {
    if let Some(path) = prefix.strip_suffix(&[":", ":"]) {
        let base = before_group(path, "<", ">");
        let direct = base.strip_suffix(&[":", ":"]).unwrap_or(base);
        return direct.last().is_some_and(|word| owners.contains(word));
    }
    let Some(path) = prefix.strip_suffix(&["."]) else {
        return false;
    };
    let base = before_group(path, "(", ")");
    if let Some((&name, parent)) = base.split_last() {
        return owners.contains(name)
            || bindings.contains(name)
            || parent
                .strip_suffix(&[":", ":"])
                .and_then(|part| part.last())
                .is_some_and(|owner| owners.contains(owner));
    }
    false
}

/// Split a binding or write in `statement`, returning its names, optional type annotation and right-hand value.
/// Comparisons and closure arrows return no assignment.
///
/// A generic result annotation may precede an assignment, whereas a comparison is never a binding. See
/// [`typed_assignment_and_comparisons`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/inspect.rs).
fn assignment<'word>(statement: &'word [&'word str]) -> Option<Assignment<'word>> {
    for (index, &word) in statement.iter().enumerate() {
        if word != "=" || index == 0 {
            continue;
        }
        let before = statement.get(..index)?;
        let previous = before.last().copied()?;
        let value = statement.get(index.checked_add(1)?..)?;
        if matches!(previous, "=" | "!" | "<")
            || (previous == ">" && !(before.contains(&"let") && before.contains(&":") && before.contains(&"<")))
            || value.first().is_some_and(|&token| matches!(token, "=" | ">"))
        {
            continue;
        }
        let left = before.splitn(2, |&token| token == "let").nth(1).unwrap_or(before);
        let mut parts = left.splitn(2, |&token| token == ":");
        let names = parts
            .next()?
            .iter()
            .copied()
            .filter(|&token| identifier(token) && !matches!(token, "mut" | "ref" | "_"))
            .collect();
        return Some(Assignment {
            names,
            annotation: parts.next().unwrap_or_default(),
            value,
        });
    }
    None
}

/// Borrowed assignment components for local dataflow.
struct Assignment<'word> {
    /// Assigned identifier names, excluding modifiers.
    names: Vec<&'word str>,
    /// Type names after an explicit colon.
    annotation: &'word [&'word str],
    /// Right side without the assignment operator.
    value: &'word [&'word str],
}

/// Return whether `word` is an identifier eligible for binding and use tracking.
///
/// A method on a different receiver gets no credit even when the right type is imported. See
/// [`receiver_ownership`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests.rs).
fn identifier(word: &str) -> bool {
    let mut characters = word.chars();
    characters
        .next()
        .is_some_and(|symbol| symbol.is_alphabetic() || symbol == '_')
        && characters.all(|symbol| symbol.is_alphanumeric() || symbol == '_')
}

/// Return whether `words` include a disabled branch, local replacement for `name`, or assertion substitute.
///
/// A quoted or disabled assertion cannot substitute for an observable call. See
/// [`visible_calls_and_assertions`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests.rs).
fn disabled(
    words: &[&str],
    name: &str,
) -> bool {
    words.windows(2).any(|pair| {
        pair == ["if", "false"]
            || pair == ["cfg", "("]
            || pair == ["cfg_attr", "("]
            || pair == ["fn", name]
            || (pair.last() == Some(&"!")
                && pair
                    .first()
                    .is_some_and(|&word| matches!(word, "todo" | "unimplemented" | "unreachable" | "macro_rules")))
    })
}

/// Names and bindings carried between statements in one snippet.
#[derive(Default)]
struct Context<'word> {
    /// Definition or re-export names, including imported workflow names for modules.
    names: BTreeSet<&'word str>,
    /// All eligible associated types or trait aliases.
    owners: BTreeSet<&'word str>,
    /// Current receiver bindings, including hidden setup.
    receivers: BTreeSet<&'word str>,
    /// Variables visibly derived from the API.
    observed: BTreeSet<&'word str>,
}

impl<'word> Context<'word> {
    /// Resolve visible `statement` uses of `kind` according to `shown` and return eligible assertion tokens.
    ///
    /// A method on a different receiver gets no credit even when the right type is imported. See
    /// [`receiver_ownership`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests.rs).
    fn uses(
        &mut self,
        statement: &'word [&'word str],
        shown: &[bool],
        kind: &str,
    ) -> BTreeSet<&'word str> {
        let mut local = self.observed.clone();
        for (index, &candidate) in statement.iter().enumerate() {
            if shown.get(index) != Some(&true) || !self.names.contains(candidate) {
                continue;
            }
            let tail = statement.get(index.saturating_add(1)..).unwrap_or_default();
            let prefix = statement.get(..index).unwrap_or_default();
            if (kind == "function" && !tail.starts_with(&["("]) && !tail.starts_with(&[":", ":", "<"]))
                || (matches!(kind, "macro" | "proc_macro") && !tail.starts_with(&["!"]))
                || (!self.owners.is_empty() && !receiver(prefix, &self.owners, &self.receivers))
            {
                continue;
            }
            local.extend([candidate]);
            if let Some(&name) = prefix.strip_suffix(&["."]).and_then(|tokens| tokens.last())
                && identifier(name)
            {
                self.observed.extend([name]);
            }
        }
        local
    }

    /// Apply `binding` from a `visible` or hidden statement to receiver and observation provenance using `local` names.
    ///
    /// A hidden reassignment or a comparison with an equivalent expression invalidates the observation. See
    /// [`reassignments_and_constants`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests.rs).
    fn update(
        &mut self,
        binding: Assignment<'word>,
        visible: bool,
        local: &BTreeSet<&str>,
    ) {
        let observed = visible
            && (binding.annotation.iter().any(|name| self.names.contains(name))
                || binding.value.iter().any(|name| local.contains(name)));
        let direct = binding.annotation.iter().any(|name| self.owners.contains(name))
            || binding
                .value
                .iter()
                .take_while(|&&word| !matches!(word, "(" | "{" | "."))
                .any(|name| self.owners.contains(name) || self.receivers.contains(name));
        if observed {
            self.observed.extend(binding.names.iter().copied());
        } else {
            self.observed.retain(|name| !binding.names.contains(name));
        }
        if direct {
            self.receivers.extend(binding.names);
        } else {
            self.receivers.retain(|name| !binding.names.contains(name));
        }
    }
}

/// Return syntax issues for `item`'s example `block` in crate `name`. A `boundary` check requires visible failure
/// evidence from the same API. Semantic relevance still requires human review.
///
/// A quoted or disabled assertion cannot substitute for an observable call. See
/// [`visible_calls_and_assertions`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests.rs).
///
/// # Errors
/// Reject lexical failure, malformed assertions or inconsistent visibility metadata.
pub(in crate::quality_fixtures) fn inspect(
    item: &Contract,
    block: &Block,
    name: &str,
    boundary: bool,
) -> Result<Vec<String>, String> {
    let tokenized = tokens(&block.compiled())?;
    let code: Vec<_> = tokenized.iter().map(|token| token.0.as_str()).collect();
    if !code.contains(&name) {
        return Ok(vec![format!("example does not reference {name}")]);
    }
    if disabled(&code, &item.name) {
        return Ok(vec![
            "example contains a placeholder, disabled block or local assertion substitute".into(),
        ]);
    }
    let hidden: BTreeSet<_> = (1_usize..)
        .zip(block.source.lines())
        .filter_map(|(index, line)| {
            let text = line.trim();
            (text == "#" || text.starts_with("# ")).then_some(index)
        })
        .collect();
    let displayed: Vec<_> = tokenized.iter().map(|token| !hidden.contains(&token.1)).collect();
    let mut context = Context {
        names: item.aliases.iter().map(String::as_str).collect(),
        owners: item.owner.iter().map(String::as_str).collect(),
        ..Context::default()
    };
    context.names.extend([item.name.as_str()]);
    if item.kind == "module" {
        context.names.extend([name]);
        for (index, &word) in code.iter().enumerate() {
            if word == "use"
                && let Some(tail) = code.get(index..)
                && let Some(end) = tail.iter().position(|&part| part == ";")
                && let Some(path) = tail.get(1..end)
                && path.contains(&name)
            {
                context
                    .names
                    .extend(path.iter().copied().filter(|part| identifier(part)));
            }
        }
    }
    let markers = if !boundary {
        [].as_slice()
    } else if item.fallible == "Result" {
        &["Err", "is_err"]
    } else {
        &["None", "is_none"]
    };
    let mut start = 0_usize;
    let mut depth = 0_usize;
    for (index, &word) in code.iter().enumerate() {
        match word {
            "[" | "(" => depth = depth.saturating_add(1),
            "]" | ")" => depth = depth.saturating_sub(1),
            _ => {}
        }
        let end = index.saturating_add(1);
        if (word == ";" && depth == 0) || end == code.len() {
            let statement = code.get(start..end).ok_or("invalid statement extent")?;
            let shown = displayed.get(start..end).ok_or("invalid visibility extent")?;
            start = end;
            if statement.first() == Some(&"use") {
                continue;
            }
            let local = context.uses(statement, shown, &item.kind);
            if let Some(binding) = assignment(statement) {
                context.update(binding, shown.contains(&true), &local);
            }
            let visible: Vec<_> = statement
                .iter()
                .zip(shown)
                .filter_map(|(&value, &keep)| keep.then_some(value))
                .collect();
            if observed_assertion(&visible, &local, markers)? {
                return Ok(Vec::new());
            }
        }
    }
    Ok(vec![format!(
        "missing visible use and nontrivial assertion for {}",
        item.name
    )])
}

#[cfg(test)]
mod tests {
    //! Assignment parser regression.
    use super::{assignment, words};
    /// Verify typed generic bindings while excluding comparison operators.
    ///
    /// # Errors
    /// Return tokenization and assignment classification failures.
    #[test]
    fn typed_assignment_and_comparisons() -> Result<(), String> {
        use crate::checks::check_eq;
        for (source, valid) in [
            ("let sample: Result<Sample, Fault> = demo::next()", true),
            ("first >= last", false),
            ("first <= last", false),
        ] {
            let tokens = words(source)?;
            let text: Vec<_> = tokens.iter().map(String::as_str).collect();
            check_eq!(assignment(&text).is_some(), valid);
        }
        Ok(())
    }
}
