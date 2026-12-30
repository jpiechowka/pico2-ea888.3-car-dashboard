//! Rustdoc extraction, lexical test ownership and required negative diagnostics.
use alloc::collections::BTreeSet;
use std::path::Path;

use serde_json::Value;

use super::{Contract, Doctest, array, field, suppressions, text};
use crate::quality_fixtures::json_lines;

/// Return true only for the unnumbered provider restriction in the documented `name` and exact `code`.
///
/// A changed restriction note cannot establish the expected failure of the original implementation. See
/// [`unnumbered_provider_requires_both_sites`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests.rs).
///
/// # Errors
/// Return invalid regular expression errors.
pub(super) fn provider(
    name: &str,
    code: &str,
) -> Result<bool, String> {
    Ok(matcher!(
        r"^(?:.*/)?src/acquisition\.rs - (?:acquisition|measurements)::AcquisitionOwner(?:<[^>]+>)? \(line \d+\)$"
    )?
    .is_match(&name.replace('\\', "/"))
        && code
            .lines()
            .any(|line| line == "use dashboard_core::acquisition::ConfigurationHandle;")
        && code
            .lines()
            .any(|line| line == "impl ConfigurationHandle for Switching {"))
}

/// Return the only primary trimmed source line of `diagnostic`, or no value for ambiguous or absent evidence.
///
/// A changed restriction note cannot establish the expected failure of the original implementation. See
/// [`unnumbered_provider_requires_both_sites`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests.rs).
///
/// # Errors
/// Reject malformed spans and non-text source lines.
fn primary(diagnostic: &Value) -> Result<Option<&str>, String> {
    let mut line = None;
    for span in array(diagnostic, "spans")? {
        if field(span, "is_primary")?.as_bool() == Some(true) {
            for entry in array(span, "text")? {
                if line.replace(text(entry, "text")?.trim()).is_some() {
                    return Ok(None);
                }
            }
        }
    }
    Ok(line)
}

/// Return whether the unnumbered `diagnostic` matches both the attempted implementation and the real restricting trait.
///
/// A changed restriction note cannot establish the expected failure of the original implementation. See
/// [`unnumbered_provider_requires_both_sites`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests.rs).
///
/// # Errors
/// Reject incomplete source evidence and malformed diagnostic fields.
fn restriction(diagnostic: &Value) -> Result<bool, String> {
    if text(diagnostic, "level")? != "error"
        || text(diagnostic, "message")? != "trait cannot be implemented outside `dashboard_core`"
        || primary(diagnostic)? != Some("impl ConfigurationHandle for Switching {")
    {
        return Ok(false);
    }
    for child in array(diagnostic, "children")? {
        if child.get("level").and_then(Value::as_str) == Some("note")
            && child.get("message").and_then(Value::as_str) == Some("trait restricted here")
            && primary(child)? == Some("pub impl(self) trait ConfigurationHandle {")
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Return success only when every expected compiler error in `case` appears once in JSON `stderr`.
///
/// A changed restriction note cannot establish the expected failure of the original implementation. See
/// [`unnumbered_provider_requires_both_sites`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests.rs).
///
/// # Errors
/// Reject missing, repeated and unrelated warnings or diagnostics. Ignore only the final abort summary.
pub(super) fn negative(
    case: &Doctest,
    stderr: &str,
) -> Result<(), String> {
    let required: BTreeSet<_> = matcher!(r"\bE\d{4}\b")?
        .find_iter(&case.info)
        .map(|capture| capture.as_str())
        .collect();
    let mut expected: Vec<_> = required.into_iter().collect();
    let special = expected.is_empty() && provider(&case.name, &case.code)?;
    if special {
        expected.push("restricted provider");
    }
    let mut actual = Vec::new();
    for diagnostic in json_lines(stderr)? {
        if !matches!(
            diagnostic.get("level").and_then(Value::as_str),
            Some("warning" | "error")
        ) {
            continue;
        }
        let message = text(&diagnostic, "message")?;
        if let Some(code) = diagnostic.get("code").filter(|item| !item.is_null()) {
            actual.push(text(code, "code")?.to_owned());
            continue;
        }
        if diagnostic
            .get("spans")
            .is_none_or(|spans| spans.as_array().is_some_and(Vec::is_empty))
            && matcher!(r"^aborting due to \d+ previous errors?$")?.is_match(message)
        {
            continue;
        }
        if special && restriction(&diagnostic)? {
            actual.push("restricted provider".to_owned());
        } else {
            return Err(format!("{}: unexpected compiler diagnostic", case.name));
        }
    }
    actual.sort_unstable();
    if expected.is_empty() || actual != expected {
        return Err(format!(
            "{}: expected {}, got {}",
            case.name,
            expected.join(","),
            actual.join(",")
        ));
    }
    Ok(())
}

/// Return all discovery records in version-two rustdoc `data`, checking each against the selected `edition`.
///
/// The extracted doctests must identify the same assertions later executed by libtest. See
/// [`discovery_format_execution_and_baseline`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests/runtime.rs).
///
/// # Errors
/// Reject malformed discovery, extraction, flags or source identities. Mode and source-guard findings remain on cases.
pub(in crate::quality_fixtures) fn discover(
    data: &Value,
    edition: &str,
) -> Result<Vec<Doctest>, String> {
    if field(data, "format_version")?.as_u64() != Some(2) {
        return Err("unknown rustdoc doctest schema".into());
    }
    let mut cases = Vec::new();
    for test in array(data, "doctests")? {
        let attributes = field(test, "doctest_attributes")?;
        let code = text(test, "original_code")?;
        let info = text(attributes, "original")?;
        let name = text(test, "name")?;
        let file = text(test, "file")?;
        let line = field(test, "line")?.as_u64().ok_or("missing doctest line")?;
        if !name.starts_with(&format!("{file} - ")) || !name.ends_with(&format!("(line {line})")) {
            return Err(format!("inconsistent doctest source location: {name}"));
        }
        let mut problems = Vec::new();
        if text(attributes, "ignore")? != "None"
            || field(attributes, "rust")?.as_bool() != Some(true)
            || !array(attributes, "unknown")?.is_empty()
            || field(attributes, "test_harness")?.as_bool() != Some(false)
            || field(attributes, "should_panic")?.as_bool() != Some(false)
        {
            problems.push("ignored, unknown or unsupported doctest mode".into());
        }
        let actual = field(attributes, "edition")?;
        if !actual.is_null() && actual.as_str() != Some(edition) {
            problems.push("doctest edition differs from the selected crate".into());
        }
        let fail = field(attributes, "compile_fail")?
            .as_bool()
            .ok_or("invalid negative mode")?;
        if fail && array(attributes, "error_codes")?.is_empty() && !provider(name, code)? {
            problems.push("compile_fail needs a specific diagnostic code".into());
        }
        let generated = field(test, "doctest_code")?;
        let returns_result = match generated.get("wrapper") {
            Some(wrapper) if !wrapper.is_null() => {
                field(wrapper, "returns_result")?
                    .as_bool()
                    .ok_or("invalid result wrapper")?
            }
            _ => false,
        };
        let attributes_text = text(generated, "crate_level")?;
        if !matcher!(r"#!\[\s*(?:deny|forbid)\s*\([^)]*\bwarnings\b")?.is_match(attributes_text) {
            problems.push("doctest must enable deny(warnings) via the crate doc(test(attr(...)))".into());
        }
        if matcher!(r"#!\[\s*allow\s*\(")?.is_match(attributes_text) {
            problems.push("rustdoc injected a crate-wide allowance".into());
        }
        problems.extend(suppressions::rust(code, true)?);
        cases.push(Doctest {
            name: name.into(),
            code: code.into(),
            info: info.into(),
            negative: fail,
            compile_only: field(attributes, "no_run")?
                .as_bool()
                .ok_or("invalid compile-only mode")?,
            problems,
            returns_result,
        });
    }
    Ok(cases)
}

/// Return whether `case` belongs to `item` under crate `name`, including generic owner, lexical module and location.
///
/// A similarly named method in another module cannot satisfy this definition. See
/// [`definition_coordinates`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests.rs).
///
/// # Errors
/// Reject invalid owner patterns and unrepresentable source positions.
pub(super) fn owns(
    item: &Contract,
    case: &Doctest,
    name: &str,
) -> Result<bool, String> {
    let Some(site) = matcher!(r"^(.+):([1-9]\d*)$")?.captures(&item.location) else {
        return Ok(false);
    };
    let Some(test) = matcher!(r"^(.+) - (.*?)\s*\(line ([1-9]\d*)\)$")?.captures(&case.name) else {
        return Ok(false);
    };
    let (_, [source, definition]) = site.extract();
    let (_, [file, owner, line]) = test.extract();
    if Path::new(&source.replace('\\', "/")) != Path::new(&file.replace('\\', "/"))
        || (item.kind != "module"
            && line.parse::<u64>().map_err(|error| error.to_string())?
                > definition.parse::<u64>().map_err(|error| error.to_string())?)
    {
        return Ok(false);
    }
    let mut path = owner.trim();
    if path.is_empty() {
        return Ok(item.kind == "module" && item.name == name);
    }
    if let Some(module) = item.module.as_ref() {
        for component in module {
            let Some(remainder) = path.strip_prefix(component).and_then(|tail| tail.strip_prefix("::")) else {
                return Ok(false);
            };
            path = remainder;
        }
    }
    if !item.owner.is_empty() {
        let Some(qualified) = path.strip_suffix(&item.name).and_then(|head| head.strip_suffix("::")) else {
            return Ok(false);
        };
        let plain = if let Some((kind, arguments)) = qualified.split_once('<') {
            if !arguments.ends_with('>') {
                return Ok(false);
            }
            kind
        } else {
            qualified
        };
        let leaf = if item.module.is_none() {
            plain.rsplit("::").next().unwrap_or_default()
        } else {
            plain
        };
        return Ok(item.owner.iter().any(|alias| alias == leaf));
    }
    let leaf = path.split('<').next().unwrap_or_default();
    let label = leaf.strip_suffix('!').unwrap_or(leaf);
    Ok(label == item.name || item.aliases.iter().any(|alias| alias == label))
}

/// Remove and return the first unused entry of `candidates` that belongs to `item` in crate `name`.
///
/// An otherwise identical example on another function must remain unmatched. See
/// [`exact_owner_and_hidden_code`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests.rs).
///
/// # Errors
/// Reject invalid ownership evidence. No match returns no value.
pub(super) fn take<'cases>(
    candidates: Option<&mut Vec<&'cases Doctest>>,
    item: &Contract,
    name: &str,
) -> Result<Option<&'cases Doctest>, String> {
    if let Some(rows) = candidates {
        for (index, case) in rows.iter().enumerate() {
            if owns(item, case, name)? {
                return Ok(Some(rows.remove(index)));
            }
        }
    }
    Ok(None)
}
