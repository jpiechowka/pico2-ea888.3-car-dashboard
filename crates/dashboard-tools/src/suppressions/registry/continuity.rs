//! Compare reviewed sites against the preceding tree. Never regenerate approvals here.
//! Attribute identity and scope are independent of line numbers and full-owner hashes.
use alloc::collections::{BTreeMap, BTreeSet};

use proc_macro2::{Delimiter, TokenStream, TokenTree};

use super::{Record, records, sites};

#[cfg(test)]
mod tests;

/// Bind named declarations by header and statements by all tokens up to their semicolon.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Target {
    /// Still searching the siblings preceding the attribute.
    Before,
    /// Awaiting the annotated item or anonymous block.
    Attribute,
    /// A named function or inline module.
    Named,
    /// Keep the entire statement including every conditional branch.
    Statement,
}

impl Target {
    /// Update the target kind and return whether `token` ends this sibling.
    /// A `let` initializer may have several braced branches before its semicolon.
    fn boundary(
        &mut self,
        token: &TokenTree,
    ) -> bool {
        if *self == Self::Attribute {
            *self = if matches!(token, TokenTree::Ident(key) if key == "let" || key == "use")
                || matches!(token, TokenTree::Punct(punct) if punct.as_char() == '=')
            {
                Self::Statement
            } else if matches!(token, TokenTree::Ident(key) if key == "fn" || key == "mod") {
                Self::Named
            } else {
                Self::Attribute
            };
        }
        matches!(token, TokenTree::Punct(punct) if punct.as_char() == ';')
            || (*self != Self::Statement
                && matches!(token, TokenTree::Group(group) if group.delimiter() == Delimiter::Brace))
    }
}

/// Return the enclosing declaration headers and the target at UTF-8 byte `offset` in `source`.
///
/// Keep visibility, generics, predicates, other attributes and the complete annotation.
/// Bodies of named items may evolve. Anonymous blocks have no stable name, so bind their contents.
/// Outer doc attributes are deliberately ignored. Rust tokenization leaves cfg-disabled code visible.
/// Match [byte ranges](https://docs.rs/proc-macro2/1.0.113/proc_macro2/struct.Span.html#method.byte_range)
/// against the same normalized source as the marker matcher. This does not expand macros.
///
/// # Errors
/// Return a missing or ambiguous attachment instead of guessing across syntax boundaries.
fn attachment(
    source: &TokenStream,
    offset: usize,
) -> Result<Vec<String>, String> {
    let mut context = Vec::new();
    let mut level = source.clone();
    loop {
        let mut header = TokenStream::new();
        let mut tokens = level.into_iter().peekable();
        let mut target = Target::Before;
        let mut child = None;
        while let Some(token) = tokens.next() {
            let span = token.span().byte_range();
            if span.start == offset {
                if !matches!(&token, TokenTree::Punct(punct) if punct.as_char() == '#') {
                    return Err("unbound review marker".into());
                }
                target = Target::Attribute;
            }
            if span.contains(&offset)
                && let TokenTree::Group(group) = token
            {
                context.push(format!("{:?}:{}", group.delimiter(), header));
                child = Some(group.stream());
                break;
            }
            if matches!(&token, TokenTree::Punct(punct) if punct.as_char() == '#')
                && matches!(tokens.peek(), Some(TokenTree::Group(group)) if group.delimiter() == Delimiter::Bracket
                    && matches!(group.stream().into_iter().next(), Some(TokenTree::Ident(key)) if key == "doc"))
            {
                let _doc = tokens.next();
                continue;
            }
            if target.boundary(&token) {
                if target != Target::Before {
                    if target == Target::Named && matches!(token, TokenTree::Group(_)) {
                        context.push(format!("item:{header}"));
                    } else {
                        context.push(format!("statement:{header}:{token}"));
                    }
                    return Ok(context);
                }
                header = TokenStream::new();
                continue;
            }
            header.extend([token]);
        }
        level = child.ok_or("cannot identify expectation attachment")?;
    }
}

/// Return the ordered sites in LF-normalized `source` for `owner` against its exact `entries`.
/// Each result preserves the decision text and its lexical attachment.
///
/// # Errors
/// Reject malformed Rust tokens, unknown sites, mismatched source hashes or incomplete registration.
fn decisions(
    entries: &BTreeMap<&str, Record<'_>>,
    owner: &str,
    source: &str,
) -> Result<Vec<(String, Vec<String>)>, String> {
    let normalized = source.strip_prefix('\u{feff}').unwrap_or(source).replace("\r\n", "\n");
    let tokens = normalized
        .parse::<TokenStream>()
        .map_err(|error| format!("{owner}: {error}"))?;
    let mut seen = BTreeSet::new();
    let mut decisions = Vec::new();
    for site in sites(owner, &normalized)? {
        if entries.get(site.ident).is_none_or(|record| record.row != site.row) || !seen.insert(site.ident) {
            return Err(format!("{}: unverified expectation or owner digest", site.ident));
        }
        decisions.push((site.decision.to_owned(), attachment(&tokens, site.offset)?));
    }
    if seen.len() != entries.values().filter(|row| row.owner == owner).count() {
        return Err(format!("{owner}: missing registered site"));
    }
    Ok(decisions)
}

/// Return success for matching `prior` and `candidate` decisions. Load the two versions of
/// each changed owner once via `sources`. The independent audit still consumes every current site.
///
/// # Errors
/// Reject changed approvals, malformed rows, unavailable source, stale hashes or changed scope.
pub(crate) fn compare<Load>(
    prior: &str,
    candidate: &str,
    sources: Load,
) -> Result<(), String>
where
    Load: Fn(&str) -> Result<(String, String), String>,
{
    let old = records(prior)?;
    let new = records(candidate)?;
    if old.keys().ne(new.keys()) {
        return Err("registered Clippy IDs changed, independent review required".into());
    }
    let mut changed = BTreeSet::new();
    for (ident, before) in &old {
        let after = new.get(ident).ok_or("missing registered site")?;
        if before.owner != after.owner || before.lint != after.lint {
            return Err(format!("{ident}: owner or lint changed, independent review required"));
        }
        if before.row != after.row {
            let _first = changed.insert(before.owner);
        }
    }
    for owner in changed {
        let (before, after) = sources(owner)?;
        if decisions(&old, owner, &before)? != decisions(&new, owner, &after)? {
            return Err(format!(
                "{owner}: expectation or attachment changed, independent review required"
            ));
        }
    }
    Ok(())
}
