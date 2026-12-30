"""Verify the standalone RP2040 ABI source without running or flashing it.

The fixture is not a Cargo target. Apply the host package's effective denies
to the same edition, ISA, optimization and panic strategy as the link check.
With --out DIR retain probe.o, rendered documentation and a command receipt
in a new directory. For the separate CI link, --hal-artifact DIR/cargo.jsonl
prints only the selected .rlib from the successful build with --target-dir DIR.
"""

import argparse
from collections.abc import Sequence
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import tomllib

from owned_process import run_bounded
from rust_examples import CARGO_CHECKS, blocks, discover, read_bounded
from rust_matrix import environment, toolchain
from rust_suppressions import lex
from script_values import array_items, object_fields, string_value


ROOT = Path(__file__).resolve().parents[2]
HOST = ROOT / "host"
MANIFEST = HOST / "Cargo.toml"
FIXTURE = HOST / "tests/fixtures/rp2040_di_abi.rs"
TARGET = "thumbv6m-none-eabi"
HAL = ROOT / "firmware/vendor/embassy-rp"
HAL_FEATURES = ("intrinsics", "rom-func-cache", "rom-v2-intrinsics", "rp2040")

# A binary's linker-only lint attributes are invalid on a library crate.
# Compile the original crate and its example in one unit. Never link the
# second entry point or execute any of these unsafe calls.
EXAMPLE_MODULE = """
/// Compile the example against this binary's actual entry point.
mod documented_usage {
    /// Check that bit 32 reaches all three double-word routines.
    ///
    /// # Safety
    ///
    /// Requires the same RP2040 ROM and ARM runtime as the entry point.
    /// This symbol exists only in metadata and has no startup environment.
    ///
    /// # Panics
    ///
    /// Panics if the total differs from the expected full-width count.
    #[unsafe(no_mangle)]
    unsafe extern "C" fn verify_high_word() {
"""


def unique_fields(pairs: list[tuple[str, object]]) -> dict[str, object]:
    """Reject ambiguous Cargo records, including duplicate nested keys."""
    fields = dict(pairs)
    if len(fields) != len(pairs):
        raise ValueError("duplicate key in Cargo evidence")
    return fields


def archive_path(record: dict[str, object], target_dir: Path) -> Path:
    """Bind the HAL release graph to an existing archive inside its build directory."""
    manifest = HAL / "Cargo.toml"
    package = tomllib.loads(manifest.read_text(encoding="utf-8"))["package"]
    profile = object_fields(record["profile"], "invalid HAL profile")
    target = object_fields(record["target"], "invalid HAL target")
    features = array_items(record["features"], "invalid HAL features")
    if (
        record["package_id"] != f"path+{HAL.as_uri()}#{package['version']}"
        or Path(string_value(record["manifest_path"], "missing HAL manifest")) != manifest
        or Path(string_value(target["src_path"], "missing HAL source")) != HAL / "src/lib.rs"
        or target["kind"] != ["lib"]
        or target["crate_types"] != ["lib"]
        or target["edition"] != package["edition"]
        or record["executable"] is not None
        or profile["test"] is not False
        or profile["opt_level"] != "3"
        or profile["debug_assertions"] is not False
        or profile["overflow_checks"] is not False
        or sorted(string_value(feature, "invalid HAL feature") for feature in features)
        != list(HAL_FEATURES)
    ):
        raise ValueError("unexpected RP2040 HAL source, target, profile or features")
    files = [
        Path(string_value(path, "invalid HAL artifact path"))
        for path in array_items(record["filenames"], "missing HAL artifacts")
    ]
    archives = [path for path in files if path.suffix == ".rlib"]
    if len(archives) != 1:
        raise ValueError("expected exactly one HAL .rlib")
    path = archives[0]
    if (
        not path.is_absolute()
        or ".." in path.parts
        or any(ord(char) < 32 for char in str(path))
        or not path.is_relative_to(target_dir / TARGET / "release")
        or not re.fullmatch(r"libembassy_rp(?:-[0-9a-f]{16})?\.rlib", path.name)
        or path.is_symlink()
        or not path.is_file()
        or path.resolve(strict=True) != path
    ):
        raise ValueError("untrusted HAL archive path")
    with path.open("rb") as stream:
        if stream.read(8) != b"!<arch>\n" or not stream.read(1):
            raise ValueError("invalid HAL archive header")
    return path


def hal_artifact(receipt: Path) -> Path:
    """Select one compiler artifact from a complete, successful Cargo JSON stream."""
    if receipt.is_symlink() or not receipt.is_file():
        raise ValueError("missing or redirected Cargo receipt")
    selected: dict[str, object] | None = None
    complete = False
    for line in read_bounded(receipt).splitlines():
        record = object_fields(
            json.loads(line, object_pairs_hook=unique_fields), "invalid Cargo record"
        )
        if complete:
            raise ValueError("extra Cargo record after build completion")
        reason = record["reason"]
        if reason == "build-finished":
            if record["success"] is not True:
                raise ValueError("unsuccessful HAL build")
            complete = True
        elif reason == "compiler-artifact":
            target = object_fields(record["target"], "missing artifact target")
            if target["name"] == "embassy_rp":
                if selected is not None:
                    raise ValueError("ambiguous HAL library records")
                selected = record
        elif reason == "compiler-message":
            diagnostic = object_fields(record["message"], "malformed compiler message")
            if diagnostic["level"] in {"warning", "error", "failure-note"}:
                raise ValueError("unexpected HAL compiler diagnostic")
        elif reason != "build-script-executed":
            raise ValueError(f"unrecognized Cargo event {reason!r}")
    if not complete or selected is None:
        raise ValueError("missing HAL artifact or final successful build record")
    return archive_path(selected, receipt.parent.resolve(strict=True))


def example_source(source: bytes, metadata: bytes) -> bytes:
    """Check the displayed high-bit assertion and compile rustdoc's exact snippet."""
    (case,) = discover(object_fields(json.loads(metadata), "invalid doctest output"), "2024")
    docs = "\n".join(
        token.text.removeprefix(" ") for token in lex(source.decode()) if token.kind == "doc"
    )
    (block,) = blocks(docs)
    if (
        case.problems
        or case.negative
        or not case.compile_only
        or " - count_bits (line " not in case.name
        or not block.example
        or case.info != block.info
        or case.code != block.compiled
    ):
        raise ValueError(f"expected a matching no_run entry-point example: {case.problems}")
    # This unsafe image never runs. Independently check the documented operand
    # and result, including that the low word alone would miss the set bit.
    code = "".join(token.text for token in lex(block.displayed) if token.kind in {"ident", "punct"})
    match = re.search(
        r"let(\w+)=unsafe\{count_bits\((0x[0-9a-fA-F_]+)\)\};assert_eq!\(\1,([\d_]+)_i32,",
        code,
    )
    if not match:
        raise ValueError("missing visible ABI call and result assertion")
    value = int(match[2], 16)
    if value != 1 << 32:
        raise ValueError("the ABI example must isolate bit 32")
    leading = 64 - value.bit_length()
    trailing = (value & -value).bit_length() - 1
    total = (value & 0xFFFF_FFFF).bit_count() + value.bit_count() + leading + trailing
    if int(match[3]) != total:
        raise ValueError("incorrect ABI example bit count")
    return source + (EXAMPLE_MODULE + case.code + "\n    }\n}\n").encode()


def lint_flags(manifest: bytes) -> dict[str, list[str]]:
    """Translate the inherited tables in Cargo priority order, including check-cfg."""
    data = tomllib.loads(manifest.decode("utf-8"))
    if data["lints"] != {"workspace": True} or data["package"]["edition"] != "2024":
        raise ValueError("the ARM ABI fixture requires reviewed host lint inheritance and edition")
    tables = data["workspace"]["lints"]
    required = {
        "rust": {"warnings", "missing_docs", "unsafe_op_in_unsafe_fn"},
        "clippy": {"all", "pedantic", "nursery", *CARGO_CHECKS},
        "rustdoc": {"all", "missing_doc_code_examples"},
    }
    result: dict[str, list[str]] = {}
    for tool, rules in required.items():
        table = tables[tool]
        if missing := rules.difference(table):
            raise ValueError(f"{tool} missing required denies {sorted(missing)}")
        flags: list[tuple[int, str]] = []
        for name, spec in table.items():
            if isinstance(spec, str):
                spec = {"level": spec}
            if not isinstance(spec, dict) or set(spec) - {"level", "priority", "check-cfg"}:
                raise ValueError(f"unrecognized {tool} lint settings for {name}")
            level = spec["level"]
            priority = spec.get("priority", 0)
            if type(priority) is not int or level not in {"deny", "forbid"}:
                raise ValueError(f"invalid or weakened {tool} lint {name}")
            lint = name if tool == "rust" else f"{tool}::{name}"
            flags.append((priority, ("-D" if level == "deny" else "-F") + lint))
            for predicate in spec.get("check-cfg", []):
                if lint != "unexpected_cfgs" or not isinstance(predicate, str):
                    raise ValueError(f"unexpected check-cfg on {lint}")
                flags.append((priority, "--check-cfg=" + predicate))
        result[tool] = [flag for _, flag in sorted(flags)]
    return result


def verify(out: Path) -> int:
    """Check only the fixed fixture and retain the result of each independent gate."""
    if FIXTURE.is_symlink() or FIXTURE.resolve(strict=True) != FIXTURE:
        raise ValueError("unexpected ABI source path")
    pin = toolchain(None)
    env = environment(pin, os.environ)
    env.update(CARGO_MANIFEST_DIR=str(HOST), CARGO_TARGET_DIR=str(out / "target"))
    manifest = MANIFEST.read_bytes()
    policy = lint_flags(manifest)
    common = [
        "--edition=2024",
        "--crate-name",
        FIXTURE.stem,
        "--target",
        TARGET,
        "-Copt-level=2",
        "-Cpanic=abort",
        *policy["rust"],
    ]
    steps = {
        "format": [
            "rustfmt",
            "--check",
            "--edition=2024",
            "--config-path",
            str(ROOT / "rustfmt.toml"),
        ],
        "clippy": [
            "clippy-driver",
            *common,
            *policy["clippy"],
            "--emit=metadata",
            "--out-dir",
            str(out),
        ],
        "object": ["rustc", *common, "--emit=obj", "-o", str(out / "probe.o")],
        "public": ["rustdoc", *common, *policy["rustdoc"], "-o", str(out / "public")],
        "private": [
            "rustdoc",
            *common,
            *policy["rustdoc"],
            "--document-private-items",
            "-o",
            str(out / "private"),
        ],
        "extraction": [
            "rustdoc",
            *common,
            *policy["rustdoc"],
            "-Zunstable-options",
            "--output-format=doctest",
        ],
    }
    source = FIXTURE.read_bytes()
    runs: list[dict[str, object]] = []
    failures: list[str] = []

    def run(name: str, args: list[str], input_bytes: bytes | None = None) -> bytes:
        command = ["rustup", "run", pin, *args, str(FIXTURE) if input_bytes is None else "-"]
        result = run_bounded(command, env=env, cwd=HOST, timeout=180, input_bytes=input_bytes)
        if result.stdout and name != "extraction":
            sys.stdout.buffer.write(result.stdout)
        for channel, data in (("stdout", result.stdout), ("stderr", result.stderr)):
            (out / f"{name}.{channel}").write_bytes(data)
        record: dict[str, object] = {"step": name, "command": command, "status": result.returncode}
        if input_bytes is not None:
            record["stdin_sha256"] = hashlib.sha256(input_bytes).hexdigest()
        runs.append(record)
        if result.returncode or re.search(rb"(?m)^\s*warning(?:\[.*?\])?:", result.stderr):
            failures.append(name)
        return result.stdout

    for name, args in steps.items():
        output = run(name, args)
        if name == "extraction" and name not in failures:
            try:
                example = example_source(source, output)
            except (AssertionError, KeyError, TypeError, ValueError) as error:
                failures.append(f"example extraction: {error}")
            else:
                run("example-clippy", steps["clippy"], example)
    for mode in ("public", "private"):
        page = out / mode / FIXTURE.stem / "index.html"
        if not page.is_file() or not page.stat().st_size:
            failures.append(f"missing {mode} documentation")
    obj = out / "probe.o"
    if not obj.is_file():
        failures.append("missing ABI object")
    else:
        with obj.open("rb") as stream:
            header = stream.read(20)
        # ELF32, little-endian, relocatable ARM object. The link gate separately
        # verifies actual symbol ownership in the final image.
        if header[:6] != b"\x7fELF\x01\x01" or header[16:] != b"\x01\x00\x28\x00":
            failures.append("unexpected ABI object format")
    if source != FIXTURE.read_bytes() or manifest != MANIFEST.read_bytes():
        failures.append("fixture or manifest changed during verification")
    receipt = {
        "source_sha256": hashlib.sha256(source).hexdigest(),
        "manifest_sha256": hashlib.sha256(manifest).hexdigest(),
        "commands": runs,
        "failures": failures,
    }
    (out / "result.json").write_text(json.dumps(receipt, indent=2) + "\n", encoding="utf-8")
    if failures:
        print(f"ARM ABI source checks failed: {', '.join(failures)}", file=sys.stderr)
        return 1
    print(f"ARM ABI source checks passed on {pin}. Link and symbol checks run separately.")
    return 0


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument(
        "--hal-artifact", type=Path, help="print the verified HAL archive from DIR/cargo.jsonl"
    )
    mode.add_argument("--out", type=Path, help="retain receipts and the object in a new directory")
    args = parser.parse_args(argv)
    if args.hal_artifact:
        print(hal_artifact(args.hal_artifact))
        return 0
    if args.out:
        args.out.mkdir(parents=True, exist_ok=False)
        return verify(args.out.resolve(strict=True))
    with tempfile.TemporaryDirectory(prefix="rp2040-abi-") as directory:
        return verify(Path(directory))


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (
        AssertionError,
        OSError,
        KeyError,
        TypeError,
        ValueError,
        RuntimeError,
        subprocess.SubprocessError,
    ) as error:
        print(f"ARM ABI source verification unavailable: {error}", file=sys.stderr)
        raise SystemExit(1) from error
