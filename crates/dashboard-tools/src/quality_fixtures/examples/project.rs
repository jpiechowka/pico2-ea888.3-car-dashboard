//! Bind each rustdoc invocation to its exact Cargo selector, profile and dependency graph.
use super::{
    ARM,
    BTreeMap,
    Block,
    Doctest,
    Map,
    Path,
    Selection,
    Tools,
    Value,
    array,
    contracts,
    discover,
    driver,
    evidence,
    field,
    inspect,
    json,
    matrix,
    one,
    read_bounded,
    receipts,
    reconcile,
    sha,
    strings,
    text,
};

/// Return the unique matching compiler artifact from `events` for `package` and `selected`.
///
/// Changing a feature must expose the new method, and restoring the original selector must preserve executed
/// coverage. See
/// [`discovery_format_execution_and_baseline`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests/runtime.rs).
///
/// # Errors
/// Reject missing completion, unissued selectors, repeated artifacts and cached rustdoc evidence.
fn artifact<'records>(
    events: &'records [Value],
    package: &Value,
    selected: &Value,
) -> Result<&'records Value, String> {
    matrix::require_completion(events)?;
    let id = field(package, "id")?;
    let found = one(
        events.iter().filter(|row| {
            row.get("reason").and_then(Value::as_str) == Some("compiler-artifact")
                && row.get("package_id") == Some(id)
                && row.get("target") == Some(selected)
        }),
        "requested compiler artifact",
    )?;
    if field(found, "fresh")?.as_bool() != Some(false) {
        return Err("cargo rustdoc did not run freshly for this selector".into());
    }
    Ok(found)
}

/// Cargo package and selector for one report. The host triple is always taken from the pinned compiler.
struct Project<'input> {
    /// Full workspace metadata including actual output and build directories.
    metadata: &'input Value,
    /// Selected package metadata.
    package: &'input Value,
    /// Selected target metadata.
    target: &'input Value,
    /// Effective crate identifier.
    name: String,
    /// Ordered selector, profile and target arguments.
    args: &'input Selection,
    /// True only for a host-native command.
    native: bool,
    /// Common build flags shared across rustdoc extraction, compilation and execution.
    common: Vec<String>,
}

impl<'input> Project<'input> {
    /// Return the unique `args` selector in `metadata`, checking execution eligibility against `host`.
    ///
    /// Changing a feature must expose the new method, and restoring the original selector must preserve executed
    /// coverage. See
    /// [`discovery_format_execution_and_baseline`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests/runtime.rs).
    ///
    /// # Errors
    /// Reject unrecognized target triples and ambiguous package or target names.
    fn select(
        metadata: &'input Value,
        args: &'input Selection,
        host: &str,
    ) -> Result<Self, String> {
        let native = args.target == host;
        if !native && !matches!(args.target.as_str(), ARM | "wasm32-unknown-unknown") {
            return Err("unsupported documentation target".into());
        }
        let selector = args
            .selector
            .first()
            .and_then(|flag| flag.strip_prefix("--"))
            .ok_or("missing target selector")?;
        let package = one(
            array(metadata, "packages")?
                .iter()
                .filter(|member| member.get("name").and_then(Value::as_str) == Some(&args.package)),
            "Cargo package",
        )?;
        let kind = json!([selector]);
        let target = one(
            array(package, "targets")?.iter().filter(|item| {
                item.get("kind") == Some(&kind)
                    && args
                        .selector
                        .get(1)
                        .is_none_or(|name| item.get("name").and_then(Value::as_str) == Some(name))
            }),
            "selected Cargo target",
        )?;
        let name = text(target, "name")?.replace('-', "_");
        let mut common = [
            "--locked",
            "--package",
            &args.package,
            "--target",
            &args.target,
            "--message-format=json-render-diagnostics",
        ]
        .map(str::to_owned)
        .to_vec();
        common.extend_from_slice(&args.options);
        Ok(Self {
            metadata,
            package,
            target,
            name,
            args,
            native,
            common,
        })
    }

    /// Return rustdoc flags for this exact selector, using `tools` and `env` for independent prerequisite audits.
    ///
    /// Changing a feature must expose the new method, and restoring the original selector must preserve executed
    /// coverage. See
    /// [`discovery_format_execution_and_baseline`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests/runtime.rs).
    ///
    /// # Errors
    /// Reject incomplete checks, unresolved imports, unexpected diagnostics or conflicting direct unit graphs.
    fn flags(
        &self,
        tools: &mut Tools,
        env: &BTreeMap<String, String>,
    ) -> Result<Vec<String>, String> {
        let mut common = self.common.clone();
        common.extend_from_slice(&self.args.selector);
        let mut flags = vec!["rustdoc".to_owned()];
        flags.extend_from_slice(&common);
        flags.extend(["--".to_owned(), "-Zunstable-options".to_owned()]);
        if self
            .args
            .selector
            .first()
            .is_some_and(|kind| matches!(kind.as_str(), "--test" | "--bench"))
        {
            flags.extend(["--cfg".to_owned(), "test".to_owned()]);
            if array(self.package, "targets")?
                .iter()
                .any(|target| target.get("kind") == Some(&json!(["lib"])))
            {
                let directory = Path::new(text(self.metadata, "target_directory")?);
                let source = Path::new(text(self.target, "src_path")?);
                let manifest = Path::new(text(self.package, "manifest_path")?);
                let mut prerequisite = |command: &[String]| -> Result<String, String> {
                    let mut argv = vec!["cargo".to_owned()];
                    argv.extend_from_slice(command);
                    let output = tools.run(argv, Some(env), None, None, false)?;
                    if !command.iter().any(|word| word == "--unit-graph") {
                        matrix::run::audit_check_output(
                            &tools.root,
                            &output,
                            directory,
                            command,
                            &self.args.package,
                            &self.args.target,
                            source,
                        )?;
                    }
                    Ok(output)
                };
                let mut check = vec!["check".to_owned()];
                check.extend_from_slice(&self.common);
                check.push("--all-targets".into());
                prerequisite(&check).map(drop)?;
                flags.extend(matrix::documentation_externs(
                    prerequisite,
                    &common,
                    manifest,
                    source,
                    &self.args.target,
                    directory,
                )?);
            }
        }
        Ok(flags)
    }

    /// Return the exercised library artifacts and unit-graph command for `cases`, updating `rows` on actual evidence.
    /// `tools` supplies the pinned host invocation, while `env` is used for foreign metadata builds.
    ///
    /// Changing a feature must expose the new method, and restoring the original selector must preserve executed
    /// coverage. See
    /// [`discovery_format_execution_and_baseline`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests/runtime.rs).
    ///
    /// # Errors
    /// Reject missing, failed, unlisted, skipped or duplicate doctests and failed cross-compilation.
    fn exercise(
        &self,
        tools: &mut Tools,
        env: &BTreeMap<String, String>,
        cases: &[Doctest],
        rows: &mut [Value],
    ) -> Result<(Vec<Value>, Vec<String>), String> {
        let mut command = vec![if self.native {
            "test".to_owned()
        } else {
            "build".to_owned()
        }];
        command.extend_from_slice(&self.common);
        if !self.native {
            command.push("--lib".into());
            return Ok((tools.cargo(command.clone(), env)?, command));
        }
        command.push("--doc".into());
        let mut execution = command.clone();
        execution.extend(["--", "-Z", "unstable-options", "--format", "json"].map(str::to_owned));
        let mut discovery = execution.clone();
        discovery.push("--list".into());
        let names: Vec<_> = cases.iter().map(|case| case.name.clone()).collect();
        let tested = tools.flags(&self.args.target, true);
        let listing = tools.cargo(discovery, &tested)?;
        receipts::results(&names, &listing, true).map(drop)?;
        for row in rows.iter_mut() {
            *row.get_mut("discovered").ok_or("missing discovery state")? = Value::Bool(true);
        }
        let build = tools.cargo(execution, &tested)?;
        receipts::results(&names, &build, false).map(drop)?;
        for (case, row) in cases.iter().zip(rows) {
            let result = if case.negative {
                "compile_fail"
            } else if case.compile_only {
                "compiled"
            } else {
                "executed"
            };
            *row.get_mut("result").ok_or("missing test status")? = Value::String(result.into());
        }
        Ok((build, command))
    }

    /// Return the strict snippet check result for `cases` with resolved `features` and `env`, preserving
    /// execution and Clippy outcomes in `rows` and command history in `tools`.
    ///
    /// Changing a feature must expose the new method, and restoring the original selector must preserve executed
    /// coverage. See
    /// [`discovery_format_execution_and_baseline`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests/runtime.rs).
    ///
    /// # Errors
    /// Reject tool, receipt, dependency graph or snippet failures, preserving prior test evidence.
    fn snippets(
        &self,
        tools: &mut Tools,
        env: &BTreeMap<String, String>,
        features: &[String],
        cases: &[Doctest],
        rows: &mut [Value],
    ) -> Result<(), String> {
        let (events, mut command) = self.exercise(tools, env, cases, rows)?;
        command.extend(["-Zunstable-options".into(), "--unit-graph".into()]);
        let graph = one(tools.cargo(command, env)?, "Cargo unit graph")?;
        let mode = if self.native { "doctest" } else { "build" };
        let direct = driver::direct_units(&graph, self.package, &self.name, &self.args.target, features, mode)?;
        let build = driver::Build {
            package: self.package,
            workspace: Path::new(text(self.metadata, "workspace_root")?),
            name: &self.name,
            target: &self.args.target,
            edition: text(self.target, "edition")?,
            features,
            events: &events,
            direct: &direct,
            directory: Path::new(text(self.metadata, "build_directory")?),
        };
        let checked = driver::strict(tools, &build, cases)?;
        for (case, row) in cases.iter().zip(rows) {
            let verified = checked.contains(&case.name);
            *row.get_mut("clippy").ok_or("missing Clippy status")? = Value::Bool(verified);
            if !self.native && verified {
                let outcome = if case.negative { "compile_fail" } else { "compiled" };
                *row.get_mut("result").ok_or("missing compile result")? = Value::String(outcome.into());
            }
        }
        Ok(())
    }
}

/// Return one initially unverified test row for `case`, counting assertions only in its `matched` visible block.
///
/// Changing a feature must expose the new method, and restoring the original selector must preserve executed
/// coverage. See
/// [`discovery_format_execution_and_baseline`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests/runtime.rs).
///
/// # Errors
/// Reject lexical errors in displayed documentation.
fn initial(
    case: &Doctest,
    matched: &BTreeMap<String, Block>,
) -> Result<Value, String> {
    let visible = matched.get(&case.name).map(Block::displayed);
    let words = inspect::words(visible.as_deref().unwrap_or_default())?;
    let assertions = words
        .windows(2)
        .filter(|pair| {
            pair.first()
                .is_some_and(|word| matches!(word.as_str(), "assert" | "assert_eq" | "assert_ne"))
                && pair.last().is_some_and(|word| word == "!")
        })
        .count();
    Ok(
        json!({"name":case.name,"compiled_sha256":sha(case.code.as_bytes()),"displayed_sha256":visible.map(|source|sha(source.as_bytes())),
        "info":case.info,"assertions":assertions,"discovered":false,"result":"unverified","clippy":false}),
    )
}

/// Run the expanded API and doctest checks selected by `args` for the actual `host`.
/// Return tool status while retaining observed `entries`, `errors` and command receipts in `tools`.
///
/// Changing a feature must expose the new method, and restoring the original selector must preserve executed
/// coverage. See
/// [`discovery_format_execution_and_baseline`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests/runtime.rs).
///
/// # Errors
/// Reject malformed selectors and inconsistent workspaces, artifacts, tests and snippet evidence.
pub(super) fn audit(
    tools: &mut Tools,
    args: &Selection,
    host: &str,
    entries: &mut Map<String, Value>,
    errors: &mut Vec<String>,
) -> Result<(), String> {
    let env = tools.flags(&args.target, false);
    let query = ["metadata", "--locked", "--format-version", "1", "--no-deps"]
        .map(str::to_owned)
        .to_vec();
    let metadata = one(tools.cargo(query, &env)?, "workspace metadata")?;
    let project = Project::select(&metadata, args, host)?;
    let library = args.selector.iter().eq(["--lib"]);
    let edition = text(project.target, "edition")?;
    let mut configuration = project.common.clone();
    configuration.extend_from_slice(&args.selector);
    entries.extend([
        ("configuration".into(), json!(configuration)),
        ("edition".into(), json!(edition)),
    ]);
    let flags = project.flags(tools, &env)?;
    let mut api_flags = flags.clone();
    api_flags.extend(
        [
            "--output-format=json",
            "--document-private-items",
            "--document-hidden-items",
        ]
        .map(str::to_owned),
    );
    let api = tools.cargo(api_flags, &env)?;
    let owner = artifact(&api, project.package, project.target)?;
    let features = strings(array(owner, "features")?)?;
    entries.extend([("features".into(), json!(features))]);
    let path = Path::new(text(&metadata, "target_directory")?)
        .join(&args.target)
        .join("doc")
        .join(format!("{}.json", project.name));
    let data = evidence::parse(read_bounded(&path)?.as_bytes(), "expanded Rust API")?;
    let items = contracts::contracts(&data, &project.name, &args.target, library)?;
    if items.is_empty() {
        return Err("unexpected empty rustdoc coverage".into());
    }
    let mut extraction = flags;
    extraction.push("--output-format=doctest".into());
    let discovery = tools.cargo(extraction, &env)?;
    let actual = artifact(&discovery, project.package, project.target)?;
    if field(actual, "features")? != field(owner, "features")? {
        return Err("rustdoc and doctest feature mismatch".into());
    }
    let test_data = one(
        discovery.iter().filter(|row| row.get("doctests").is_some()),
        "doctest discovery",
    )?;
    let cases = discover(test_data, edition)?;
    let inventory = reconcile(
        &items,
        &cases,
        &project.name,
        &receipts::test_names(args.tests.as_deref())?,
    )?;
    errors.extend(inventory.errors);
    let mut rows: Vec<_> = cases
        .iter()
        .map(|case| initial(case, &inventory.matched))
        .collect::<Result<_, _>>()?;
    entries.extend([
        ("items".into(), Value::Array(inventory.rows)),
        ("tests".into(), Value::Array(Vec::new())),
    ]);
    if cases.is_empty() {
        if library {
            errors.push("unexpected zero doctests for library".into());
        }
        if !library || !project.native {
            return Ok(());
        }
    }
    let examples = cases
        .iter()
        .map(|case| (case.name.clone(), case.code.clone()))
        .collect::<Vec<_>>();
    if let Err(error) = tools.formatting(&examples, edition) {
        errors.push(error);
    }
    let status = if !library || field(project.target, "doctest")?.as_bool() != Some(true) {
        errors.push("Rust blocks outside a doctested library require a verified executable harness".into());
        Ok(())
    } else {
        project.snippets(tools, &env, &features, &cases, &mut rows)
    };
    entries.extend([("tests".into(), Value::Array(rows))]);
    status
}
