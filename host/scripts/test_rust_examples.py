"""Regression controls for the expanded API and executable documentation guard."""

from dataclasses import replace
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

import rust_examples as guard
from owned_process import run_bounded


class CodeTests(unittest.TestCase):
    def test_unnumbered_provider_failure_requires_both_real_sites(self) -> None:
        case = guard.Doctest(
            "src/acquisition.rs - acquisition::AcquisitionOwner (line 12)",
            "use dashboard_core::acquisition::ConfigurationHandle;\n"
            "impl ConfigurationHandle for Switching {\n}",
            "compile_fail",
            True,
            False,
            (),
        )
        error = json.dumps(
            {
                "level": "error",
                "message": "trait cannot be implemented outside `dashboard_core`",
                "spans": [
                    {
                        "is_primary": True,
                        "text": [{"text": "impl ConfigurationHandle for Switching {"}],
                    }
                ],
                "children": [
                    {
                        "level": "note",
                        "message": "trait restricted here",
                        "spans": [
                            {
                                "is_primary": True,
                                "text": [{"text": "pub impl(self) trait ConfigurationHandle {"}],
                            }
                        ],
                    }
                ],
            }
        )
        missing_note_text = json.loads(error)
        missing_note_text["children"][0]["spans"][0]["text"] = []
        for owner in ("acquisition", "measurements"):
            provider = replace(case, name=case.name.replace("acquisition::", owner + "::"))
            guard.verify_negative(provider, error)
            for invalid in (
                json.dumps(missing_note_text),
                error.replace("Switching", "Other"),
                error.replace("impl(self)", "impl(crate)"),
                error.replace("trait restricted here", "other note"),
                error.replace("dashboard_core", "elsewhere"),
                error.replace("true", "false"),
                error + "\n" + error,
                "",
            ):
                with self.assertRaisesRegex(ValueError, "expected|unexpected"):
                    guard.verify_negative(provider, invalid)
            for wrong in (
                replace(provider, name=provider.name.replace("Owner", "State")),
                replace(provider, name=provider.name.replace("acquisition.rs", "measurements.rs")),
                replace(provider, name=provider.name.replace(owner + "::", "other::")),
                replace(provider, name=provider.name.replace(owner + "::", owner + "::child::")),
                replace(provider, code=provider.code.replace("acquisition::", "measurements::")),
                replace(provider, code=provider.code.replace("Switching", "Other")),
            ):
                self.assertFalse(guard.restricted_provider(wrong.name, wrong.code))
                with self.assertRaisesRegex(ValueError, "unexpected"):
                    guard.verify_negative(wrong, error)

    def test_owner_requires_the_receiver_of_the_observed_call(self) -> None:
        item = guard.Contract(
            "get", "function", "src/lib.rs:20", "Reads a byte.", True, owner=("Sensor",)
        )
        for valid in (
            "assert_eq!(demo::Sensor::get(), 4);",
            "assert_eq!(demo::Sensor(4).get(), 4);",
            "assert_eq!(demo::Sensor::Active.get(), 4);",
            "let sensor = demo::Sensor::new(); assert_eq!(sensor.get(), 4);",
            "# let sensor: demo::Sensor = demo::new();\nassert_eq!(sensor.get(), 4);",
        ):
            with self.subTest(valid=valid):
                self.assertEqual(
                    guard.inspect_example(item, guard.Block(valid, "rust", 1, True), "demo"), []
                )
        for invalid in (
            "use demo::Other; assert_eq!(Other::default().get(),42);",
            "use demo::Sensor; assert_eq!(demo::Other::get(), 4);",
            "let sensor = demo::Sensor::new(); assert_eq!(demo::Other::new().get(),4);",
            "let mut source = demo::Sensor::new(); source = demo::Other::new(); assert_eq!(source.get(),4);",
        ):
            with self.subTest(invalid=invalid):
                self.assertTrue(
                    guard.inspect_example(item, guard.Block(invalid, "rust", 1, True), "demo")
                )

    def test_reassignments_and_constant_assertions_cannot_supply_examples(self) -> None:
        item = guard.Contract("count", "function", "src/lib.rs:8", "Count pixels.", True)
        for invalid in (
            "let mut total = demo::count(); total = 4; assert_eq!(total,4);",
            "let mut total = demo::count();\n# total = 4;\nassert_eq!(total,4);",
            "let total = demo::count();\n# let total = 4;\nassert_eq!(total,4);",
            "let mut total = demo::count(); total += 4; assert_eq!(total,4);",
            "assert!(demo::count() == 4 || true);",
            "assert!(true || demo::count() == 4);",
            "assert_eq!(demo::count() == 4 || true, true);",
            "let total = demo::count(); assert_eq!(total+0,total);",
            "let total = demo::count(); assert!((total) == total);",
            "let total = demo::count(); assert!(total <= total);",
        ):
            with self.subTest(invalid=invalid):
                self.assertTrue(
                    guard.inspect_example(item, guard.Block(invalid, "", 1, True), "demo")
                )
        valid = "let mut total = 0; total = demo::count(); assert_eq!(total,4);"
        self.assertEqual(guard.inspect_example(item, guard.Block(valid, "", 1, True), "demo"), [])
        setup = "# let mut configured = false;\n# configured = true;\nassert_eq!(demo::count(), 4);"
        self.assertEqual(guard.inspect_example(item, guard.Block(setup, "", 1, True), "demo"), [])

    def test_defining_module_disambiguates_identical_methods(self) -> None:
        item = guard.Contract(
            "new",
            "function",
            "src/lib.rs:25",
            "Construct a frame.",
            True,
            owner=("Sensor",),
            module=("data",),
        )
        for path, accepted in (
            ("data::Sensor::new", True),
            ("other::Sensor::new", False),
            ("Sensor::new", False),
        ):
            case = guard.Doctest(f"src/lib.rs - {path} (line 20)", "code", "rust", False, False, ())
            with self.subTest(path=path):
                self.assertEqual(guard.owns(item, case, "demo"), accepted)

    def test_doctest_must_precede_the_right_definition_in_the_right_file(self) -> None:
        item = guard.Contract("size", "function", "src/frame.rs:24", "Size.", True)
        for case in (
            "src/other.rs - size (line 9)",
            "src/frame.rs - size (line 25)",
            "src/frame.rs - other::size (line 9)",
            "src/frame.rs - size (line 0)",
        ):
            with self.subTest(case=case):
                self.assertFalse(
                    guard.owns(item, guard.Doctest(case, "code", "rust", False, False, ()), "demo")
                )
        self.assertTrue(
            guard.owns(
                item,
                guard.Doctest(r"src\frame.rs - size (line 15)", "code", "rust", False, False, ()),
                "demo",
            )
        )

    def test_same_named_methods_use_the_correct_generic_owner_and_export(self) -> None:
        body = "assert_eq!(demo::Frame::new(1).0, 1);"
        item = guard.Contract(
            "new", "function", "src/lib.rs:10", "Create a frame.", True, owner=("Input", "Frame")
        )
        eligible = guard.Doctest(
            "src/lib.rs - parts::Input<T>::new (line 4)", body, "rust", False, False, ()
        )
        wrong = guard.Doctest(
            "src/lib.rs - parts::Counter::new (line 4)", body, "rust", False, False, ()
        )
        self.assertTrue(guard.owns(item, eligible, "demo"))
        self.assertFalse(guard.owns(item, wrong, "demo"))
        self.assertEqual(
            guard.inspect_example(item, guard.Block(body, "rust", 4, True), "demo"), []
        )
        self.assertTrue(
            guard.inspect_example(
                item, guard.Block(body.replace("Frame", "Counter"), "rust", 4, True), "demo"
            )
        )

    def test_hidden_setup_and_escaped_hash_are_compiled(self) -> None:
        code = "# use demo::Widget;\n#\n    # let x = 1;\n##[derive(Debug)]\nstruct Visible;"
        block = guard.Block(code, "rust", 4, True)
        self.assertEqual(
            block.compiled, "use demo::Widget;\n\nlet x = 1;\n#[derive(Debug)]\nstruct Visible;"
        )
        self.assertEqual(block.displayed, "#[derive(Debug)]\nstruct Visible;")

    def test_typed_binding_uses_the_named_public_type(self) -> None:
        bound = guard.assignment(guard.words("let sample: Result<Sample, Fault> = demo::next()"))
        self.assertIsNotNone(bound)
        self.assertIsNone(guard.assignment(guard.words("first >= last")))
        self.assertIsNone(guard.assignment(guard.words("first <= last")))
        item = guard.Contract("Sample", "struct", "src/lib.rs:10", "One sample.", True)
        code = "let sample: demo::Sample = demo::next();\nassert_eq!(sample.size(), 3);"
        self.assertEqual(
            guard.inspect_example(item, guard.Block(code, "rust", 1, True), "demo"), []
        )

    def test_real_calls_and_assertions_only(self) -> None:
        item = guard.Contract("count", "function", "src/lib.rs:10", "Count items.", True)
        for source in (
            "assert_eq!(demo::count(), 3);",
            "# use demo::count;\nlet total = count();\nassert_eq!(total, 3);",
        ):
            self.assertEqual(
                guard.inspect_example(item, guard.Block(source, "", 1, True), "demo"), []
            )
        for source in (
            "// demo::count()\nassert_eq!(1 + 1, 2);",
            'let _ = r#"assert_eq!(demo::count(), 3);"#;',
            "/* /* nested */ assert!(demo::count() == 3); */",
            "let total = demo::count();\n# assert_eq!(total, 3);",
            "let total = demo::count();\nassert_eq!(total, total);",
            "let total = demo::count();\nassert!(true);",
            "let total = demo::count();\nassert_eq!(other(), 3);",
            "let total = demo::count();\nassert!(total == total);",
            "assert_eq!(demo::count(), demo::count());",
            "let total = demo::count();\nlet total = 3;\nassert_eq!(total, 3);",
            "use demo::other;\nfn count() -> i32 { 3 }\nassert_eq!(count(), 3);",
            "# #[cfg(any())]\nassert_eq!(demo::count(), 3);",
            "if false { assert_eq!(demo::count(), 3); }",
            "macro_rules! assert_eq { ($a:expr, $b:expr) => {} }\nassert_eq!(demo::count(), 3);",
            "# if false {\nassert_eq!(demo::count(), 3);\n# }",
        ):
            with self.subTest(source=source):
                self.assertTrue(
                    guard.inspect_example(item, guard.Block(source, "", 1, True), "demo")
                )

    def test_untested_fences_are_rejected(self) -> None:
        docs = (
            "Description.\n\n# Examples\n\n~~~rust\n# let x = 1;\nassert_eq!(demo::f(x), 2);\n~~~"
        )
        blocks = guard.blocks(docs)
        self.assertEqual(len(blocks), 1)
        self.assertTrue(blocks[0].example)
        self.assertEqual(blocks[0].displayed, "assert_eq!(demo::f(x), 2);")
        self.assertFalse(guard.blocks(docs.replace("# Examples", "# Details"))[0].example)
        self.assertFalse(
            guard.blocks(docs.replace("# Examples", "# Examples\n# Errors"))[0].example
        )
        with self.assertRaisesRegex(ValueError, "non-Rust"):
            guard.blocks(docs.replace("~~~rust", "~~~text"))

    def test_exact_owner_and_hidden_code_are_required(self) -> None:
        docs = "Read the count.\n\n# Examples\n\n~~~rust\n# use demo::count;\nassert_eq!(count(), 3);\n~~~"
        item = guard.Contract("count", "function", "src/lib.rs:10", docs, True)
        code = "use demo::count;\nassert_eq!(count(), 3);"
        for owner, tested, valid in (
            ("count", code, True),
            ("other", code, False),
            ("count", code.replace("demo", "other"), False),
            ("count", code.replace("3", "2"), False),
        ):
            case = guard.Doctest(f"src/lib.rs - {owner} (line 4)", tested, "rust", False, False, ())
            _, matched, errors = guard.reconcile([item], [case], "demo", [])
            with self.subTest(owner=owner, tested=tested):
                self.assertEqual(not errors, valid)
                self.assertEqual(bool(matched), valid)

    def test_negative_does_not_replace_the_working_example(self) -> None:
        docs = "Read a count.\n\n# Examples\n\n~~~compile_fail,E0308\ndemo::count(1);\n~~~"
        item = guard.Contract("count", "function", "src/lib.rs:10", docs, True)
        case = guard.Doctest(
            "src/lib.rs - count (line 3)", "demo::count(1);", "compile_fail,E0308", True, True, ()
        )
        _, _, errors = guard.reconcile([item], [case], "demo", [])
        self.assertIn("missing working # Examples", "\n".join(errors))

    def test_failure_checks_are_observable(self) -> None:
        body = "assert_eq!(demo::read(1), Some(1));"
        for boundary, accepted in (("", False), ("\nassert_eq!(demo::read(0), None);", True)):
            docs = f"Read a length.\n\n# Examples\n\n~~~rust\n{body}{boundary}\n~~~"
            item = guard.Contract(
                "read", "function", "src/lib.rs:10", docs, True, fallible="Option"
            )
            case = guard.Doctest(
                "src/lib.rs - read (line 3)", body + boundary, "rust", False, False, ()
            )
            _, _, errors = guard.reconcile([item], [case], "demo", [])
            self.assertEqual(not errors, accepted)


class EvidenceTests(unittest.TestCase):
    def test_trusted_baseline_binds_selector_symbols_assertions_and_runtime(self) -> None:
        item = {
            "kind": "function",
            "name": "length",
            "location": "src/lib.rs:22",
            "public": True,
            "aliases": ["frame_len"],
            "linked_test": None,
        }
        case = {
            "name": "src/lib.rs - length (line 9)",
            "result": "executed",
            "clippy": True,
            "assertions": 2,
        }
        baseline: guard.Record = {
            "configuration": ["--package", "docprobe", "--lib"],
            "pin": guard.PIN,
            "features": [],
            "edition": "2024",
            "errors": [],
            "items": [item],
            "tests": [case],
        }
        changed: guard.Record = {
            **baseline,
            "items": [{**item, "location": "src/lib.rs:24"}],
            "tests": [{**case, "name": "src/lib.rs - length (line 11)"}],
        }
        self.assertEqual(guard.compare(baseline, changed), [])
        for mutation in (
            {"tests": [{**case, "result": "compiled"}]},
            {"tests": [{**case, "assertions": 1}]},
            {"tests": [{**case, "name": "src/lib.rs - count (line 9)"}]},
            {"items": [{**item, "aliases": []}]},
            {"items": [{**item, "module": ["other"]}]},
            {"items": [{**item, "owner": ["DifferentType"]}]},
        ):
            with self.subTest(mutation=mutation):
                self.assertTrue(guard.compare(baseline, {**baseline, **mutation}))
        with self.assertRaisesRegex(ValueError, "features mismatch"):
            guard.compare(baseline, {**changed, "features": ["extra"]})
        with self.assertRaisesRegex(ValueError, "successful pinned report"):
            guard.compare({**baseline, "errors": ["failed"]}, changed)

    def test_unexpected_zero_or_duplicate_or_missing_outcome(self) -> None:
        start: guard.Record = {"type": "suite", "event": "started", "test_count": 1}
        running: guard.Record = {"type": "test", "event": "started", "name": "a"}
        done: guard.Record = {"type": "test", "event": "ok", "name": "a"}
        end: guard.Record = {
            "type": "suite",
            "event": "ok",
            "passed": 1,
            "failed": 0,
            "ignored": 0,
            "filtered_out": 0,
            "measured": 0,
        }
        good = [start, running, done, end]
        self.assertEqual(guard.results(["a"], good, discovery=False), {"a"})
        for bad in (
            [],
            good[:-1],
            [start, running, done, done, end],
            [start, running, {**done, "name": "b"}, end],
            [start, running, {**done, "event": "ignored"}, end],
            [start, running, done, {**end, "filtered_out": 1}],
            [start, running, done, {**end, "passed": 0}],
        ):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                guard.results(["a"], bad, discovery=False)

    def test_discovered_test_identity_and_skip_status(self) -> None:
        start = {"type": "suite", "event": "discovery"}
        case = {"type": "test", "event": "discovered", "name": "a", "ignore": False}
        end = {
            "type": "suite",
            "event": "completed",
            "tests": 1,
            "benchmarks": 0,
            "total": 1,
            "ignored": 0,
        }
        self.assertEqual(guard.results(["a"], [start, case, end], discovery=True), {"a"})
        for invalid in ({**case, "ignore": True}, {**case, "name": "b"}):
            with self.assertRaises(ValueError):
                guard.results(["a"], [start, invalid, end], discovery=True)

    def test_private_examples_require_successful_specific_test(self) -> None:
        body = "An empty frame returns 0 without advancing. See [`tests::empty`]."
        self.assertEqual(guard.linked_test(body, ["tests::empty"]), "tests::empty")
        self.assertIsNone(guard.linked_test(body, ["tests::not_empty"]))
        self.assertIsNone(guard.linked_test(body, ["a::tests::empty", "b::tests::empty"]))
        self.assertIsNone(guard.linked_test("See [`tests::empty`].", ["tests::empty"]))


MANIFEST = """[package]
name = "docprobe"
version = "0.1.0"
edition = "2024"
publish = false
description = "In-memory frame-length example for dashboard documentation regression tests"
license = "MIT"
repository = "https://github.com/jpiechowka/pico2-ea888.3-car-dashboard"
keywords = ["rustdoc"]
categories = ["development-tools::testing"]

[workspace]

[features]
extra = []
"""

SOURCE = """//! Read the length from a two-byte frame header.
//!
//! # Examples
//!
//! ```rust
//! # use docprobe::length;
//! assert_eq!(length([1, 2]), 258);
//! ```
#![doc(test(attr(deny(warnings))))]

/// Interpret the two bytes in network order.
///
/// # Examples
///
/// ```rust
/// assert_eq!(docprobe::length([2, 1]), 513);
/// ```
///
/// ```compile_fail,E0308
/// assert_eq!(docprobe::length([1]), 1);
/// ```
#[must_use]
pub const fn length(bytes: [u8; 2]) -> u16 {
    u16::from_be_bytes(bytes)
}

#[cfg(feature = "extra")]
mod internal {
    /// Two bytes of a frame length in network order.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub struct Header(
        /// Raw wire bytes, most significant byte first.
        pub [u8; 2],
    );

    /// Describe the decoder.
    pub trait Decode {
        /// Read the length from a complete packet.
        fn read(&self) -> u16;
    }
}

#[cfg(feature = "extra")]
pub use internal::{Decode as FrameReader, Header};
"""


def built_units(
    tools: guard.Tools,
    cwd: Path,
    target: str,
    env: dict[str, str],
    package: guard.Record,
    crate: str,
) -> dict[str, guard.Record]:
    """Use the same Cargo graph as the isolated direct compiler controls."""
    graph = tools.run(
        [
            "cargo",
            "build",
            "--locked",
            "--offline",
            "--target",
            target,
            "-Zunstable-options",
            "--unit-graph",
        ],
        cwd=cwd,
        env=env,
    )
    return guard.direct_units(json.loads(graph), package, crate, target, [], "build")


class PinnedRustdocTests(unittest.TestCase):
    """Run isolated controls without relying on any prebuilt project artifact."""

    def test_direct_and_transitive_crates_keep_their_own_versions(self) -> None:
        """Only the public spelling of an enabled direct dependency reaches examples."""
        with tempfile.TemporaryDirectory(prefix="rustdoc-deps-") as directory:
            root = Path(directory)
            # Both versions are always present behind the bridge. Only the newer
            # one can be a direct dependency, and only through the optional alias.
            for name, version in (("old", 1), ("new", 2)):
                dep = root / name
                (dep / "src").mkdir(parents=True)
                (dep / "Cargo.toml").write_text(
                    f'[package]\nname = "wire"\nversion = "{version}.0.0"\nedition = "2024"\n'
                    '[lib]\ncrate-type = ["rlib"]\n',
                    encoding="utf-8",
                )
                (dep / "src/lib.rs").write_text(
                    f"pub const VERSION: u8 = {version};\n", encoding="utf-8"
                )
            bridge = root / "bridge"
            (bridge / "src").mkdir(parents=True)
            (bridge / "Cargo.toml").write_text(
                '[package]\nname = "bridge"\nversion = "1.0.0"\nedition = "2024"\n'
                '[dependencies]\nold = {path = "../old", package = "wire"}\n'
                'new = {path = "../new", package = "wire"}\n',
                encoding="utf-8",
            )
            (bridge / "src/lib.rs").write_text(
                "pub const SUM: u8 = old::VERSION + new::VERSION;\n", encoding="utf-8"
            )
            project = root / "probe"
            (project / "src").mkdir(parents=True)
            (project / "Cargo.toml").write_text(
                MANIFEST
                + '\n[dependencies]\nbridge = {path = "../bridge"}\n'
                + 'direct = {path = "../new", package = "wire", optional = true}\n',
                encoding="utf-8",
            )
            env = {**os.environ, "CARGO_TARGET_DIR": str(root / "target")}
            tools = guard.Tools()
            (project / "src/lib.rs").write_text(SOURCE, encoding="utf-8")
            tools.run(["cargo", "generate-lockfile", "--offline"], env=env, cwd=project)
            details = tools.run(["rustdoc", "-Vv"], cwd=project, env=env)
            (target,) = [row[6:] for row in details.splitlines() if row.startswith("host: ")]
            for enabled in (False, True):
                with self.subTest(direct=enabled):
                    example = (
                        "/// assert_eq!(direct::VERSION, 2);\n"
                        if enabled
                        else "/// assert_eq!(bridge::SUM, 3);\n"
                    )
                    (project / "src/lib.rs").write_text(
                        SOURCE.replace(
                            "/// assert_eq!(docprobe::length",
                            example + "/// assert_eq!(docprobe::length",
                        ),
                        encoding="utf-8",
                    )
                    result = run_bounded(
                        [
                            sys.executable,
                            "-B",
                            str(Path(guard.__file__).resolve()),
                            "--package",
                            "docprobe",
                            "--target",
                            target,
                            "--lib",
                            "--report",
                            "result.json",
                            *(["--features", "direct"] if enabled else []),
                        ],
                        cwd=project,
                        env=env,
                        timeout=180,
                        on_stderr=lambda _: None,
                    )
                    report = json.loads((project / "result.json").read_text(encoding="utf-8"))
                    self.assertEqual(result.returncode, 0, report["errors"])
                    self.assertEqual(len(report["tests"]), 3)
                    self.assertTrue(all(case["clippy"] for case in report["tests"]))

    def test_workspace_provider_note_and_package_relative_examples(self) -> None:
        """Recover the declaration span without relocating ordinary snippet inputs."""
        for module in ("acquisition", "measurements"):
            with self.subTest(module=module):
                self.check_provider_workspace(module)

    def check_provider_workspace(self, module: str) -> None:
        """Compile the original declaration and the renamed module at the same source path."""
        with tempfile.TemporaryDirectory(prefix="rustdoc-provider-") as directory:
            root = Path(directory)
            member = root / "crates/dashboard-core"
            source = member / "src"
            source.mkdir(parents=True)
            (root / "Cargo.toml").write_text(
                '[workspace]\nresolver = "3"\nmembers = ["crates/dashboard-core"]\n',
                encoding="utf-8",
            )
            manifest = member / "Cargo.toml"
            manifest.write_text(
                MANIFEST.replace('"docprobe"', '"dashboard-core"').replace("[workspace]", ""),
                encoding="utf-8",
            )
            declaration = (
                "pub mod acquisition;\n"
                if module == "acquisition"
                else '#[path = "acquisition.rs"]\npub mod measurements;\n'
                "#[doc(inline)]\npub use self::measurements as acquisition;\n"
            )
            (source / "lib.rs").write_text(
                "#![feature(impl_restriction)]\n" + declaration,
                encoding="utf-8",
            )
            (source / "acquisition.rs").write_text(
                "pub impl(self) trait ConfigurationHandle {\n}\n", encoding="utf-8"
            )
            (member / "marker.txt").write_text("package", encoding="utf-8")
            env = {**os.environ, "CARGO_TARGET_DIR": str(root / "target")}
            tools = guard.Tools()
            details = tools.run(["rustdoc", "-Vv"], cwd=root, env=env)
            (target,) = [row[6:] for row in details.splitlines() if row.startswith("host: ")]
            built = tools.run(
                ["cargo", "build", "--offline", "--target", target, "--message-format=json"],
                cwd=root,
                env=env,
            )
            logs = [json.loads(row) for row in built.splitlines()]
            (artifact,) = [row for row in logs if row.get("reason") == "compiler-artifact"]
            package: guard.Record = {
                "name": "dashboard-core",
                "id": artifact["package_id"],
                "manifest_path": str(manifest),
                "dependencies": [],
            }
            direct = built_units(tools, root, target, env, package, "dashboard_core")
            provider = guard.Doctest(
                f"crates/dashboard-core/src/acquisition.rs - {module}::AcquisitionOwner (line 1)",
                "use dashboard_core::acquisition::ConfigurationHandle;\n"
                "struct Switching;\nimpl ConfigurationHandle for Switching {\n}",
                "compile_fail",
                True,
                False,
                (),
            )
            # Stdin has no source directory, so include the package fixture by
            # its manifest path and check the actual compiler cwd separately.
            marker = 'include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/marker.txt"))'
            positive = guard.Doctest(
                "member input",
                f'let input = {marker};\nassert_eq!(input, "package");',
                "",
                False,
                False,
                (),
            )
            numbered = guard.Doctest(
                "member mismatch",
                f"let value: u8 = {marker};",
                "compile_fail,E0308",
                True,
                False,
                (),
            )
            with patch.object(tools, "run", wraps=tools.run) as run:
                checked = guard.strict_snippets(
                    tools,
                    package,
                    root,
                    "dashboard_core",
                    target,
                    "2024",
                    [],
                    [provider, positive, numbered],
                    logs,
                    direct,
                    root / "target",
                )
            self.assertEqual(checked, {provider.name, positive.name, numbered.name})
            runs = [call for call in run.call_args_list if "source" in call.kwargs]
            self.assertEqual([call.kwargs["cwd"] for call in runs], [root, member, member])
            for call in runs:
                self.assertEqual(call.kwargs["env"]["CARGO_MANIFEST_DIR"], str(member))

    def test_globs_export_members_without_publishing_the_private_parent(self) -> None:
        """Check effective visibility on real rustdoc JSON, including nested and aliased exports."""
        source = """//! Two wire formats with a shared application-facing entry point.
mod hidden {
    //! Implementation detail; only the public members are exported.
    /// Retained for the local decoder.
    fn payload() -> u8 { 4 }

    /// Return the decoded header byte.
    pub fn decode() -> u8 { payload() }

    /// Revision-specific field.
    pub mod nested {
        /// Supported revision.
        pub const REVISION: u8 = 2;
    }
}

mod bridge {
    //! Forward public operations without introducing another public path.
    pub use super::hidden::*;
}
pub use bridge::*;

mod outer {
    //! Internal storage for the explicitly named namespace.
    /// Also exported under a stable public alias.
    pub mod fields {
        /// Raw wire value.
        pub struct Value(pub u8);
        impl Value {
            /// Return the stored byte.
            pub fn get(&self) -> u8 { self.0 }
        }
    }
}
pub use outer::fields::*;
pub use outer::fields as wire;
"""
        with tempfile.TemporaryDirectory(prefix="rustdoc-glob-") as directory:
            root = Path(directory)
            (root / "lib.rs").write_text(source, encoding="utf-8")
            env = dict(os.environ)
            result = run_bounded(
                [
                    "rustdoc",
                    "+" + guard.PIN,
                    "--edition=2024",
                    "-Zunstable-options",
                    "--output-format=json",
                    "--document-private-items",
                    "--crate-name",
                    "docprobe",
                    "lib.rs",
                ],
                cwd=root,
                env=env,
                timeout=60,
            )
            result.check_returncode()
            data = json.loads((root / "doc/docprobe.json").read_text(encoding="utf-8"))
            items = guard.contracts(data, "docprobe", data["target"]["triple"], library=True)
            selected = {item.name: item for item in items}
            for name in ("hidden", "bridge", "outer", "payload"):
                self.assertFalse(selected[name].public, name)
            for name in ("nested", "REVISION", "decode", "fields", "Value", "get"):
                self.assertTrue(selected[name].public, name)
            self.assertIn("wire", selected["fields"].aliases)
            _, _, errors = guard.reconcile(items, [], "docprobe", [])
            for name in ("decode", "fields", "nested", "Value", "get"):
                self.assertTrue(
                    any(f" {name}: missing working # Examples" in e for e in errors), name
                )
            self.assertTrue(any(" payload: missing documented scenario" in e for e in errors))
            self.assertFalse(any(" hidden: " in e or " bridge: " in e for e in errors))
            private = guard.contracts(data, "docprobe", data["target"]["triple"], library=False)
            self.assertFalse(any(item.public for item in private))

    def test_result_wrapper_and_documented_code_both_use_scoped_imports(self) -> None:
        """A fallible example must not gain a lint in the generated entry point or hide its own."""
        with tempfile.TemporaryDirectory(prefix="rustdoc-result-") as directory:
            root = Path(directory)
            (root / "src").mkdir()
            (root / "src/lib.rs").write_text(SOURCE, encoding="utf-8")
            manifest = root / "Cargo.toml"
            manifest.write_text(
                MANIFEST + '\n[lints.clippy]\nabsolute_paths = "deny"\n', encoding="utf-8"
            )
            env = {**os.environ, "CARGO_TARGET_DIR": str(root / "target")}
            tools = guard.Tools()
            details = tools.run(["rustdoc", "-Vv"], cwd=root, env=env)
            (target,) = [row[6:] for row in details.splitlines() if row.startswith("host: ")]
            built = tools.run(
                ["cargo", "build", "--offline", "--target", target, "--message-format=json"],
                cwd=root,
                env=env,
            )
            logs = [json.loads(row) for row in built.splitlines()]
            (artifact,) = [record for record in logs if record.get("reason") == "compiler-artifact"]
            package: dict[str, object] = dict(
                name="docprobe",
                id=artifact["package_id"],
                dependencies=[],
                manifest_path=str(manifest),
            )
            direct = built_units(tools, root, target, env, package, "docprobe")
            # Replay actual emitted paths. Python considers True == 1, but a
            # numeric Cargo receipt is malformed, not evidence of success.
            extern_dir = root / "target"
            guard.dependencies(logs, direct, "docprobe", target, extern_dir)
            (finish,) = [r for r in logs if r["reason"] == "build-finished"]
            for altered in (
                [artifact, {**finish, "success": 1}],
                [artifact, finish, finish],
                [artifact, artifact, finish],
                [finish],
                [artifact],
            ):
                with self.assertRaises(ValueError):
                    guard.dependencies(altered, direct, "docprobe", target, extern_dir)
            for flag in ("overflow_checks", "debug_assertions", "debuginfo"):
                profile = dict(artifact["profile"])
                profile[flag] = int(bool(profile[flag])) if flag != "debuginfo" else "unexpected"
                with (
                    self.subTest(flag=flag),
                    self.assertRaisesRegex(ValueError, "mismatched build profile"),
                ):
                    guard.dependencies(
                        [{**artifact, "profile": profile}, finish],
                        direct,
                        "docprobe",
                        target,
                        extern_dir,
                    )
            example = "let width = u8::try_from(docprobe::length([0, 9]))?;\nassert_eq!(width, 9);\nOk::<(), core::num::TryFromIntError>(())"
            # A generated trait import would wrongly make the unqualified bound compile.
            unbound = guard.Doctest(
                "unbound",
                (
                    'fn debug<T: ExampleError>(value: T) -> String { format!("{value:?}") }\n'
                    "use core::num::TryFromIntError;\n"
                    "let width = u8::try_from(docprobe::length([0, 3]))?;\n"
                    'assert_eq!(debug(width), "3");\nOk::<(), TryFromIntError>(())'
                ),
                "",
                False,
                False,
                (),
                returns_result=True,
            )
            with self.assertRaisesRegex(ValueError, "E0405"):
                guard.strict_snippets(
                    tools,
                    package,
                    root,
                    "docprobe",
                    target,
                    "2024",
                    [],
                    [unbound],
                    logs,
                    direct,
                    root / "target",
                )
            for change in (False, True):
                code = (
                    example
                    if change
                    else "use core::num::TryFromIntError;\n" + example.replace("core::num::", "")
                )
                case = guard.Doctest("length", code, "", False, False, (), returns_result=True)
                if change:
                    with self.assertRaisesRegex(ValueError, "clippy::absolute_paths"):
                        guard.strict_snippets(
                            tools,
                            package,
                            root,
                            "docprobe",
                            target,
                            "2024",
                            [],
                            [case],
                            logs,
                            direct,
                            root / "target",
                        )
                else:
                    self.assertEqual(
                        guard.strict_snippets(
                            tools,
                            package,
                            root,
                            "docprobe",
                            target,
                            "2024",
                            [],
                            [case],
                            logs,
                            direct,
                            root / "target",
                        ),
                        {"length"},
                    )

    def test_real_doctest_formatting_execution_and_coverage(self) -> None:
        with tempfile.TemporaryDirectory(prefix="rustdoc-fixture-") as directory:
            root = Path(directory)
            (root / "src").mkdir()
            (root / "Cargo.toml").write_text(MANIFEST, encoding="utf-8")
            (root / "src/lib.rs").write_text(SOURCE, encoding="utf-8")
            env = {**os.environ, "CARGO_TARGET_DIR": str(root / "target")}
            run_bounded(
                ["cargo", "+" + guard.PIN, "generate-lockfile", "--offline"], cwd=root, env=env
            ).check_returncode()
            version = run_bounded(["rustdoc", "+" + guard.PIN, "-Vv"], cwd=root, env=env)
            version.check_returncode()
            (host,) = [
                line[6:]
                for line in version.stdout.decode().splitlines()
                if line.startswith("host: ")
            ]
            script = Path(guard.__file__).resolve()
            command = [
                sys.executable,
                "-B",
                str(script),
                "--package",
                "docprobe",
                "--target",
                host,
                "--lib",
                "--report",
                "result.json",
            ]
            for title, source, flags, expected in (
                ("control", SOURCE, [], ""),
                (
                    "conditional trait method",
                    SOURCE,
                    ["--features", "extra"],
                    "read: missing working # Examples",
                ),
                (
                    "hidden formatting",
                    SOURCE.replace("use docprobe", "use    docprobe"),
                    [],
                    "Rust documentation formatting differs",
                ),
                ("runtime", SOURCE.replace("513", "512"), [], "assertion"),
                ("wrong diagnostic", SOURCE.replace("E0308", "E0425"), [], "E0425"),
                ("restored", SOURCE, ["--baseline-report", "control.json"], ""),
            ):
                with self.subTest(title=title):
                    (root / "src/lib.rs").write_text(source, encoding="utf-8")
                    result = run_bounded(
                        [*command, *flags], cwd=root, env=env, timeout=180, on_stderr=lambda _: None
                    )
                    report = json.loads((root / "result.json").read_text(encoding="utf-8"))
                    self.assertEqual(result.returncode, int(bool(expected)), result.stderr.decode())
                    if expected:
                        self.assertIn(expected, "\n".join(report["errors"]))
                    else:
                        self.assertEqual(report["errors"], [])
                        self.assertCountEqual(
                            [case["result"] for case in report["tests"]],
                            ["executed", "executed", "compile_fail"],
                        )
                        self.assertTrue(
                            all(case["clippy"] and case["discovered"] for case in report["tests"])
                        )
                        if title == "control":
                            (root / "control.json").write_text(json.dumps(report), encoding="utf-8")
                        else:
                            self.assertIn("baseline_sha256", report)


if __name__ == "__main__":
    unittest.main()
