//! Parse TOML structurally so quoting and inline tables cannot alter policy decisions.
use toml::{Table, Value};

use super::{Issue, flags};

/// Return whether `value` is a nonempty configured option.
///
/// Nonempty formatting exclusions are rejected in the formatter fixtures.
/// See [`suppressions::tests::corpus`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
fn enabled(value: &Value) -> bool {
    match *value {
        Value::Boolean(flag) => flag,
        Value::Integer(number) => number != 0,
        Value::Float(number) => number != 0.0,
        Value::Datetime(_) => true,
        Value::String(_) => value.as_str().is_some_and(|text| !text.is_empty()),
        Value::Array(_) => value.as_array().is_some_and(|array| !array.is_empty()),
        Value::Table(_) => value.as_table().is_some_and(|table| !table.is_empty()),
    }
}

/// Check `section` under `prefix` for lint levels, appending to `issues`.
///
/// Workspace and package lint declarations cannot weaken a required level.
/// See [`suppressions::tests::corpus`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
///
/// # Errors
/// Return a malformed tool or lint table.
fn lints(
    section: &Table,
    prefix: &str,
    issues: &mut Vec<Issue>,
) -> Result<(), String> {
    let Some(value) = section.get("lints") else {
        return Ok(());
    };
    for (tool, rules) in value.as_table().ok_or("invalid lints table")? {
        if tool == "workspace" {
            if rules.as_bool() != Some(true) {
                issues.push(Issue::new(1, "disabled workspace lint inheritance"));
            }
            continue;
        }
        for (lint, rule) in rules.as_table().ok_or("invalid lint rules")? {
            let level = rule.get("level").unwrap_or(rule).as_str().unwrap_or("invalid");
            if !matches!(level, "deny" | "forbid") {
                issues.push(Issue::new(
                    1,
                    format!("{prefix}lints.{tool}.{lint}: invalid level '{level}'"),
                ));
            }
        }
    }
    Ok(())
}

/// Append Clippy or formatter option violations from `doc` at `name` to `issues`.
///
/// The fixtures exercise extra Clippy settings and disabled formatting.
/// See [`suppressions::tests::corpus`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
fn tools(
    name: &str,
    doc: &Table,
    issues: &mut Vec<Issue>,
) {
    if matches!(name, "clippy.toml" | ".clippy.toml") {
        for (key, value) in doc {
            let allowed = match key.as_str() {
                "check-private-items" => value.as_bool() == Some(true),
                "missing-docs-in-crate-items" | "missing-docs-allow-unused" => value.as_bool() == Some(false),
                _ => false,
            };
            if !allowed {
                issues.push(Issue::new(1, format!("unreviewed Clippy setting {key}")));
            }
        }
    }
    if matches!(name, "rustfmt.toml" | ".rustfmt.toml") {
        for key in ["ignore", "skip_children", "disable_all_formatting"] {
            if doc.get(key).is_some_and(enabled) {
                issues.push(Issue::new(1, format!("formatting exclusion {key}")));
            }
        }
        for key in ["unstable_features", "format_code_in_doc_comments"] {
            if doc.get(key).is_some_and(|value| value.as_bool() != Some(true)) {
                issues.push(Issue::new(1, format!("disabled formatting option {key}")));
            }
        }
        let width = doc
            .get("doc_comment_code_block_width")
            .and_then(Value::as_integer)
            .unwrap_or_default();
        let max = doc.get("max_width").and_then(Value::as_integer).unwrap_or(100);
        if width > max {
            issues.push(Issue::new(1, "doc_comment_code_block_width exceeds max_width"));
        }
    }
}

/// Return policy findings for TOML `text` at lowercase filename `name`.
///
/// The TOML mutations cover both compiler overrides and formatter exclusions.
/// See [`suppressions::tests::corpus`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
///
/// # Errors
/// Reject malformed TOML or unexpected policy table shapes.
pub(super) fn inspect(
    name: &str,
    text: &str,
) -> Result<Vec<Issue>, String> {
    let doc: Table = text.parse::<Table>().map_err(|error| error.message().to_owned())?;
    let mut found = Vec::new();
    tools(name, &doc, &mut found);
    lints(&doc, "", &mut found)?;
    if let Some(workspace) = doc.get("workspace") {
        lints(
            workspace.as_table().ok_or("invalid workspace table")?,
            "workspace.",
            &mut found,
        )?;
    }
    if let Some(environment) = doc.get("env") {
        for (key, raw) in environment.as_table().ok_or("invalid environment table")? {
            let value = if let Some(table) = raw.as_table() {
                table.get("value").and_then(Value::as_str).unwrap_or_default()
            } else {
                raw.as_str().ok_or("expected string environment value")?
            };
            for message in flags::environment(key, value)? {
                found.push(Issue::new(1, message));
            }
        }
    }
    if let Some(build) = doc.get("build").and_then(Value::as_table) {
        if build
            .get("warnings")
            .is_some_and(|value| value.as_str() != Some("deny"))
        {
            found.push(Issue::new(1, "weakened build.warnings"));
        }
        for key in ["rustc", "rustdoc", "rustc-wrapper", "rustc-workspace-wrapper"] {
            if build.get(key).is_some_and(enabled) {
                found.push(Issue::new(1, format!("build.{key}: external tool override")));
            }
        }
    }
    let config = matches!(name, "config.toml" | "config");
    if config && doc.contains_key("include") {
        found.push(Issue::new(1, "unreviewed Cargo config include"));
    }
    let mut pending = doc.values().collect::<Vec<_>>();
    while let Some(value) = pending.pop() {
        if let Some(table) = value.as_table() {
            pending.extend(table.values());
        } else if let Some(array) = value.as_array() {
            pending.extend(array);
        } else {
            found.extend(flags::findings(value.as_str().unwrap_or_default(), 1)?);
        }
    }
    if config {
        for (index, row) in text.lines().enumerate() {
            if !row.trim_start().starts_with('#') && regex!(r#"['"]@[^'"]+['"]"#)?.is_match(row) {
                found.push(Issue::new(index.saturating_add(1), "opaque compiler response file"));
            }
        }
    }
    Ok(found)
}
