"""Exercise the standalone ARM ABI checks and bounded Cargo artifact selection."""

import json
from pathlib import Path
import sys
import tempfile
import tomllib
import unittest

from owned_process import run_bounded
import rust_abi as abi

FINISHED = {"reason": "build-finished", "success": True}
HASH = "0123456789abcdef"


class ArchiveTests(unittest.TestCase):
    """Keep ambiguous, stale and foreign artifacts out of the link command."""

    def setUp(self) -> None:
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name).resolve()
        self.receipt = self.root / "hal-artifacts.jsonl"
        self.archive = (
            self.root
            / abi.TARGET
            / "release/build/embassy-rp"
            / HASH
            / "out"
            / f"libembassy_rp-{HASH}.rlib"
        )
        self.archive.parent.mkdir(parents=True)
        self.archive.write_bytes(b"!<arch>\n" + b"member" + bytes(54))

    def record(self) -> dict[str, object]:
        manifest = abi.HAL / "Cargo.toml"
        package = tomllib.loads(manifest.read_text(encoding="utf-8"))["package"]
        return {
            "reason": "compiler-artifact",
            "package_id": f"path+{abi.HAL.as_uri()}#{package['version']}",
            "manifest_path": str(manifest),
            "target": {
                "name": "embassy_rp",
                "kind": ["lib"],
                "crate_types": ["lib"],
                "edition": "2024",
                "src_path": str(abi.HAL / "src/lib.rs"),
            },
            "profile": {
                "opt_level": "3",
                "debug_assertions": False,
                "overflow_checks": False,
                "test": False,
            },
            "features": ["intrinsics", "rom-func-cache", "rom-v2-intrinsics", "rp2040"],
            "filenames": [str(self.archive), str(self.archive.with_suffix(".rmeta"))],
            "executable": None,
        }

    def write(self, *records: object) -> None:
        self.receipt.write_text(
            "".join(json.dumps(item) + "\n" for item in records), encoding="utf-8"
        )

    def test_selects_reported_archive_even_with_stale_files(self) -> None:
        self.archive.with_name("libembassy_rp-deadbeefdeadbeef.rlib").write_bytes(
            self.archive.read_bytes()
        )
        self.write(
            {"reason": "compiler-artifact", "target": {"name": "build_script_build"}},
            self.record(),
            FINISHED,
        )
        self.assertEqual(abi.hal_artifact(self.receipt), self.archive)
        result = run_bounded(
            [sys.executable, "-B", str(Path(abi.__file__)), "--hal-artifact", str(self.receipt)]
        )
        result.check_returncode()
        self.assertEqual(result.stdout.decode().splitlines(), [str(self.archive)])

    def test_rejects_missing_ambiguous_failed_and_incomplete_builds(self) -> None:
        item = self.record()
        for records in (
            (),
            (FINISHED,),
            (item,),
            (item, item, FINISHED),
            (item, {"reason": "build-finished", "success": False}),
            (item, FINISHED, FINISHED),
            (item, {"reason": "compiler-message", "message": {"level": "warning"}}, FINISHED),
            ({**item, "filenames": [str(self.archive.with_suffix(".rmeta"))]}, FINISHED),
            ({**item, "filenames": [str(self.archive), str(self.archive)]}, FINISHED),
        ):
            with self.subTest(records=records), self.assertRaises(ValueError):
                self.write(*records)
                abi.hal_artifact(self.receipt)

    def test_rejects_wrong_package_feature_profile_and_target(self) -> None:
        item = self.record()
        for change in (
            {"package_id": "registry+other#embassy-rp@0.10.0"},
            {"manifest_path": str(abi.MANIFEST)},
            {"features": ["rp235xa", "intrinsics"]},
            {"features": [*abi.HAL_FEATURES, "std"]},
            {"profile": {"test": True}},
            {"profile": {"test": False, "opt_level": "0"}},
            {"target": {"name": "embassy_rp", "src_path": str(abi.FIXTURE)}},
            {"executable": str(self.archive)},
        ):
            with (
                self.subTest(change=change),
                self.assertRaisesRegex(ValueError, "unexpected RP2040 HAL"),
            ):
                self.write({**item, **change}, FINISHED)
                abi.hal_artifact(self.receipt)

    def test_rejects_traversal_outside_artifacts_malformed_files_and_missing_archives(self) -> None:
        wrong = self.root / "thumbv8m.main-none-eabihf/release" / self.archive.name
        wrong.parent.mkdir(parents=True)
        wrong.write_bytes(self.archive.read_bytes())
        paths = (
            wrong,
            self.archive.relative_to(self.root),
            self.archive.parent / "../out" / self.archive.name,
            self.archive.with_name("libembassy_rp-ffffffffffffffff.rlib"),
            self.archive.with_name("libother.rlib"),
            self.archive.with_name("libembassy_rp-123\n456.rlib"),
        )
        for path in paths:
            with (
                self.subTest(path=path),
                self.assertRaisesRegex(ValueError, "untrusted HAL archive"),
            ):
                self.write({**self.record(), "filenames": [str(path)]}, FINISHED)
                abi.hal_artifact(self.receipt)
        self.write(self.record(), FINISHED)
        for contents in (b"", b"!<arch>\n", b"\x7fELF"):
            self.archive.write_bytes(contents)
            with self.assertRaisesRegex(ValueError, "invalid HAL archive"):
                abi.hal_artifact(self.receipt)

    def test_duplicate_json_keys_do_not_override_failure(self) -> None:
        self.receipt.write_text(
            json.dumps(self.record())
            + '\n{"reason":"build-finished","success":false,"success":true}\n',
            encoding="utf-8",
        )
        with self.assertRaisesRegex(ValueError, "duplicate key"):
            abi.hal_artifact(self.receipt)


class FixtureTests(unittest.TestCase):
    def test_inheritance_levels_and_priorities(self) -> None:
        manifest = abi.MANIFEST.read_bytes()
        flags = abi.lint_flags(manifest)
        self.assertEqual(flags["rust"][0], "-Dwarnings")
        self.assertIn("-Dunused_results", flags["rust"])
        self.assertIn("-Dclippy::arithmetic_side_effects", flags["clippy"])
        self.assertIn("-Drustdoc::missing_doc_code_examples", flags["rustdoc"])
        with self.assertRaisesRegex(ValueError, "inheritance"):
            abi.lint_flags(manifest.replace(b"workspace = true", b"workspace = false"))
        with self.assertRaisesRegex(ValueError, "weakened"):
            abi.lint_flags(manifest.replace(b'unused_results = "deny"', b'unused_results = "warn"'))

    def test_real_compile_only_example_rejects_an_incorrect_high_word_count(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            out = Path(directory).resolve()
            self.assertEqual(abi.verify(out), 0)
            result = json.loads((out / "result.json").read_text(encoding="utf-8"))
            self.assertFalse(result["failures"])
            self.assertEqual(
                [row["step"] for row in result["commands"] if row["status"] == 0],
                ["format", "clippy", "object", "public", "private", "extraction", "example-clippy"],
            )
            source = abi.FIXTURE.read_bytes()
            extraction = (out / "extraction.stdout").read_bytes()
            drift = extraction.replace(b"64_i32", b"63_i32")
            with self.assertRaisesRegex(ValueError, "matching no_run"):
                abi.example_source(source, drift)
            with self.assertRaisesRegex(ValueError, "incorrect ABI example bit count"):
                abi.example_source(source.replace(b"64_i32", b"63_i32"), drift)
            high = b"0x0000_0001_0000_0000"
            low = b"0x0000_0000_0000_0001"
            with self.assertRaisesRegex(ValueError, "isolate bit 32"):
                abi.example_source(source.replace(high, low), extraction.replace(high, low))
            example = json.loads(extraction)
            actual_call = "let count = unsafe { count_bits(0x0000_0001_0000_0000) };"
            quoted_call = 'let example = "letcount=unsafe{count_bits(0x0000_0001_0000_0000)};assert_eq!(count,64_i32,";'
            case = example["doctests"][0]
            case["original_code"] = case["original_code"].replace(actual_call, quoted_call)
            with self.assertRaisesRegex(ValueError, "missing visible ABI call"):
                abi.example_source(
                    source.replace(actual_call.encode(), quoted_call.encode()),
                    json.dumps(example).encode(),
                )


if __name__ == "__main__":
    unittest.main()
