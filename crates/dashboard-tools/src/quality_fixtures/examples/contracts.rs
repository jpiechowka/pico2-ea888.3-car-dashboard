//! Traverse lexical modules and exported Rust API names separately, retaining the actual definition identity.
use alloc::collections::btree_map::Entry;

use serde_json::Value;

use super::{BTreeMap, BTreeSet, Contract, array, field, one, text};

/// One local definition with its unique rustdoc kind and kind-specific data.
struct Definition<'json> {
    /// Full item from the rustdoc index.
    raw: &'json Value,
    /// Single key in the inner representation.
    kind: &'json str,
    /// Kind-specific payload.
    body: &'json Value,
}

impl Definition<'_> {
    /// Return the ordered child IDs of a module, trait or implementation.
    ///
    /// Re-exporting a nested type and its method must keep the original private namespace private. See
    /// [`glob_reexports_are_visible`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests/runtime.rs).
    ///
    /// # Errors
    /// Reject missing or non-numeric child identities.
    fn children(&self) -> Result<Vec<u64>, String> {
        array(self.body, "items")?
            .iter()
            .map(|value| value.as_u64().ok_or_else(|| "invalid rustdoc child".to_owned()))
            .collect()
    }

    /// Return the last path segment of a Result or Option return type, or the empty string for other items.
    ///
    /// An ordinary byte-returning decoder needs a working example without an error case. See
    /// [`glob_reexports_are_visible`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests/runtime.rs).
    ///
    /// # Errors
    /// Reject missing function signatures and malformed resolved paths.
    fn fallible(&self) -> Result<String, String> {
        if self.kind == "function"
            && let Some(path) = field(field(self.body, "sig")?, "output")?.get("resolved_path")
        {
            let tail = text(path, "path")?.rsplit("::").next().unwrap_or_default();
            if matches!(tail, "Result" | "Option") {
                return Ok(tail.to_owned());
            }
        }
        Ok(String::new())
    }

    /// Return the source span or a generated-item label for definition `id`.
    ///
    /// A feature exposing another method must add a separate requirement at its own definition. See
    /// [`discovery_format_execution_and_baseline`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests/runtime.rs).
    ///
    /// # Errors
    /// Reject malformed file or line evidence.
    fn location(
        &self,
        id: u64,
    ) -> Result<String, String> {
        let site = field(self.raw, "span")?;
        if site.is_null() {
            return Ok(format!("generated item {id}"));
        }
        let line = array(site, "begin")?
            .first()
            .and_then(Value::as_u64)
            .ok_or("invalid source line")?;
        Ok(format!("{}:{line}", text(site, "filename")?))
    }
}

/// Expanded local graph. External crate definitions are excluded from local coverage.
#[derive(Default)]
struct Graph<'json> {
    /// Unique local item identities.
    items: BTreeMap<u64, Definition<'json>>,
    /// Module segments from the defining path, independent of aliases.
    modules: BTreeMap<u64, Vec<String>>,
    /// Inherited trait implementation members without independent API contracts.
    inherited: BTreeSet<u64>,
    /// Pinned compiler-derived core implementation details.
    details: BTreeSet<u64>,
    /// Inherent method sets per resolved type.
    methods: BTreeMap<u64, BTreeSet<u64>>,
    /// Definition ID of each method's owning type or trait.
    owners: BTreeMap<u64, u64>,
    /// Definitions reachable through public names.
    exported: BTreeSet<u64>,
    /// Local aliases per original definition, sorted for stable receipts.
    aliases: BTreeMap<u64, BTreeSet<String>>,
}

impl<'json> Graph<'json> {
    /// Return the local graph for `document` after validating the exact crate `name`, `target` and `library` status.
    ///
    /// Re-exporting a nested type and its method must keep the original private namespace private. See
    /// [`glob_reexports_are_visible`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests/runtime.rs).
    ///
    /// # Errors
    /// Reject wrong schema, missing private items, malformed identities and invalid export relationships.
    fn parse(
        document: &'json Value,
        name: &str,
        target: &str,
        library: bool,
    ) -> Result<Self, String> {
        if field(document, "format_version")?.as_u64() != Some(61)
            || field(document, "includes_private")?.as_bool() != Some(true)
        {
            return Err("unexpected rustdoc JSON schema or missing private items".into());
        }
        if text(field(document, "target")?, "triple")? != target {
            return Err("rustdoc target mismatch".into());
        }
        let root = field(document, "root")?.as_u64().ok_or("missing root")?;
        let mut graph = Self::default();
        for (key, raw) in field(document, "index")?.as_object().ok_or("missing rustdoc index")? {
            if field(raw, "crate_id")?.as_u64().ok_or("invalid rustdoc crate ID")? != 0 {
                continue;
            }
            let id = key.parse::<u64>().map_err(|error| error.to_string())?;
            let (kind, body) = one(
                field(raw, "inner")?.as_object().ok_or("missing rustdoc definition")?,
                "rustdoc definition kind",
            )?;
            if field(raw, "id")?.as_u64() != Some(id)
                || graph.items.insert(id, Definition { raw, kind, body }).is_some()
            {
                return Err("inconsistent rustdoc item identity".into());
            }
        }
        let top = graph.items.get(&root).ok_or("missing rustdoc root")?;
        if top.kind != "module"
            || text(top.raw, "name")? != name
            || field(top.body, "is_crate")?.as_bool() != Some(true)
        {
            return Err("wrong rustdoc root crate".into());
        }
        graph.namespaces(root)?;
        graph.implementations(field(document, "paths")?)?;
        if library {
            graph.exports(root)?;
        }
        Ok(graph)
    }

    /// Assign defining module paths beginning at `root`, returning success for a complete traversal.
    ///
    /// Re-exporting a nested type and its method must keep the original private namespace private. See
    /// [`glob_reexports_are_visible`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests/runtime.rs).
    ///
    /// # Errors
    /// Reject absent or unnamed parent modules and malformed child lists.
    fn namespaces(
        &mut self,
        root: u64,
    ) -> Result<(), String> {
        let mut pending = vec![root];
        self.modules.extend([(root, Vec::new())]);
        while let Some(id) = pending.pop() {
            let definition = self.items.get(&id).ok_or("missing module definition")?;
            let mut namespace = self.modules.get(&id).ok_or("missing parent module")?.clone();
            if id != root {
                namespace.push(text(definition.raw, "name")?.to_owned());
            }
            for child in definition.children()? {
                if let Some(item) = self.items.get(&child)
                    && let Entry::Vacant(slot) = self.modules.entry(child)
                {
                    let _name = slot.insert(namespace.clone());
                    if item.kind == "module" {
                        pending.push(child);
                    }
                }
            }
        }
        Ok(())
    }

    /// Bind trait and inherent method owners and identify compiler-only details using resolved `paths`.
    /// Return success after processing every local implementation.
    ///
    /// Re-exporting a nested type and its method must keep the original private namespace private. See
    /// [`glob_reexports_are_visible`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests/runtime.rs).
    ///
    /// # Errors
    /// Reject malformed implementation, attribute or owner metadata.
    fn implementations(
        &mut self,
        paths: &Value,
    ) -> Result<(), String> {
        if !paths.is_object() {
            return Err("invalid rustdoc paths".into());
        }
        for (&id, definition) in &self.items {
            if definition.kind == "trait" {
                self.owners
                    .extend(definition.children()?.into_iter().map(|child| (child, id)));
            }
            if definition.kind != "impl" {
                continue;
            }
            let body = definition.body;
            let implemented = field(body, "trait")?;
            let children = definition.children()?;
            if !implemented.is_null()
                || field(body, "is_synthetic")?.as_bool().ok_or("invalid synthetic flag")?
                || !field(body, "blanket_impl")?.is_null()
            {
                self.inherited.extend(&children);
                if !implemented.is_null()
                    && array(definition.raw, "attrs")?
                        .iter()
                        .any(|entry| entry.as_str() == Some("automatically_derived"))
                {
                    let key = field(implemented, "id")?
                        .as_u64()
                        .ok_or("invalid derived trait")?
                        .to_string();
                    if let Some(origin) = paths.get(&key)
                        && origin.get("crate_id").and_then(Value::as_u64) != Some(0)
                    {
                        let path = field(origin, "path")?;
                        if path == &serde_json::json!(["core", "clone", "TrivialClone"]) && children.is_empty() {
                            self.details.extend([id]);
                        }
                        if path == &serde_json::json!(["core", "cmp", "Eq"]) {
                            for child in children {
                                let method = self.items.get(&child).ok_or("missing compiler method")?;
                                if text(method.raw, "name")? == "assert_fields_are_eq" {
                                    self.details.extend([child]);
                                }
                            }
                        }
                    }
                }
                continue;
            }
            if let Some(owner) = field(body, "for")?.get("resolved_path") {
                let identity = field(owner, "id")?.as_u64().ok_or("unknown impl type")?;
                self.methods.entry(identity).or_default().extend(&children);
                self.owners.extend(children.into_iter().map(|child| (child, identity)));
            }
        }
        Ok(())
    }

    /// Return local members reachable through a public `parent` module or trait.
    ///
    /// Re-exporting a nested type and its method must keep the original private namespace private. See
    /// [`glob_reexports_are_visible`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests/runtime.rs).
    ///
    /// # Errors
    /// Reject malformed child lists and visibility metadata.
    fn public_members(
        &self,
        parent: &Definition<'_>,
    ) -> Result<Vec<u64>, String> {
        let mut members = Vec::new();
        for id in parent.children()? {
            if let Some(child) = self.items.get(&id)
                && (parent.kind == "trait" || field(child.raw, "visibility")?.as_str() == Some("public"))
            {
                members.push(id);
            }
        }
        Ok(members)
    }

    /// Traverse exports and method edges from library `root`, returning success even for already visited cyclic uses.
    ///
    /// Re-exporting a nested type and its method must keep the original private namespace private. See
    /// [`glob_reexports_are_visible`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests/runtime.rs).
    ///
    /// # Errors
    /// Reject malformed re-exports, aliases and missing inherent methods.
    fn exports(
        &mut self,
        root: u64,
    ) -> Result<(), String> {
        let mut pending = vec![root];
        while let Some(id) = pending.pop() {
            let Some(item) = self.items.get(&id) else {
                continue;
            };
            if !self.exported.insert(id) {
                continue;
            }
            match item.kind {
                "use" => {
                    let dest = field(item.body, "id")?;
                    if !dest.is_null() {
                        let child = dest.as_u64().ok_or("invalid re-export")?;
                        let glob = field(item.body, "is_glob")?
                            .as_bool()
                            .ok_or("invalid rustdoc glob flag")?;
                        if glob
                            && let Some(module) =
                                self.items.get(&child).filter(|definition| definition.kind == "module")
                        {
                            pending.extend(self.public_members(module)?);
                        } else {
                            pending.push(child);
                            if !glob {
                                self.aliases
                                    .entry(child)
                                    .or_default()
                                    .extend([text(item.body, "name")?.to_owned()]);
                            }
                        }
                    }
                }
                "module" | "trait" => pending.extend(self.public_members(item)?),
                _ => {}
            }
            if let Some(methods) = self.methods.get(&id) {
                for method in methods {
                    let entry = self.items.get(method).ok_or("missing inherent method")?;
                    if field(entry.raw, "visibility")?.as_str() == Some("public") {
                        pending.push(*method);
                    }
                }
            }
        }
        Ok(())
    }

    /// Return stable source-ordered contract records for every local documented definition.
    ///
    /// Re-exporting a nested type and its method must keep the original private namespace private. See
    /// [`glob_reexports_are_visible`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests/runtime.rs).
    ///
    /// # Errors
    /// Reject hidden documentation and missing name, method or span evidence.
    fn inventory(&self) -> Result<Vec<Contract>, String> {
        let mut items = Vec::new();
        let hidden = matcher!(r"\bdoc\s*\(\s*hidden\b")?;
        for (&id, definition) in &self.items {
            let entry = definition.raw;
            if !self.details.contains(&id)
                && array(entry, "attrs")?
                    .iter()
                    .any(|value| hidden.is_match(&value.to_string()))
            {
                return Err(format!("item {id}: hidden documentation"));
            }
            if matches!(definition.kind, "impl" | "use" | "extern_crate") {
                continue;
            }
            let raw = field(entry, "docs")?;
            let docs = if raw.is_null() {
                ""
            } else {
                raw.as_str().ok_or("invalid item docs")?
            };
            if self.inherited.contains(&id) && docs.is_empty() {
                continue;
            }
            let name = text(entry, "name")?;
            let mut owner = Vec::new();
            if definition.kind == "function"
                && let Some(owner_id) = self.owners.get(&id)
                && let Some(original) = self.items.get(owner_id)
            {
                owner.push(text(original.raw, "name")?.to_owned());
                owner.extend(self.aliases.get(owner_id).into_iter().flatten().cloned());
            }
            items.push(Contract {
                name: name.to_owned(),
                kind: definition.kind.to_owned(),
                location: definition.location(id)?,
                docs: docs.to_owned(),
                public: self.exported.contains(&id),
                aliases: self.aliases.get(&id).into_iter().flatten().cloned().collect(),
                fallible: definition.fallible()?,
                owner,
                module: self.modules.get(self.owners.get(&id).unwrap_or(&id)).cloned(),
            });
        }
        items.sort_by(|left, right| (&left.location, &left.name).cmp(&(&right.location, &right.name)));
        Ok(items)
    }
}

/// Return local API records for the expanded `document` with expected `name`, `target` and `library` status.
///
/// Re-exporting a nested type and its method must keep the original private namespace private. See
/// [`glob_reexports_are_visible`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/quality_fixtures/examples/tests/runtime.rs).
///
/// # Errors
/// Reject malformed or mismatched rustdoc JSON, invalid reachability and hidden local items.
pub(super) fn contracts(
    document: &Value,
    name: &str,
    target: &str,
    library: bool,
) -> Result<Vec<Contract>, String> {
    Graph::parse(document, name, target, library)?.inventory()
}
