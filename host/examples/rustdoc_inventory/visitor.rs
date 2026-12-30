//! Parsed item contracts; source fixtures exercise coverage without compiling them.

use proc_macro2::Span;
use syn::parse::discouraged::Speculative as _;
use syn::parse::{ParseStream, Parser as _};
use syn::spanned::Spanned as _;
use syn::token::Paren;
use syn::visit::{self, Visit};
use syn::{Attribute, Expr, FnArg, ImplItem, Item, Lit, Meta, ReturnType, Signature, TraitItem};

/// One source item and the structural gaps its documentation still contains.
#[derive(Debug)]
pub(crate) struct Entry {
    /// Stable category, such as `function`, `field` or `module`.
    pub kind: &'static str,
    /// Lexical path within the file; tuple fields use decimal indices.
    pub name: String,
    /// One-based line containing the item's defining identifier.
    pub line: usize,
    /// Joined doc attributes; ordinary comments are intentionally excluded.
    pub docs: String,
    /// Missing documentation or contract markers; empty means structurally covered.
    pub missing: Vec<String>,
}

/// Parse `source` and return all defining items, including private/disabled code.
///
/// # Errors
/// Returns a syntax error for invalid Rust; macro expansion is not performed.
pub(crate) fn inspect_source(source: &str) -> syn::Result<Vec<Entry>> {
    let parsed = parse_source(source)?;
    let mut inventory = Inventory::default();
    inventory.record("file", "<file>", &parsed.attrs, Span::call_site(), None);
    inventory.visit_file(&parsed);
    match inventory.unsupported {
        Some(error) => Err(error),
        None => Ok(inventory.entries),
    }
}

/// Return the inventory AST for `source`, preserving comments and identifier spans.
///
/// Syn 3 preserves a top-level `pub impl(self) trait` as opaque tokens.
/// Parse that exact prefix separately so the visitor still sees its methods. The declaration, supertraits, methods and
/// their bodies still go through Syn. Rustc enforces the implementation boundary.
///
/// # Errors
///
/// Return a syntax error for unsupported restrictions, invalid bodies or trailing
/// tokens. Never skip a declaration to recover from a parser error.
pub(crate) fn parse_source(source: &str) -> syn::Result<syn::File> {
    let ordinary = syn::parse_file(source);
    if !source.contains("impl")
        || ordinary
            .as_ref()
            .is_ok_and(|file| !file.items.iter().any(|item| matches!(item, Item::Verbatim(_))))
    {
        return ordinary;
    }
    let restricted = |input: ParseStream<'_>| {
        let attrs = input.call(Attribute::parse_inner)?;
        let mut items = Vec::new();
        while !input.is_empty() {
            let lookahead = input.fork();
            let mut docs = lookahead.call(Attribute::parse_outer)?;
            if lookahead.peek(syn::Token![pub]) && lookahead.peek2(syn::Token![impl]) && lookahead.peek3(Paren) {
                let public = lookahead.parse::<syn::Token![pub]>()?;
                let _: syn::Token![impl] = lookahead.parse()?;
                let scope;
                let _parens = syn::parenthesized!(scope in lookahead);
                let _: syn::Token![self] = scope.parse()?;
                if !scope.is_empty() || !lookahead.peek(syn::Token![trait]) {
                    return Err(lookahead.error("expected impl(self) trait"));
                }
                let mut declaration: syn::ItemTrait = lookahead.parse()?;
                declaration.vis = syn::Visibility::Public(public);
                // Syn already collected the trait body's inner attributes.
                // The outer contract must precede them without dropping either.
                docs.append(&mut declaration.attrs);
                declaration.attrs = docs;
                input.advance_to(&lookahead);
                items.push(Item::Trait(declaration));
            } else {
                let item = input.parse()?;
                if matches!(item, Item::Verbatim(_)) {
                    return Err(lookahead.error("unsupported opaque item in documentation inventory"));
                }
                items.push(item);
            }
        }
        Ok(syn::File {
            shebang: None,
            frontmatter: None,
            attrs,
            items,
        })
    };
    restricted.parse_str(source)
}

/// Ordered AST traversal state; scopes include nested block items and methods.
#[derive(Default)]
struct Inventory {
    /// Lexical owners; popped after visiting each owner's children.
    scopes: Vec<String>,
    /// Source-order entries accumulated without evaluating cfg predicates.
    entries: Vec<Entry>,
    /// Reject new, unclassified syntax until its documentation rules have been reviewed.
    unsupported: Option<syn::Error>,
}

/// Join literal documentation in `attrs`; returns empty for comments/doc(hidden).
///
/// Nonliteral `doc = include_str!(...)` is recorded for rendered-doc review;
/// this source-only inventory cannot evaluate arbitrary attribute expressions.
pub(crate) fn documentation(attrs: &[Attribute]) -> String {
    attrs
        .iter()
        .filter_map(|attr| {
            if !attr.path().is_ident("doc") {
                return None;
            }
            match attr.meta.clone() {
                Meta::NameValue(meta) => {
                    if let Expr::Lit(value) = meta.value {
                        if let Lit::Str(literal) = value.lit {
                            Some(literal.value())
                        } else {
                            Some(String::new())
                        }
                    } else {
                        Some("[computed documentation: verify rendered output]".into())
                    }
                }
                Meta::Path(_) | Meta::List(_) => None,
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Names bound inside a function argument pattern; `_` contributes no binding.
#[derive(Default)]
struct Bindings(
    /// Argument binding names in pattern traversal order; wildcards are omitted.
    Vec<String>,
);

impl<'ast> Visit<'ast> for Bindings {
    /// Record `i` and visit subpatterns; returns after collecting nested names.
    fn visit_pat_ident(
        &mut self,
        i: &'ast syn::PatIdent,
    ) {
        self.0.push(i.ident.to_string());
        visit::visit_pat_ident(self, i);
    }
}

impl Inventory {
    /// Append `kind`/`name` at `span`, using `attrs` and optional `signature`.
    ///
    /// Returns after recording gaps. Function receivers inherit the owner's
    /// contract; named pattern bindings need explicit backticked mentions.
    fn record(
        &mut self,
        kind: &'static str,
        name: &str,
        attrs: &[Attribute],
        span: Span,
        signature: Option<&Signature>,
    ) {
        let docs = documentation(attrs);
        let mut missing = Vec::new();
        if docs.trim().is_empty() {
            missing.push("docs".into());
        }
        if let Some(function) = signature {
            for argument in &function.inputs {
                if let FnArg::Typed(typed) = argument.clone() {
                    let mut bindings = Bindings::default();
                    bindings.visit_pat(&typed.pat);
                    for binding in bindings.0 {
                        if !docs.contains(&format!("`{binding}`")) {
                            missing.push(format!("argument:{binding}"));
                        }
                    }
                }
            }
            if matches!(&function.output, ReturnType::Type(_, ty) if !matches!(ty.as_ref(), syn::Type::Tuple(tuple) if tuple.elems.is_empty()))
                && !docs.to_ascii_lowercase().contains("return")
            {
                missing.push("returns".into());
            }
            if matches!(function.safety, syn::Safety::Unsafe(_)) && !docs.contains("# Safety") {
                missing.push("safety".into());
            }
        }
        let path = if self.scopes.is_empty() {
            name.into()
        } else {
            format!("{}::{name}", self.scopes.join("::"))
        };
        self.entries.push(Entry {
            kind,
            name: path,
            line: span.start().line,
            docs,
            missing,
        });
    }

    /// Record the `kind` of `ident`, its `attrs` and optional `signature`, then
    /// `visit_children` with that name on the lexical scope stack.
    fn nested(
        &mut self,
        kind: &'static str,
        ident: &syn::Ident,
        attrs: &[Attribute],
        signature: Option<&Signature>,
        visit_children: impl FnOnce(&mut Self),
    ) {
        let name = ident.to_string();
        self.record(kind, &name, attrs, ident.span(), signature);
        self.scopes.push(name);
        visit_children(self);
        if self.scopes.pop().is_none() {
            self.unsupported = Some(syn::Error::new(ident.span(), "unbalanced documentation scope"));
        }
    }
}

impl<'ast> Visit<'ast> for Inventory {
    /// Record `i` and recursively visit children; returns with scope restored.
    ///
    /// Imports and impl containers inherit referenced-item documentation. An
    /// out-of-line module's docs live in its separately inventoried source file.
    fn visit_item(
        &mut self,
        i: &'ast Item,
    ) {
        match *i {
            Item::Const(_)
            | Item::Enum(_)
            | Item::Fn(_)
            | Item::Macro(_)
            | Item::Mod(_)
            | Item::Static(_)
            | Item::Struct(_)
            | Item::Trait(_)
            | Item::TraitAlias(_)
            | Item::Type(_)
            | Item::Union(_)
            | Item::ExternCrate(_)
            | Item::ForeignMod(_)
            | Item::Impl(_)
            | Item::Use(_)
            | Item::Verbatim(_) => visit::visit_item(self, i),
            _ => self.unsupported = Some(syn::Error::new(i.span(), "unsupported documentation node")),
        }
    }

    /// Record the constant in `i` and visit its children.
    fn visit_item_const(
        &mut self,
        i: &'ast syn::ItemConst,
    ) {
        self.nested("constant", &i.ident, &i.attrs, None, |visitor| {
            visit::visit_item_const(visitor, i);
        });
    }

    /// Record the enum in `i` and visit its children.
    fn visit_item_enum(
        &mut self,
        i: &'ast syn::ItemEnum,
    ) {
        self.nested("enum", &i.ident, &i.attrs, None, |visitor| {
            visit::visit_item_enum(visitor, i);
        });
    }

    /// Record the function in `i` and visit its children.
    fn visit_item_fn(
        &mut self,
        i: &'ast syn::ItemFn,
    ) {
        self.nested("function", &i.sig.ident, &i.attrs, Some(&i.sig), |visitor| {
            visit::visit_item_fn(visitor, i);
        });
    }

    /// Record the macro in `i` and visit its children.
    fn visit_item_macro(
        &mut self,
        i: &'ast syn::ItemMacro,
    ) {
        let Some(ident) = i.ident.as_ref() else {
            visit::visit_item_macro(self, i);
            return;
        };
        self.nested("macro", ident, &i.attrs, None, |visitor| {
            visit::visit_item_macro(visitor, i);
        });
    }

    /// Record the module in `i` and visit its children.
    fn visit_item_mod(
        &mut self,
        i: &'ast syn::ItemMod,
    ) {
        if i.content.is_none() {
            visit::visit_item_mod(self, i);
            return;
        }
        self.nested("module", &i.ident, &i.attrs, None, |visitor| {
            visit::visit_item_mod(visitor, i);
        });
    }

    /// Record the static in `i` and visit its children.
    fn visit_item_static(
        &mut self,
        i: &'ast syn::ItemStatic,
    ) {
        self.nested("static", &i.ident, &i.attrs, None, |visitor| {
            visit::visit_item_static(visitor, i);
        });
    }

    /// Record the struct in `i` and visit its children.
    fn visit_item_struct(
        &mut self,
        i: &'ast syn::ItemStruct,
    ) {
        self.nested("struct", &i.ident, &i.attrs, None, |visitor| {
            visit::visit_item_struct(visitor, i);
        });
    }

    /// Record the trait in `i` and visit its children.
    fn visit_item_trait(
        &mut self,
        i: &'ast syn::ItemTrait,
    ) {
        self.nested("trait", &i.ident, &i.attrs, None, |visitor| {
            visit::visit_item_trait(visitor, i);
        });
    }

    /// Record the trait alias in `i` and visit its children.
    fn visit_item_trait_alias(
        &mut self,
        i: &'ast syn::ItemTraitAlias,
    ) {
        self.nested("trait alias", &i.ident, &i.attrs, None, |visitor| {
            visit::visit_item_trait_alias(visitor, i);
        });
    }

    /// Record the type alias in `i` and visit its children.
    fn visit_item_type(
        &mut self,
        i: &'ast syn::ItemType,
    ) {
        self.nested("type alias", &i.ident, &i.attrs, None, |visitor| {
            visit::visit_item_type(visitor, i);
        });
    }

    /// Record the union in `i` and visit its children.
    fn visit_item_union(
        &mut self,
        i: &'ast syn::ItemUnion,
    ) {
        self.nested("union", &i.ident, &i.attrs, None, |visitor| {
            visit::visit_item_union(visitor, i);
        });
    }

    /// Record the impl in `i` and visit its children.
    fn visit_item_impl(
        &mut self,
        i: &'ast syn::ItemImpl,
    ) {
        self.scopes.push(format!("impl@{}", i.impl_token.span.start().line));
        visit::visit_item_impl(self, i);
        if self.scopes.pop().is_none() {
            self.unsupported = Some(syn::Error::new(i.span(), "unbalanced documentation scope"));
        }
    }

    /// Record associated `i` under its trait; returns after visiting defaults.
    fn visit_trait_item(
        &mut self,
        i: &'ast TraitItem,
    ) {
        match *i {
            TraitItem::Const(_)
            | TraitItem::Fn(_)
            | TraitItem::Type(_)
            | TraitItem::Macro(_)
            | TraitItem::Verbatim(_) => visit::visit_trait_item(self, i),
            _ => self.unsupported = Some(syn::Error::new(i.span(), "unsupported documentation node")),
        }
    }

    /// Record the associated constant in `i` and visit its children.
    fn visit_trait_item_const(
        &mut self,
        i: &'ast syn::TraitItemConst,
    ) {
        self.nested("associated constant", &i.ident, &i.attrs, None, |visitor| {
            visit::visit_trait_item_const(visitor, i);
        });
    }

    /// Record the method in `i` and visit its children.
    fn visit_trait_item_fn(
        &mut self,
        i: &'ast syn::TraitItemFn,
    ) {
        self.nested("method", &i.sig.ident, &i.attrs, Some(&i.sig), |visitor| {
            visit::visit_trait_item_fn(visitor, i);
        });
    }

    /// Record the associated type in `i` and visit its children.
    fn visit_trait_item_type(
        &mut self,
        i: &'ast syn::TraitItemType,
    ) {
        self.nested("associated type", &i.ident, &i.attrs, None, |visitor| {
            visit::visit_trait_item_type(visitor, i);
        });
    }

    /// Record associated `i` under its impl; returns after visiting its body.
    fn visit_impl_item(
        &mut self,
        i: &'ast ImplItem,
    ) {
        match *i {
            ImplItem::Const(_) | ImplItem::Fn(_) | ImplItem::Type(_) | ImplItem::Macro(_) | ImplItem::Verbatim(_) => {
                visit::visit_impl_item(self, i);
            }
            _ => self.unsupported = Some(syn::Error::new(i.span(), "unsupported documentation node")),
        }
    }

    /// Record the associated constant in `i` and visit its children.
    fn visit_impl_item_const(
        &mut self,
        i: &'ast syn::ImplItemConst,
    ) {
        self.nested("associated constant", &i.ident, &i.attrs, None, |visitor| {
            visit::visit_impl_item_const(visitor, i);
        });
    }

    /// Record the method in `i` and visit its children.
    fn visit_impl_item_fn(
        &mut self,
        i: &'ast syn::ImplItemFn,
    ) {
        self.nested("method", &i.sig.ident, &i.attrs, Some(&i.sig), |visitor| {
            visit::visit_impl_item_fn(visitor, i);
        });
    }

    /// Record the associated type in `i` and visit its children.
    fn visit_impl_item_type(
        &mut self,
        i: &'ast syn::ImplItemType,
    ) {
        self.nested("associated type", &i.ident, &i.attrs, None, |visitor| {
            visit::visit_impl_item_type(visitor, i);
        });
    }

    /// Record `i` and any payload fields; returns with the enum scope restored.
    fn visit_variant(
        &mut self,
        i: &'ast syn::Variant,
    ) {
        self.record("variant", &i.ident.to_string(), &i.attrs, i.ident.span(), None);
        self.scopes.push(i.ident.to_string());
        visit::visit_variant(self, i);
        if self.scopes.pop().is_none() {
            self.unsupported = Some(syn::Error::new(i.span(), "unbalanced documentation scope"));
        }
    }

    /// Record named fields in `i`; returns after visiting nested type syntax.
    fn visit_fields_named(
        &mut self,
        i: &'ast syn::FieldsNamed,
    ) {
        for field in &i.named {
            if let Some(ident) = field.ident.as_ref() {
                self.record("field", &ident.to_string(), &field.attrs, ident.span(), None);
            }
            visit::visit_field(self, field);
        }
    }

    /// Record positional fields in `i`; returns after visiting each type.
    fn visit_fields_unnamed(
        &mut self,
        i: &'ast syn::FieldsUnnamed,
    ) {
        for (index, field) in i.unnamed.iter().enumerate() {
            self.record("field", &index.to_string(), &field.attrs, field.span(), None);
            visit::visit_field(self, field);
        }
    }

    /// Record external `i`; returns after visiting its declaration types.
    fn visit_foreign_item(
        &mut self,
        i: &'ast syn::ForeignItem,
    ) {
        match *i {
            syn::ForeignItem::Fn(_)
            | syn::ForeignItem::Static(_)
            | syn::ForeignItem::Type(_)
            | syn::ForeignItem::Macro(_)
            | syn::ForeignItem::Verbatim(_) => visit::visit_foreign_item(self, i),
            _ => self.unsupported = Some(syn::Error::new(i.span(), "unsupported documentation node")),
        }
    }

    /// Record the foreign function in `i` and visit its children.
    fn visit_foreign_item_fn(
        &mut self,
        i: &'ast syn::ForeignItemFn,
    ) {
        self.record(
            "foreign function",
            &i.sig.ident.to_string(),
            &i.attrs,
            i.sig.ident.span(),
            Some(&i.sig),
        );
        visit::visit_foreign_item_fn(self, i);
    }

    /// Record the foreign static in `i` and visit its children.
    fn visit_foreign_item_static(
        &mut self,
        i: &'ast syn::ForeignItemStatic,
    ) {
        self.record("foreign static", &i.ident.to_string(), &i.attrs, i.ident.span(), None);
        visit::visit_foreign_item_static(self, i);
    }

    /// Record the foreign type in `i` and visit its children.
    fn visit_foreign_item_type(
        &mut self,
        i: &'ast syn::ForeignItemType,
    ) {
        self.record("foreign type", &i.ident.to_string(), &i.attrs, i.ident.span(), None);
        visit::visit_foreign_item_type(self, i);
    }
}

#[cfg(test)]
mod tests {
    //! Handwritten syntax fixtures detect omitted items and false documentation.

    use super::inspect_source;
    use crate::fixture_checks::{Checked as _, check, check_eq};

    /// Keep a restricted trait's contract, method, and adjacent item at the
    /// original lines. Reject malformed syntax even after the restriction.
    ///
    /// # Errors
    ///
    /// Return the parser error if the valid restricted trait fails admission.
    ///
    /// Return a failure if the visitor loses a contract or accepts an invalid declaration.
    #[test]
    fn restricted_trait_retains_method_coverage() -> Result<(), String> {
        let items = inspect_source(
            "//! Contract.\n/// Stable provider.\npub impl(self) trait Handle {\n//! Immutable.\nfn \
             get(&self);\n}\nstruct Next;",
        )
        .checked()?;
        let actual: Vec<_> = items.iter().map(|item| (item.name.as_str(), item.line)).collect();
        check_eq!(
            actual,
            [("<file>", 1), ("Handle", 3), ("Handle::get", 5), ("Next", 7)],
            "the visitor must retain the declaration, method and trailing item"
        );
        check!(
            items
                .iter()
                .any(|item| item.name == "Handle" && item.docs.trim() == "Stable provider.\n Immutable.")
        );
        check!(
            items
                .iter()
                .any(|item| item.name == "Handle::get" && !item.missing.is_empty())
        );
        for invalid in [
            "pub impl(super) trait H {}",
            "pub impl(self x) trait H {}",
            "pub impl(self) trait H { fn bad; }",
            "pub impl(self) trait H {} fn",
        ] {
            check!(inspect_source(invalid).is_err(), "unexpected recovery for {invalid}");
        }
        Ok(())
    }

    /// Return missing-contract lists for every entry parsed from `source`.
    ///
    /// # Errors
    /// Returns fixture parsing errors.
    fn gaps(source: &str) -> Result<Vec<(String, Vec<String>)>, String> {
        Ok(inspect_source(source)
            .checked()?
            .into_iter()
            .filter(|entry| !entry.missing.is_empty())
            .map(|entry| (entry.name, entry.missing))
            .collect())
    }

    /// Private declarations and cfg-disabled code must not escape inventory.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with its source location.
    #[test]
    fn finds_private_fields_variants_and_disabled_functions() -> Result<(), String> {
        let entries = inspect_source(
            "//! Fixture.\nstruct State { count: u8 }\nenum Event { Ready { id: u32 }, Off }\n#[cfg(any())] fn \
             hidden(value: u8) -> u8 { value }",
        )
        .checked()?;
        let names: Vec<_> = entries.iter().map(|entry| entry.name.as_str()).collect();
        check_eq!(
            names,
            [
                "<file>",
                "State",
                "State::count",
                "Event",
                "Event::Ready",
                "Event::Ready::id",
                "Event::Off",
                "hidden"
            ]
        );
        check_eq!(entries.last().checked()?.line, 4);
        check_eq!(entries.last().checked()?.missing, ["docs", "argument:value", "returns"]);
        Ok(())
    }

    /// Plain comments, doc(hidden) and empty doc strings cannot satisfy coverage.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with its source location.
    #[test]
    fn rejects_non_documentation_and_empty_docs() -> Result<(), String> {
        let missing =
            gaps("//! Fixture.\n// prose\n#[doc(hidden)]\nfn hidden() {}\n#[doc = \"   \" ]\nconst EMPTY: u8 = 0;")?;
        check_eq!(
            missing,
            [
                ("hidden".into(), vec!["docs".into()]),
                ("EMPTY".into(), vec!["docs".into()])
            ]
        );
        Ok(())
    }

    /// Argument and result contracts attach to functions, not primitive keywords.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with its source location.
    #[test]
    fn accepts_concise_input_return_contracts() -> Result<(), String> {
        check!(
            gaps(
                "//! Fixture.\n/// Convert `value` from milliseconds; returns elapsed seconds.\nfn seconds(value: \
                 u32) -> u32 { value / 1000 }"
            )?
            .is_empty()
        );
        let missing = gaps("//! Fixture.\n/// Converts a time value.\nfn seconds(value: u32) -> u32 { value / 1000 }")?;
        check_eq!(
            missing,
            [("seconds".into(), vec!["argument:value".into(), "returns".into()])]
        );
        Ok(())
    }

    /// Methods, tuple fields and associated items are checked inside their owners.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with its source location.
    #[test]
    fn traverses_traits_impls_and_tuple_fields() -> Result<(), String> {
        let entries = inspect_source(
            "//! Fixture.\nstruct Pair(u8, u8);\ntrait Read { type Error; const LIMIT: usize; fn read(&self, at: \
             usize) -> u8; }\nimpl Pair { fn get(&self) -> u8 { self.0 } }",
        )
        .checked()?;
        let names: Vec<_> = entries.iter().map(|entry| entry.name.as_str()).collect();
        check_eq!(
            names,
            [
                "<file>",
                "Pair",
                "Pair::0",
                "Pair::1",
                "Read",
                "Read::Error",
                "Read::LIMIT",
                "Read::read",
                "impl@4::get"
            ]
        );
        Ok(())
    }

    /// Binding patterns require each named argument; ignored values require none.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with its source location.
    #[test]
    fn checks_pattern_arguments_and_safety_contract() -> Result<(), String> {
        let missing = gaps(
            "//! Fixture.\n/// Returns the sum of `a` and `b`.\nunsafe fn sum((a, b): (u8, u8), _: ()) -> u8 { a + b }",
        )?;
        check_eq!(missing, [("sum".into(), vec!["safety".into()])]);
        Ok(())
    }

    /// Nested items and macro definitions remain visible without expanding tokens.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with its source location.
    #[test]
    fn visits_nested_items_and_macros() -> Result<(), String> {
        let entries = inspect_source(
            "//! Fixture.\nfn outer() { const INNER: u8 = 0; }\nmacro_rules! make { () => { struct Generated; }; }",
        )
        .checked()?;
        let names: Vec<_> = entries.iter().map(|entry| entry.name.as_str()).collect();
        check_eq!(names, ["<file>", "outer", "outer::INNER", "make"]);
        Ok(())
    }

    /// A malformed file must fail, rather than reporting complete empty coverage.
    ///
    /// # Errors
    /// Returns the first fixture error or mismatch with its source location.
    #[test]
    fn malformed_source_is_an_error() -> Result<(), String> {
        check!(inspect_source("fn broken(").is_err());
        Ok(())
    }
}
