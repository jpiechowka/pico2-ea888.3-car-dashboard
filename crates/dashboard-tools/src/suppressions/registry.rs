//! Consume exact lint decisions only once, comparing LF-normalized complete source hashes.
use alloc::collections::BTreeMap;
use std::path::Path;

use serde_json::Value;

use super::{EXPECT_ERROR, Issue, REGISTRY, read};
use crate::{evidence, sha};

pub mod continuity;

/// Return the unique approved rows from `root`. Only individual denied nursery or restriction members qualify.
///
/// Duplicate IDs, wrong lint groups and path traversal cannot qualify for approval.
/// See [`suppressions::tests::registry_scope`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
///
/// # Errors
/// Return missing, malformed, duplicated or out-of-scope records and invalid tool inventories.
pub(super) fn approvals(root: &Path) -> Result<BTreeMap<String, String>, String> {
    let source = read(&root.join("docs/validation/rust-lint-inventory.json"))?;
    let inventory = evidence::parse(source.as_bytes(), "Rust lint inventory")?;
    let rules = inventory
        .pointer("/tools/clippy")
        .and_then(Value::as_object)
        .ok_or("missing Clippy inventory")?;
    let text = read(&root.join("LINT_POLICY.md"))?;
    let mut entries = BTreeMap::new();
    for (ident, record) in records(&text)? {
        let lint = record.lint;
        let rule = rules.get(lint).ok_or_else(|| format!("{ident}: missing Clippy rule"))?;
        let groups = rule
            .get("groups")
            .and_then(Value::as_array)
            .ok_or("invalid Clippy rule groups")?;
        if rule.get("level").and_then(Value::as_str) != Some("deny")
            || groups.len() != 1
            || !matches!(groups.first().and_then(Value::as_str), Some("restriction" | "nursery"))
        {
            return Err(format!("{ident}: unexpected Clippy review scope"));
        }
        let _unique = entries.insert(ident.to_owned(), record.row.to_owned());
    }
    Ok(entries)
}

/// A unique decision. The exact row includes the normalized source digest.
struct Record<'text> {
    /// Repository-relative source path restricted to reviewed application trees.
    owner: &'text str,
    /// Single unqualified Clippy lint name.
    lint: &'text str,
    /// Strict canonical Markdown row consumed by the independent source audit.
    row: &'text str,
}

/// Return one nonempty registry parsed from `text`, indexed by stable site ID.
///
/// # Errors
/// Reject malformed rows, duplicated IDs, unsafe owner paths and missing or repeated registry markers.
fn records(text: &str) -> Result<BTreeMap<&str, Record<'_>>, String> {
    if text.lines().filter(|&line| line == REGISTRY).count() != 1 {
        return Err("expected exactly one reviewed exception registry".into());
    }
    let mut entries = BTreeMap::new();
    // Detect a damaged ID or column separator too. Family ranges in the
    // explanatory table use an en dash immediately after the first ID.
    let prefix = regex!(r"^\s*\|\s*[A-Za-z][0-9]+(?:\s|\||$)")?;
    let grammar = regex!(r"^\| ([A-Z][0-9]{3}) \| \x60([\w./-]+\.rs)\x60 \| \x60(\w+)\x60 \| ([0-9a-f]{64}) \|$")?;
    for row in text.lines().filter(|row| prefix.is_match(row)) {
        let captures = grammar.captures(row).ok_or("malformed Clippy review row")?;
        let (_, [ident, owner, lint, _hash]) = captures.extract();
        if !["firmware/ble-probe/src/", "firmware/pico2/src/", "configurator/src/"]
            .iter()
            .any(|root_path| owner.starts_with(root_path))
            || owner.split('/').any(|component| matches!(component, "" | "." | ".."))
            || entries.insert(ident, Record { owner, lint, row }).is_some()
        {
            return Err(format!("{ident}: unexpected Clippy review scope"));
        }
    }
    if entries.is_empty() {
        return Err("missing reviewed Clippy sites".into());
    }
    Ok(entries)
}

/// One source occurrence, shared by continuity and the independent finding audit.
struct Site<'text> {
    /// One-based line of the expectation keyword.
    line: usize,
    /// Exact registry identifier.
    ident: &'text str,
    /// Required canonical row with a freshly computed full-file SHA-256.
    row: String,
    /// Exact marker, rationale, configuration gate, attribute and reason.
    decision: &'text str,
    /// UTF-8 byte offset of the attribute's leading hash in normalized source.
    offset: usize,
}

/// Return the rows and expectation lines for `name` and LF-normalized source `text`.
///
/// A missing rationale, malformed attribute or orphaned identifier breaks the review.
/// See [`suppressions::tests::reviewed_owners`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
///
/// # Errors
/// Reject orphaned markers, invalid rationale, conditional scope mismatches and unparseable sites.
fn sites<'text>(
    name: &str,
    text: &'text str,
) -> Result<Vec<Site<'text>>, String> {
    let count = text.matches(concat!("CLIPPY-", "LOCAL")).count();
    if count == 0 {
        return Ok(Vec::new());
    }
    let pattern = regex!(
        r#"(?m)^[ \t]*// CLIPPY[-]LOCAL ([A-Z][0-9]{3}) (?:\x{2014}|-) ([^\n]{12,})\n[ \t]*#\[(?:cfg_attr\(\s*(filter_(?:pico2|ngm_identity|ngm_collector|ble_probe)_(?:info|warn|error)),\s*)?expect\(\s*clippy::(\w+),\s*reason\s*=\s*"([^"\n]{12,})"\s*,?\s*\)\s*(\))?\]"#
    )?;
    let checksum = sha(text.as_bytes());
    let mut rows = Vec::new();
    for matched in pattern.captures_iter(text) {
        let field = |key| matched.get(key).ok_or("missing Clippy field");
        let ident = field(1)?.as_str();
        let rationale = field(2)?;
        let gate = matched.get(3).is_some();
        let lint = field(4)?.as_str();
        let reason = field(5)?.as_str();
        if rationale.as_str().trim().chars().count() < 12 || reason.trim().chars().count() < 12 {
            return Err(format!("{ident}: missing Clippy rationale or reason"));
        }
        if gate != matched.get(6).is_some() || gate != (lint == "missing_asserts_for_indexing") {
            return Err(format!("{ident}: only level-specific defmt blocks are conditional"));
        }
        let start = rationale.end();
        let attribute = text.get(start..field(0)?.end()).ok_or("bad expectation range")?;
        let offset = start.saturating_add(attribute.find("expect(").ok_or("missing expectation")?);
        let location = text
            .get(..offset)
            .ok_or("bad expectation offset")?
            .matches('\n')
            .count()
            .saturating_add(1);
        rows.push(Site {
            line: location,
            ident,
            row: format!("| {ident} | `{name}` | `{lint}` | {checksum} |"),
            decision: field(0)?.as_str(),
            offset: start
                .checked_add(attribute.find('#').ok_or("missing attribute")?)
                .ok_or("bad attribute offset")?,
        });
    }
    if rows.len() != count {
        return Err(format!("{name}: malformed or orphaned Clippy review marker"));
    }
    Ok(rows)
}

/// Remove only exact registered `issues` in `text` at `name`, consuming `remaining` entries once.
///
/// Changing an unrelated line of the owner invalidates the original approval.
/// See [`suppressions::tests::reviewed_owners`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
///
/// # Errors
/// Return an unexpected scope, changed owner, missing or ambiguous observation. Earlier rows may be consumed.
pub(super) fn review(
    name: &str,
    text: &str,
    issues: &mut Vec<Issue>,
    remaining: &mut BTreeMap<String, String>,
) -> Result<(), String> {
    for site in sites(name, &text.replace("\r\n", "\n"))? {
        let ident = site.ident;
        if remaining.get(ident) != Some(&site.row) {
            return Err(format!("{ident}: unreviewed expectation or changed owner"));
        }
        let mut positions = issues
            .iter()
            .enumerate()
            .filter(|&(_, issue)| issue.line == site.line && issue.message == EXPECT_ERROR);
        let (position, _) = positions
            .next()
            .ok_or_else(|| format!("{ident}: missing or ambiguous expectation"))?;
        if positions.next().is_some() {
            return Err(format!("{ident}: missing or ambiguous expectation"));
        }
        let _consumed = issues.remove(position);
        let _registered = remaining.remove(ident).ok_or("missing expected registration")?;
    }
    Ok(())
}
