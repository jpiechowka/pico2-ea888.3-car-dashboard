"""Run release partitions, then check their job evidence and the real Markdown harness.

Only release jobs from the same trusted workflow run can supply artifacts. Digests
detect stale or changed evidence, not a malicious producer with write access.
The workflow independently requires successful preflight before running shards.
"""

import argparse
import base64
from collections import defaultdict
from collections.abc import Sequence
import gzip
import hashlib
import json
import math
import os
from pathlib import Path
import re
import sys
import tempfile
import zlib

import rust_examples as examples
import rust_matrix as matrix
import rust_policy as policy
from script_values import array_items, integer_value, object_fields, string_value

SHARDS = 128
Record = dict[str, object]
Snippet = tuple[str, str, str]
Owner = tuple[str, str, str, str]
DIGEST = re.compile("[a-f0-9]{64}")


def require(condition: bool, message: str) -> None:
    if not condition:
        raise ValueError(message)


def unique(pairs: list[tuple[str, object]]) -> Record:
    result: Record = {}
    for key, value in pairs:
        require(key not in result, "duplicate JSON key")
        result[key] = value
    return result


def decode(raw: str) -> Record:
    doc = object_fields(json.loads(raw, object_pairs_hook=unique), "expected JSON record")
    # Also disallow non-finite numeric values accepted by Python's decoder.
    matrix.json_line(doc)
    return doc


def digest(value: object) -> str:
    return hashlib.sha256(matrix.json_line(value).encode()).hexdigest()


def owner(job: matrix.Job) -> Owner:
    return job.cwd, job.package, job.variant, job.profile


def partition(jobs: Sequence[matrix.Job], count: int) -> list[list[matrix.Job]]:
    """Schedule each non-Markdown job once, preserving native-test ownership."""
    require(
        bool(jobs) and jobs[-1].action == "markdown" and 1 <= count <= 256,
        "invalid release plan or shard count",
    )
    groups: dict[Owner, list[matrix.Job]] = defaultdict(list)
    require(len({job.label for job in jobs}) == len(jobs), "duplicate release job")
    for job in jobs[:-1]:
        require(job.action != "markdown", "duplicate final Markdown check")
        groups[owner(job)].append(job)
    shards: list[list[matrix.Job]] = [[] for _ in range(count)]
    for group in sorted(groups.values(), key=len, reverse=True):
        min(shards, key=len).extend(group)
    require(all(shards), "empty release shard")
    return shards


def identity(jobs: Sequence[matrix.Job], commit: str, index: int) -> str:
    """Bind the complete ordered commands, relative paths and per-job environment."""
    require(re.fullmatch("[0-9a-f]{40}", commit) is not None, "missing release commit")
    state = hashlib.sha256(f"{commit}:{index}\n".encode())
    for job in jobs:
        state.update(matrix.json_line(job.record()).encode())
    return state.hexdigest()


def checkout() -> tuple[str, str]:
    """The source tree must equal the trigger at both ends of each phase."""
    root = matrix.ROOT
    commit = policy.git(root, "rev-parse", "HEAD").decode().strip()
    require(commit == os.environ["GITHUB_SHA"], "release checkout does not match workflow trigger")
    require(
        not policy.git(root, "status", "--porcelain=v1", "-z", "--untracked-files=all"),
        "dirty release checkout",
    )
    return commit, policy.snapshot(root)


def context(before: tuple[str, str], jobs: Sequence[matrix.Job], out: Path, host: str) -> str:
    commit, snapshot = before
    invocation = {
        key: os.environ[key]
        for key in (
            "GITHUB_RUN_ID",
            "GITHUB_RUN_ATTEMPT",
            "GITHUB_REPOSITORY",
            "GITHUB_WORKFLOW_REF",
            "RUNNER_OS",
            "RUNNER_ARCH",
        )
    }
    require(all(invocation.values()), "missing workflow identity")
    return digest(
        {
            "schema": 2,
            "plan": identity(jobs, commit, 0),
            "shards": SHARDS,
            "snapshot": snapshot,
            "host": host,
            "tools": decode(examples.read_bounded(out / "versions.json")),
            "python": list(sys.version_info[:3]),
            "workflow": invocation,
        }
    )


def packed_report(path: Path) -> str:
    """Compress the actual report, retaining exact bytes and no compiler output logs."""
    require(path.is_file() and not path.is_symlink(), "invalid example report")
    raw = examples.read_bounded(path).encode()
    return base64.b64encode(zlib.compress(raw)).decode("ascii")


def restore_report(encoded: object, path: Path) -> None:
    compressed = base64.b64decode(string_value(encoded, "missing example report"), validate=True)
    stream = zlib.decompressobj()
    raw = stream.decompress(compressed, examples.MAX_BYTES + 1)
    require(
        stream.eof and not stream.unused_data and len(raw) <= examples.MAX_BYTES,
        "invalid compressed example size or trailer",
    )
    with path.open("xb") as file:
        file.write(raw)


def results(job: matrix.Job, row: Record, index: int) -> None:
    """Check matrix status, selected artifacts and test totals without rerunning Cargo."""
    require(
        row["label"] == job.label
        and integer_value(row["index"], "invalid job index") == index
        and row["status"] == "passed"
        and integer_value(row["exit"], "invalid exit") == 0
        and row["problems"] == []
        and integer_value(row["diagnostics"], "invalid diagnostics") == 0
        and row["compiled"] == sorted(set(job.expected)),
        f"failed or mismatched job {job.label}",
    )
    fields = {
        "index",
        "label",
        "exit",
        "stdout",
        "stderr",
        "seconds",
        "argv",
        "target_dir",
        "tests",
        "compiled",
        "diagnostics",
        "generated",
        "problems",
        "status",
    }
    if job.images:
        fields.add("image")
    if job.extern_manifest:
        fields.add("documentation_inputs")
    if job.action.startswith("examples-") or job.action == "markdown":
        fields.update(("example_sha256", "host_scenarios_for_cross_build"))
    require(
        set(row) == fields
        and Path(string_value(row["target_dir"], "missing output directory")).is_absolute(),
        "malformed result fields",
    )
    elapsed = row["seconds"]
    require(
        isinstance(elapsed, (int, float))
        and not isinstance(elapsed, bool)
        and math.isfinite(elapsed)
        and elapsed >= 0,
        "invalid job duration",
    )
    for key in ("stdout", "stderr"):
        require(
            re.fullmatch(r"logs/[0-9a-f]{64}\.gz", string_value(row[key], "missing job log"))
            is not None,
            "invalid log digest",
        )
    for name, value in object_fields(row["generated"], "invalid generated evidence").items():
        require(
            bool(name) and DIGEST.fullmatch(string_value(value, "missing source hash")) is not None,
            "bad generated digest",
        )
    tests = array_items(row["tests"], "invalid test evidence")
    require(
        bool(tests) == (job.action in {"test", "doctest"}), "missing or unexpected test evidence"
    )
    total = 0
    for raw in tests:
        suite = object_fields(raw, "invalid test suite")
        passed = integer_value(suite["passed"], "invalid passed count")
        require(
            passed >= 0
            and set(suite) == {"passed", "failed", "ignored", "measured", "filtered"}
            and all(
                integer_value(v, "invalid test count") == 0
                for k, v in suite.items()
                if k != "passed"
            ),
            "incomplete test suite",
        )
        total += passed
    require(not tests or total > 0, "empty test evidence")
    if job.action == "test":
        require(
            len(tests) == len(set(job.expected) - matrix.CRITERION), "test target count mismatch"
        )
    require(("image" in row) == bool(job.images), "unexpected or missing image result")
    if job.images:
        image_result(job, object_fields(row["image"], "missing linked image"))


def image_result(job: matrix.Job, image: Record) -> None:
    """Bind the linked program to its target's release gate and exact ELF identity."""
    program = object_fields(image["program"], "missing program metadata")
    elf = string_value(program["elf_sha256"], "missing ELF hash")
    require(
        image["profile"] == job.profile
        and image["hardware_qualified"] is False
        and integer_value(image["headroom"], "missing RAM evidence") > 0
        and integer_value(image["static_ram_bytes"], "missing static RAM") > 0
        and integer_value(image["elf_bytes"], "missing ELF") > 0
        and integer_value(image["flash_bytes"], "missing flash evidence") > 0
        and DIGEST.fullmatch(elf) is not None
        and ("admission" in image) == (job.profile == "release"),
        "invalid image receipt",
    )
    if job.package == matrix.PICO:
        require(
            job.images == ("pico2",)
            and bool(object_fields(image["configuration"], "missing dashboard configuration")),
            "wrong dashboard image",
        )
        schema, gate, status = 3, "practical_image", "STATIC_IMAGE_CHECKS_PASS"
    else:
        require(
            job.package == matrix.PROBE
            and job.images == (image["tool"],)
            and bool(object_fields(image["reservation"], "missing reservation")),
            "wrong probe image",
        )
        schema, gate, status = 1, "ble_probe_elf_layout_only", "ELF_LAYOUT_CHECKS_PASS"
    if job.profile == "release":
        admission = object_fields(image["admission"], "missing release admission")
        require(
            integer_value(admission["schema"], "invalid schema") == schema
            and admission["gate"] == gate
            and admission["status"] == status
            and admission["hardware_qualified"] is False
            and admission["complete_instruction_proof"] is False
            and admission["headroom"] == image["headroom"]
            and admission["static_ram_bytes"] == image["static_ram_bytes"]
            and admission["elf_sha256"] == elf
            and bool(object_fields(admission["stack"], "missing frame admission")),
            "mismatched release admission",
        )
        if job.package == matrix.PROBE:
            require(
                admission["tool"] == image["tool"]
                and admission["capture_reservation"] == image["reservation"]
                and admission["program"] == program,
                "probe evidence mismatch",
            )


def command(job: matrix.Job, row: Record, out: Path, index: int, native: str | None) -> None:
    """Never execute an uploaded command. Reconstruct the expected invocation locally."""
    actual = [
        string_value(x, "invalid argument") for x in array_items(row["argv"], "missing command")
    ]
    expected = list(job.argv)
    if job.action.startswith("examples-"):
        expected[0] = sys.executable
        if native is not None:
            expected += ["--test-results", str(out / native)]
        require(
            row["host_scenarios_for_cross_build"]
            is (native is not None and job.target in {matrix.ARM, matrix.WASM}),
            "wrong native scenario provenance",
        )
        expected += ["--report", str(out / "examples" / f"{index}.json")]
    if job.extern_manifest:
        # Supplemental metadata edges vary by build directory. The checked
        # selectors, compiler flags and ordered graph queries may not change.
        extra = actual[len(expected) :]
        require(
            len(extra) >= 2
            and extra[0] == "--extern"
            and extra[1].endswith(".rmeta")
            and all(x.startswith(("--extern=", "-Ldependency=")) for x in extra[2:]),
            "invalid supplemental documentation edges",
        )
        expected.extend(extra)
        inputs = array_items(row["documentation_inputs"], "missing documentation commands")
        require(len(inputs) == 3, "incomplete selector commands")
        selector = list(job.argv[3 : job.argv.index("--")])
        graph = ["-Zunstable-options", "--unit-graph"]
        checked = [*job.argv[:2], "check", *selector]
        expected_graphs = [
            [*job.argv[:2], "rustdoc", *selector, *graph],
            [*checked, *graph],
            checked,
        ]
        if object_fields(inputs[-1], "missing check")["argv"] == [*checked, "-Zpanic-abort-tests"]:
            expected_graphs[1] = [*checked, "-Zpanic-abort-tests", *graph]
            expected_graphs[2] = [*checked, "-Zpanic-abort-tests"]
        for raw, invocation in zip(inputs, expected_graphs, strict=True):
            step = object_fields(raw, "invalid selector command")
            require(
                integer_value(step["exit"], "invalid selector exit") == 0
                and step["error"] is None
                and step["argv"] == invocation,
                "failed selector command",
            )
    require(actual == expected, f"changed invocation for {job.label}")


def harness_report(path: Path) -> Record:
    document = decode(examples.read_bounded(path))
    require(
        f"commit-hash: {examples.COMMIT}\n"
        in string_value(document["rustdoc"], "missing rustdoc version"),
        "wrong rustdoc commit",
    )
    commands = array_items(document["commands"], "missing executed commands")
    require(bool(commands), "empty harness command list")
    first = object_fields(commands[0], "invalid version probe")
    require(
        first["args"] == ["rustdoc", "+" + examples.PIN, "-Vv"]
        and integer_value(first["status"], "invalid version exit") == 0,
        "missing version probe",
    )
    return document


def checked_report(job: matrix.Job, path: Path, row: Record) -> set[Snippet]:
    """Reapply the serial harness receipt and exact executed/displayed source checks."""
    require(not path.is_symlink() and path.is_file(), "invalid report file")
    document = harness_report(path)
    require(row["example_sha256"] == matrix.example_receipt(job, path), "changed example evidence")
    native = job.target not in {matrix.ARM, matrix.WASM}
    for raw_case in array_items(document["tests"], "invalid example test list"):
        case = object_fields(raw_case, "bad example case")
        require(
            case["discovered"] is native and (native or case["result"] != "executed"),
            "wrong test execution mode",
        )
        for field in ("compiled_sha256", "displayed_sha256"):
            require(
                DIGEST.fullmatch(string_value(case[field], "missing example hash")) is not None,
                "malformed example hash",
            )
    matches = examples.verified_snippets(path)
    for compiled, displayed, _ in matches:
        require(
            DIGEST.fullmatch(compiled) is not None and DIGEST.fullmatch(displayed) is not None,
            "invalid snippet digest",
        )
    require(
        job.target not in {matrix.ARM, matrix.WASM} or not matches, "non-native execution receipt"
    )
    return matches


def verify_logs(row: Record, original: Path, seen: set[str]) -> None:
    """Verify local content-addressed evidence before omitting raw logs from upload."""
    inputs = array_items(row.get("documentation_inputs", []), "invalid documentation inputs")
    for record in [row, *(object_fields(raw, "bad selector record") for raw in inputs)]:
        for field in ("stdout", "stderr"):
            name = string_value(record[field], "missing log")
            if name in seen:
                continue
            require(re.fullmatch(r"logs/[0-9a-f]{64}\.gz", name) is not None, "invalid log path")
            path = original / name
            require(
                not path.is_symlink() and path.resolve(strict=True).parent == original / "logs",
                "log outside shard",
            )
            with gzip.open(path, "rb") as stream:
                raw_log = stream.read(matrix.OUTPUT_LIMIT + 1)
            require(
                len(raw_log) <= matrix.OUTPUT_LIMIT
                and hashlib.sha256(raw_log).hexdigest() == path.stem,
                "missing or changed matrix output",
            )
            seen.add(name)


def validate_rows(
    jobs: Sequence[matrix.Job],
    rows: Sequence[object],
    original: Path,
    *,
    stage: Path | None = None,
    matched: set[Snippet] | None = None,
    staged: dict[str, str] | None = None,
) -> list[Record]:
    """Publish or independently recheck all rows, never accepting snippet lists.

    Only previously validated identical test logs may supply native evidence.
    Stage complete original reports only when they add Markdown candidates.
    """
    require(original.is_absolute(), "missing shard output path")
    planned = {owner(job) for job in jobs if job.action == "test"}
    tests: dict[Owner, str] = {}
    records: list[Record] = []
    seen: set[str] = set()
    for position, (raw, job) in enumerate(zip(rows, jobs, strict=True), 1):
        wire = object_fields(raw, "invalid release row")
        if stage is None:
            row = wire
        else:
            fields = (
                {"job", "result", "report"}
                if job.action.startswith("examples-")
                else {"job", "result"}
            )
            require(
                set(wire) == fields and wire["job"] == digest(job.record()), "unplanned release row"
            )
            row = object_fields(wire["result"], "missing matrix row")
        results(job, row, position)
        key = owner(job)
        native = tests.get(key)
        command(job, row, original, position, native)
        if stage is None:
            verify_logs(row, original, seen)
        if job.action == "test":
            require(
                key not in tests and job.target not in {matrix.ARM, matrix.WASM},
                "ambiguous native test",
            )
            tests[key] = string_value(row["stdout"], "missing native log")
        entry: Record = {"job": digest(job.record()), "result": row}
        if job.action.startswith("examples-"):
            require(
                key not in planned or native is not None, "native test did not precede examples"
            )
            if stage is None:
                path = original / "examples" / f"{position}.json"
                checked_report(job, path, row)
                entry["report"] = packed_report(path)
            else:
                if matched is None or staged is None:
                    raise ValueError("missing Markdown staging inventory")
                # One reused temporary path in the fresh verification directory.
                # Never interpret a receipt path as a local source or executable.
                path = stage.parent / "pending.json"
                restore_report(wire["report"], path)
                snippets = checked_report(job, path, row)
                if snippets - matched:
                    name = f"{len(matched)}.json"
                    path.rename(stage / name)
                    staged[name] = string_value(row["example_sha256"], "missing staged digest")
                    matched.update(snippets)
                else:
                    path.unlink()
        if stage is None:
            records.append(entry)
    return records


def write_receipt(
    folder: Path, index: int, jobs: Sequence[matrix.Job], commit: str, run: str, out: Path
) -> None:
    """Bind job records and original report bytes to this workflow invocation."""
    lines = examples.read_bounded(out / "results.jsonl").splitlines()
    rows = validate_rows(jobs, [decode(raw) for raw in lines], out)
    payload = {"run": run, "identity": identity(jobs, commit, index), "out": str(out), "rows": rows}
    content = matrix.json_line({"receipt": payload, "sha256": digest(payload)}).encode()
    require(len(content) <= examples.MAX_BYTES, "release receipt exceeds reader limit")
    folder.mkdir(exist_ok=False)
    with (folder / f"{index}.json").open("xb") as file:
        file.write(content)


def merge(
    receipts: Path, shards: Sequence[Sequence[matrix.Job]], commit: str, run: str, out: Path
) -> set[Snippet]:
    """Verify every job against the regenerated plan and restore Markdown evidence."""
    require(
        bool(shards) and all(shards) and not receipts.is_symlink() and receipts.is_dir(),
        "missing release receipts",
    )
    require(
        {p.name for p in receipts.iterdir()} == {f"{i + 1}.json" for i in range(len(shards))},
        "incomplete or unexpected release receipt set",
    )
    matched: set[Snippet] = set()
    stage = out / "examples"
    staged: dict[str, str] = {}
    stage.mkdir()
    for index, jobs in enumerate(shards, 1):
        path = receipts / f"{index}.json"
        require(
            not path.is_symlink()
            and path.is_file()
            and path.resolve(strict=True).parent == receipts.resolve(strict=True),
            "invalid release receipt path",
        )
        record = decode(examples.read_bounded(path))
        payload = object_fields(record["receipt"], "invalid shard receipt")
        require(
            set(record) == {"receipt", "sha256"}
            and set(payload) == {"run", "identity", "out", "rows"}
            and record["sha256"] == digest(payload)
            and payload["run"] == run
            and payload["identity"] == identity(jobs, commit, index),
            f"wrong release receipt {index}",
        )
        original = Path(string_value(payload["out"], "invalid output path"))
        validate_rows(
            jobs,
            array_items(payload["rows"], "missing job evidence"),
            original,
            stage=stage,
            matched=matched,
            staged=staged,
        )
    require(bool(matched), "no executed Markdown candidates")
    with (out / "markdown-inputs.json").open("xb") as manifest:
        manifest.write(matrix.json_line(staged).encode())
    return matched


def verify_stage(out: Path, expected: Record) -> None:
    stage = out / "examples"
    require(
        not stage.is_symlink() and stage.is_dir() and bool(expected),
        "missing Markdown input directory",
    )
    require({p.name for p in stage.iterdir()} == set(expected), "changed Markdown input set")
    for name, value in expected.items():
        path = stage / name
        require(
            not path.is_symlink()
            and path.is_file()
            and hashlib.sha256(examples.read_bounded(path).encode()).hexdigest() == value,
            "changed Markdown example receipt",
        )


def markdown(job: matrix.Job, out: Path, env: dict[str, str]) -> None:
    """Run the same final matrix job against freshly revalidated example reports."""
    require(
        job.action == "markdown"
        and job.argv == ("python", "host/scripts/rust_examples.py", "--markdown"),
        "unexpected final command",
    )
    expected_inputs = decode(examples.read_bounded(out / "markdown-inputs.json"))
    verify_stage(out, expected_inputs)
    with (out / "markdown-diagnostics.jsonl").open("x", encoding="utf-8") as diagnostics:
        row = matrix.execute_job(
            job, 1, env, out / "markdown-target", out, diagnostics, matrix.Receipts()
        )
    (out / "markdown-result.json").write_text(matrix.json_line(row), encoding="utf-8")
    results(job, row, 1)
    verify_stage(out, expected_inputs)
    report = out / "markdown.json"
    harness_report(report)
    expected = [
        sys.executable,
        *job.argv[1:],
        "--reports-dir",
        str(out / "examples"),
        "--report",
        str(report),
    ]
    require(
        row["argv"] == expected and row["example_sha256"] == matrix.example_receipt(job, report),
        "unverified Markdown harness",
    )


def main() -> int:
    """Use only the current checked-out revision to construct commands."""
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    actions = parser.add_mutually_exclusive_group(required=True)
    actions.add_argument("--list", action="store_true")
    actions.add_argument("--shard", type=int, choices=range(1, SHARDS + 1))
    actions.add_argument("--merge", action="store_true")
    args = parser.parse_args()
    if args.list:
        print(json.dumps(list(range(1, SHARDS + 1))))
        return 0
    before = checkout()
    commit = before[0]
    root = matrix.ROOT
    pin = matrix.toolchain(None)
    policy.policy(root)
    target = root / "target"
    target.mkdir(exist_ok=True)
    out = Path(tempfile.mkdtemp(prefix="release-", dir=target))
    (out / "logs").mkdir()
    env = matrix.environment(pin, os.environ)
    env["CARGO_TARGET_DIR"] = str(out / "metadata")
    host, packages = matrix.inventory(pin, out, env)
    policy.coverage(root, packages)
    jobs = matrix.complete_plan(pin, host, packages)
    shards = partition(jobs, SHARDS)
    run = context(before, jobs, out, host)
    folder = target / "release-receipts"
    if args.shard is not None:
        selected = shards[args.shard - 1]
        matrix.plan(out, pin, host, packages, selected, True)
        if matrix.run(out, env, selected, True, "strict"):
            return 1
        require(before == checkout(), "release checkout changed during shard")
        write_receipt(folder, args.shard, selected, commit, run, out)
    else:
        merge(folder, shards, commit, run, out)
        markdown(jobs[-1], out, env)
    require(before == checkout(), "release checkout changed")
    if args.merge:
        print(f"Verified {len(jobs)} release checks for {commit}, including Markdown.")
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (
        AssertionError,
        KeyError,
        IndexError,
        OSError,
        TypeError,
        ValueError,
        RuntimeError,
        EOFError,
        OverflowError,
        zlib.error,
    ) as error:
        sys.exit(f"Release verification failed: {error}")
