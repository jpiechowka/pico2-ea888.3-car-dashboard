//! Parse retained research and imported script inputs using Ruff's native AST. No module is executed or imported.
use alloc::collections::BTreeSet;
use core::slice::from_ref;

use ruff_python_ast::visitor::{self, Visitor};
use ruff_python_ast::{Expr, ExprCall, FStringPartRef, Keyword, Operator, Stmt};
use ruff_python_parser::parse_module;
use ruff_text_size::{Ranged, TextSize};

use super::{Issue, flags, syntax};

/// Borrowed nodes grouped by the checks that need them, with no second AST allocation.
#[derive(Default)]
struct Nodes<'ast> {
    /// Assignments, including annotated and augmented forms.
    statements: Vec<&'ast Stmt>,
    /// Calls, dictionaries and argument containers.
    expressions: Vec<&'ast Expr>,
    /// Named keyword arguments, including environment bindings.
    keywords: Vec<&'ast Keyword>,
}

impl<'ast> Visitor<'ast> for Nodes<'ast> {
    /// Retain `stmt` for assignment checks and visit nested statements.
    ///
    /// Assignment mutations are inspected without running the script.
    /// See [`suppressions::tests::corpus`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
    fn visit_stmt(
        &mut self,
        stmt: &'ast Stmt,
    ) {
        self.statements.push(stmt);
        visitor::walk_stmt(self, stmt);
    }

    /// Retain `expr` for collection and subprocess checks, then traverse children.
    ///
    /// Nested argument containers retain forbidden options.
    /// See [`suppressions::tests::corpus`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
    fn visit_expr(
        &mut self,
        expr: &'ast Expr,
    ) {
        self.expressions.push(expr);
        visitor::walk_expr(self, expr);
    }

    /// Retain `keyword` for environment bindings and inspect its value.
    ///
    /// Keyword arguments can supply an active process environment.
    /// See [`suppressions::tests::corpus`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
    fn visit_keyword(
        &mut self,
        keyword: &'ast Keyword,
    ) {
        self.keywords.push(keyword);
        visitor::walk_keyword(self, keyword);
    }
}

/// Return static string fragments of `node`, combining adjacent strings, bytes, additions and f-string literals.
///
/// The script controls include statically joined compiler options.
/// See [`suppressions::tests::corpus`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
fn literal(node: &Expr) -> String {
    let mut value = String::new();
    let mut pending = vec![node];
    while let Some(expr) = pending.pop() {
        if let Some(string) = expr.as_string_literal_expr() {
            value.push_str(string.value.to_str());
        }
        if let Some(bytes) = expr.as_bytes_literal_expr() {
            value.push_str(&String::from_utf8_lossy(&bytes.value.bytes().collect::<Vec<_>>()));
        }
        if let Some(parts) = expr.as_bin_op_expr()
            && parts.op == Operator::Add
        {
            pending.push(&parts.right);
            pending.push(&parts.left);
        }
        if let Some(joined) = expr.as_f_string_expr() {
            for part in &joined.value {
                match part {
                    FStringPartRef::Literal(text) => value.push_str(text.as_str()),
                    FStringPartRef::FString(template) => {
                        for section in template.elements.literals() {
                            value.push_str(&section.value);
                        }
                    }
                }
            }
        }
    }
    value
}

/// Return expression positions bound to process environments in `nodes`. Unused fixture dictionaries are inert.
///
/// An environment mapping used by a subprocess is distinct from inert fixture data.
/// See [`suppressions::tests::corpus`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
fn environments(nodes: &Nodes<'_>) -> BTreeSet<TextSize> {
    let mut values = Vec::new();
    for call in nodes.expressions.iter().filter_map(|expr| expr.as_call_expr()) {
        for key in &call.arguments.keywords {
            if key.arg.as_ref().is_some_and(|name| name.as_str() == "env") {
                values.push(&key.value);
            }
        }
        if let Some(method) = call.func.as_attribute_expr()
            && method.attr.as_str() == "update"
            && method
                .value
                .as_attribute_expr()
                .is_some_and(|owner| owner.attr.as_str() == "environ")
        {
            values.extend(&call.arguments.args);
        }
    }
    let names = values
        .iter()
        .filter_map(|item| item.as_name_expr())
        .map(|variable| variable.id.as_str())
        .collect::<BTreeSet<_>>();
    let mut positions = values.into_iter().map(Ranged::start).collect::<BTreeSet<_>>();
    for assignment in nodes.statements.iter().filter_map(|stmt| stmt.as_assign_stmt()) {
        if assignment
            .targets
            .iter()
            .filter_map(Expr::as_name_expr)
            .any(|name| names.contains(name.id.as_str()))
        {
            let _new = positions.insert(assignment.value.start());
        }
    }
    positions
}

/// Line lookup and accumulated policy violations for a single parsed script.
struct Audit {
    /// Newline byte positions for mapping AST byte ranges to source line numbers.
    breaks: Vec<usize>,
    /// Matched violations without raw command arguments or environment values.
    issues: Vec<Issue>,
}

impl Audit {
    /// Return the one-based source line containing `offset`.
    ///
    /// Script mutations must point back to the original source line.
    /// See [`suppressions::tests::corpus`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
    fn line(
        &self,
        offset: TextSize,
    ) -> usize {
        self.breaks
            .partition_point(|&position| position < usize::from(offset))
            .saturating_add(1)
    }

    /// Check the static `value` at `offset`, also scanning Rust when `generated` is set.
    ///
    /// Generated Rust and shell flags are inspected without running the generator.
    /// See [`suppressions::tests::corpus`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
    ///
    /// # Errors
    /// Return a flag matcher or malformed template error.
    fn text(
        &mut self,
        offset: TextSize,
        value: &str,
        generated: bool,
    ) -> Result<(), String> {
        let line = self.line(offset);
        self.issues.extend(flags::findings(value, line)?);
        if generated {
            self.issues.extend(syntax::template(value, line)?);
        }
        Ok(())
    }

    /// Detect a nonempty static assignment to `key` at `offset`, including the special putenv case.
    ///
    /// A static tool override must fail regardless of its process API.
    /// See [`suppressions::tests::corpus`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
    ///
    /// # Errors
    /// Return the environment matcher failure.
    fn assignment(
        &mut self,
        offset: TextSize,
        key: &str,
    ) -> Result<(), String> {
        if flags::override_key(key)? {
            self.issues
                .push(Issue::new(self.line(offset), "external tool override"));
        }
        Ok(())
    }

    /// Check literal values assigned by `stmt`, including subscript mutations.
    ///
    /// Direct assignments can inject generated attributes or environment settings.
    /// See [`suppressions::tests::corpus`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
    ///
    /// # Errors
    /// Return a matcher or malformed template error.
    fn statement(
        &mut self,
        stmt: &Stmt,
    ) -> Result<(), String> {
        let (targets, expression) = if let Some(assignment) = stmt.as_assign_stmt() {
            (assignment.targets.as_slice(), assignment.value.as_ref())
        } else if let Some(augmented) = stmt.as_aug_assign_stmt() {
            (from_ref(augmented.target.as_ref()), augmented.value.as_ref())
        } else if let Some(typed) = stmt.as_ann_assign_stmt()
            && let Some(expr) = typed.value.as_deref()
        {
            (from_ref(typed.target.as_ref()), expr)
        } else {
            return Ok(());
        };
        let value = literal(expression);
        self.text(stmt.start(), &value, true)?;
        if !value.is_empty() {
            for target in targets.iter().filter_map(Expr::as_subscript_expr) {
                self.assignment(stmt.start(), &literal(&target.slice))?;
            }
        }
        Ok(())
    }

    /// Check the explicit arguments of `call` and detect writes of computed Rust templates.
    ///
    /// The corpus checks command arguments and generated source passed to writers.
    /// See [`suppressions::tests::corpus`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
    ///
    /// # Errors
    /// Return matcher and generated source errors.
    fn call(
        &mut self,
        call: &ExprCall,
    ) -> Result<(), String> {
        let name = if let Some(method) = call.func.as_attribute_expr() {
            method.attr.as_str()
        } else if let Some(function) = call.func.as_name_expr() {
            function.id.as_str()
        } else {
            return Ok(());
        };
        let arguments = &call.arguments.args;
        if name == "putenv"
            && arguments.len() == 2
            && let Some(key) = arguments.first()
        {
            self.assignment(call.start(), &literal(key))?;
        }
        let emits = matches!(name, "write" | "writelines" | "write_text" | "write_bytes" | "print");
        if emits
            || matches!(
                name,
                "run" | "run_bounded" | "system" | "Popen" | "append" | "extend" | "putenv"
            )
        {
            for argument in arguments {
                self.text(argument.start(), &literal(argument), emits)?;
            }
        }
        Ok(())
    }

    /// Inspect `node` with the environment dictionary positions in `active`. A standalone warning-help pair is benign.
    ///
    /// The argument controls distinguish legitimate compiler help from weakening flags.
    /// See [`suppressions::tests::corpus`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
    ///
    /// # Errors
    /// Return a nested matcher or template failure.
    fn expression(
        &mut self,
        node: &Expr,
        active: &BTreeSet<TextSize>,
    ) -> Result<(), String> {
        let values = if let Some(dictionary) = node.as_dict_expr() {
            if active.contains(&node.start()) {
                for item in dictionary {
                    if let Some(key) = item.key.as_ref()
                        && !literal(&item.value).is_empty()
                    {
                        self.assignment(item.value.start(), &literal(key))?;
                    }
                }
            }
            dictionary.iter_values().collect::<Vec<_>>()
        } else if let Some(list) = node.as_list_expr() {
            list.elts.iter().collect()
        } else if let Some(tuple) = node.as_tuple_expr() {
            tuple.elts.iter().collect()
        } else if let Some(set) = node.as_set_expr() {
            set.elts.iter().collect()
        } else if let Some(call) = node.as_call_expr() {
            return self.call(call);
        } else {
            return Ok(());
        };
        let mut arguments = values.into_iter().peekable();
        while let Some(argument) = arguments.next() {
            let value = literal(argument);
            if value.strip_prefix('-') == Some("W") && arguments.peek().is_some_and(|next| literal(next) == "help") {
                continue;
            }
            self.text(argument.start(), &value, false)?;
        }
        Ok(())
    }
}

/// Parse `text` without importing the script and return findings with original one-based source positions.
///
/// The retained script cases exercise syntax, flag and emitted source checks.
/// See [`suppressions::tests::corpus`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/suppressions/tests.rs).
///
/// # Errors
/// Return syntax, pattern, or invalid generated Rust errors. No script is executed.
pub(super) fn inspect(text: &str) -> Result<Vec<Issue>, String> {
    let module = parse_module(text).map_err(|error| error.to_string())?;
    let mut nodes = Nodes::default();
    nodes.visit_body(&module.syntax().body);
    let active = environments(&nodes);
    let mut audit = Audit {
        breaks: text.match_indices('\n').map(|(index, _)| index).collect(),
        issues: Vec::new(),
    };
    for stmt in nodes.statements {
        audit.statement(stmt)?;
    }
    for keyword in nodes.keywords {
        let value = literal(&keyword.value);
        audit.text(keyword.start(), &value, true)?;
        if !value.is_empty()
            && let Some(key) = keyword.arg.as_ref()
        {
            audit.assignment(keyword.start(), key.as_str())?;
        }
    }
    for expr in nodes.expressions {
        audit.expression(expr, &active)?;
    }
    Ok(audit.issues)
}
