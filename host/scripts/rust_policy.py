"""Verify the frozen Rust policy without running project binaries or device runners."""

from collections.abc import Mapping, Sequence
from dataclasses import asdict
import hashlib
import json
from pathlib import Path
import re
import sys
import tomllib

from owned_process import run_bounded
import rust_examples
import rust_matrix as matrix
import rust_suppressions
from script_values import string_value

ROOT = matrix.ROOT
INVENTORY = "docs/validation/rust-lint-inventory.json"
STANDING = "## Standing rule for every change"
FIXTURE = "host/tests/fixtures/rp2040_di_abi.rs"
WORKFLOW = ".github/workflows/ci.yml"
COMMAND = "python host/scripts/verify_rust.py"
MIGRATION_BASE = "c1a546d5de90587d35e45785bd261b241568a4eb"
# Bootstrap anchors, independently compared with the trusted revision thereafter.
RULES_HASH = "1c21c0ae79f4344eeacc7755cea5f521b9e493cb76365bdb01890fb5b19b7da2"
REGISTRY_HASH = "b85924f0beab2a58f0da4731477a359be8249e16d228680655cd1eaebadab268"
TARGET_HASH = "f189395f4ccc856a174f20d139564a9a12c7170ce733602f2dd96c1ec094298b"
# Cargo metadata omits custom harness selection and profile overrides.
# Bind those inputs independently of the resolved target/feature graph.
MANIFEST_HASH = "711b99424f49e322f6f30c22c26c7a936c485cb055885175c45852a2c1b77d22"
FROZEN = {
    "firmware/.cargo/config.toml": "4ea8a4f4f9287a94768e00d1d0da58d329322bf3741acaa9660c773d0dedf776",
    "rustfmt.toml": "9ac522f266c714dc5d2d8a1b8f977fe6b46c4d4ace8bc5ef50853fe58bc72df7",
    INVENTORY: REGISTRY_HASH,
}
GROUPS = {
    "rustc": ("warnings",),
    "clippy": ("all", "pedantic", "nursery"),
    "rustdoc": ("all",),
    "cargo": ("default",),
}
PINS = ("rust-toolchain.toml", "host/rust-toolchain.toml", "firmware/rust-toolchain.toml")
CHECKERS = (
    "verify_rust",
    "rust_release",
    "rust_policy",
    "rust_examples",
    "rust_matrix",
    "rust_probes",
    "rust_suppressions",
    "rust_abi",
)
POLICY_INPUTS = (
    *FROZEN,
    *PINS,
    "AGENTS.md",
    "LINT_POLICY.md",
    "clippy.toml",
    ".cargo/config.toml",
    WORKFLOW,
    "host/scripts/benchmark_environment.py",
    "host/scripts/owned_process.py",
    "firmware/scripts/script_values.py",
    *(f"host/scripts/{name}.py" for name in CHECKERS),
)
Registry = dict[str, dict[str, dict[str, object]]]


def sha(text: str) -> str:
    """Compare Git text independent of Windows checkout line endings."""
    return hashlib.sha256(text.replace("\r\n", "\n").encode()).hexdigest()


def read(root: Path, name: str) -> str:
    """Fail on missing, symlinked or escaping policy inputs."""
    path = root / name
    if path.is_symlink() or not path.resolve(strict=True).is_relative_to(root):
        raise ValueError(f"{name}: policy input outside checkout")
    return path.read_text(encoding="utf-8")


def standing(text: str) -> str:
    """Extract the mandatory section including the local command."""
    if text.count(STANDING) != 1:
        raise ValueError("missing or duplicate standing rules in AGENTS.md")
    start = text.index(STANDING)
    return text[start:].split("\n## ", 1)[0].rstrip()


def git(root: Path, *args: str) -> bytes:
    """Read Git objects without modifying another branch, worktree or index."""
    result = run_bounded(["git", *args], cwd=root, timeout=60, stdout_limit=16 * 1024 * 1024)
    if result.returncode:
        raise ValueError(f"Git {args[0]} failed")
    return result.stdout


def trusted(root: Path, base: str) -> str:
    """Compare guard implementation with a resolved base, never candidate manifests alone."""
    if not re.fullmatch(r"[a-f0-9]{40}", base):
        raise ValueError("expected full trusted base commit ID")
    names = set(git(root, "ls-tree", "-r", "--name-only", "-z", base).decode().split("\0"))
    if INVENTORY not in names:
        # The migration parent has no guard. A partial guard must not cause
        # a later change to be treated as a first install.
        if base != MIGRATION_BASE or {"LINT_POLICY.md", "host/scripts/verify_rust.py"} & names:
            raise ValueError("only the original migration parent may bootstrap the policy")
        return "bootstrap"
    tests = sorted(name for name in names if re.fullmatch(r"host/scripts/test_rust_\w+\.py", name))
    for name in (*POLICY_INPUTS, *tests):
        previous = git(root, "show", f"{base}:{name}").decode()
        current = read(root, name)
        if name == "AGENTS.md":
            previous, current = standing(previous), standing(current)
        if sha(previous) != sha(current):
            raise ValueError(f"{name}: trusted Rust controls changed, independent review required")
    return "matched"


def load_registry(root: Path) -> Registry:
    """Load only the reviewed registry. A candidate cannot delete its own obligation."""
    text = read(root, INVENTORY)
    if sha(text) != REGISTRY_HASH:
        raise ValueError(f"{INVENTORY}: unreviewed registry change")
    tools: Registry = json.loads(text)["tools"]
    if set(tools) != set(GROUPS):
        raise ValueError("missing lint namespace")
    return tools


def tables(registry: Registry, *, host: bool) -> dict[str, dict[str, object]]:
    """Expand the mandatory groups and additive decisions into exact Cargo keys."""
    expected: dict[str, dict[str, object]] = {}
    for tool, rules in registry.items():
        table: dict[str, object] = {
            group: {"level": "deny", "priority": -1} for group in GROUPS[tool]
        }
        for name, row in rules.items():
            via = row["via"]
            if via == "owner-policy":
                if (
                    (tool, name) != ("clippy", "multiple_crate_versions")
                    or row["level"] != "unselected"
                    or row["default"] != "allow"
                    or not row.get("evidence")
                ):
                    raise ValueError(f"unreviewed exclusion of {tool}::{name}")
                continue
            if via == "incompatible":
                if not row.get("evidence"):
                    raise ValueError(f"unsupported omission of {tool}::{name}")
                continue
            if row["level"] != "deny":
                raise ValueError(f"{tool}::{name} requires deny")
            if via == "default-deny":
                if row["default"] != "deny":
                    raise ValueError(f"{tool}::{name} is not denied by default")
                continue
            if via == name and name not in table:
                if row["scope"] == "all" or (name == "non_kebab_case_bins" and not host):
                    table[name] = "deny"
                continue
            group = "default" if tool == "clippy" and via == "all" else via
            if via not in table or (via != name and group not in list_of_names(row["groups"])):
                raise ValueError(f"{tool}::{name} not covered by {via}")
        expected["rust" if tool == "rustc" else tool] = table
    if host:
        expected["rust"]["unexpected_cfgs"] = {
            "level": "deny",
            "check-cfg": ['cfg(feature, values("ngm-collector"))'],
        }
    return expected


def list_of_names(value: object) -> list[str]:
    """Accept only a list of strings from the sealed inventory."""
    if not isinstance(value, list):
        raise ValueError("expected list of policy names")
    return [string_value(name, "expected policy name") for name in value]


def header(levels: list[str], registry: Registry, fixture: bool) -> str:
    """Match the reviewed leading attributes, before any conditional application code."""
    gates = "#![feature(" + ",".join(sorted(rust_examples.GATES)) + ")]"
    gates += (
        "#![cfg_attr(doc,feature(rustdoc_missing_doc_code_examples))]"
        "#![cfg_attr(doc,deny(rustdoc::missing_doc_code_examples))]"
        "#![doc(test(attr(deny(warnings))))]"
    )
    if fixture:
        levels = [
            *levels,
            *sorted(
                name
                for name, row in registry["rustc"].items()
                if row["default"] == "allow"
                and row["level"] == "deny"
                and name != "unsafe_code"
                and name not in levels
            ),
        ]
    return gates + ("#![deny(" + ",".join(levels) + ")]" if levels else "")


def policy(root: Path) -> None:
    """Check policy files, inherited lints and each independently compiled root."""
    if sha(standing(read(root, "AGENTS.md"))) != RULES_HASH:
        raise ValueError("AGENTS.md: standing rules or verification command changed")
    for path, digest in FROZEN.items():
        if sha(read(root, path)) != digest:
            raise ValueError(f"{path}: unreviewed policy change")
    registry = load_registry(root)
    inventory = json.loads(read(root, INVENTORY))
    if tomllib.loads(read(root, "clippy.toml")) != {
        "check-private-items": True,
        "missing-docs-in-crate-items": False,
        "missing-docs-allow-unused": False,
    }:
        raise ValueError("clippy.toml: unexpected options")
    if tomllib.loads(read(root, ".cargo/config.toml")) != {"build": {"warnings": "deny"}}:
        raise ValueError("Cargo warnings or build inputs changed")
    for path in PINS:
        pin = tomllib.loads(read(root, path))["toolchain"]
        components = {"clippy", "rustfmt"}
        if path.startswith("firmware/"):
            components.add("llvm-tools-preview")
            if pin.get("targets") != [matrix.ARM]:
                raise ValueError("missing M33 toolchain target")
        if pin["channel"] != inventory["pin"]["channel"] or not components.issubset(
            pin["components"]
        ):
            raise ValueError(f"{path}: wrong toolchain")
    ci = read(root, WORKFLOW)
    pins = set(re.findall(r"(?m)^\s+toolchain:\s*(\S+)", ci))
    if pins != {inventory["pin"]["channel"]} or any(
        ci.splitlines().count("            " + COMMAND + " " + mode) != 1
        for mode in ("--quick", "--preflight")
    ):
        raise ValueError("CI command or toolchain changed")
    for path in inventory["workspaces"]:
        actual = tomllib.loads(read(root, path))["workspace"]["lints"]
        required = tables(registry, host=path == "host/Cargo.toml")
        if actual != required:
            changes = [
                f"{tool}.{name}"
                for tool, table in required.items()
                for name, rule in table.items()
                if actual.get(tool, {}).get(name) != rule
            ]
            raise ValueError(f"{path}: changed lint levels or groups {changes}")
    for path in inventory["members"]:
        if tomllib.loads(read(root, path)).get("lints") != {"workspace": True}:
            raise ValueError(f"{path}: missing workspace inheritance")
    sections = {"profile", "package", "lib", "bin", "example", "bench", "test"}
    plans = {
        name: {
            key: value for key, value in tomllib.loads(read(root, name)).items() if key in sections
        }
        for name in {*inventory["members"], *inventory["workspaces"]}
    }
    if sha(json.dumps(plans, sort_keys=True)) != MANIFEST_HASH:
        raise ValueError("unreviewed Cargo profile, package or harness selection")
    for path, levels in inventory["roots"].items():
        source = read(root, path)
        prefix = header(levels, registry, path == FIXTURE)
        if not re.sub(r"\s+", "", source[:4096]).startswith(prefix):
            raise ValueError(f"{path}: missing or changed lint gates or per-root denies")


def coverage(root: Path, members: Sequence[matrix.Package]) -> None:
    """Compare Cargo target flags, feature edges, edition and source paths to the freeze."""
    inventory = json.loads(read(root, INVENTORY))
    roots = {target.path for member in members for target in member.targets}
    if roots | {FIXTURE} != set(inventory["roots"]):
        raise ValueError("Cargo targets and per-root policy differ")
    if sha(json.dumps([asdict(package) for package in members], sort_keys=True)) != TARGET_HASH:
        raise ValueError(
            "Cargo package, feature or target selection differs from the reviewed matrix"
        )
    names = (
        git(root, "ls-files", "-z", "--cached", "--others", "--exclude-standard")
        .decode()
        .split("\0")
    )
    manifests = {name for name in names if Path(name).name == "Cargo.toml"}
    vendor = {f"firmware/vendor/{name}/Cargo.toml" for name in rust_suppressions.VENDOR_DIGESTS}
    if manifests != {*inventory["workspaces"], *inventory["members"], *vendor}:
        raise ValueError("new or missing Cargo manifest")
    settings = {
        name
        for name in names
        if Path(name).name
        in {
            "clippy.toml",
            ".clippy.toml",
            "rustfmt.toml",
            ".rustfmt.toml",
            "rust-toolchain.toml",
            "rust-toolchain",
        }
        or name.endswith((".cargo/config", ".cargo/config.toml"))
    }
    if settings != {
        *PINS,
        "rustfmt.toml",
        "clippy.toml",
        ".cargo/config.toml",
        "firmware/.cargo/config.toml",
        "firmware/vendor/cyw43/rustfmt.toml",
        "firmware/vendor/trouble-host/rustfmt.toml",
    }:
        raise ValueError("unreviewed Rust configuration or toolchain file")


def listing(registry: Registry, tool: str, edition: str, text: str) -> None:
    """Reconcile the live driver output with every frozen default and group membership."""
    prefix = "" if tool == "rustc" else f"{tool}::"
    levels = {
        name.removeprefix(prefix).replace("-", "_"): level
        for name, level in re.findall(r"^\s*([a-z0-9:-]+)\s+(allow|warn|deny|forbid)\s", text, re.M)
        if name.startswith(prefix)
    }
    groups: dict[str, set[str]] = {}
    for key, body in re.findall(
        r"^\s*([a-z0-9:-]+)  ([a-z0-9:,-]+(?:, [a-z0-9:-]+)*)$", text, re.M
    ):
        if key.startswith(prefix) and key not in {"name", "----"}:
            groups[key.removeprefix(prefix).replace("-", "_")] = {
                name.removeprefix(prefix).replace("-", "_") for name in body.split(", ")
            }
    if tool == "rustc":
        groups["warnings"] = {
            name for name, level in levels.items() if level == "warn" and name != "warnings"
        }
    expected = registry[tool]
    if levels.keys() != expected.keys():
        raise ValueError(f"{tool}: unreviewed lint names {levels.keys() ^ expected.keys()}")
    for name, row in expected.items():
        membership = sorted(group for group, names in groups.items() if name in names)
        wanted = set(list_of_names(row["groups"]))
        if tool == "rustc" and name != "warnings" and edition == "2021":
            wanted.discard("warnings")
            if row.get("edition2021", row["default"]) == "warn":
                wanted.add("warnings")
        if levels[name] != row.get("edition" + edition, row["default"]) or membership != sorted(
            wanted
        ):
            raise ValueError(f"{tool}::{name} ({edition}) changed default or groups")


def live(out: Path, host: str, env: Mapping[str, str]) -> None:
    """Verify every edition/triple listing and the exact binary and native Cargo identities."""
    registry = load_registry(ROOT)
    data = json.loads(read(ROOT, INVENTORY))
    pin = data["pin"]

    def query(cwd: str, *argv: str) -> str:
        result = matrix.execute(argv, cwd, env)
        if (
            result.code
            or result.code is None
            or matrix.WARNING.search(result.stderr.decode("utf-8", "replace"))
        ):
            raise ValueError(f"{cwd} {argv}: tool failed or warned")
        return result.stdout.decode().replace("\r\n", "\n").strip("\n")

    for cwd in matrix.WORKSPACES:
        if not query(cwd, "rustup", "show", "active-toolchain").startswith(
            f"{pin['channel']}-{host} "
        ):
            raise ValueError(f"{cwd}: unreviewed active compiler")
        for tool, flags in {
            "rustc": ("-Vv",),
            "cargo": ("-Vv",),
            "rustdoc": ("--version",),
            "clippy": ("clippy", "--version"),
            "rustfmt": ("--version",),
        }.items():
            actual = query(cwd, "cargo" if tool == "clippy" else tool, *flags)
            if actual.splitlines()[0] != pin[tool] or (
                tool in {"rustc", "cargo"}
                and f"commit-hash: {pin[tool + '_commit']}\n" not in actual
            ):
                raise ValueError(f"{cwd}: {tool} differs from pinned registry")
        config = tomllib.loads(
            read(ROOT, "firmware/.cargo/config.toml" if cwd == "firmware" else ".cargo/config.toml")
        )
        for section in ("build", "target") if cwd == "firmware" else ("build",):
            effective = json.loads(
                query(
                    cwd,
                    "cargo",
                    "-Z",
                    "unstable-options",
                    "config",
                    "get",
                    section,
                    "--format",
                    "json",
                )
            )
            if effective != {section: config[section]}:
                raise ValueError(f"{cwd}: unreviewed effective Cargo {section} options")
    if not {matrix.WASM, matrix.ARM, "thumbv6m-none-eabi", host} <= set(
        query(".", "rustup", "target", "list", "--installed").split()
    ):
        raise ValueError("install required Wasm and ARM targets")
    for target in data["targets"]:
        for edition in ("2021", "2024"):
            for tool in ("rustc", "clippy", "rustdoc"):
                driver = "clippy-driver" if tool == "clippy" else tool
                text = query(
                    ".",
                    "rustup",
                    "run",
                    pin["channel"],
                    driver,
                    "--edition",
                    edition,
                    "--target",
                    target,
                    "-W",
                    "help",
                )
                (out / f"{driver}-{edition}-{target}.txt").write_text(text, encoding="utf-8")
                listing(registry, tool, edition, text)


def snapshot(root: Path) -> str:
    """Bind the entire candidate including tracked files and new visible inputs."""
    state = hashlib.sha256()
    for raw in sorted(
        git(root, "ls-files", "-z", "--cached", "--others", "--exclude-standard").split(b"\0")
    ):
        if raw:
            path = root / raw.decode()
            if path.is_symlink() or not path.resolve(strict=True).is_relative_to(root):
                raise ValueError("unsafe source path")
            with path.open("rb") as stream:
                state.update(raw + b"\0" + hashlib.file_digest(stream, "sha256").digest())
    return state.hexdigest()


if __name__ == "__main__":
    try:
        policy(ROOT)
    except (ValueError, KeyError, OSError) as exc:
        sys.exit(f"Policy drift: {exc}")
    print("Rust policy inputs match the reviewed freeze.")
