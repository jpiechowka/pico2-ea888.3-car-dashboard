"""Verify that unrelated failures, missing outputs and weak controls cannot pass."""

import json
import os
from pathlib import Path
import tempfile
import tomllib
import unittest
from unittest.mock import patch

import rust_examples
import rust_matrix
import rust_probes as probes


def fixture(code: str) -> probes.Probe:
    """Return one probe by its final diagnostic, including the paired shadowing case."""
    (result,) = (case for case in probes.cases() if case.expected[-1] == code)
    return result


def compiler_output(
    code: str, *, level: str = "error", primary: bool = True, copies: int = 1, group: str = ""
) -> str:
    """Construct protocol inputs for the diagnostic parser without invoking a compiler."""
    message = json.dumps(
        {
            "reason": "compiler-message",
            "target": {"name": probes.CRATE},
            "message": {
                "code": {"code": code},
                "message": "fixture",
                "level": level,
                "rendered": f"implied by `-D clippy::{group}`",
                "spans": [{"is_primary": primary}],
            },
        }
    )
    return "\n".join(
        [message] * copies + [json.dumps({"reason": "build-finished", "success": False})]
    )


class ProbeChecks(unittest.TestCase):
    def test_all_gates_and_group_only_cases_are_covered(self) -> None:
        selected = {code for case in probes.cases() for code in case.expected}
        self.assertTrue(set(probes.GROUPS).issubset(selected))
        self.assertEqual(set(probes.GROUPS.values()), {"all", "pedantic", "nursery"})
        for codes in rust_examples.GATES.values():
            self.assertTrue(selected.issuperset(codes))
        self.assertTrue(
            {
                "rustdoc::missing_doc_code_examples",
                "clippy::cargo_common_metadata",
                "cargo::manual_readme",
                "cargo::missing_lints_inheritance",
                "clippy::missing_safety_doc",
                "clippy::missing_panics_doc",
                "clippy::missing_errors_doc",
            }.issubset(selected)
        )

    def test_mutations_are_unique_and_unsafe_inputs_never_run(self) -> None:
        for case in probes.cases():
            with self.subTest(case=case.expected):
                self.assertNotEqual(case.control, case.changed())
                args = probes.command(case.route)
                self.assertFalse(
                    any(arg.startswith(("-D", "-F", "--deny", "--forbid")) for arg in args)
                )
                if "unsafe" in case.control + case.changed():
                    self.assertIn(args[1], ("check", "clippy"))
                if "test" in args:
                    self.assertEqual(case.control, probes.DOCUMENTED)
                    self.assertIn("--doc", args)
        with self.assertRaisesRegex(ValueError, "unique site"):
            probes.Probe("doc", ("missing",), "abc", "xyz", "abcabc").changed()
        with self.assertRaisesRegex(ValueError, "unknown probe"):
            probes.command("run")

    def test_projected_workspace_preserves_lints_and_refuses_unreviewed_code(self) -> None:
        original = probes.policies()
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            prefix = probes.prepare(root, original)
            before = tomllib.loads(original["Cargo.toml"].decode())["workspace"]["lints"]
            after = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))["workspace"][
                "lints"
            ]
            self.assertEqual(before, after)
            self.assertIn("must_not_suspend", prefix)
            for name in probes.CONFIGS:
                self.assertEqual((root / name).read_bytes(), original[name])
        for name, addition in (
            (probes.HEADER, b"pub fn run() {}\n"),
            (".cargo/config.toml", b"[env]\nNEW='extra'\n"),
        ):
            with tempfile.TemporaryDirectory() as tmp, self.subTest(name=name):
                changed = dict(original)
                changed[name] = addition + original[name]
                with self.assertRaises(ValueError):
                    probes.prepare(Path(tmp), changed)

    def test_only_exact_error_severity_span_and_group_can_pass(self) -> None:
        code = "clippy::unreadable_literal"
        probes.diagnostics(compiler_output(code, group="pedantic"), (code,))
        for value in (
            compiler_output(code, group="nursery"),
            compiler_output(code, group="pedantic", copies=2),
            compiler_output(code, group="pedantic", level="warning"),
            compiler_output(code, group="pedantic", primary=False),
            compiler_output("E0308"),
            "",
        ):
            with self.subTest(value=value), self.assertRaises(ValueError):
                probes.diagnostics(value, (code,))
        with self.assertRaisesRegex(ValueError, "artifact"):
            probes.diagnostics('{"reason":"build-finished","success":true}', ())

    def test_bad_control_cannot_start_a_mutation_and_restores_the_original(self) -> None:
        case = fixture("implicit_provenance_casts")
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            prefix = probes.prepare(root, probes.policies())
            with patch.object(
                probes,
                "process",
                return_value=rust_matrix.Capture(101, b"", b"error: broken toolchain"),
            ):
                rows = probes.run_probe(root, {}, prefix, case)
            self.assertEqual([row["phase"] for row in rows], ["control", "restored"])
            self.assertTrue(all("error" in row for row in rows))
            self.assertEqual(
                (root / "fixture/src/lib.rs").read_text(encoding="utf-8"),
                prefix + case.control + "\n",
            )

    def test_doctest_failure_must_be_runtime_and_formatting_must_be_inside_docs(self) -> None:
        runtime = fixture("doctest assertion")
        formatting = fixture("doctest formatting")
        with self.assertRaisesRegex(ValueError, "doctest result"):
            probes.verify(
                runtime,
                True,
                rust_matrix.Capture(101, b"doctest compilation failed", b""),
                runtime.changed(),
            )
        with self.assertRaisesRegex(ValueError, "doctest result"):
            probes.verify(
                runtime, False, rust_matrix.Capture(0, b"running 0 tests", b""), runtime.control
            )
        with self.assertRaisesRegex(ValueError, "formatting changes"):
            probes.verify(
                formatting,
                True,
                rust_matrix.Capture(1, b"-fn f( ) {}\n+fn f() {}", b""),
                formatting.changed(),
            )

    def test_format_mutation_is_visible_even_in_colored_ci_logs(self) -> None:
        """Run the real control, malformed example and restoration under hosted color defaults."""
        with tempfile.TemporaryDirectory(prefix="rust-probes-") as tmp:
            directory = Path(tmp)
            prefix = probes.prepare(directory, probes.policies())
            env = rust_matrix.environment(
                rust_matrix.toolchain(None),
                {**os.environ, "GITHUB_ACTIONS": "true", "CI": "true", "TERM": "xterm-256color"},
            )
            env.update(
                CARGO_HOME=str(directory / "cargo-home"), CARGO_TARGET_DIR=str(directory / "target")
            )
            lock = probes.process(directory, env, ["cargo", "generate-lockfile", "--offline"])
            self.assertEqual(lock.code, 0, lock.stderr)
            rows = probes.run_probe(directory, env, prefix, fixture("doctest formatting"))
            self.assertEqual([row["phase"] for row in rows], ["control", "mutation", "restored"])
            self.assertEqual([row["exit"] for row in rows], [0, 1, 0])
            self.assertEqual([row["error"] for row in rows if "error" in row], [])
            self.assertEqual(rows[0]["source_sha256"], rows[2]["source_sha256"])
            self.assertNotEqual(rows[0]["source_sha256"], rows[1]["source_sha256"])

    def test_native_inheritance_requires_both_lint_and_warning_denial(self) -> None:
        case = fixture("cargo::missing_lints_inheritance")
        for stderr in (
            b"error: warnings are denied by `build.warnings` configuration",
            b"warning: missing `[lints]` to inherit `[workspace.lints]`",
        ):
            with self.subTest(stderr=stderr), self.assertRaisesRegex(ValueError, "inheritance"):
                probes.verify(case, True, rust_matrix.Capture(101, b"", stderr), "")

    def test_separate_example_guard_rejects_a_setup_only_example(self) -> None:
        case = fixture("missing visible use and nontrivial assertion for count")
        self.assertEqual(probes.example_errors(case.control), [])
        self.assertEqual(tuple(probes.example_errors(case.changed())), case.expected)

    def test_source_controls_and_receipts(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            prefix = probes.prepare(root, probes.policies())
            records = probes.source_checks(root, prefix)
            self.assertEqual(len(records), 21)
            for offset in range(0, len(records), 3):
                control, mutation, restored = records[offset : offset + 3]
                self.assertEqual(control["findings"], [])
                self.assertTrue(mutation["findings"])
                self.assertEqual(restored["findings"], [])
                self.assertEqual(control["source_sha256"], restored["source_sha256"])
                self.assertNotEqual(control["source_sha256"], mutation["source_sha256"])
                self.assertNotIn("error", mutation)

    def test_final_execution_refuses_modified_source_or_manifest(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            prefix = probes.prepare(root, probes.policies())
            with patch.object(probes, "process") as child:
                # prepare writes only the header, so there is no approved example yet.
                with self.assertRaisesRegex(ValueError, "verified source"):
                    probes.restored_examples(root, {}, prefix)
                (root / "fixture/Cargo.toml").write_text("[package]", encoding="utf-8")
                with self.assertRaisesRegex(ValueError, "manifest"):
                    probes.restored_examples(root, {}, prefix)
                child.assert_not_called()


if __name__ == "__main__":
    unittest.main()
