//! Verify actual compiler registries and active Cargo sections for each pinned workspace.
use alloc::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use regex::Regex;
use serde_json::{Value, json};

use super::{inventory, manifest, names, text};
use crate::{evidence, files, matrix};

/// Normalize the published lint `name` after removing its exact driver `prefix`.
/// Return the canonical manifest spelling with underscores.
///
/// A changed group or default must fail reconciliation. See
/// [`policy::tests::classification`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/policy/tests.rs).
fn canonical(
    name: &str,
    prefix: &str,
) -> String {
    name.strip_prefix(prefix).unwrap_or(name).replace('-', "_")
}

/// Match compiler `listing` against the complete `registry` for `tool` and `edition`.
/// Return success only for an exact match of names, defaults and group memberships.
///
/// A changed group or default must fail reconciliation. See
/// [`policy::tests::classification`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/policy/tests.rs).
///
/// # Errors
/// Return the changed driver surface, rejecting unknown rules even when their default is deny.
pub(super) fn check(
    registry: &Value,
    tool: &str,
    edition: &str,
    listing: &str,
) -> Result<(), String> {
    let prefix = if tool == "rustc" {
        String::new()
    } else {
        format!("{tool}::")
    };
    let defaults =
        Regex::new(r"(?m)^\s*([a-z0-9:-]+)\s+(allow|warn|deny|forbid)\s").map_err(|error| error.to_string())?;
    let memberships =
        Regex::new(r"(?m)^\s*([a-z0-9:-]+)  ([a-z0-9:,-]+(?:, [a-z0-9:-]+)*)$").map_err(|error| error.to_string())?;
    let mut levels = BTreeMap::new();
    for row in defaults.captures_iter(listing) {
        let (_, [name, level]) = row.extract();
        if name.starts_with(&prefix) && levels.insert(canonical(name, &prefix), level).is_some() {
            return Err(format!("duplicate rule {name}"));
        }
    }
    let mut groups = BTreeMap::new();
    for row in memberships.captures_iter(listing) {
        let (_, [group, body]) = row.extract();
        if group.starts_with(&prefix) && !matches!(group, "name" | "----") {
            let members = body
                .split(", ")
                .map(|member| canonical(member, &prefix))
                .collect::<BTreeSet<_>>();
            let _old = groups.insert(canonical(group, &prefix), members);
        }
    }
    if tool == "rustc" {
        let warning = levels
            .iter()
            .filter(|&(name, level)| *level == "warn" && name != "warnings")
            .map(|(name, _)| name.clone())
            .collect();
        let _old = groups.insert("warnings".to_owned(), warning);
    }
    let expected = registry
        .get(tool)
        .and_then(Value::as_object)
        .ok_or("missing driver registry")?;
    if levels.len() != expected.len() {
        return Err(format!(
            "{tool}: changed lint count {} expected {}",
            levels.len(),
            expected.len()
        ));
    }
    let override_key = format!("edition{edition}");
    for (name, row) in expected {
        let actual = groups
            .iter()
            .filter(|&(_, set)| set.contains(name))
            .map(|(key, _)| key.as_str())
            .collect::<BTreeSet<_>>();
        let mut wanted = names(row.get("groups"), "lint groups")?
            .into_iter()
            .collect::<BTreeSet<_>>();
        let level = row
            .get(&override_key)
            .and_then(Value::as_str)
            .unwrap_or(text(row, "default")?);
        if tool == "rustc" && name != "warnings" && edition == "2021" {
            if level == "warn" {
                let _new = wanted.insert("warnings");
            } else {
                let _previous = wanted.remove("warnings");
            }
        }
        if levels.get(name).copied() != Some(level) || actual != wanted {
            return Err(format!("{tool}::{name} ({edition}) changed name, default or groups"));
        }
    }
    Ok(())
}

/// Invocation scope for the exact checkout, compiler environment and recorded driver listings.
struct Driver<'scope> {
    /// Repository root.
    root: &'scope Path,
    /// Controlled child process environment.
    child: &'scope BTreeMap<String, String>,
    /// Immutable inventory pin.
    pin: &'scope Value,
}
impl Driver<'_> {
    /// Run `args` in workspace `cwd` and return normalized UTF-8 stdout.
    ///
    /// An unavailable compiler or unsupported version fails the driver check. See
    /// [`policy::live::tests::tool_status`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/policy/live.rs).
    ///
    /// # Errors
    /// Reject compiler diagnostics, failed exits, missing tools and invalid text.
    fn query(
        &self,
        cwd: &str,
        args: &[&str],
    ) -> Result<String, String> {
        let words = args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>();
        let result = matrix::execute(self.root, &words, cwd, self.child);
        if result.code != Some(0_i32) || matrix::warning(&String::from_utf8_lossy(&result.stderr))? {
            return Err(format!("workspace={cwd} command={} failed or warned", args.join(" ")));
        }
        Ok(str::from_utf8(&result.stdout)
            .map_err(|error| error.to_string())?
            .replace("\r\n", "\n")
            .trim_matches('\n')
            .to_owned())
    }

    /// Return success when the workspace `cwd` actually uses the approved `host` compiler and target settings.
    ///
    /// An unavailable compiler or unsupported version fails the driver check. See
    /// [`policy::live::tests::tool_status`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/policy/live.rs).
    ///
    /// # Errors
    /// Reject any mismatch between the pinned channel, commit IDs, driver versions and Cargo sections.
    fn versions(
        &self,
        cwd: &str,
        host: &str,
    ) -> Result<(), String> {
        let channel = text(self.pin, "channel")?;
        if !self
            .query(cwd, &["rustup", "show", "active-toolchain"])?
            .starts_with(&format!("{channel}-{host} "))
        {
            return Err(format!("{cwd}: unreviewed compiler"));
        }
        for (tool, command) in [
            ("rustc", &["rustc", "-Vv"][..]),
            ("cargo", &["cargo", "-Vv"]),
            ("rustdoc", &["rustdoc", "--version"]),
            ("clippy", &["cargo", "clippy", "--version"]),
            ("rustfmt", &["rustfmt", "--version"]),
        ] {
            let report = self.query(cwd, command)?;
            if report.lines().next() != Some(text(self.pin, tool)?)
                || (matches!(tool, "rustc" | "cargo")
                    && !report.contains(&format!(
                        "commit-hash: {}\n",
                        text(self.pin, &format!("{tool}_commit"))?
                    )))
            {
                return Err(format!("{cwd}: {tool} differs from pinned registry"));
            }
        }
        let firmware = cwd == "firmware";
        let config = manifest(
            self.root,
            if firmware {
                "firmware/.cargo/config.toml"
            } else {
                ".cargo/config.toml"
            },
        )?;
        let sections = if firmware {
            &["build", "target"][..]
        } else {
            &["build"][..]
        };
        for &section in sections {
            let raw = self.query(
                cwd,
                &[
                    "cargo",
                    "-Z",
                    "unstable-options",
                    "config",
                    "get",
                    section,
                    "--format",
                    "json",
                ],
            )?;
            if evidence::parse(raw.as_bytes(), "Cargo settings")?
                != json!({(section):config.get(section).ok_or("missing Cargo section")?})
            {
                return Err(format!("{cwd}: unreviewed Cargo {section} options"));
            }
        }
        Ok(())
    }
}

/// Check installed targets, commits and driver listings under `root` using `child` and the live `host`.
/// Return success after all 30 reviewed inventories are recorded in `out`.
///
/// An unavailable compiler or unsupported version fails the driver check. See
/// [`policy::live::tests::tool_status`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/policy/live.rs).
///
/// # Errors
/// Reject any missing listing, changed membership, compiler mismatch or incomplete write.
pub(super) fn verify(
    root: &Path,
    out: &Path,
    host: &str,
    child: &BTreeMap<String, String>,
) -> Result<(), String> {
    let data = inventory(root)?;
    let pin = data.get("pin").ok_or("missing inventory pin")?;
    let registry = data.get("tools").ok_or("missing lint registry")?;
    let driver = Driver { root, child, pin };
    for cwd in matrix::WORKSPACES {
        driver.versions(cwd, host)?;
    }
    let targets = driver.query(".", &["rustup", "target", "list", "--installed"])?;
    if ![matrix::WASM, matrix::ARM, "thumbv6m-none-eabi", host]
        .iter()
        .all(|target| targets.split_whitespace().any(|word| word == *target))
    {
        return Err("install required Wasm and ARM targets".into());
    }
    for target in names(data.get("targets"), "targets")? {
        for edition in ["2021", "2024"] {
            for tool in ["rustc", "clippy", "rustdoc"] {
                let program = if tool == "clippy" { "clippy-driver" } else { tool };
                // The two words form rustc's read-only lint registry query on every driver.
                let (query, value) = "-W help".split_once(' ').ok_or("missing lint query")?;
                let listing = driver.query(
                    ".",
                    &[
                        "rustup",
                        "run",
                        text(pin, "channel")?,
                        program,
                        "--edition",
                        edition,
                        "--target",
                        target,
                        query,
                        value,
                    ],
                )?;
                files::create(
                    &out.join(format!("{program}-{edition}-{target}.txt")),
                    listing.as_bytes(),
                )?;
                check(registry, tool, edition, &listing)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    //! Driver failures are fatal even with well-formed frozen input.
    use alloc::collections::BTreeMap;

    use serde_json::json;

    use super::{Driver, verify};
    use crate::checks::{Checked as _, check};
    /// Return an error if missing command, channel or registry evidence is accepted.
    ///
    /// # Errors
    /// Return an unexpected child outcome or filesystem error.
    #[test]
    fn tool_status() -> Result<(), String> {
        let dir = tempfile::tempdir().checked()?;
        let root = dir.path();
        let child = BTreeMap::new();
        let pin = json!({"channel":"wrong-channel"});
        let driver = Driver {
            root,
            child: &child,
            pin: &pin,
        };
        check!(driver.query(".", &["nonexistent-test-driver-1b3d"]).is_err());
        check!(driver.versions(".", "not-a-host").is_err());
        check!(verify(root, root, "test", &child).is_err());
        dir.close().checked()
    }
}
