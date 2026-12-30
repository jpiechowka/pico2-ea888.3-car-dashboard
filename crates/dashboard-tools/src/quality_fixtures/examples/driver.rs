//! Resolve the actual Cargo build graph and run strict Clippy on each extracted source, including hidden lines.
use tempfile::Builder;

use super::{
    ARM,
    BTreeMap,
    BTreeSet,
    CARGO_CHECKS,
    Doctest,
    GATES,
    PIN,
    Path,
    Tools,
    Value,
    array,
    discovery,
    field,
    inspect,
    json,
    manifest,
    matrix,
    one,
    path_text,
    read_bounded,
    sha,
    text,
};

/// Return all inherited Rust and Clippy denies and explicit gated lints for `package` in `workspace`.
///
/// An unqualified trait must remain unresolved when the generated wrapper handles a fallible example. See
/// [`scoped_result_wrapper_and_typed_profiles`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests/runtime.rs).
///
/// # Errors
/// Reject malformed manifests or weakened settings, including a weaker individual restriction.
fn lint_args(
    package: &Value,
    workspace: &Path,
) -> Result<Vec<String>, String> {
    let path = Path::new(text(package, "manifest_path")?);
    let member = manifest(read_bounded(path)?.as_bytes())?;
    let workspace_manifest;
    let mut lints = member.get("lints");
    if lints.and_then(|table| table.get("workspace")).and_then(Value::as_bool) == Some(true) {
        workspace_manifest = manifest(read_bounded(&workspace.join("Cargo.toml"))?.as_bytes())?;
        lints = Some(field(field(&workspace_manifest, "workspace")?, "lints")?);
    }
    let mut flags = BTreeSet::from(
        [
            "-Dwarnings",
            "-Dclippy::all",
            "-Dclippy::default",
            "-Dclippy::pedantic",
            "-Dclippy::nursery",
        ]
        .map(str::to_owned),
    );
    flags.extend(CARGO_CHECKS.map(|key| format!("-Dclippy::{key}")));
    for (_, codes) in GATES {
        flags.extend(codes.iter().map(|name| format!("-D{name}")));
    }
    for (tool, prefix) in [("rust", ""), ("clippy", "clippy::")] {
        if let Some(table) = lints.and_then(|raw| raw.get(tool)) {
            for (name, rule) in table.as_object().ok_or("invalid snippet lint table")? {
                let level = rule.as_str().or_else(|| rule.get("level").and_then(Value::as_str));
                let deny = match level {
                    Some("deny") => "-D",
                    Some("forbid") => "-F",
                    _ => return Err(format!("weakened {tool} lint {name} in snippet policy")),
                };
                flags.extend([format!("{deny}{prefix}{name}")]);
            }
        }
    }
    Ok(flags.into_iter().collect())
}

/// Return direct aliases from one pinned `graph` for `package`, crate `name`, `target`, exact `features` and
/// the matching build or host-doctest `mode`.
///
/// An optional direct alias and a transitive dependency can name different versions of the same library. See
/// [`alias_versions_are_distinct`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests/runtime.rs).
///
/// # Errors
/// Reject unexpected root, platform, feature, edge, alias, index or dependency evidence.
pub(super) fn direct_units(
    graph: &Value,
    package: &Value,
    name: &str,
    target: &str,
    features: &[String],
    mode: &str,
) -> Result<BTreeMap<String, Value>, String> {
    if field(graph, "version")?.as_u64() != Some(1) {
        return Err("unsupported Cargo unit graph".into());
    }
    let units = array(graph, "units")?;
    let unit = |index: &Value| {
        index
            .as_u64()
            .and_then(|value| usize::try_from(value).ok())
            .and_then(|position| units.get(position))
            .ok_or("Cargo unit index out of bounds")
    };
    let root = unit(one(array(graph, "roots")?, "Cargo root")?)?;
    let selected = field(root, "target")?;
    let enabled = json!(features);
    if text(root, "pkg_id")? != text(package, "id")?
        || text(root, "mode")? != mode
        || !matches!(mode, "build" | "doctest")
        || text(root, "platform")? != target
        || field(root, "features")? != &enabled
        || field(selected, "kind")? != &json!(["lib"])
        || text(selected, "name")? != name
    {
        return Err(format!("mismatched Cargo root for {name}"));
    }
    let mut direct = BTreeMap::new();
    if mode == "build" {
        direct.extend([(name.to_owned(), root.clone())]);
    }
    for edge in array(root, "dependencies")? {
        let alias = text(edge, "extern_crate_name")?;
        let item = unit(field(edge, "index")?)?;
        let dependency = field(item, "target")?;
        let kind = one(array(dependency, "kind")?, "Cargo dependency kind")?
            .as_str()
            .ok_or("missing dependency kind")?;
        let build = text(item, "mode")?;
        if kind == "custom-build" && build == "run-custom-build" {
            continue;
        }
        let platform = field(item, "platform")?;
        if build != "build"
            || !matches!(kind, "lib" | "rlib" | "proc-macro")
            || (kind == "proc-macro" && !platform.is_null())
            || (kind != "proc-macro" && platform.as_str() != Some(target))
            || field(edge, "noprelude")?.as_bool() != Some(false)
            || alias.is_empty()
            || direct.insert(alias.to_owned(), item.clone()).is_some()
        {
            return Err(format!("invalid or ambiguous Cargo edge for {alias}"));
        }
    }
    let own = direct.get(name).ok_or("missing tested library")?;
    if text(own, "pkg_id")? != text(package, "id")?
        || field(own, "target")? != selected
        || field(own, "features")? != &enabled
    {
        return Err(format!("missing or mismatched tested library for {name}"));
    }
    Ok(direct)
}

/// Inputs shared by every snippet from one resolved Cargo build.
pub(super) struct Build<'selection> {
    /// Full Cargo package metadata.
    pub package: &'selection Value,
    /// Workspace root used to resolve inherited lints and external trait declarations.
    pub workspace: &'selection Path,
    /// Effective crate identifier, with hyphens replaced by underscores.
    pub name: &'selection str,
    /// Exact target triple.
    pub target: &'selection str,
    /// Selected Cargo target edition.
    pub edition: &'selection str,
    /// Resolved active feature names.
    pub features: &'selection [String],
    /// Original compiler-artifact and completion messages.
    pub events: &'selection [Value],
    /// Direct import aliases and selected graph nodes.
    pub direct: &'selection BTreeMap<String, Value>,
    /// Absolute Cargo build pool for this invocation.
    pub directory: &'selection Path,
}

/// Return the isolated source for `case` under `target` with a collision-free format import respecting `tokens`.
///
/// An unqualified trait must remain unresolved when the generated wrapper handles a fallible example. See
/// [`scoped_result_wrapper_and_typed_profiles`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests/runtime.rs).
///
/// # Errors
/// Reject malformed entry-point patterns and invalid digest extents.
fn wrapper(
    case: &Doctest,
    target: &str,
    tokens: &BTreeSet<String>,
) -> Result<String, String> {
    let gates = GATES.map(|(gate, _)| gate).join(", ");
    let mut source = format!(
        "//! Check the documented behavior at `{}`.\n#![feature({gates})]\n",
        case.name
    );
    if target == ARM {
        source.push_str("#![no_std]\n");
    }
    if matcher!(r"(?m)^\s*fn\s+main\s*\(")?.is_match(&case.code) {
        source.push_str(&case.code);
        return Ok(source);
    }
    let mut alias = String::new();
    if case.returns_result {
        let digest = sha(case.code.as_bytes());
        alias = format!("dashboard_doc_fmt_{}", digest.get(..16).ok_or("short digest")?);
        while tokens.contains(&alias) {
            alias.push('_');
        }
        source.push_str("use core::fmt as ");
        source.push_str(&alias);
        source.push_str(";\n");
    }
    source.push_str(
        "/// Evaluate the documented input and verify its observable result.\n///\n/// # Panics\n/// Panics if the \
         library result violates an assertion in the example.\n",
    );
    if case.returns_result {
        source.push_str("///\n/// # Errors\n/// Returns the first error propagated by the original example.\n");
    }
    if target == ARM {
        source.push_str("#[inline]\npub ");
    }
    source.push_str("fn main()");
    if case.returns_result {
        source.push_str(" -> Result<(), impl ");
        source.push_str(&alias);
        source.push_str("::Debug>");
    }
    source.push_str(" {\n");
    source.push_str(&case.code);
    source.push_str("\n}\n");
    Ok(source)
}

/// Return the matched names of `cases` checked by the real Clippy driver using `tools` and their exact `build`.
///
/// An unqualified trait must remain unresolved when the generated wrapper handles a fallible example. See
/// [`scoped_result_wrapper_and_typed_profiles`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests/runtime.rs).
///
/// # Errors
/// Reject missing artifacts, profile changes, unresolved direct dependencies, mismatched negative diagnostics
/// or positive compilation failures. Only metadata is emitted.
pub(super) fn strict(
    tools: &mut Tools,
    build: &Build<'_>,
    cases: &[Doctest],
) -> Result<BTreeSet<String>, String> {
    let resolved =
        matrix::externs::dependencies(build.events, build.direct, build.name, build.target, build.directory)?;
    let driver = tools.run(
        ["rustup", "which", "--toolchain", PIN, "clippy-driver"]
            .map(str::to_owned)
            .to_vec(),
        None,
        None,
        None,
        false,
    )?;
    let path = Path::new(text(build.package, "manifest_path")?)
        .parent()
        .ok_or("invalid manifest path")?;
    let mut flags = [
        driver.trim(),
        "--edition",
        build.edition,
        "--target",
        build.target,
        "--emit=metadata",
        "--error-format=json",
    ]
    .map(str::to_owned)
    .to_vec();
    flags.extend(lint_args(build.package, build.workspace)?);
    flags.extend(resolved.paths);
    flags.extend(
        build
            .features
            .iter()
            .map(|feature| format!("--cfg=feature=\"{feature}\"")),
    );
    flags.push(format!("-Copt-level={}", text(&resolved.profile, "opt_level")?));
    for option in ["debug_assertions", "overflow_checks"] {
        let enabled = field(&resolved.profile, option)?
            .as_bool()
            .ok_or("invalid snippet profile")?;
        flags.push(format!(
            "-C{}={}",
            option.replace('_', "-"),
            if enabled { "yes" } else { "no" }
        ));
    }
    if build.target == ARM {
        flags.extend(["-Ctarget-cpu=cortex-m33", "-Cpanic=abort", "--crate-type=lib"].map(str::to_owned));
    }
    let mut environment = tools.env.clone();
    environment.extend([
        ("CARGO_MANIFEST_DIR".into(), path_text(path)?.into()),
        ("RUSTUP_TOOLCHAIN".into(), PIN.into()),
    ]);
    let temp = Builder::new()
        .prefix("rustdoc-check-")
        .tempdir()
        .map_err(|error| error.to_string())?;
    let mut checked = BTreeSet::new();
    for case in cases {
        let tokens: BTreeSet<_> = inspect::words(&case.code)?.into_iter().collect();
        let mut command = flags.clone();
        for (alias, file) in &resolved.externs {
            if tokens.contains(alias) {
                command.push(format!("--extern={alias}={file}"));
            }
        }
        command.extend(["--out-dir", path_text(temp.path())?, "--crate-name", "doc_example", "-"].map(str::to_owned));
        let source = wrapper(case, build.target, &tokens)?;
        let provider = case.negative
            && !matcher!(r"\bE\d{4}\b")?.is_match(&case.info)
            && discovery::provider(&case.name, &case.code)?;
        let cwd = if provider { build.workspace } else { path };
        let output = tools.run(command, Some(&environment), Some(cwd), Some(&source), case.negative)?;
        if case.negative {
            discovery::negative(case, &output)?;
        }
        if !checked.insert(case.name.clone()) {
            return Err("duplicate checked snippet".into());
        }
    }
    temp.close().map_err(|error| error.to_string())?;
    Ok(checked)
}

#[cfg(test)]
mod tests {
    //! Validate the effective example driver arguments against both workspace contexts.
    use serde_json::json;

    use super::lint_args;
    use crate::checks::check;
    use crate::quality_fixtures::{CARGO_CHECKS, check_cargo_levels, root};

    /// Require each selected Cargo denial in snippets for both member and self-hosted manifests.
    ///
    /// # Errors
    /// Return missing manifests, changed generated flags or a missed omission.
    #[test]
    fn example_cargo_levels() -> Result<(), String> {
        let repo = root()?;
        for (workspace, member) in [("host", "host/Cargo.toml"), (".", "crates/dashboard-tools/Cargo.toml")] {
            let package = json!({"manifest_path":repo.join(member)});
            let generated = lint_args(&package, &repo.join(workspace))?;
            check_cargo_levels(&generated)?;
            for key in CARGO_CHECKS {
                let expected = format!("-Dclippy::{key}");
                let mut missing = generated.clone();
                missing.retain(|flag| flag != &expected);
                check!(check_cargo_levels(&missing).is_err());
            }
        }
        Ok(())
    }
}
