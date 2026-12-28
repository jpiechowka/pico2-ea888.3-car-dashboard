//! Literal item-include ownership; generated or unknown expansion never grants coverage.

use alloc::collections::{BTreeMap, BTreeSet};

use syn::parse::{ParseStream, Parser as _};
use syn::spanned::Spanned as _;
use syn::visit::{self, Visit};

/// One directly documented owner of a literal included source fragment.
#[derive(Clone, Debug)]
pub(crate) struct Owner {
    /// Repository-relative includer path; never an external file.
    pub path: String,
    /// One-based literal include invocation line.
    pub line: usize,
    /// File and enclosing named-scope contracts, without ordinary comments.
    pub docs: String,
}

/// Resolves literal item includes in `sources`, returning documented owners per fragment.
///
/// Every direct includer must have file and enclosing-scope documentation. Only the
/// fragment file contract may inherit; its individual items remain independently checked.
///
/// # Errors
/// Dynamic includes grant nothing. Missing/escaping paths, syntax errors, cycles and
/// nesting beyond 128 files return Err; no filesystem access or macro expansion occurs.
pub(crate) fn resolve(sources: &BTreeMap<String, String>) -> Result<BTreeMap<String, Vec<Owner>>, String> {
    let mut incoming: BTreeMap<String, Vec<Owner>> = BTreeMap::new();
    let mut outgoing: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (path, source) in sources {
        let file = super::visitor::parse_source(source).map_err(|error| format!("{path}: {error}"))?;
        let mut visitor = Includes {
            contracts: vec![super::visitor::documentation(&file.attrs)],
            found: Vec::new(),
            invalid_scope: false,
        };
        visitor.visit_file(&file);
        if visitor.invalid_scope || visitor.contracts.len() != 1 {
            return Err(format!("{path}: unsupported or unbalanced include owner"));
        }
        for (literal, line, docs) in visitor.found {
            let target = relative_target(path, &literal)?;
            if !sources.contains_key(&target) {
                return Err(format!("{path}:{line}: literal include is not inventoried: {target}"));
            }
            outgoing.entry(path.clone()).or_default().push(target.clone());
            incoming.entry(target).or_default().push(Owner {
                path: path.clone(),
                line,
                docs,
            });
        }
    }
    let mut complete = BTreeMap::new();
    for path in sources.keys() {
        let depth = acyclic(path, &outgoing, &mut BTreeSet::new(), &mut complete)?;
        if !(1..=128).contains(&depth) {
            return Err(format!("invalid include depth {depth} at {path}"));
        }
    }
    incoming.retain(|_, owners| owners.iter().all(|owner| !owner.docs.trim().is_empty()));
    Ok(incoming)
}

/// Returns the inventoried relative target of `literal` within `caller`'s directory.
/// Rejects platform-absolute/backslash paths and traversal beyond the repository root.
///
/// # Errors
/// Returns a diagnostic for malformed or escaping paths.
fn relative_target(
    caller: &str,
    literal: &str,
) -> Result<String, String> {
    if literal.is_empty() || literal.starts_with('/') || literal.contains(['\\', ':']) {
        return Err(format!("{caller}: unsafe literal include path: {literal}"));
    }
    let mut parts: Vec<_> = caller
        .rsplit_once('/')
        .map_or_else(Vec::new, |(parent, _)| parent.split('/').collect());
    for part in literal.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return Err(format!("{caller}: literal include escapes root: {literal}"));
                }
            }
            _ => parts.push(part),
        }
    }
    Ok(parts.join("/"))
}

/// Checks `path`'s `edges`, sharing `active` ancestors and `complete` longest suffix depths.
///
/// Returns the longest path's file count, including `path`.
///
/// # Errors
/// Rejects cycles and paths exceeding 128 files, including previously checked tails.
fn acyclic(
    path: &str,
    edges: &BTreeMap<String, Vec<String>>,
    active: &mut BTreeSet<String>,
    complete: &mut BTreeMap<String, usize>,
) -> Result<usize, String> {
    if let Some(&depth) = complete.get(path) {
        return if active.len().checked_add(depth).is_some_and(|count| count <= 128) {
            Ok(depth)
        } else {
            Err(format!("literal include depth limit at {path}"))
        };
    }
    if active.len() >= 128 || !active.insert(path.into()) {
        return Err(format!("literal include cycle or depth limit at {path}"));
    }
    let mut depth = 1;
    if let Some(children) = edges.get(path) {
        for child in children {
            depth = depth.max(
                acyclic(child, edges, active, complete)?
                    .checked_add(1)
                    .ok_or("include graph depth overflow")?,
            );
        }
    }
    if !active.remove(path) || complete.insert(path.into(), depth).is_some() {
        return Err(format!("incoherent include graph at {path}"));
    }
    Ok(depth)
}

/// Syntax visitor retaining direct scope contracts and literal item include sites.
struct Includes {
    /// File followed by enclosing named-item documentation; empty scopes disqualify.
    contracts: Vec<String>,
    /// Literal path, one-based line and qualifying owner docs, empty if undocumented.
    found: Vec<(String, usize, String)>,
    /// First unclassified or unbalanced scope blocks all inherited documentation.
    invalid_scope: bool,
}
impl<'ast> Visit<'ast> for Includes {
    /// Records literal built-in `i` invocations in any syntax position, without expansion.
    /// Returns after visiting arguments; dynamic or custom-qualified macros grant nothing.
    fn visit_macro(
        &mut self,
        i: &'ast syn::Macro,
    ) {
        let segments: Vec<_> = i
            .path
            .segments
            .iter()
            .map(|segment| segment.ident.to_string())
            .collect();
        let builtin = segments == ["include"] || segments == ["core", "include"] || segments == ["std", "include"];
        let literal_argument = |input: ParseStream<'_>| -> syn::Result<syn::LitStr> {
            let literal = input.parse()?;
            let _comma = input.parse::<Option<syn::Token![,]>>()?;
            Ok(literal)
        };
        if builtin && let Ok(literal) = literal_argument.parse2(i.tokens.clone()) {
            let docs = if self.contracts.iter().any(|contract| contract.trim().is_empty()) {
                String::new()
            } else {
                self.contracts.join("\n\n")
            };
            self.found.push((literal.value(), i.span().start().line, docs));
        }
        visit::visit_macro(self, i);
    }

    /// Records literal `i` include sites and visits children under their own contracts.
    /// Returns after restoring the enclosing scope; computed include arguments are ignored.
    fn visit_item(
        &mut self,
        i: &'ast syn::Item,
    ) {
        match *i {
            syn::Item::Mod(_)
            | syn::Item::Fn(_)
            | syn::Item::Impl(_)
            | syn::Item::Trait(_)
            | syn::Item::Const(_)
            | syn::Item::Enum(_)
            | syn::Item::ExternCrate(_)
            | syn::Item::ForeignMod(_)
            | syn::Item::Macro(_)
            | syn::Item::Static(_)
            | syn::Item::Struct(_)
            | syn::Item::TraitAlias(_)
            | syn::Item::Type(_)
            | syn::Item::Union(_)
            | syn::Item::Use(_)
            | syn::Item::Verbatim(_) => visit::visit_item(self, i),
            _ => self.invalid_scope = true,
        }
    }

    /// Visit the fn in `i` under its enclosing documentation.
    fn visit_item_fn(
        &mut self,
        i: &'ast syn::ItemFn,
    ) {
        self.contracts.push(super::visitor::documentation(&i.attrs));
        visit::visit_item_fn(self, i);
        if self.contracts.pop().is_none() {
            self.invalid_scope = true;
        }
    }

    /// Visit the mod in `i` under its enclosing documentation.
    fn visit_item_mod(
        &mut self,
        i: &'ast syn::ItemMod,
    ) {
        if i.content.is_none() {
            visit::visit_item_mod(self, i);
            return;
        }
        self.contracts.push(super::visitor::documentation(&i.attrs));
        visit::visit_item_mod(self, i);
        if self.contracts.pop().is_none() {
            self.invalid_scope = true;
        }
    }

    /// Visit the impl in `i` under its enclosing documentation.
    fn visit_item_impl(
        &mut self,
        i: &'ast syn::ItemImpl,
    ) {
        self.contracts.push(super::visitor::documentation(&i.attrs));
        visit::visit_item_impl(self, i);
        if self.contracts.pop().is_none() {
            self.invalid_scope = true;
        }
    }

    /// Visit the trait in `i` under its enclosing documentation.
    fn visit_item_trait(
        &mut self,
        i: &'ast syn::ItemTrait,
    ) {
        self.contracts.push(super::visitor::documentation(&i.attrs));
        visit::visit_item_trait(self, i);
        if self.contracts.pop().is_none() {
            self.invalid_scope = true;
        }
    }
}

#[cfg(test)]
mod tests {
    //! Include graphs must retain every source/item gap without a documented owner.
    use alloc::collections::BTreeMap;

    use super::resolve;
    use crate::fixture_checks::{Checked as _, check, check_eq};

    /// Returns owned fixture sources from `pairs`, without filesystem access.
    fn sources(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .copied()
            .map(|(path, source)| (path.into(), source.into()))
            .collect()
    }

    /// Both actual root contracts must qualify, with their distinct source locations retained.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with its source location.
    #[test]
    fn two_documented_roots_cover_only_fragment_file_contract() -> Result<(), String> {
        let input = sources(&[
            ("src/main.rs", "//! Standard owner.\ninclude!(\"application.rs\");"),
            (
                "src/bin/info.rs",
                "//! Identity owner.\ninclude!(\"../application.rs\");",
            ),
            ("src/application.rs", "fn missing() {}"),
        ]);
        let inherited = resolve(&input).checked()?;
        let owners = inherited.get("src/application.rs").checked()?;
        check_eq!(owners.len(), 2);
        check!(owners.iter().all(|owner| owner.line == 2 && !owner.docs.is_empty()));
        let items = super::super::inspect_source(input.get("src/application.rs").checked()?).checked()?;
        check!(
            items
                .iter()
                .any(|entry| entry.name == "missing" && entry.missing == ["docs"])
        );
        Ok(())
    }

    /// An undocumented caller blocks inherited coverage even when another caller has prose.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with its source location.
    #[test]
    fn every_includer_must_be_documented() -> Result<(), String> {
        let input = sources(&[
            ("a.rs", "//! Owner.\ninclude!(\"part.rs\");"),
            ("b.rs", "include!(\"part.rs\");"),
            ("part.rs", "fn f() {}"),
        ]);
        check!(!resolve(&input).checked()?.contains_key("part.rs"));
        Ok(())
    }

    /// Orphan and computed-include fragments cannot gain a manufactured contract.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with its source location.
    #[test]
    fn dynamic_and_orphan_sources_remain_uncovered() -> Result<(), String> {
        let input = sources(&[
            ("a.rs", "//! Owner.\ninclude!(concat!(\"part\", \".rs\"));"),
            ("part.rs", "fn f() {}"),
            ("orphan.rs", "fn g() {}"),
        ]);
        check!(resolve(&input).checked()?.is_empty());
        Ok(())
    }

    /// Unsafe or missing literal edges fail instead of disappearing from ownership.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with its source location.
    #[test]
    fn escaping_missing_and_platform_paths_are_rejected() -> Result<(), String> {
        for path in ["../outside.rs", "/outside.rs", "C:/outside.rs", "a\\b.rs", "missing.rs"] {
            let source = format!("//! Owner.\ninclude!({path:?});");
            check!(resolve(&sources(&[("a.rs", &source)])).is_err(), "{path}");
        }
        Ok(())
    }

    /// Documented nodes cannot hide cycles, including a direct self-include.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with its source location.
    #[test]
    fn cycles_are_rejected() -> Result<(), String> {
        for input in [
            sources(&[("a.rs", "//! Owner.\ninclude!(\"a.rs\");")]),
            sources(&[
                ("a.rs", "//! Owner.\ninclude!(\"b.rs\");"),
                ("b.rs", "include!(\"a.rs\");"),
            ]),
        ] {
            check!(resolve(&input).is_err());
        }
        Ok(())
    }

    /// Tail-first lexical visitation must still count every file on the longest path.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with its source location.
    #[test]
    fn cached_tail_depth_enforces_exact_file_limit() -> Result<(), String> {
        let mut input = BTreeMap::from([("f000.rs".into(), "//! Leaf.".into())]);
        for index in 1_u16..128 {
            check!(
                input
                    .insert(
                        format!("f{index:03}.rs"),
                        format!("//! Owner.\ninclude!(\"f{:03}.rs\");", index.checked_sub(1).checked()?),
                    )
                    .is_none(),
                "unique include source"
            );
        }
        check!(resolve(&input).is_ok(), "128 files must be accepted");
        check!(
            input
                .insert("f128.rs".into(), "//! Owner.\ninclude!(\"f127.rs\");".into())
                .is_none(),
            "unique include source"
        );
        check!(resolve(&input).is_err(), "129 files must be rejected");
        Ok(())
    }

    /// A valid optional trailing comma retains both documented and undocumented owners.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with its source location.
    #[test]
    fn trailing_comma_preserves_every_owner() -> Result<(), String> {
        let mut input = sources(&[
            ("a.rs", "//! Owner.\ninclude!(\"part.rs\",);"),
            ("part.rs", "fn f() {}"),
        ]);
        check_eq!(resolve(&input).checked()?.get("part.rs").checked()?.len(), 1);
        check!(
            input.insert("b.rs".into(), "include!(\"part.rs\",);".into()).is_none(),
            "unique include source"
        );
        check!(!resolve(&input).checked()?.contains_key("part.rs"));
        Ok(())
    }

    /// Nested item includes require a documented enclosing module as well as its file owner.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with its source location.
    #[test]
    fn undocumented_nested_scope_cannot_borrow_unrelated_file_prose() -> Result<(), String> {
        let input = sources(&[
            ("a.rs", "//! Owner.\nmod hidden { include!(\"part.rs\"); }"),
            ("part.rs", "fn f() {}"),
        ]);
        check!(!resolve(&input).checked()?.contains_key("part.rs"));
        Ok(())
    }

    /// Qualified and cfg-disabled includers still participate in the every-owner rule.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with its source location.
    #[test]
    fn qualified_and_disabled_includers_are_not_skipped() -> Result<(), String> {
        let input = sources(&[
            ("a.rs", "//! Owner.\ncore::include!(\"part.rs\");"),
            ("b.rs", "#[cfg(any())] std::include!(\"part.rs\");"),
            ("part.rs", "fn f() {}"),
        ]);
        check!(!resolve(&input).checked()?.contains_key("part.rs"));
        Ok(())
    }
}
