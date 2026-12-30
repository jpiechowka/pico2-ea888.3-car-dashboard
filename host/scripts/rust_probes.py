"""Verify clean, failing and restored controls against the live Rust policy.

The temporary member inherits the repository's exact workspace lint tables.
Only the arithmetic example runs. Pointer and unsafe fixtures go exclusively
through cargo check or cargo clippy, without additional lint-level arguments.
These probes complement the project matrix and trusted-base drift checks.
"""

import argparse
from collections.abc import Mapping, Sequence
from dataclasses import dataclass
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
import rust_examples
import rust_matrix
import rust_suppressions


ROOT = Path(__file__).resolve().parents[2]
CRATE = "dashboard_lint_probe"
HEADER = "crates/dashboard-provenance/src/lib.rs"
CONFIGS = ("rust-toolchain.toml", ".cargo/config.toml", "rustfmt.toml", "clippy.toml")
POLICY = (*CONFIGS, "Cargo.toml", HEADER, "docs/validation/rust-lint-inventory.json")
PACKAGE = """[package]
name = "dashboard-lint-probe"
version = "0.0.0"
edition = "2024"
description = "Verify dashboard diagnostics with isolated compile-only fixtures"
license = "MIT"
repository = "https://github.com/jpiechowka/pico2-ea888.3-car-dashboard"
keywords = ["dashboard", "lint"]
categories = ["development-tools::testing"]

[lints]
workspace = true
"""
EXAMPLE = """/// Counts set bits in `input`.
///
/// # Examples
/// ```rust
/// assert_eq!(dashboard_lint_probe::count(3), 2);
/// ```
"""
COUNT = """#[inline]
#[must_use = "Use the population count."]
pub const fn count(input: u32) -> u32 { input.count_ones() }"""
DOCUMENTED = EXAMPLE + COUNT
PRIVATE = """/// Counts set bits in `value`.
const fn population(value: u32) -> u32 { value.count_ones() }
/// Returns the number of set bits in `input`.
""" + COUNT.replace("input.count_ones()", "population(input)")
ERRORS = """/// Checks the width in `input`.
///
/// # Errors
/// Returns an error when `input` is zero.
const fn checked(input: u8) -> Result<u8, &'static str> {
    if input == 0 { Err("zero width") } else { Ok(input) }
}
/// Validates a width of `input` pixels.
///
/// # Errors
/// Rejects a width of zero.
#[inline]
pub const fn width(input: u8) -> Result<u8, &'static str> { checked(input) }"""
PANICS = """/// Checks a width of `input` pixels.
///
/// # Panics
/// Panics on zero width.
const fn checked(input: u8) -> u8 {
    assert!(input > 0, "zero width");
    input
}
/// Returns a positive width of `input` pixels.
///
/// # Panics
/// Panics if `input` is zero.
#[inline]
#[must_use = "Use the validated width."]
pub const fn width(input: u8) -> u8 { checked(input) }"""
SAFETY = """/// Reads one byte at `ptr`.
///
/// # Safety
/// The caller must provide a readable byte throughout the call.
const unsafe fn byte(ptr: *const u8) -> u8 {
    // SAFETY: The caller guarantees that the byte is readable.
    unsafe { *ptr }
}
/// Reads the first byte of `input`.
#[inline]
#[must_use = "Use the byte."]
pub const fn first(input: &[u8; 32]) -> u8 {
    // SAFETY: The array contains at least one initialized byte.
    unsafe { byte(input.as_ptr()) }
}"""
TRAITS = """/// Base channel.
pub trait Base {
    /// Returns the base channel number.
    fn channel(&self) -> u8 { 0 }
}
impl Base for bool {}
/// Extended channel.
pub trait Extra: Base {
    /// Returns the extended channel number.
    fn extended(&self) -> u8 { 1 }
}
impl Extra for bool {}"""
SUSPEND = """/// An exclusive lock that must be released before suspension.
#[must_not_suspend]
#[derive(Debug)]
pub struct Guard;
impl Drop for Guard {
    fn drop(&mut self) {}
}
/// Waits for an event after releasing the guard.
pub async fn wait() {
    let guard = Guard;
    drop(guard);
    core::future::pending::<()>().await;
}"""
READ_POINTER = """/// Checks the address in `ptr` without reading memory.
#[inline]
#[must_use = "Use the result."]
pub const fn check(ptr: *const u8) -> bool {
    ptr.is_null()
}"""


@dataclass(frozen=True)
class Probe:
    """One edit to the source or member manifest with exact expected diagnoses."""

    route: str
    expected: tuple[str, ...]
    original: str
    replacement: str
    control: str

    def changed(self) -> str:
        if self.control.count(self.original) != 1 or self.original == self.replacement:
            raise ValueError(f"{self.expected}: mutation must change one unique site")
        return self.control.replace(self.original, self.replacement, 1)


def cases() -> tuple[Probe, ...]:
    """The shadowing resolution case produces two errors from one method rename."""
    shadow = "shadowing_supertrait_items"
    return (
        Probe(
            "check",
            ("unused_variables",),
            "extra }",
            "0 }",
            "/// Counts active slots.\npub fn count() -> u32 { let extra = 1; extra }",
        ),
        Probe(
            "check",
            ("let_underscore_drop",),
            "drop(String::new())",
            "let _ = String::new()",
            "/// Releases an empty string.\npub fn reset() { drop(String::new()); }",
        ),
        Probe(
            "check",
            ("implicit_provenance_casts",),
            "core::ptr::without_provenance(address)",
            "address as *const i32",
            "/// Converts `address` without dereferencing it.\n"
            "pub fn pointer(address: usize) -> *const i32 { core::ptr::without_provenance(address) }",
        ),
        Probe(
            "check",
            ("multiple_supertrait_upcastable",),
            "Bridge: Source",
            "Bridge: Source + Sink",
            "/// Input.\npub trait Source {}\n/// Output.\npub trait Sink {}\n"
            "/// A bridge between devices.\npub trait Bridge: Source {}",
        ),
        Probe(
            "check",
            ("must_not_suspend",),
            "drop(guard);\n    core::future::pending::<()>().await;",
            "core::future::pending::<()>().await;\n    drop(guard);",
            SUSPEND,
        ),
        Probe(
            "check",
            ("non_exhaustive_omitted_patterns",),
            "kind == std::io::ErrorKind::NotFound",
            "match kind { std::io::ErrorKind::NotFound => true, _ => false }",
            "/// Tests whether `kind` identifies a missing file.\n"
            "pub fn missing(kind: std::io::ErrorKind) -> bool { kind == std::io::ErrorKind::NotFound }",
        ),
        Probe("check", (shadow,), "fn extended", "fn channel", TRAITS),
        Probe(
            "check",
            (shadow, "resolving_to_items_shadowing_supertrait_items"),
            "fn extended",
            "fn channel",
            TRAITS + "\n/// Reads the active channel.\npub fn active() -> u8 { true.channel() }",
        ),
        Probe(
            "check",
            ("unmarked_unchecked_type_aliases",),
            "const COUNT: u32 = 4",
            "type Count = u32",
            "/// Pixel count.\npub const COUNT: u32 = 4;",
        ),
        Probe(
            "check",
            ("unqualified_local_imports",),
            "use crate::first",
            "use first",
            "/// Constants.\npub mod first {\n    /// Number of columns.\n    pub const COLUMNS: u8 = 8;\n}\n"
            "use crate::first::COLUMNS;\n/// Pixels per row.\npub const WIDTH: u8 = COLUMNS;",
        ),
        Probe(
            "clippy",
            ("clippy::missing_docs_in_private_items",),
            "/// Counts set bits in `value`.\n",
            "",
            PRIVATE,
        ),
        Probe(
            "clippy",
            ("clippy::missing_errors_doc",),
            "///\n/// # Errors\n/// Returns an error when `input` is zero.\n",
            "",
            ERRORS,
        ),
        Probe(
            "clippy",
            ("clippy::missing_panics_doc",),
            "///\n/// # Panics\n/// Panics on zero width.\n",
            "",
            PANICS,
        ),
        Probe(
            "clippy",
            ("clippy::missing_safety_doc",),
            "///\n/// # Safety\n/// The caller must provide a readable byte throughout the call.\n",
            "",
            SAFETY,
        ),
        Probe(
            "clippy",
            ("clippy::let_and_return",),
            "input.count_ones()",
            "let total = input.count_ones(); total",
            DOCUMENTED,
        ),
        Probe(
            "clippy",
            ("clippy::unreadable_literal",),
            "123_456",
            "123456",
            "/// Number of samples to process.\npub const SAMPLES: u32 = 123_456;",
        ),
        Probe(
            "clippy", ("clippy::missing_const_for_fn",), "const fn count", "fn count", DOCUMENTED
        ),
        Probe(
            "clippy",
            ("clippy::cargo_common_metadata",),
            'keywords = ["dashboard", "lint"]\n',
            "",
            PACKAGE,
        ),
        Probe(
            "clippy",
            ("clippy::unwrap_used",),
            'assert!(input > 0, "zero"); input.saturating_sub(1)',
            "input.checked_sub(1).unwrap()",
            "/// Returns the predecessor of `input`.\n///\n/// # Panics\n/// Panics when `input` is zero.\n"
            '#[inline]\n#[must_use = "Use the value."]\npub const fn read(input: u32) -> u32 { assert!(input > 0, "zero"); input.saturating_sub(1) }',
        ),
        Probe(
            "clippy",
            ("clippy::eq_op",),
            "input == 0",
            "input == input",
            '/// Tests for a zero `input`.\n#[inline]\n#[must_use = "Observe the comparison."]\n'
            "pub const fn equal(input: u32) -> bool { input == 0 }",
        ),
        Probe(
            "clippy",
            ("clippy::not_unsafe_ptr_arg_deref",),
            "ptr.is_null()",
            "// SAFETY: The required validity guarantee is deliberately absent in this compile-only negative case.\n    unsafe { *ptr == 0 }",
            READ_POINTER,
        ),
        Probe(
            "clippy",
            ("clippy::manual_contains",),
            "input.contains(&0)",
            "input.iter().any(|byte| *byte == 0)",
            '/// Checks for an unset byte in `input`.\n#[inline]\n#[must_use = "Observe the result."]\n'
            "pub fn check(input: &[u8]) -> bool { input.contains(&0) }",
        ),
        Probe(
            "check", ("cargo::manual_readme",), "[lints]", 'readme = "README.md"\n[lints]', PACKAGE
        ),
        Probe(
            "check",
            ("cargo::missing_lints_inheritance",),
            "[lints]\nworkspace = true\n",
            "",
            PACKAGE,
        ),
        Probe("doc", ("rustdoc::unescaped_backticks",), "`input`.", "`input.", DOCUMENTED),
        Probe(
            "doc",
            ("rustdoc::missing_doc_code_examples",),
            EXAMPLE,
            "/// Counts set bits in `input`.\n",
            DOCUMENTED,
        ),
        Probe(
            "example",
            ("missing visible use and nontrivial assertion for count",),
            "assert_eq!(dashboard_lint_probe::count(3), 2);",
            "let _count = dashboard_lint_probe::count(3);",
            DOCUMENTED,
        ),
        Probe("test", ("doctest assertion",), "count(3), 2", "count(3), 1", DOCUMENTED),
        Probe("fmt", ("doctest formatting",), "assert_eq!(", "assert_eq!  (", DOCUMENTED),
    )


GROUPS = {
    "clippy::let_and_return": "all",
    "clippy::unreadable_literal": "pedantic",
    "clippy::missing_const_for_fn": "nursery",
}


def source_cases() -> dict[str, str]:
    """Inert negative inputs for the actual source guard, never sent to rustc."""
    return {
        "forbidden allow": "#[allow(dead_code)]\nfn idle() {}",
        "stale expectation": '#[expect(clippy::unwrap_used, reason = "OLD")] fn idle() {}',
        "missing comment": '#[expect(clippy::unwrap_used, reason = "OLD")] fn read(item: Option<u8>) -> u8 { item.unwrap() }',
        "missing reason": "// CLIPPY-FP OLD\n#[expect(clippy::unwrap_used)] fn idle() {}",
        "unregistered ID": '// CLIPPY-FP OLD\n#[expect(clippy::unwrap_used, reason = "OLD")] fn idle() {}',
        "broad scope": '#![expect(clippy::pedantic, reason = "OLD")]',
        "second hidden hit": '#[expect(clippy::unwrap_used, reason = "OLD")] fn read(pair: (Option<u8>, Option<u8>)) -> (u8,u8) { (pair.0.unwrap(), pair.1.unwrap()) }',
    }


def source_checks(directory: Path, header: str) -> list[dict[str, object]]:
    """Apply the same token pass to disposable files with no registered sites in the fixture."""
    rows: list[dict[str, object]] = []
    path = directory / "fixture/src/lib.rs"
    for label, bad in source_cases().items():
        expected = (
            "forbidden allow attribute"
            if label == "forbidden allow"
            else rust_suppressions.EXPECT_ERROR
        )
        for phase in ("control", "mutation", "restored"):
            body = bad if phase == "mutation" else DOCUMENTED
            path.write_text(header + body + "\n", encoding="utf-8")
            issues = [
                item.message
                for item in rust_suppressions.inspect(path, path.read_text(encoding="utf-8"))
            ]
            row: dict[str, object] = {
                "guard": "rust_suppressions.inspect",
                "case": label,
                "phase": phase,
                "findings": issues,
                "source_sha256": hashlib.sha256(path.read_bytes()).hexdigest(),
            }
            if issues != ([expected] if phase == "mutation" else []):
                row["error"] = f"{label} {phase}: unexpected findings {issues}"
            rows.append(row)
    return rows


def policies() -> dict[str, bytes]:
    """Take a fresh snapshot so concurrent changes invalidate the run."""
    return {name: (ROOT / name).read_bytes() for name in POLICY}


def prepare(directory: Path, inputs: Mapping[str, bytes]) -> str:
    """Create one offline member with the real lint tables and host crate attributes."""
    for path in CONFIGS:
        target = directory / path
        target.parent.mkdir(exist_ok=True)
        target.write_bytes(inputs[path])
    source = inputs["Cargo.toml"].decode().replace("\r\n", "\n")
    start = source.index("[workspace.lints.rust]")
    section = source[start:]
    lints = tomllib.loads(source)["workspace"]["lints"]
    if tomllib.loads(section) != {"workspace": {"lints": lints}}:
        raise ValueError("unexpected settings alongside workspace lint tables")
    manifest = '[workspace]\nresolver = "2"\nmembers = ["fixture"]\n\n' + section
    (directory / "Cargo.toml").write_text(manifest, encoding="utf-8")
    member = directory / "fixture"
    (member / "src").mkdir(parents=True)
    (member / "README.md").write_text("# Disposable dashboard lint checks\n", encoding="utf-8")
    (member / "Cargo.toml").write_text(PACKAGE, encoding="utf-8")
    header = inputs[HEADER].decode().replace("\r\n", "\n").partition("//!")[0]
    if not header.startswith("#![feature(") or "rustdoc_missing_doc_code_examples" not in header:
        raise ValueError("missing crate-level gates in the host policy")
    inventory = json.loads(inputs["docs/validation/rust-lint-inventory.json"])
    expected_header = (
        "#![feature(" + ",".join(sorted(rust_examples.GATES)) + ")]"
        "#![cfg_attr(doc,feature(rustdoc_missing_doc_code_examples))]"
        "#![cfg_attr(doc,deny(rustdoc::missing_doc_code_examples))]"
        "#![doc(test(attr(deny(warnings))))]"
        "#![deny(" + ",".join(inventory["roots"][HEADER]) + ")]"
    )
    if re.sub(r"\s+", "", header) != expected_header:
        raise ValueError("the policy header must contain only reviewed attributes")
    if tomllib.loads(inputs[".cargo/config.toml"].decode()) != {"build": {"warnings": "deny"}}:
        raise ValueError("unexpected build config for isolated probes")
    if inventory["pin"]["channel"] != rust_matrix.toolchain(None):
        raise ValueError("probe pin differs from lint inventory")
    required = {code for probe in cases() for code in probe.expected}
    for gate, codes in rust_examples.GATES.items():
        if gate not in header or not required.issuperset(codes):
            raise ValueError(f"unexercised gate {gate}")
    for key in rust_examples.CARGO_CHECKS:
        if lints["clippy"].get(key) != "deny" or inventory["tools"]["clippy"][key]["via"] != key:
            raise ValueError(f"missing individual Cargo check {key}")
    for code, group in GROUPS.items():
        key = code.split("::")[1]
        entry = inventory["tools"]["clippy"][key]
        if (
            key in lints["clippy"]
            or entry["via"] != group
            or entry["level"] != "deny"
            or lints["clippy"][group]["level"] != "deny"
        ):
            raise ValueError(f"{code} is no longer an unlisted member of {group}")
    prefix = header + "//! Temporary verification of dashboard lint behavior.\n\n"
    (member / "src/lib.rs").write_text(prefix, encoding="utf-8")
    return prefix


def command(route: str) -> list[str]:
    """Use only the normal selector, offline resolution and diagnostic format."""
    if route == "fmt":
        # Rustfmt can prepend ANSI codes to diff markers on hosted Windows
        # even with CARGO_TERM_COLOR=never. Keep the two-line check exact.
        return ["cargo", "fmt", "--all", "--", "--check", "--color", "never"]
    if route == "test":
        return ["cargo", "test", "--offline", "--locked", "--doc"]
    if route == "example":
        route = "doc"
    if route not in {"doc", "clippy", "check"}:
        raise ValueError(f"unknown probe route {route}")
    args = ["cargo", route, "--offline", "--locked", "--message-format=json"]
    if route == "doc":
        args.append("--no-deps")
    return args


def diagnostics(stdout: str, expected: tuple[str, ...]) -> None:
    """Require the emitted error, owning crate and span. Reject incidental errors."""
    actual: list[str] = []
    completed: list[bool] = []
    artifact = False
    for line in stdout.splitlines():
        record = json.loads(line)
        if record["reason"] == "build-finished":
            completed.append(record["success"])
        elif record["reason"] == "compiler-artifact" and record["target"]["name"] == CRATE:
            artifact = True
        elif record["reason"] == "compiler-message":
            message = record["message"]
            if message["level"] not in {"error", "warning", "failure-note"}:
                continue
            code = (message["code"] or {}).get("code")
            if message["level"] != "error" or not code or record["target"]["name"] != CRATE:
                raise ValueError(f"unrelated diagnostic: {message['message']}")
            if not any(span["is_primary"] for span in message["spans"]):
                raise ValueError(f"{code} has no primary span")
            if (
                code in GROUPS
                and f"implied by `-D clippy::{GROUPS[code]}`" not in message["rendered"]
            ):
                raise ValueError(f"{code} was not denied by its group")
            actual.append(code)
    if (
        sorted(actual) != sorted(expected)
        or completed != [not expected]
        or (not expected and not artifact)
    ):
        raise ValueError(
            f"expected {expected}, got {actual}, completion {completed}, artifact {artifact}"
        )


def example_errors(source: str) -> list[str]:
    """Inspect the same documented function and visible example that rustdoc rendered."""
    docs = "\n".join(
        row.removeprefix("///").removeprefix(" ")
        for row in source.splitlines()
        if row.startswith("///")
    )
    item = rust_examples.Contract("count", "function", "fixture/src/lib.rs", docs, True)
    (block,) = rust_examples.blocks(docs)
    if not block.example:
        raise ValueError("example is no longer under # Examples")
    return rust_examples.inspect_example(item, block, CRATE)


def verify(probe: Probe, changed: bool, result: rust_matrix.Capture, source: str) -> None:
    """Reject warning-only, unrelated compiler, skipped, empty or failed controls."""
    expected = probe.expected if changed else ()
    stdout = result.stdout.decode("utf-8")
    stderr = result.stderr.decode("utf-8")
    if expected == ("cargo::missing_lints_inheritance",):
        # Without inheritance this native lint falls back to warn. Cargo's own
        # build.warnings setting must reject it even if rustc only issued warnings.
        if (
            result.code != 101
            or result.error
            or "warning: missing `[lints]` to inherit `[workspace.lints]`" not in stderr
            or "`cargo::missing_lints_inheritance` is set to `warn` by default" not in stderr
            or "error: warnings are denied by `build.warnings` configuration" not in stderr
            or not re.search(r"fixture[/\\]Cargo.toml", stderr)
        ):
            raise ValueError("missing native inheritance warning or build.warnings failure")
        for line in stdout.splitlines():
            event = json.loads(line)
            if event["reason"] == "compiler-message" and (
                event["message"]["level"] != "warning"
                or event["message"]["code"]["code"] != "unused_features"
            ):
                raise ValueError("unexpected compiler diagnostic during manifest probe")
        return
    if result.error or result.code is None or re.search(r"(?m)^\s*warning(?:\[|:)", stderr):
        raise ValueError(result.error or stderr[-1000:])
    if probe.route == "example":
        diagnostics(stdout, ())
        if result.code or tuple(example_errors(source)) != expected:
            raise ValueError("example guard did not independently verify the expected behavior")
    elif probe.route == "test":
        summary = "FAILED. 0 passed; 1 failed" if changed else "ok. 1 passed; 0 failed"
        if (
            result.code != (101 if changed else 0)
            or f"test result: {summary}; 0 ignored; 0 measured; 0 filtered out" not in stdout
            or not re.search(r"src[/\\]lib.rs - count \(line \d+\)", stdout)
            or (
                changed
                and (
                    "assertion `left == right` failed" not in stdout
                    or "left: 2" not in stdout
                    or "right: 1" not in stdout
                )
            )
        ):
            raise ValueError("unexpected doctest result or assertion")
    elif probe.route == "fmt":
        delta = [line for line in stdout.splitlines() if line.startswith(("+", "-"))]
        expected_diff = (
            [
                "-/// assert_eq!  (dashboard_lint_probe::count(3), 2);",
                "+/// assert_eq!(dashboard_lint_probe::count(3), 2);",
            ]
            if changed
            else []
        )
        if result.code != int(changed) or delta != expected_diff:
            raise ValueError(f"unexpected formatting changes: {delta}")
    elif expected == ("cargo::manual_readme",):
        if (
            result.code != 101
            or "error: explicit `package.readme` can be inferred" not in stderr
            or "`cargo::manual_readme` is set to `deny`" not in stderr
            or not re.search(r"fixture[/\\]Cargo.toml:\d+:\d+", stderr)
            or "due to 1 previous error" not in stderr
        ):
            raise ValueError("expected native cargo::manual_readme manifest rejection")
    else:
        if result.code != (101 if changed else 0):
            raise ValueError(f"unexpected command exit {result.code}")
        diagnostics(stdout, expected)


def process(directory: Path, env: Mapping[str, str], args: Sequence[str]) -> rust_matrix.Capture:
    """Capture both streams under a bounded child tree, without running a device runner."""
    result = run_bounded(
        args,
        cwd=directory,
        env=env,
        timeout=120,
        stdout_limit=4 * 1024 * 1024,
        stderr_limit=1024 * 1024,
        on_stderr=lambda _: None,
    )
    return rust_matrix.Capture(result.returncode, result.stdout, result.stderr)


def run_probe(
    directory: Path, env: Mapping[str, str], header: str, probe: Probe
) -> list[dict[str, object]]:
    """Recreate source before every phase and restore even on diagnostic failure."""
    manifest = directory / "fixture/Cargo.toml"
    library = directory / "fixture/src/lib.rs"
    args = command(probe.route)
    rows: list[dict[str, object]] = []
    for phase in ("control", "mutation", "restored"):
        changed = phase == "mutation"
        if changed and rows[0].get("error"):
            continue
        body = probe.changed() if changed else probe.control
        if probe.control == PACKAGE:
            contents, source = body, header
        else:
            contents, source = PACKAGE, header + body + "\n"
        if probe.route == "test" and source not in {
            header + DOCUMENTED + "\n",
            header + DOCUMENTED.replace("count(3), 2", "count(3), 1") + "\n",
        }:
            raise ValueError("runtime probes are limited to the known counting example")
        manifest.write_text(contents, encoding="utf-8")
        library.write_text(source, encoding="utf-8")
        row: dict[str, object] = {
            "expected": list(probe.expected),
            "phase": phase,
            "command": args,
            "source_sha256": hashlib.sha256(library.read_bytes()).hexdigest(),
            "manifest_sha256": hashlib.sha256(manifest.read_bytes()).hexdigest(),
        }
        try:
            result = process(directory, env, args)
            row.update(
                exit=result.code, stdout=result.stdout.decode(), stderr=result.stderr.decode()
            )
            verify(probe, changed, result, source)
        except (ValueError, KeyError, TypeError, OSError, subprocess.SubprocessError) as error:
            row["error"] = str(error)
        rows.append(row)
    return rows


def restored_examples(
    directory: Path, env: Mapping[str, str], header: str
) -> list[dict[str, object]]:
    """Run the formatter, regenerate docs and execute only the restored example."""
    manifest = directory / "fixture/Cargo.toml"
    library = directory / "fixture/src/lib.rs"
    expected_source = header + DOCUMENTED + "\n"
    if manifest.read_text(encoding="utf-8") != PACKAGE:
        raise ValueError("fixture manifest was not restored")
    rows: list[dict[str, object]] = []
    for route in ("fmt", "doc", "test"):
        if library.read_text(encoding="utf-8") != expected_source:
            raise ValueError("doctest restoration or formatting changed the verified source")
        args = ["cargo", "fmt", "--all"] if route == "fmt" else command(route)
        result = process(directory, env, args)
        row: dict[str, object] = {
            "phase": "restored-examples",
            "command": args,
            "source_sha256": hashlib.sha256(library.read_bytes()).hexdigest(),
            "exit": result.code,
            "stdout": result.stdout.decode(),
            "stderr": result.stderr.decode(),
        }
        try:
            verify(
                next(case for case in cases() if case.route == route),
                False,
                result,
                expected_source,
            )
        except (ValueError, KeyError, TypeError) as error:
            row["error"] = str(error)
        rows.append(row)
    return rows


def run() -> tuple[list[dict[str, object]], dict[str, str]]:
    """Execute the full suite in a disposable, offline, dependency-free workspace."""
    inputs = policies()
    rows: list[dict[str, object]] = []
    with tempfile.TemporaryDirectory(prefix="rust-probes-") as tmp:
        directory = Path(tmp)
        prefix = prepare(directory, inputs)
        env = rust_matrix.environment(rust_matrix.toolchain(None), os.environ)
        env.update(
            CARGO_HOME=str(directory / "cargo-home"), CARGO_TARGET_DIR=str(directory / "target")
        )
        lock = process(directory, env, ["cargo", "generate-lockfile", "--offline"])
        if lock.code or lock.stderr.strip():
            raise ValueError(f"offline lock generation failed: {lock.stderr.decode()[-1000:]}")
        for probe in cases():
            result = run_probe(directory, env, prefix, probe)
            errors = [row for row in result if row.get("error")]
            print("FAIL" if errors else "PASS", *probe.expected, flush=True)
            for row in errors:
                print(row["phase"], row["error"], file=sys.stderr)
            rows.extend(result)
        guard_results = source_checks(directory, prefix)
        rows.extend(guard_results)
        restored = restored_examples(directory, env, prefix)
        rows.extend(restored)
        for row in [*guard_results, *restored]:
            if row.get("error"):
                print(row["error"], file=sys.stderr)
    if inputs != policies():
        raise ValueError("policy changed during probes")
    return rows, {name: hashlib.sha256(data).hexdigest() for name, data in inputs.items()}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--report", type=Path, help="new JSON receipt, including command output")
    args = parser.parse_args()
    rows, digests = run()
    if args.report:
        with args.report.open("x", encoding="utf-8") as file:
            json.dump({"inputs": digests, "results": rows}, file, indent=2)
    expected = 3 * (len(cases()) + len(source_cases())) + 3
    if any("error" in row for row in rows) or len(rows) != expected:
        return 1
    print(
        f"Passed {len(cases())} tool probes, {len(source_cases())} source probes and restored examples."
    )
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (ValueError, KeyError, TypeError, OSError, subprocess.SubprocessError) as failure:
        print(f"Rust probe failure: {failure}", file=sys.stderr)
        raise SystemExit(1) from failure
