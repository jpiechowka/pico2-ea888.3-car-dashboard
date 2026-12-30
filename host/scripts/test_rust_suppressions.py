"""Exercise suppression checks on isolated inputs without running generated code."""

import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import rust_suppressions as guard


class SuppressionAudit(unittest.TestCase):
    def reject(self, path: str, source: str, message: str, line: int = 1) -> None:
        """Require the precise gate to fail, not an unrelated input error."""
        findings = list(guard.inspect(Path(path), source))
        self.assertTrue(
            any(entry.line == line and message in entry.message for entry in findings),
            (path, findings),
        )

    def clean(self, path: str, source: str) -> None:
        self.assertEqual(list(guard.inspect(Path(path), source)), [])

    def test_inactive_multiline_conditional_and_inner_attributes(self) -> None:
        self.reject(
            "src/lib.rs", "#[cfg(any())]\n#[allow(dead_code)]\nfn f() {}", "allow attribute", 2
        )
        self.reject(
            "tests/deep.rs",
            "# /* one /* nested */ */ ! [cfg_attr(never,\n cfg_attr(test,\n r#allow /*why*/ (unused))) ]",
            "allow attribute",
            3,
        )
        self.reject("benches/test.rs", "#![doc(test(attr(allow(unused))))]", "allow attribute")
        self.reject("build.rs", "#[warn(clippy::pedantic)]", "warn attribute")
        self.reject("src/lib.rs", "#[cfg_attr(doc, warn(missing_docs))]", "warn attribute")
        self.clean("src/lib.rs", "#![cfg_attr(doc, deny(clippy::pedantic))]")

    def test_comments_strings_characters_lifetimes_and_method_calls_are_opaque(self) -> None:
        self.clean(
            "src/lib.rs",
            r"""// #[allow(unused)]
/* nested /* #[expect(unknown)] */ #[warn(unused)] */
/// A literal `#[allow(dead_code)]` is prose.
fn validate<'a>(input: &'a str) -> &'a str {
    let c = '\'';
    let bytes = br###" #[allow(dead_code)] "## "###;
    let example = r#"#[expect(dead_code)]"#;
    let command = c"quoted \"#[warn(unsafe_code)]\"";
    let msg = "/* #[allow(unused)]";
    Some(input).expect(msg)
}""",
        )
        self.reject(
            "src/lib.rs",
            'const S: &str = r###"# [allow(unused)]"###;\n#[allow(unused)]',
            "allow attribute",
            2,
        )
        with self.assertRaisesRegex(ValueError, "unterminated Rust block comment"):
            list(guard.rust("/* /* */ #[allow(unused)]"))
        with self.assertRaisesRegex(ValueError, "unterminated Rust raw string"):
            list(guard.rust('r###"x"## #[allow(unused)]'))

    def test_macro_tokens_in_definitions_calls_and_aliases(self) -> None:
        self.reject(
            "crate.rs",
            "macro_rules! gen { () => { #[allow(dead_code)] fn f() {} } }",
            "allow attribute",
        )
        self.reject("crate.rs", "emit!(expect(clippy::unwrap_used));", "expect meta argument")
        self.reject("crate.rs", "quote! { #![allow(deprecated)] }", "allow attribute")
        self.reject(
            "crate.rs",
            "macro_rules! make { ($level:ident) => { #[$level(unused)] fn f() {} } }",
            "computed attribute name",
        )
        self.clean(
            "crate.rs",
            "macro_rules! pass { (#[$a:meta]) => { #[$a] fn f() {} } } pass!(#[inline]);",
        )

    def test_hidden_code_format_and_test_exclusions(self) -> None:
        self.reject("crate.rs", "#[cfg(any(test, not(clippy)))]", "Clippy-only cfg")
        self.reject("crate.rs", "if cfg!(clippy) { return; }", "Clippy-only cfg expression")
        self.reject("crate.rs", '#[cfg(feature = "cargo-clippy")]', "Clippy-only cfg")
        self.reject("crate.rs", "#[cfg_attr(test, doc(hidden))]", "hidden documentation")
        self.reject("crate.rs", "#[cfg_attr(any(), rustfmt::skip)]", "formatting skip")
        self.reject("crate.rs", "#[ignore]", "ignored test")
        self.reject("crate.rs", "#[cfg_attr(foo, ignore)]", "ignored test")
        self.clean("crate.rs", "fn expect(x: bool) -> bool { x } fn main() { expect(true); }")
        self.clean("crate.rs", "let x = cfg!(test); let clippy = x;")

    def test_fragment_and_workflow_templates(self) -> None:
        self.reject("generated.inc", "#[cfg_attr(never,\n allow(unused))]", "allow attribute", 2)
        self.reject(
            "ci.yaml",
            "run: |\n  cat > src.rs <<'RUST'\n  #[cfg_attr(unix,\n     allow(unused))]\n  RUST",
            "generated forbidden allow",
            4,
        )
        self.reject("ci.sh", 'echo "#[allow(unused)]" > foo.rs', "generated forbidden allow")
        self.reject("cmd.sh", "cargo clippy -- --cap''-lints=warn", "flag --cap-lints")
        self.reject(
            "cmd.sh", "cargo test --config 'build.warnings=\"allow\"'", "weakened build.warnings"
        )
        self.reject(
            "args.py",
            "env = {'RUSTC_WRAPPER':'wrap'}\nchild(args, env=env)",
            "external tool override",
        )
        self.reject("args.py", "os.putenv('RUSTC_BOOTSTRAP', '1')", "external tool override")
        self.clean("test.py", "assert original == {'RUSTC':'untrusted'}")
        self.clean("ci.yml", "run: cargo clippy -- -D warnings # Avoid -A warnings")

    def test_unregistered_expectations_are_closed(self) -> None:
        self.reject("lib.rs", "#[expect(unused)] fn clean() {}", "forbidden expect")
        self.reject(
            "lib.rs",
            '#[expect(clippy::unwrap_used, reason = "bug")] fn f() {}',
            "no registered Clippy exceptions",
        )
        self.reject(
            "lib.rs",
            "// CLIPPY-FP X1 — test evidence\n#[expect(clippy::unwrap_used)] fn f() {}",
            "forbidden expect",
            2,
        )
        self.reject(
            "lib.rs",
            '// CLIPPY-FP XX1 — tested\n// Evidence test\n#[expect(clippy::unwrap_used, reason="XX1 — local")] fn f() {}',
            "no registered Clippy exceptions",
            3,
        )
        self.reject("lib.rs", "#![expect(clippy::all)]", "forbidden expect")
        self.reject("lib.rs", "#[expect(clippy::unwrap_used)] mod tests {}", "forbidden expect")
        # A local attribute cannot discharge reports without its matching record.
        self.reject(
            "lib.rs",
            "#[expect(clippy::unwrap_used)] fn f() { Some(1).unwrap(); Some(2).unwrap(); }",
            "no registered Clippy exceptions",
        )
        self.reject("lib.rs", "#[cfg_attr(any(), expect(clippy::all))]", "forbidden expect")

    def test_reviewed_site_is_exact_and_consumed_once(self) -> None:
        name = "firmware/pico2/src/view_config.rs"
        path = guard.ROOT / name
        before = path.read_text(encoding="utf-8")
        rows = list(guard.site_entries(name, before))
        self.assertEqual(len(rows), 2)
        reviewed = {row.split()[1]: row for _, row in rows}
        self.assertEqual({key: guard.approvals(guard.ROOT)[key] for key in reviewed}, reviewed)
        for text in (before, before.replace("\n", "\r\n")):
            remaining = reviewed.copy()
            issues = list(guard.inspect(path, text))
            self.assertEqual(guard.review_sites(name, text, issues, remaining), [])
            self.assertEqual(remaining, {})
        for altered in (
            before.replace("CLIPPY-LOCAL", "reviewed", 1),
            before.replace("reason =", "wrong =", 1),
            before.replace("clippy::", "clippy::pedantic,clippy::", 1),
            before.replace("D001", "D002", 1),
            before.replace("pub(super)", "pub", 1),
            before + "\nmod child {}",
            before + "\n// CLIPPY-LOCAL A001 - orphaned rationale",
        ):
            with self.subTest(altered=altered), self.assertRaises(ValueError):
                guard.review_sites(
                    name, altered, list(guard.inspect(path, altered)), reviewed.copy()
                )
        with self.assertRaisesRegex(ValueError, "ambiguous"):
            issues = list(guard.inspect(path, before))
            guard.review_sites(name, before, issues * 2, reviewed.copy())

    def test_registry_rejects_wrong_groups_paths_and_repetition(self) -> None:
        row = guard.approvals(guard.ROOT)["D001"]
        registry = Path("docs/validation/rust-lint-inventory.json")
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            (root / registry).parent.mkdir(parents=True)
            (root / registry).write_bytes((guard.ROOT / registry).read_bytes())
            policy = root / "LINT_POLICY.md"
            for altered in (
                row + "\n" + row,
                row.replace("src/", "src/../"),
                row[:-2],
                *(
                    row.replace("redundant_pub_crate", lint)
                    for lint in (
                        "all",
                        "missing_docs",
                        "future_not_send_typo",
                        "doc_markdown",
                        "multiple_crate_versions",
                        "cargo_common_metadata",
                    )
                ),
            ):
                policy.write_text(guard.REGISTRY + "\n" + altered, encoding="utf-8")
                with self.subTest(altered=altered), self.assertRaises(ValueError):
                    guard.approvals(root)

    def test_registry_rejects_stale_records_and_legacy_counts(self) -> None:
        self.clean("LINT_POLICY.md", guard.REGISTRY)
        self.reject("LINT_POLICY.md", guard.REGISTRY + "\nCLIPPY-FP XX1", "stale Clippy", 2)
        self.reject(
            "LINT_POLICY.md", "Approved Clippy exceptions: 1", "reviewed exception registry"
        )
        self.reject(
            "LINT_POLICY.md", guard.REGISTRY + "\n" + guard.REGISTRY, "reviewed exception registry"
        )

    def test_doctests_hidden_lines_comments_and_literal_doc_attributes(self) -> None:
        self.reject("README.md", "```rust\n# #![allow(dead_code)]\n```", "allow attribute", 2)
        self.reject("guide.md", "~~~no_run\n##[allow(unused)]\n~~~", "allow attribute", 2)
        self.reject("guide.md", "    #[allow(dead_code)]\n    fn f() {}", "allow attribute")
        self.reject("lib.rs", "//! ```\n//! #![allow(unused)]\n//! ```", "allow attribute", 2)
        self.reject(
            "lib.rs", "/**\n * ~~~rust\n * #[warn(unused)]\n * ~~~\n */", "warn attribute", 3
        )
        self.reject(
            "lib.rs", '#[doc = "```rust\\n#[allow(dead_code)]\\n```"]', "allow attribute", 2
        )
        self.reject("lib.rs", "/// ```rust,ignore\n/// main();\n/// ```", "ignored doctest")
        self.reject("doc.md", "```rs\n#![allow(unused)]\n```", "allow attribute", 2)
        self.clean("doc.md", "```text\n#[allow(unused)]\n```\n\n`#[expect(unused)]`")
        self.clean("lib.rs", '/// ```rust\n/// let a = "#[allow(dead_code)]";\n/// ```')
        self.clean("lib.rs", '#[doc = "```rust"]\n#[doc = "let a = 1;"]\n#[doc = "```"]')
        with self.assertRaisesRegex(ValueError, "unclosed Markdown fence"):
            list(guard.examples("```rust\nlet a = 1;"))

    def test_generator_sources_templates_and_escaped_strings(self) -> None:
        self.reject("template.rs.in", "#![cfg_attr(foo, allow(unused))]", "allow attribute")
        self.reject("source.rs.j2", "#[allow(\n dead_code)]", "allow attribute")
        self.reject(
            "build.rs", r'fs::write(out, "\x23[allow(unused)]");', "generated forbidden allow"
        )
        self.reject("lib.rs", 'out.push_str(r#"#[expect(unused)]"#);', "generated forbidden expect")
        self.reject(
            "lib.rs", 'out.push_str(concat!("#[al", "low(unused)]"));', "generated forbidden allow"
        )
        self.reject(
            "generator.py",
            r'path.write_text("\x23[allow(dead_code)]")',
            "generated forbidden allow",
        )
        self.reject(
            "generator.py",
            'CODE = "#[allow(unused)]"\nout.write(CODE)',
            "generated forbidden allow",
        )
        self.clean("tests.py", 'assert "ok" != "#[allow(dead_code)]"')

    def test_configuration_aliases_levels_wrappers_and_settings(self) -> None:
        self.reject(
            "Cargo.toml", "workspace.lints.rust.unused='allow'", "rust.unused: invalid level"
        )
        self.reject(
            "Cargo.toml",
            '[lints."clippy"]\nall={level="warn",priority=-1}',
            "clippy.all: invalid level",
        )
        self.reject("Cargo.toml", "lints.workspace=false", "disabled workspace")
        self.reject("Cargo.toml", "lints.cargo.manual_readme='allow'", "cargo.manual_readme")
        self.reject(
            ".cargo/config", 'target."cfg(unix)".rustflags=["-A","warnings"]', "forbidden flag -A"
        )
        self.reject(
            ".cargo/config.toml", 'alias.review = "clippy -- --cap-lints=warn"', "flag --cap-lints"
        )
        self.reject(".cargo/config.toml", 'build.warnings="allow"', "weakened build.warnings")
        self.reject(
            ".cargo/config.toml", 'build.rustc-wrapper="override"', "external tool override"
        )
        self.reject(
            ".cargo/config.toml", 'env.RUSTFLAGS={value="-Awarnings", force=true}', "RUSTFLAGS"
        )
        self.reject(".clippy.toml", "allow-unwrap-in-tests=true", "unreviewed Clippy")
        self.reject("clippy.toml", "too-many-arguments-threshold=200", "unreviewed Clippy")
        self.reject("rustfmt.toml", 'ignore=["src"]', "formatting exclusion")
        self.reject("rustfmt.toml", "format_code_in_doc_comments=false", "disabled formatting")
        self.clean("Cargo.toml", "lints.rust.warnings='deny'\nlints.clippy.all={level='forbid'}")
        self.clean(".cargo/config", 'build.rustflags=["-C", "target-cpu=cortex-m33", "-Dwarnings"]')

    def test_shell_commands_scripts_and_workflow_controls(self) -> None:
        self.reject("ci.yml", "run: cargo clippy -- --force-warn=clippy::all", "flag --force-warn")
        self.reject("ci.yml", "env:\n  RUSTDOCFLAGS: '--allow missing_docs'", "flag --allow", 2)
        self.reject("run.sh", "cargo check --exclude mylib", "flag --exclude")
        self.reject("build.ps1.in", "$env:RUSTFLAGS = '-Aunused'", "flag -A")
        self.reject("args.py", 'cmd = ["rustc", "-A", "warnings"]', "flag -A")
        self.reject(
            "args.py", 'os.environ["RUSTFLAGS"] = "--cap-" + "lints=warn"', "flag --cap-lints"
        )
        self.reject("args.py", 'os.environ["RUSTC_WRAPPER"] = "shadow"', "external tool override")
        self.reject("wrapper.rs", 'cmd.args(["rustc", "-W", "warnings"]);', "flag -W")
        self.clean("ci.yml", 'run: "$tools/llvm-nm" -A --defined-only "$archive"')
        self.clean("run.sh", "rustc -W help\nclippy-driver -W help\ncargo clippy -- -D warnings")
        self.clean("setup.ps1", "Get-FileHash -Algorithm SHA256 $path")
        self.clean("tool.py", 'run_bounded(["rustc", "-W", "help"])')

    def test_inherited_and_encoded_options(self) -> None:
        for key in (
            "RUSTFLAGS",
            "RUSTDOCFLAGS",
            "CARGO_ENCODED_RUSTFLAGS",
            "CARGO_ENCODED_RUSTDOCFLAGS",
            "CARGO_BUILD_RUSTFLAGS",
            "CARGO_TARGET_THUMBV8M_MAIN_NONE_EABIHF_RUSTFLAGS",
            "CARGO_PROFILE_DEV_RUSTFLAGS",
            "CARGO_ALIAS_CHECKALL",
            "CLIPPY_ARGS",
        ):
            with self.subTest(key=key):
                (problem,) = guard.environment(
                    dict.fromkeys([key], "-C\x1ftarget-cpu=cortex-m33\x1f-A\x1fwarnings")
                )
                self.assertEqual(problem, f"{key}: forbidden flag -A")
        self.assertFalse(
            list(guard.environment({"RUSTFLAGS": "-Dwarnings -C target-cpu=cortex-m33"}))
        )
        self.assertIn(
            "opaque compiler response file", next(guard.environment({"RUSTDOCFLAGS": "@flags"}))
        )
        self.assertIn("external tool override", next(guard.environment({"RUSTC_BOOTSTRAP": "1"})))
        self.assertIn(
            "forbidden flag",
            next(guard.environment(dict(CLIPPY_ARGS="--no-deps__CLIPPY_HACKERY__-Awarnings"))),
        )

    def test_source_discovery_and_inherited_cargo_config(self) -> None:
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp).resolve() / "repo"
            files = ["Cargo.toml", "LINT_POLICY.md", "extra/case.rs", "firmware/vendor/new/lib.rs"]
            for name in files:
                path = root / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(
                    guard.REGISTRY if name == "LINT_POLICY.md" else "", encoding="utf-8"
                )
            listing = ("\0".join(files) + "\0").encode()
            selected = guard.inventory(root, listing)
            self.assertEqual(selected, {root / name for name in files})
            self.assertEqual(list(guard.check_files(root, selected)), [])
            with patch.dict(os.environ, {"CARGO_HOME": str(root.parent / "custom")}):
                for config in (root.parent / ".cargo/config", root.parent / "custom/config.toml"):
                    config.parent.mkdir()
                    config.write_text('build.warnings="warn"', encoding="utf-8")
                    self.assertIn(config, guard.inherited(root, selected))
                    self.assertIn(
                        "weakened build.warnings",
                        next(guard.check_files(root, selected | {config})),
                    )
            for bad in (
                b"",
                b"bad",
                b"../escape.rs\0",
                b"missing.rs\0",
                b"C:/bad.rs\0",
                b"x\ny.rs\0",
            ):
                with self.subTest(bad=bad), self.assertRaises(ValueError):
                    guard.inventory(root, listing + bad if bad else bad)

    def test_new_vendor_files_never_inherit_exemptions(self) -> None:
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp).resolve()
            policy = root / "LINT_POLICY.md"
            policy.write_text(guard.REGISTRY, encoding="utf-8")
            inputs = {policy}
            for original in (guard.ROOT / "firmware/vendor/cyw43/src").rglob("*.rs"):
                copy = root / original.relative_to(guard.ROOT)
                copy.parent.mkdir(parents=True, exist_ok=True)
                copy.write_bytes(original.read_bytes())
                inputs.add(copy)
            self.assertEqual(list(guard.check_files(root, inputs)), [])

            def check(source: Path, contents: str) -> list[str]:
                source.write_text(contents, encoding="utf-8")
                return list(guard.check_files(root, {*inputs, source}))

            for crate in ("cyw43", "other", "cyw43-extra"):
                with self.subTest(crate=crate):
                    source = root / "firmware/vendor" / crate / "src/new.rs"
                    source.parent.mkdir(parents=True, exist_ok=True)
                    control = check(source, "fn hidden() {}")
                    self.assertEqual(control, [])
                    errors = check(source, "#[allow(dead_code)]\nfn hidden() {}")
                    self.assertIn(
                        f"firmware/vendor/{crate}/src/new.rs:1: forbidden allow attribute", errors
                    )
                    self.assertEqual(check(source, "fn hidden() {}"), control)

            runner = root / "firmware/vendor/cyw43/src/runner.rs"
            original_text = runner.read_text(encoding="utf-8")
            changed = check(runner, original_text + "\n#[allow(dead_code)]\nfn hidden() {}")
            self.assertIn("firmware/vendor/cyw43: upstream attribute evidence changed", changed)
            self.assertEqual(check(runner, original_text), [])


if __name__ == "__main__":
    unittest.main()
