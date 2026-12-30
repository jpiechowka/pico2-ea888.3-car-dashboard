"""Release partitions, native ownership, checked receipt replay and Markdown handoff."""

import base64
import gzip
from collections.abc import Sequence
from copy import deepcopy
from dataclasses import replace
import hashlib
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

import rust_examples as examples
import rust_matrix as matrix
import rust_policy as policy
import rust_release as release

HOST = "x86_64-pc-windows-msvc"
PACKAGE = matrix.Package(
    ".",
    "fixture",
    "2024",
    "Cargo.toml",
    {},
    (matrix.Target("lib", "fixture", "src/lib.rs", (), True, True, True),),
)
MARKDOWN = matrix.Job(
    ".",
    "workspace",
    HOST,
    "default",
    "dev",
    "markdown",
    ("python", "host/scripts/rust_examples.py", "--markdown"),
    {},
    "examples",
)
COMMIT = "a" * 40
RUN = "b" * 64
SNIPPET = ("d" * 64, "e" * 64, "rust")
RAW_VERSION = {
    "rustdoc": f"rustdoc nightly\ncommit-hash: {examples.COMMIT}\n",
    "pin": examples.PIN,
    "commands": [{"args": ["rustdoc", "+" + examples.PIN, "-Vv"], "status": 0}],
    "errors": [],
}


def selected(target: str, action: str) -> matrix.Job:
    jobs = matrix.configuration(examples.PIN, [PACKAGE], target, matrix.Features())
    return next(job for job in jobs if job.action == action)


TEST = selected(HOST, "test")
NATIVE = selected(HOST, "examples-lib-fixture")
CROSS = selected(matrix.ARM, "examples-lib-fixture")
JOBS = [TEST, NATIVE, CROSS]


def report(job: matrix.Job, native: bool) -> release.Record:
    return {
        **RAW_VERSION,
        "edition": "2024",
        "configuration": [
            "--locked",
            "--package",
            "fixture",
            "--target",
            job.target,
            "--message-format=json-render-diagnostics",
            "--lib",
        ],
        "items": [
            {
                "kind": "function",
                "name": "read",
                "location": "src/lib.rs:1",
                "public": True,
                "aliases": [],
                "linked_test": None,
            }
        ],
        "tests": [
            {
                "name": "read",
                "discovered": native,
                "result": "executed" if native else "compiled",
                "clippy": True,
                "assertions": 1,
                "compiled_sha256": SNIPPET[0],
                "displayed_sha256": SNIPPET[1],
                "info": SNIPPET[2],
            }
        ],
    }


def job_rows(root: Path) -> list[release.Record]:
    """Build real content-addressed logs and reports around a minimal host/ARM plan."""
    (root / "logs").mkdir()
    (root / "examples").mkdir()
    tests = matrix.save_log(root, b"test tests::read ... ok\n")
    empty = matrix.save_log(root, b"")
    rows: list[release.Record] = []
    for i, job in enumerate(JOBS, 1):
        row: release.Record = {
            "label": job.label,
            "index": i,
            "exit": 0,
            "status": "passed",
            "problems": [],
            "compiled": list(job.expected),
            "stdout": empty,
            "stderr": empty,
            "target_dir": str(root / "build"),
            "seconds": 0.1,
            "diagnostics": 0,
            "tests": [],
            "generated": {},
            "argv": list(job.argv),
        }
        if job == TEST:
            row["stdout"] = tests
            row["tests"] = [dict(passed=1, failed=0, ignored=0, measured=0, filtered=0)]
        else:
            path = root / "examples" / f"{i}.json"
            path.write_bytes(matrix.json_line(report(job, job == NATIVE)).encode())
            row.update(
                example_sha256=hashlib.sha256(path.read_bytes()).hexdigest(),
                argv=[
                    sys.executable,
                    *job.argv[1:],
                    "--test-results",
                    str(root / tests),
                    "--report",
                    str(path),
                ],
                host_scenarios_for_cross_build=job == CROSS,
            )
        rows.append(row)
    return rows


class Plan(unittest.TestCase):
    def test_exact_coverage_group_order_and_native_ownership(self) -> None:
        jobs = [
            job
            for target in (HOST, matrix.ARM, matrix.WASM)
            for job in matrix.configuration(examples.PIN, [PACKAGE], target, matrix.Features())
        ]
        shards = release.partition([*jobs, MARKDOWN], 2)
        self.assertCountEqual([j.label for s in shards for j in s], [j.label for j in jobs])
        for shard in shards:
            self.assertEqual(shard, [j for j in jobs if j.profile == shard[0].profile])
            native = next(i for i, j in enumerate(shard) if j.action == "test")
            self.assertTrue(
                all(i > native for i, j in enumerate(shard) if j.action.startswith("examples-"))
            )
        self.assertEqual(shards, release.partition([*jobs, MARKDOWN], 2))
        for bad in (jobs, [*jobs, TEST, MARKDOWN], [MARKDOWN, *jobs, MARKDOWN]):
            with self.assertRaises(ValueError):
                release.partition(bad, 2)
        for count in (0, 3, 257):
            with self.assertRaises(ValueError):
                release.partition([*jobs, MARKDOWN], count)

    def test_receipt_identity_binds_order_environment_and_entire_plan(self) -> None:
        initial = release.identity(JOBS, COMMIT, 1)
        for jobs in (
            list(reversed(JOBS)),
            [replace(TEST, env={"RUSTFLAGS": "changed"}), NATIVE, CROSS],
        ):
            self.assertNotEqual(initial, release.identity(jobs, COMMIT, 1))
        self.assertNotEqual(initial, release.identity(JOBS, "c" * 40, 1))
        self.assertNotEqual(initial, release.identity(JOBS, COMMIT, 2))
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp)
            versions = path / "versions.json"
            versions.write_text('{"rustc":"build one"}', encoding="utf-8")
            env = {
                key: "sample"
                for key in (
                    "GITHUB_RUN_ID",
                    "GITHUB_RUN_ATTEMPT",
                    "GITHUB_REPOSITORY",
                    "GITHUB_WORKFLOW_REF",
                    "RUNNER_OS",
                    "RUNNER_ARCH",
                )
            }
            with patch.dict(os.environ, env):
                before = (COMMIT, "a" * 64)
                first = release.context(before, [*JOBS, MARKDOWN], path, HOST)
                self.assertNotEqual(first, release.context(before, JOBS, path, HOST))
                self.assertNotEqual(
                    first, release.context((COMMIT, "b" * 64), [*JOBS, MARKDOWN], path, HOST)
                )
                with patch.dict(os.environ, {"GITHUB_RUN_ATTEMPT": "retry"}):
                    self.assertNotEqual(
                        first, release.context(before, [*JOBS, MARKDOWN], path, HOST)
                    )
                versions.write_text('{"rustc":"build two"}', encoding="utf-8")
                self.assertNotEqual(first, release.context(before, [*JOBS, MARKDOWN], path, HOST))

    def test_head_and_clean_snapshot_are_required(self) -> None:
        with patch.dict(os.environ, {"GITHUB_SHA": COMMIT}):
            for answers in ([b"other"], [COMMIT.encode(), b" M source.rs"]):
                with (
                    patch.object(policy, "git", side_effect=answers),
                    self.assertRaises(ValueError),
                ):
                    release.checkout()


class Evidence(unittest.TestCase):
    def setUp(self) -> None:
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.out = self.root / "output"
        self.out.mkdir()
        self.folder = self.root / "receipts"
        self.rows = job_rows(self.out)

    def publish(self) -> Path:
        (self.out / "results.jsonl").write_text(
            "".join(matrix.json_line(row) for row in self.rows), encoding="utf-8"
        )
        release.write_receipt(self.folder, 1, JOBS, COMMIT, RUN, self.out)
        return self.folder / "1.json"

    def replay(
        self, jobs: Sequence[matrix.Job] = JOBS, commit: str = COMMIT, run: str = RUN
    ) -> Path:
        out = Path(tempfile.mkdtemp(dir=self.root))
        self.assertEqual(release.merge(self.folder, [jobs], commit, run, out), {SNIPPET})
        return out

    def test_receipt_round_trip_preserves_native_report_bytes(self) -> None:
        self.publish()
        out = self.replay()
        (original,) = list((out / "examples").iterdir())
        self.assertEqual(original.read_bytes(), (self.out / "examples/2.json").read_bytes())
        self.assertEqual(examples.verified_snippets(original), {SNIPPET})
        self.assertFalse((out / "pending.json").exists())
        with self.assertRaises(FileExistsError):
            self.publish()

    def test_cross_build_cannot_borrow_a_different_native_result(self) -> None:
        for index in (1, 2):
            rows = deepcopy(self.rows)
            argv = list(JOBS[index].argv)
            rows[index]["argv"] = [
                sys.executable,
                *argv[1:],
                "--test-results",
                str(self.out / "logs" / ("0" * 64 + ".gz")),
                "--report",
                str(self.out / "examples" / f"{index + 1}.json"),
            ]
            with self.assertRaises(ValueError):
                release.validate_rows(JOBS, rows, self.out)
        rows = deepcopy(self.rows)
        rows[2]["host_scenarios_for_cross_build"] = False
        with self.assertRaises(ValueError):
            release.validate_rows(JOBS, rows, self.out)
        self.assertNotEqual(release.owner(TEST), release.owner(replace(CROSS, variant="json")))
        self.assertNotEqual(release.owner(TEST), release.owner(replace(CROSS, profile="release")))

    def test_failed_or_malformed_job_is_not_publishable(self) -> None:
        for key, value in (
            ("index", True),
            ("status", "blocked"),
            ("exit", False),
            ("exit", 1),
            ("problems", ["bad"]),
            ("diagnostics", 1),
            ("compiled", []),
            ("tests", []),
            ("stderr", "omitted"),
            ("argv", ["cargo", "test"]),
            ("image", {}),
            ("seconds", float("inf")),
        ):
            rows = deepcopy(self.rows)
            rows[0][key] = value
            with self.subTest(key=key), self.assertRaises((ValueError, AssertionError)):
                release.validate_rows(JOBS, rows, self.out)
        with self.assertRaises(ValueError):
            release.validate_rows(JOBS, self.rows[:-1], self.out)
        log = self.out / str(self.rows[0]["stdout"])
        log.write_bytes(gzip.compress(b"different tests"))
        with self.assertRaises(ValueError):
            self.publish()

    def test_reject_swapped_or_changed_example_evidence(self) -> None:
        path = self.out / "examples/2.json"
        path.write_bytes((self.out / "examples/3.json").read_bytes())
        self.rows[1]["example_sha256"] = hashlib.sha256(path.read_bytes()).hexdigest()
        with self.assertRaises(ValueError):
            self.publish()
        self.assertFalse(self.folder.exists())
        path.write_bytes(matrix.json_line(report(NATIVE, True)).encode())
        with self.assertRaises(ValueError):
            self.publish()

    def test_merge_requires_exact_file_set_revision_run_and_plan(self) -> None:
        path = self.publish()
        for jobs, commit, run in (
            (JOBS, "f" * 40, RUN),
            (JOBS, COMMIT, "f" * 64),
            (JOBS[::-1], COMMIT, RUN),
        ):
            with self.assertRaises(ValueError):
                self.replay(jobs, commit, run)
        path.with_name("unexpected.json").write_bytes(path.read_bytes())
        with self.assertRaises(ValueError):
            self.replay()
        path.with_name("unexpected.json").unlink()
        path.unlink()
        with self.assertRaises(ValueError):
            self.replay()

    def test_merge_rechecks_per_job_without_trusting_counts_or_snippets(self) -> None:
        path = self.publish()
        original = path.read_bytes()
        for defect in ("duplicate", "missing", "changed", "stale", "extra", "bad-hash", "cross"):
            record = json.loads(original)
            payload = record["receipt"]
            rows = payload["rows"]
            if defect == "duplicate":
                rows[1] = rows[0]
            elif defect == "missing":
                rows.pop()
            elif defect == "changed":
                rows[0]["result"]["tests"][0]["failed"] = 1
            elif defect == "stale":
                rows[1]["report"] = rows[2]["report"]
            elif defect == "extra":
                payload["snippets"] = [list(SNIPPET)]
            elif defect == "cross":
                rows[2]["result"]["host_scenarios_for_cross_build"] = False
            if defect != "bad-hash":
                record["sha256"] = release.digest(payload)
            else:
                record["sha256"] = "0" * 64
            path.write_bytes(matrix.json_line(record).encode())
            with self.subTest(defect=defect), self.assertRaises(ValueError):
                self.replay()
        path.write_text('{"receipt":{},"receipt":{}}', encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "duplicate JSON key"):
            self.replay()

    def test_bounded_report_rejects_trailer_and_expansion(self) -> None:
        path = self.out / "examples/2.json"
        packed = release.packed_report(path)
        with patch.object(examples, "MAX_BYTES", 10), self.assertRaises(ValueError):
            release.restore_report(packed, self.root / "short")
        trailer = base64.b64encode(base64.b64decode(packed) + b"extra").decode("ascii")
        with self.assertRaises(ValueError):
            release.restore_report(trailer, self.root / "trailer")

    def test_release_image_needs_matching_static_evidence(self) -> None:
        job = replace(
            TEST, package=matrix.PICO, action="build", profile="release", images=("pico2",)
        )
        admission: release.Record = {
            "schema": 3,
            "gate": "practical_image",
            "status": "STATIC_IMAGE_CHECKS_PASS",
            "hardware_qualified": False,
            "complete_instruction_proof": False,
            "headroom": 70000,
            "static_ram_bytes": 454288,
            "elf_sha256": "a" * 64,
            "stack": {"method": "conservative_named_frames_v1"},
        }
        image: release.Record = {
            "profile": "release",
            "hardware_qualified": False,
            "headroom": 70000,
            "static_ram_bytes": 454288,
            "elf_bytes": 1100000,
            "flash_bytes": 900000,
            "program": {"elf_sha256": "a" * 64},
            "configuration": {"bytes": 256},
            "admission": admission,
        }
        release.image_result(job, image)
        for key, value in (
            ("schema", 1),
            ("status", "failed"),
            ("hardware_qualified", True),
            ("stack", {}),
            ("headroom", 60000),
            ("elf_sha256", "b" * 64),
        ):
            with self.subTest(key=key), self.assertRaises(ValueError):
                release.image_result(job, {**image, "admission": {**admission, key: value}})
        with self.assertRaises(ValueError):
            release.image_result(replace(job, profile="dev"), {**image, "profile": "dev"})

    def test_cross_compile_cannot_supply_a_native_markdown_match(self) -> None:
        path = self.out / "examples/3.json"
        path.write_bytes(matrix.json_line(report(CROSS, True)).encode())
        self.rows[2]["example_sha256"] = hashlib.sha256(path.read_bytes()).hexdigest()
        with self.assertRaisesRegex(ValueError, "execution mode"):
            self.publish()

    def test_integrity_of_pinned_harness_and_exact_source_hashes(self) -> None:
        path = self.out / "examples/2.json"
        for defect in ("rustdoc", "commands", "compiled_sha256", "displayed_sha256", "discovered"):
            case = report(NATIVE, True)
            if defect == "rustdoc":
                case[defect] = "wrong commit"
            elif defect == "commands":
                case[defect] = []
            else:
                tests = case["tests"]
                if not isinstance(tests, list) or not isinstance(tests[0], dict):
                    self.fail("unexpected report shape")
                tests[0][defect] = False if defect == "discovered" else "not a digest"
            path.write_bytes(matrix.json_line(case).encode())
            self.rows[1]["example_sha256"] = hashlib.sha256(path.read_bytes()).hexdigest()
            with self.subTest(defect=defect), self.assertRaises(ValueError):
                self.publish()

    def test_missing_native_test_cannot_be_substituted_by_another_profile(self) -> None:
        with self.assertRaisesRegex(ValueError, "changed invocation"):
            release.validate_rows(
                [replace(TEST, profile="release"), NATIVE, CROSS],
                [{**self.rows[0], "label": replace(TEST, profile="release").label}, *self.rows[1:]],
                self.out,
            )

    def test_markdown_rejects_missing_extra_and_modified_staged_examples(self) -> None:
        self.publish()
        for mutation in ("missing", "extra", "changed"):
            out = self.replay()
            (path,) = (out / "examples").iterdir()
            if mutation == "missing":
                path.unlink()
            elif mutation == "extra":
                path.with_name("stale.json").write_bytes(path.read_bytes())
            else:
                path.write_bytes(path.read_bytes() + b" ")
            with (
                self.subTest(mutation=mutation),
                self.assertRaisesRegex(ValueError, "changed Markdown"),
            ):
                release.markdown(MARKDOWN, out, {})

    def test_markdown_runs_the_planned_harness_and_requires_real_report(self) -> None:
        self.publish()
        out = self.replay()
        (out / "logs").mkdir()
        commands: list[list[str]] = []

        def execute(argv: Sequence[str], cwd: str, env: dict[str, str]) -> matrix.Capture:
            self.assertEqual(cwd, ".")
            self.assertEqual(env["CARGO_TARGET_DIR"], str(out / "markdown-target"))
            commands.append(list(argv))
            Path(argv[-1]).write_bytes(
                matrix.json_line({**RAW_VERSION, "markdown": ["README.md:44"]}).encode()
            )
            return matrix.Capture(0, b"checked", b"")

        with patch.object(matrix, "execute", side_effect=execute):
            release.markdown(MARKDOWN, out, {})
        self.assertEqual(
            commands,
            [
                [
                    sys.executable,
                    *MARKDOWN.argv[1:],
                    "--reports-dir",
                    str(out / "examples"),
                    "--report",
                    str(out / "markdown.json"),
                ]
            ],
        )
        self.assertEqual(
            json.loads((out / "markdown-result.json").read_bytes())["status"], "passed"
        )
        with (
            patch.object(matrix, "execute", return_value=matrix.Capture(0, b"", b"")),
            self.assertRaises((ValueError, AssertionError)),
        ):
            other = self.replay()
            (other / "logs").mkdir()
            release.markdown(MARKDOWN, other, {})
        with self.assertRaises(ValueError):
            release.markdown(replace(MARKDOWN, argv=("python", "other.py")), out, {})


if __name__ == "__main__":
    unittest.main()
