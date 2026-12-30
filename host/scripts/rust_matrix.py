"""Plan or run locked Rust verification without ever starting a device runner.

Run `python host/scripts/rust_matrix.py plan` to enumerate the strict jobs.
Use `baseline` before migration or `strict` on the final tree. A new directory
contains plan.json, results.jsonl, diagnostics.jsonl.gz and content-addressed
stdout/stderr logs. --only globs and one-based --shard I/N are partial runs.
Nobody can supply a command or edit a stored plan to change what runs.
"""

import argparse
from collections.abc import Callable, Iterable, Iterator, Mapping, Sequence
from dataclasses import asdict, dataclass, field, replace
from datetime import datetime, timezone
from fnmatch import fnmatchcase
import gzip
import hashlib
import itertools
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time
import tomllib
from typing import TextIO

from benchmark_environment import ENV_PREFIXES
from owned_process import run_bounded

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "firmware/scripts"))
WORKSPACES = (".", "host", "configurator", "studio-helper", "firmware")
PICO = "dashboard-pico2"
PROBE = "dashboard-ble-probe"
ARM = "thumbv8m.main-none-eabihf"
WASM = "wasm32-unknown-unknown"
SHARED = {"dashboard-build-profiles", "dashboard-config", "dashboard-core"}
WEB = SHARED | {
    "dashboard-helper-protocol",
    "dashboard-config-tools",
    "dashboard-startup-tools",
    "dashboard-configurator",
}
BACKENDS = ("demo", "ble-obd", "longan-rx12")
OPTIONS = ("frame-trace", "te-trace", "target-bench", "serial-display", "full-frame")
PROBE_CLOCK = "cpu280-spi70-1v30"
CUSTOM = {
    "DASHBOARD_CPU_HZ": "50000000",
    "DASHBOARD_SPI_HZ": "25000000",
    "DASHBOARD_VSEL_MV": "1100",
}
OUTPUT_LIMIT = 64 * 1024 * 1024
CRITERION = {
    "host/benches/dashboard_perf.rs",
    "host/benches/ble_protocol.rs",
    "configurator/benches/artwork_readiness.rs",
}
GENERATORS = {
    "firmware/pico2/build.rs": "clock_profile.rs",
    "firmware/ble-probe/build.rs": "probe_identity.rs",
}

# Windows libtest counts by source. Paths and minima come from c1a546d5
# plus the reviewed regressions, never from the candidate's own test output.
# Workspace feature unification enables JSON. Standalone default builds
# legitimately have five empty JSON-only suites, checked again with JSON.
ROOT_SUITES = {
    "dashboard-build-profiles": {"lib": 2, "resolver": 14},
    "dashboard-config": {
        "lib": 5,
        "advanced_config": 13,
        "ble": 3,
        "boot": 1,
        "codec": 8,
        "codec_stack": 2,
        "collect_validation": 10,
        "colours": 5,
        "contracts": 9,
        "control_config": 6,
        "controls": 7,
        "gauges": 4,
        "generated_formats": 4,
        "ignition_widget": 13,
        "legacy_v6": 3,
        "orientation": 7,
        "slot": 9,
        "startup_asset": 9,
        "startup_profile": 8,
        "v4_capacity": 2,
        "validation": 9,
    },
    "dashboard-config-tools": {
        "lib": 0,
        "main": 2,
        "clocks": 3,
        "generated_formats": 2,
        "profiles": 9,
        "project": 15,
        "snapshot": 10,
    },
    "dashboard-core": {
        "lib": 159,
        "canyonero": 26,
        "diagnostic_labels": 3,
        "discovery": 22,
        "discovery_evidence": 7,
        "discovery_failures": 12,
        "discovery_identity": 9,
        "discovery_render": 10,
        "history_timing": 3,
        "ignition": 11,
        "ignition_warnings": 12,
        "probe_metrics": 6,
        "startup": 13,
    },
    "dashboard-helper-protocol": {"lib": 0, "diagnostics": 3, "setup": 12, "wire": 10},
    "dashboard-runner": {"lib": 16},
    "dashboard-tools": {"main": 21},
    "dashboard-provenance": {"lib": 4, "main": 0, "cli": 1, "verification": 13},
    "dashboard-startup-tools": {"lib": 1, "conversion": 26, "generated_formats": 1, "gif_lzw": 1},
}
CONFIG_WITHOUT_JSON = {
    "lib": 3,
    "advanced_config": 0,
    "ble": 2,
    "boot": 1,
    "codec": 6,
    "codec_stack": 2,
    "collect_validation": 10,
    "colours": 6,
    "contracts": 5,
    "control_config": 3,
    "controls": 6,
    "gauges": 0,
    "generated_formats": 3,
    "ignition_widget": 0,
    "legacy_v6": 0,
    "orientation": 4,
    "slot": 9,
    "startup_asset": 8,
    "startup_profile": 8,
    "v4_capacity": 0,
    "validation": 9,
}


@dataclass(frozen=True)
class Target:
    kind: str
    name: str
    path: str
    required: tuple[str, ...]
    doc: bool
    doctest: bool
    test: bool

    def selector(self) -> tuple[str, ...]:
        return ("--lib",) if self.kind == "lib" else ("--" + self.kind, self.name)


@dataclass(frozen=True)
class Package:
    cwd: str
    name: str
    edition: str
    manifest: str
    features: dict[str, tuple[str, ...]]
    targets: tuple[Target, ...]


def metadata(cwd: str, data: bytes) -> list[Package]:
    """Keep package identities and all target opt-ins, including default-off examples."""
    from script_values import array_items, object_fields, string_value

    def strings(value: object) -> tuple[str, ...]:
        return tuple(
            string_value(v, "expected a string") for v in array_items(value, "expected array")
        )

    def relative(value: object) -> str:
        path = Path(string_value(value, "missing metadata path")).resolve(strict=True)
        return path.relative_to(ROOT).as_posix()

    def target(value: object) -> Target:
        item = object_fields(value, "invalid target")
        (kind,) = strings(item["kind"])
        if kind not in {"lib", "bin", "custom-build", "example", "bench", "test"}:
            raise ValueError(f"unreviewed target kind {kind}")
        if any(type(item[key]) is not bool for key in ("doc", "doctest", "test")):
            raise ValueError("invalid target selection flags")
        return Target(
            kind,
            string_value(item["name"], "missing target name"),
            relative(item["src_path"]),
            strings(item.get("required-features", [])),
            item["doc"] is True,
            item["doctest"] is True,
            item["test"] is True,
        )

    info = object_fields(json.loads(data), "invalid metadata")
    if relative(info["workspace_root"]) != cwd or info["version"] != 1:
        raise ValueError(f"wrong metadata root or version for {cwd}")
    members = set(strings(info["workspace_members"]))
    defaults = set(strings(info["workspace_default_members"]))
    packages = []
    for raw in array_items(info["packages"], "missing package list"):
        pkg = object_fields(raw, "invalid package")
        member = string_value(pkg["id"], "missing package id")
        members.remove(member)
        name = string_value(pkg["name"], "missing package name")
        if (member in defaults) != (cwd != "firmware" or name == PICO):
            raise ValueError(f"changed default workspace member {name}")
        features = object_fields(pkg["features"], "invalid features")
        targets = tuple(target(t) for t in array_items(pkg["targets"], "invalid targets"))
        if not targets or any(set(t.required) - features.keys() for t in targets):
            raise ValueError(f"missing targets or invalid required features for {name}")
        packages.append(
            Package(
                cwd,
                name,
                string_value(pkg["edition"], "missing edition"),
                relative(pkg["manifest_path"]),
                {k: strings(v) for k, v in features.items()},
                targets,
            )
        )
    if members or not packages:
        raise ValueError(f"missing workspace members for {cwd}")
    return sorted(packages, key=lambda p: p.name)


@dataclass(frozen=True)
class Features:
    enabled: tuple[str, ...] = ()
    no_default: bool = False
    custom: bool = False
    all_features: bool = False

    def name(self) -> str:
        if self.all_features:
            return "all"
        parts = ["no-default" if self.no_default else "default", *self.enabled]
        if self.custom:
            parts.append("custom")
        return "+".join(parts)

    def flags(self) -> tuple[str, ...]:
        if self.all_features:
            return ("--all-features",)
        flags = ("--no-default-features",) if self.no_default else ()
        return flags + (("--features", ",".join(self.enabled)) if self.enabled else ())

    def permits(self, package: Package, target: Target) -> bool:
        """Close over local aliases, e.g. collector also enables identity."""
        active = set(package.features if self.all_features else self.enabled)
        if not self.no_default:
            active.add("default")
        pending = list(active)
        while pending:
            for value in package.features.get(pending.pop(), ()):
                if value in package.features and value not in active:
                    active.add(value)
                    pending.append(value)
        return active.issuperset(target.required)


def powerset(names: Sequence[str]) -> Iterator[tuple[str, ...]]:
    for count in range(len(names) + 1):
        yield from itertools.combinations(names, count)


def dashboard_features(package: Package) -> Iterator[Features]:
    """Cover independent toggles, either outline, one clock and at most one backend."""
    clocks = sorted(name for name in package.features if name.startswith("cpu"))
    known = {*clocks, *BACKENDS, *OPTIONS, "simple-outline", "default"}
    if (
        known != package.features.keys()
        or len(clocks) != 8
        or package.features["default"] != ("simple-outline",)
    ):
        raise ValueError("review dashboard clock, backend and outline constraints")
    # Put existing CI jobs and the checked custom-clock control first. The
    # product below remains complete even for combinations outside CI.
    traces = ("frame-trace", "te-trace")
    first = [
        Features(),
        *(Features((b,)) for b in BACKENDS),
        *(Features((clock,)) for clock in clocks),
        *(Features((b, *traces)) for b in BACKENDS),
        Features(("ble-obd", *traces, "target-bench")),
        Features(("ble-obd", PROBE_CLOCK, *traces)),
        Features(("demo", "cpu300-spi75-1v30", *traces)),
        Features(("serial-display", "full-frame")),
        Features(("demo", *traces), no_default=True),
        Features(("demo",), custom=True),
    ]
    if not all(set(row.enabled) <= known for row in first):
        raise ValueError("CI feature no longer present")
    yield from first
    for backend, clock, options, full in itertools.product(
        ("", *BACKENDS), ("", *clocks, "custom"), powerset(OPTIONS), (False, True)
    ):
        enabled = tuple(x for x in (backend, clock, *options) if x and x != "custom")
        row = Features(enabled, full, clock == "custom")
        if row not in first:
            yield row


def variants(package: Package, platform: str) -> Iterable[Features]:
    if package.name == PICO:
        yield from dashboard_features(package)
    elif package.name == PROBE:
        if (
            set(package.features) != {"default", "ngm-identity", "ngm-collector", PROBE_CLOCK}
            or package.features["ngm-collector"] != ("ngm-identity",)
            or package.features["default"]
        ):
            raise ValueError("review discovery/identity/collector feature graph")
        for tool, clock in itertools.product(
            ("", "ngm-identity", "ngm-collector"), ("", PROBE_CLOCK)
        ):
            yield Features(tuple(x for x in (tool, clock) if x))
    else:
        names = sorted(package.features.keys() - {"default", *package.features.get("default", ())})
        if platform == ARM and package.name == "dashboard-config":
            # The json feature requires serde_json's std implementation.
            names.remove("json")
        for selected in powerset(names):
            yield Features(selected)
            if package.features.get("default"):
                yield Features(selected, no_default=True)


@dataclass(frozen=True)
class Job:
    cwd: str
    package: str
    target: str
    variant: str
    profile: str
    action: str
    argv: tuple[str, ...]
    env: dict[str, str]
    pool: str
    expected: tuple[str, ...] = ()
    images: tuple[str, ...] = ()
    extern_manifest: str = ""

    @property
    def label(self) -> str:
        return "/".join(
            (
                self.cwd if self.cwd != "." else "root",
                self.package,
                self.target,
                self.variant,
                self.profile,
                self.action,
            )
        )

    def record(self) -> dict[str, object]:
        return {"label": self.label, **vars(self)}

    @property
    def configuration(self) -> str:
        return self.label.rsplit("/", 1)[0]


def configuration(
    pin: str,
    packages: Sequence[Package],
    target: str,
    features: Features,
    *,
    workspace: bool = False,
    examples: bool = True,
) -> Iterator[Job]:
    """Yield every pass for one compatible package or workspace selection."""
    cwd = packages[0].cwd
    package = "workspace" if workspace else packages[0].name
    scope = ("--workspace",) if workspace else ("-p", package)
    native = target not in {ARM, WASM}
    eligible = [
        t
        for p in packages
        for t in p.targets
        if features.permits(p, t)
        and (native or t.kind == "lib" or (t.kind == "bin" and cwd in {"firmware", "configurator"}))
    ]
    normal = [t for t in eligible if t.kind in {"lib", "bin"}]
    if not normal:
        raise ValueError(f"no default target for {package}")
    env = {"RUSTDOCFLAGS": "-D warnings"}
    if target == ARM:
        env["RUSTDOCFLAGS"] += " -C target-cpu=cortex-m33"
        if cwd != "firmware":
            # Preserve the firmware directory's own stack-size and linker flags.
            env["RUSTFLAGS"] = "-C target-cpu=cortex-m33"
    if features.custom:
        env.update(CUSTOM)
    if cwd == "firmware":
        env["CARGO_PROFILE_RELEASE_STRIP"] = "none"
        if package == PROBE:
            env.update(
                CARGO_BUILD_JOBS="2", DEFMT_LOG="info,trouble_host=warn,cyw43=warn,cyw43_pio=warn"
            )

    def job(
        action: str,
        command: str,
        options: tuple[str, ...],
        targets: Sequence[Target],
        *,
        pool: str = "build",
        images: tuple[str, ...] = (),
        extern_manifest: str = "",
    ) -> Job:
        keep = "--no-fail-fast" if command == "test" else "--keep-going"
        args = (
            "cargo",
            "+" + pin,
            command,
            "--locked",
            keep,
            "--message-format=json",
            *scope,
            "--target",
            target,
            *features.flags(),
            *release,
            *options,
        )
        return Job(
            cwd,
            package,
            target,
            features.name(),
            profile,
            action,
            args,
            env,
            pool,
            tuple(t.path for t in targets if t.kind != "custom-build"),
            images,
            extern_manifest,
        )

    for profile in ("dev", "release"):
        release = ("--release",) if profile == "release" else ()
        yield job("check", "check", (), normal)
        selection = ("--all-targets",) if native else ()
        if native:
            yield job("check-all", "check", selection, eligible)
        yield job("clippy", "clippy", (*selection, "--", "-D", "warnings"), eligible)
        if package == PROBE:
            for binary in normal:
                options = binary.selector()
                if release:
                    options += ("--", "-C", "llvm-args=--inline-threshold=100000")
                yield job(
                    "build-" + binary.name,
                    "rustc" if release else "build",
                    options,
                    [binary],
                    images=(binary.name,),
                )
        else:
            yield job(
                "build", "build", selection, eligible, images=("pico2",) if package == PICO else ()
            )
        if native:
            yield job("test", "test", selection, eligible)
            libs = [t for t in normal if t.kind == "lib" and t.doctest]
            if libs:
                yield job("doctest", "test", ("--doc",), libs)
        for visibility in ("public", "private"):
            private = ("--document-private-items",) if visibility == "private" else ()
            for kind, option in (("lib", "--lib"), ("bin", "--bins"), ("example", "--examples")):
                selected = [t for t in eligible if t.kind == kind]
                if selected:
                    label = f"doc-{visibility}-{kind}"
                    yield job(label, "doc", ("--no-deps", option, *private), selected, pool=label)
            if not workspace:
                for t in eligible:
                    if t.kind in {"bench", "test"}:
                        label = f"doc-{visibility}-{t.kind}"
                        yield job(
                            f"{label}-{t.name}",
                            "rustdoc",
                            (*t.selector(), "--", "--cfg", "test", *private),
                            [t],
                            pool=label,
                            extern_manifest=packages[0].manifest,
                        )
        if examples and not workspace:
            script = (
                "host/scripts/rust_examples.py"
                if cwd == "."
                else "../host/scripts/rust_examples.py"
            )
            for t in eligible:
                if t.kind != "custom-build":
                    args = (
                        "python",
                        script,
                        "--package",
                        package,
                        "--target",
                        target,
                        *features.flags(),
                        *release,
                        *t.selector(),
                    )
                    yield Job(
                        cwd,
                        package,
                        target,
                        features.name(),
                        profile,
                        f"examples-{t.kind}-{t.name}",
                        args,
                        env,
                        "examples",
                    )


def matrix(pin: str, host: str, members: Sequence[Package], *, examples: bool) -> Iterator[Job]:
    for cwd in WORKSPACES:
        yield Job(
            cwd,
            "workspace",
            host,
            "default",
            "dev",
            "fmt",
            ("cargo", "+" + pin, "fmt", "--all", "--", "--check"),
            {},
            "build",
        )
    for package in members:
        if package.cwd == "firmware":
            if package.name not in {PICO, PROBE}:
                raise ValueError(f"unreviewed firmware package {package.name}")
            continue
        platforms = [host]
        if package.name in SHARED:
            platforms.append(ARM)
        if package.name in WEB:
            platforms.append(WASM)
        for platform in platforms:
            for features in variants(package, platform):
                yield from configuration(pin, [package], platform, features, examples=examples)
    for cwd in WORKSPACES:
        group = [p for p in members if p.cwd == cwd]
        if cwd != "firmware":
            yield from configuration(pin, group, host, Features(), workspace=True)
            if cwd == ".":
                for features in (Features(no_default=True), Features(all_features=True)):
                    yield from configuration(pin, group, host, features, workspace=True)
    # Never unify pairing-enabled dashboard and discovery-only probe dependencies.
    for name in (PROBE, PICO):
        (device,) = (p for p in members if p.cwd == "firmware" and p.name == name)
        for features in variants(device, ARM):
            yield from configuration(pin, [device], ARM, features, examples=examples)


def environment(pin: str, original: Mapping[str, str]) -> dict[str, str]:
    """Neutralize external compiler overrides in children only. Retain Cargo config."""
    excluded = (
        *ENV_PREFIXES,
        "CARGO_FEATURE_",
        "CARGO_ALIAS_",
        "CARGO_UNSTABLE_",
        "CLIPPY_",
        "RUSTFMT",
        "DASHBOARD_",
        "BLE_PROBE_",
        "DEFMT_LOG",
        "RUST_TEST_",
        "RUSTUP_TOOLCHAIN",
        "CARGO_TERM_",
    )
    values = {k: v for k, v in original.items() if not k.upper().startswith(excluded)}
    values.update(
        RUSTUP_TOOLCHAIN=pin,
        CARGO_INCREMENTAL="0",
        RUSTC_WRAPPER="",
        RUSTC_WORKSPACE_WRAPPER="",
        CARGO_TERM_COLOR="never",
    )
    return values


def toolchain(override: str | None) -> str:
    def channel(path: Path) -> str:
        from script_values import string_value

        with path.open("rb") as stream:
            return string_value(tomllib.load(stream)["toolchain"]["channel"], "missing pin")

    pin = override if override is not None else channel(ROOT / "rust-toolchain.toml")
    if not re.fullmatch(r"nightly-[0-9]{4}-[0-9]{2}-[0-9]{2}", pin):
        raise ValueError(f"expected a dated nightly, got {pin!r}")
    for cwd in WORKSPACES:
        path = ROOT / cwd / "rust-toolchain.toml"
        if override is None and path.exists() and channel(path) != pin:
            raise ValueError(f"inconsistent nightly pin in {path}")
    return pin


def select(jobs: Iterable[Job], patterns: Sequence[str], shard: str) -> list[Job]:
    """Assign a configuration together with its tests and subsequent example checks."""
    number, total = (int(value) for value in shard.split("/"))
    if not 1 <= number <= total:
        raise ValueError("use one-based shard I/N, with 1 <= I <= N")
    matches = set()
    chosen = []
    labels = set()
    checks: dict[str, Job] = {}
    for job in jobs:
        label = job.label
        if label in labels:
            raise ValueError(f"duplicate job {label}")
        labels.add(label)
        key = label.rsplit("/", 2)[0]
        if int.from_bytes(hashlib.sha256(key.encode()).digest()) % total != number - 1:
            continue
        hits = [pattern for pattern in patterns if fnmatchcase(label, pattern)]
        if job.action == "check-all" and not hits and patterns:
            checks[job.configuration] = job
        if hits or not patterns:
            if job.extern_manifest and job.configuration in checks:
                chosen.append(checks.pop(job.configuration))
            chosen.append(job)
            matches.update(hits)
    if not chosen or set(patterns) - matches:
        raise ValueError(f"no jobs for shard or selectors {sorted(set(patterns) - matches)}")
    return chosen


def complete_plan(pin: str, host: str, members: Sequence[Package]) -> list[Job]:
    """Include the repository Markdown pass only after all example receipts exist."""
    jobs = select(matrix(pin, host, members, examples=True), [], "1/1")
    jobs.append(
        Job(
            ".",
            "workspace",
            host,
            "default",
            "dev",
            "markdown",
            ("python", "host/scripts/rust_examples.py", "--markdown"),
            {},
            "examples",
        )
    )
    return jobs


def json_line(value: object) -> str:
    return json.dumps(value, separators=(",", ":"), sort_keys=True, allow_nan=False) + "\n"


def save_log(out: Path, data: bytes) -> str:
    """Retain one compressed copy of identical streams from blocked jobs."""
    name = hashlib.sha256(data).hexdigest() + ".gz"
    path = out / "logs" / name
    if not path.exists():
        with gzip.open(path, "xb", compresslevel=5) as stream:
            stream.write(data)
    return "logs/" + name


@dataclass(frozen=True)
class Capture:
    code: int | None
    stdout: bytes
    stderr: bytes
    error: str | None = None


def execute(argv: Sequence[str], cwd: str, env: Mapping[str, str]) -> Capture:
    stdout = bytearray()
    stderr = bytearray()
    try:
        result = run_bounded(
            argv,
            cwd=ROOT / cwd,
            env=env,
            timeout=1800,
            stdout_limit=OUTPUT_LIMIT,
            stderr_limit=OUTPUT_LIMIT,
            on_stdout=stdout.extend,
            on_stderr=stderr.extend,
        )
        return Capture(result.returncode, result.stdout, result.stderr)
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        return Capture(None, bytes(stdout), bytes(stderr), f"{type(error).__name__}: {error}")


WARNING = re.compile(
    r"(?im)^(?:\s*(?:warning|error|fatal error)(?:\[.*?\])?[: ]|.*?:\s*warning\s+(?:LNK|[A-Z])?\d+:"
    r"|.*?\b(?:rust-lld|ld|link(?:\.exe)?):\s*warning:)"
)
RESULT = re.compile(
    r"(?m)^test result: (ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored; "
    r"(\d+) measured; (\d+) filtered out"
)


def inventory(pin: str, out: Path, env: dict[str, str]) -> tuple[str, list[Package]]:
    """Fail closed on missing tools, malformed metadata, version drift or warnings."""

    def query(cwd: str, *argv: str) -> bytes:
        result = execute(argv, cwd, env)
        with (out / "preflight.jsonl").open("a", encoding="utf-8") as log:
            log.write(
                json_line(
                    {
                        "cwd": cwd,
                        "argv": argv,
                        "exit": result.code,
                        "error": result.error,
                        "stdout": save_log(out, result.stdout),
                        "stderr": save_log(out, result.stderr),
                    }
                )
            )
        stderr = result.stderr.decode("utf-8", "replace")
        if result.code != 0 or WARNING.search(stderr):
            raise ValueError(f"{cwd} {argv}: {result.error or stderr[-1000:]}")
        return result.stdout

    versions = {
        "active": query(".", "rustup", "show", "active-toolchain").decode().strip(),
        "rustc": query(".", "rustc", "+" + pin, "-Vv").decode().strip(),
        "cargo": query(".", "cargo", "+" + pin, "-Vv").decode().strip(),
        "rustdoc": query(".", "rustdoc", "+" + pin, "--version").decode().strip(),
        "clippy": query(".", "cargo", "+" + pin, "clippy", "--version").decode().strip(),
        "rustfmt": query(".", "rustfmt", "+" + pin, "--version").decode().strip(),
    }
    (out / "versions.json").write_text(json_line(versions), encoding="utf-8")
    (host,) = re.findall(r"(?m)^host: ([a-z0-9_-]+)\r?$", versions["rustc"])
    if not versions["active"].startswith(pin + "-" + host + " "):
        raise ValueError("rustup did not select the requested dated nightly")
    packages = []
    for cwd in WORKSPACES:
        data = query(
            cwd, "cargo", "+" + pin, "metadata", "--locked", "--format-version", "1", "--no-deps"
        )
        packages.extend(metadata(cwd, data))
    return host, packages


def plan(
    out: Path, pin: str, host: str, packages: Sequence[Package], jobs: Sequence[Job], partial: bool
) -> None:
    """Stream a deterministic, checkout-relative command inventory."""
    header = {
        "schema": 1,
        "pin": pin,
        "host": host,
        "partial": partial,
        "packages": [asdict(package) for package in packages],
        "count": len(jobs),
    }
    with (out / "plan.json").open("x", encoding="utf-8", newline="\n") as stream:
        stream.write(json_line(header).removesuffix("}\n") + ',"jobs":[\n')
        for index, row in enumerate(jobs):
            if index:
                stream.write(",")
            stream.write(json_line(row.record()))
        stream.write("]}\n")


@dataclass(frozen=True)
class Evidence:
    diagnostics: list[dict[str, object]]
    targets: set[str]
    binaries: dict[str, Path]
    tests: list[dict[str, int]]
    problems: list[str]
    generators: dict[str, Path]


def rustdoc_extern(stdout: bytes, manifest: Path) -> tuple[str, ...]:
    """Supply the same-package library omitted by Cargo for --test and --bench.

    Require a unique non-test metadata artifact in the pinned selector check.
    Never choose the first of several release copies or glob an output directory.
    """
    from script_values import array_items, object_fields, string_value

    libraries = []
    dependencies: set[str] = set()
    for line in stdout.splitlines():
        if not line.startswith(b"{"):
            continue
        message = object_fields(json.loads(line), "invalid Cargo message")
        if message.get("reason") != "compiler-artifact":
            continue
        package = Path(string_value(message["manifest_path"], "missing artifact manifest"))
        target = object_fields(message["target"], "missing artifact target")
        profile = object_fields(message["profile"], "missing artifact profile")
        if target["kind"] not in (["lib"], ["proc-macro"]) or profile["test"] is not False:
            continue
        name = string_value(target["name"], "missing crate name")
        for item in array_items(message["filenames"], "missing library artifacts"):
            path = Path(string_value(item, "invalid library artifact"))
            if (
                path.suffix in {".rmeta", ".dll", ".so", ".dylib"}
                and path.is_absolute()
                and path.is_file()
            ):
                if package == manifest and path.suffix == ".rmeta":
                    libraries.append(f"{name}={path}")
                else:
                    dependencies.add(f"-Ldependency={path.parent}")
    if len(libraries) != 1:
        raise ValueError(f"expected exactly one checked library for {manifest}")
    return ("--extern", libraries[0], *sorted(dependencies))


def _documentation_edges(
    graph: dict[str, object], mode: str, target: str, source: Path
) -> tuple[dict[str, object], dict[str, dict[str, object]]]:
    """Resolve the single selected test or bench and its direct, named imports."""
    from script_values import array_items, integer_value, object_fields, string_value

    if integer_value(graph["version"], "invalid Cargo graph version") != 1:
        raise ValueError("unsupported Cargo graph version")
    units = array_items(graph["units"], "missing Cargo graph units")

    def unit(value: object) -> dict[str, object]:
        index = integer_value(value, "invalid Cargo unit index")
        if not 0 <= index < len(units):
            raise ValueError("Cargo unit index out of bounds")
        return object_fields(units[index], "invalid Cargo unit")

    (index,) = array_items(graph["roots"], "missing Cargo root")
    root = unit(index)
    selected = object_fields(root["target"], "missing documented target")
    if (
        root["mode"] != mode
        or root["platform"] != target
        or selected["kind"] not in (["test"], ["bench"])
        or Path(string_value(selected["src_path"], "missing selector path")) != source
    ):
        raise ValueError("mismatched documentation selector")
    direct: dict[str, dict[str, object]] = {}
    for value in array_items(root["dependencies"], "missing documentation edges"):
        edge = object_fields(value, "invalid documentation edge")
        dep = unit(edge["index"])
        item = object_fields(dep["target"], "missing documentation dependency")
        if item["kind"] == ["custom-build"] and dep["mode"] == "run-custom-build":
            continue
        alias = string_value(edge["extern_crate_name"], "missing direct alias")
        proc = item["kind"] == ["proc-macro"]
        if (
            item["kind"] not in (["lib"], ["rlib"], ["proc-macro"])
            or dep["mode"] != ("build" if proc else "check")
            or dep["platform"] != (None if proc else target)
            or edge["noprelude"] is not False
            or not re.fullmatch(r"[a-zA-Z_][a-zA-Z_0-9]*", alias)
            or alias in direct
        ):
            raise ValueError("unreviewed or duplicate documentation edge")
        direct[alias] = dep
    return root, direct


def documentation_externs(
    run: Callable[[list[str]], str],
    common: list[str],
    manifest: Path,
    source: Path,
    target: str,
    build_dir: Path,
) -> tuple[str, ...]:
    """Compile only supplemental metadata in the exact rustdoc pool and panic profile.

    All-target checks can contain both unwind and abort copies of a library. Even
    matching filenames from another pool can encode different dependencies.
    Keep the all-target check independent. Never alter test or link profiles.
    """
    from rust_examples import check_profile, dependencies
    from script_values import array_items, object_fields, string_value

    def graph(
        command: list[str], mode: str
    ) -> tuple[dict[str, object], dict[str, dict[str, object]]]:
        raw = run([*command, "-Zunstable-options", "--unit-graph"])
        return _documentation_edges(
            object_fields(json.loads(raw), "invalid unit graph"), mode, target, source
        )

    documented, supplied = graph(["rustdoc", *common], "doc")
    profile = object_fields(documented["profile"], "missing rustdoc profile")
    if profile["panic"] not in ("abort", "unwind"):
        raise ValueError("unreviewed rustdoc panic strategy")
    check = ["check", *common]
    if profile["panic"] == "abort":
        # Metadata only. Cargo otherwise forces unwind for --test/--bench
        # while rustdoc retains the workspace release panic strategy.
        check.append("-Zpanic-abort-tests")
    checked, direct = graph(check, "check")
    if any(checked[k] != documented[k] for k in ("pkg_id", "features", "profile", "target")):
        raise ValueError("rustdoc and check disagree on the selected unit")
    for alias, unit in supplied.items():
        if alias not in direct or any(
            direct[alias][k] != unit[k]
            for k in ("pkg_id", "platform", "features", "profile", "target", "mode")
        ):
            raise ValueError(f"mismatched direct documentation dependency {alias}")
    (own,) = [alias for alias, unit in direct.items() if unit["pkg_id"] == checked["pkg_id"]]
    raw = run(check)
    events = [
        object_fields(json.loads(line), "invalid check artifact")
        for line in raw.splitlines()
        if line.strip()
    ]
    (root,) = [
        event
        for event in events
        if event.get("reason") == "compiler-artifact"
        and event["package_id"] == checked["pkg_id"]
        and event["target"] == checked["target"]
    ]
    if (
        root["features"] != checked["features"]
        or direct[own]["features"] != checked["features"]
        or Path(string_value(root["manifest_path"], "missing test manifest")) != manifest
        or own in supplied
    ):
        raise ValueError("wrong feature set, manifest or unexpected local extern")
    if any(
        event.get("reason") == "compiler-message"
        and object_fields(event.get("message"), "invalid check diagnostic").get("level")
        in {"warning", "error", "failure-note", "error: internal compiler error"}
        for event in events
    ):
        raise ValueError("unexpected selector diagnostic")
    check_profile(
        object_fields(root["profile"], "missing test profile"), profile, str(source), test=True
    )
    (filename,) = array_items(root["filenames"], "missing selector metadata")
    stub = Path(string_value(filename, "invalid selector metadata"))
    if (
        not stub.is_absolute()
        or stub.suffix != ".rmeta"
        or not stub.is_file()
        or not stub.resolve(strict=True).is_relative_to((build_dir / target).resolve(strict=True))
    ):
        raise ValueError("invalid test or benchmark metadata")
    # Selector stubs are typically zero bytes. Only the non-test library
    # matched below can be supplied as --extern.
    paths, resolved, _ = dependencies(events, direct, own, target, build_dir)
    # Keep the independent manifest, cardinality and artifact-path check.
    one = rustdoc_extern(raw.encode(), manifest)
    if one[1] != f"{own}={resolved[own]}":
        raise ValueError("package manifest disagrees with checked documentation edge")
    # Cargo rustdoc omits the package library and can omit dev dependencies
    # for harness-free benchmarks. Never expose a transitive crate as a direct alias.
    return (
        *one[:2],
        *(
            f"--extern={key}={resolved[key]}"
            for key in sorted(direct.keys() - supplied.keys() - {own})
        ),
        *paths,
    )


def check_suites(
    job: Job, programs: Mapping[str, Path], runs: list[str], results: list[dict[str, int]]
) -> list[str]:
    """Bind each Windows root test minimum to its executable in actual launch order."""
    if job.cwd != "." or job.target != "x86_64-pc-windows-msvc":
        return []
    if len(runs) != len(results) or len(set(runs)) != len(runs):
        return ["ambiguous test execution order"]
    launched = dict(zip(runs, results, strict=True))
    problems = []
    for package, suites in ROOT_SUITES.items():
        if job.package not in {"workspace", package}:
            continue
        if package == job.package == "dashboard-config" and job.variant == "default":
            suites = CONFIG_WITHOUT_JSON
        for name, minimum in suites.items():
            folder = "src" if name in {"lib", "main"} else "tests"
            source = f"crates/{package}/{folder}/{name}.rs"
            program = programs.get(source)
            if program is None or program.name not in launched:
                problems.append(f"missing reviewed suite {source}")
            elif launched[program.name]["passed"] < minimum:
                problems.append(f"{source}: fewer than {minimum} tests passed")
    return problems


def evaluate(job: Job, result: Capture) -> Evidence:
    """Reconcile Cargo artifacts by source and inspect diagnostics even on exit 0."""
    from script_values import object_fields, string_value

    stdout = result.stdout.decode("utf-8", "replace")
    stderr = result.stderr.decode("utf-8", "replace")
    problems = []
    if result.code != 0:
        problems.append(result.error or f"exit {result.code}")
    diagnostics: list[dict[str, object]] = []
    targets: set[str] = set()
    binaries: dict[str, Path] = {}
    scripts: dict[str, str] = {}
    outputs: dict[str, Path] = {}
    test_programs: dict[str, Path] = {}
    for line in itertools.chain(stderr.splitlines(), stdout.splitlines()):
        if WARNING.search(line):
            diagnostics.append({"message": line, "tool": "process"})
    if job.argv[0] == "cargo" and job.action != "fmt":
        complete = False
        # Test programs own stdout after the build-finished message.
        for line in stdout.splitlines():
            if not line.startswith("{"):
                continue
            record = object_fields(json.loads(line), "invalid Cargo JSON")
            reason = string_value(record.get("reason"), "missing Cargo reason")
            if reason == "build-finished":
                complete = record.get("success") is True
                break
            if reason == "build-script-executed":
                package = string_value(record["package_id"], "missing generator package")
                outputs[package] = Path(string_value(record["out_dir"], "missing generator output"))
            if reason == "compiler-message":
                msg = object_fields(record.get("message"), "invalid compiler diagnostic")
                level = string_value(msg.get("level"), "missing diagnostic level")
                if level in {"warning", "error", "failure-note", "error: internal compiler error"}:
                    spans = msg.get("spans")
                    locations = []
                    if isinstance(spans, list):
                        locations = [
                            {
                                key: span.get(key)
                                for key in ("file_name", "line_start", "column_start")
                            }
                            for span in spans
                            if isinstance(span, dict) and span.get("is_primary")
                        ]
                    code = msg.get("code")
                    diagnostics.append(
                        {
                            "level": level,
                            "message": msg.get("message"),
                            "lint": code.get("code") if isinstance(code, dict) else None,
                            "spans": locations,
                            "package": record.get("package_id"),
                        }
                    )
            if reason == "compiler-artifact":
                target = object_fields(record.get("target"), "invalid Cargo artifact")
                path = Path(string_value(target.get("src_path"), "missing source path"))
                if not path.is_relative_to(ROOT):
                    continue
                source = path.relative_to(ROOT).as_posix()
                if target.get("kind") == ["custom-build"] and not source.startswith(
                    "firmware/vendor/"
                ):
                    scripts[string_value(record["package_id"], "missing generator package")] = (
                        source
                    )
                if source not in job.expected:
                    continue
                if job.action.startswith("doc-"):
                    files = record.get("filenames")
                    if not isinstance(files, list) or not any(
                        isinstance(file, str)
                        and Path(file).name == "index.html"
                        and Path(file).is_file()
                        for file in files
                    ):
                        continue
                targets.add(source)
                executable = record.get("executable")
                if isinstance(executable, str):
                    name = string_value(target.get("name"), "missing executable name")
                    binaries[name] = Path(executable)
                    if (
                        job.action == "test"
                        and object_fields(record.get("profile"), "invalid Cargo profile").get(
                            "test"
                        )
                        is True
                    ):
                        if source in test_programs:
                            problems.append(f"duplicate test executable for {source}")
                        test_programs[source] = Path(executable)
        if not complete:
            problems.append("missing successful Cargo build-finished message")
        for missing in sorted(set(job.expected) - targets):
            problems.append(f"missing compiler artifact for {missing}")
        if job.cwd == "firmware":
            expected = set(GENERATORS) if job.package == PROBE else {"firmware/pico2/build.rs"}
            for missing in sorted(expected - set(scripts.values())):
                problems.append(f"missing build script {missing}")
        for package in scripts.keys() - outputs.keys():
            problems.append(f"missing build output for {scripts[package]}")
    if diagnostics:
        problems.append(f"{len(diagnostics)} warning/error diagnostics")
    tests = []
    if job.action in {"test", "doctest"}:
        keys = ("passed", "failed", "ignored", "measured", "filtered")
        for match in RESULT.finditer(stdout):
            counts = dict(zip(keys, map(int, match.groups()[1:]), strict=True))
            tests.append(counts)
            if match[1] != "ok" or any(
                counts[key] for key in ("failed", "ignored", "measured", "filtered")
            ):
                problems.append(f"incomplete test suite {len(tests)}")
        if not any(row["passed"] for row in tests):
            problems.append(f"no passing tests reported by {job.action}")
        if job.action == "test":
            # Cargo also emits ordinary dependency builds for libraries and bin
            # targets. Only the harness artifact and an actual Running record
            # prove that Cargo invoked this specific executable.
            runs = [
                Path(name).name for name in re.findall(r"(?m)^\s*Running .*?\((.+)\)\r?$", stderr)
            ]
            for source in job.expected:
                program = test_programs.get(source)
                if program is None or runs.count(program.name) != 1:
                    problems.append(f"missing unique test invocation for {source}")
            if len(tests) != len(set(job.expected) - CRITERION):
                problems.append("test suite count does not match Cargo selection")
            problems.extend(check_suites(job, test_programs, runs, tests))
            named = len(re.findall(r"(?m)^test .+ \.\.\. ok\r?$", stdout))
            if named != sum(row["passed"] for row in tests):
                problems.append("named tests do not match suite totals")
            if set(job.expected) & CRITERION:
                smoke = re.findall(r"(?m)^Testing [^\r\n]+\r?\nSuccess\r?$", stdout)
                if len(smoke) < len(set(job.expected) & CRITERION):
                    problems.append("missing Criterion smoke results")
    generators = {src: outputs[pkg] for pkg, src in scripts.items() if pkg in outputs}
    return Evidence(diagnostics, targets, binaries, tests, problems, generators)


def generated_sources(evidence: Evidence, target_dir: Path) -> dict[str, str]:
    """Audit the generated files named by this build, including cached build-script outputs."""
    from rust_suppressions import SOURCE_LIMIT, inspect

    digests: dict[str, str] = {}
    for source, folder in evidence.generators.items():
        folder = folder.resolve(strict=True)
        if not folder.is_relative_to(target_dir.resolve()) or not folder.is_dir():
            raise ValueError(f"{source} emitted outside this Cargo target directory")
        for path in folder.rglob("*.rs"):
            if path.is_symlink() or not path.resolve(strict=True).is_relative_to(folder):
                raise ValueError(f"generated Rust path escaped {folder}")
            with path.open("rb") as stream:
                raw = stream.read(SOURCE_LIMIT + 1)
            if len(raw) > SOURCE_LIMIT:
                raise ValueError(f"generated source too large: {path}")
            name = source + "/" + path.relative_to(folder).as_posix()
            digests[name] = hashlib.sha256(raw).hexdigest()
            for issue in inspect(path, raw.decode("utf-8")):
                evidence.problems.append(f"{name}:{issue.line}: {issue.message}")
        if source in GENERATORS and source + "/" + GENERATORS[source] not in digests:
            evidence.problems.append(f"missing generated Rust {GENERATORS[source]}")
    return digests


def audit_check_output(
    output: str,
    target_dir: Path,
    command: list[str],
    package: str,
    target: str,
    source: Path,
) -> None:
    """Check standalone example prerequisites with the matrix diagnostics and generator audit."""
    from rust_examples import require_completion
    from script_values import object_fields

    require_completion(
        [
            object_fields(json.loads(line), "invalid Cargo check")
            for line in output.splitlines()
            if line.strip()
        ]
    )
    if not command or command[0] != "check":
        raise ValueError("expected metadata check")
    profile = "release" if "--release" in command else "dev"
    # Standalone fixtures may use a workspace outside the repository. Their
    # source and profile are still bound by documentation_externs below.
    expected = (source.relative_to(ROOT).as_posix(),) if source.is_relative_to(ROOT) else ()
    job = Job(
        str(Path.cwd()),
        package,
        target,
        "selector",
        profile,
        "check-extern",
        ("cargo", *command),
        {},
        str(target_dir),
        expected,
    )
    evidence = evaluate(job, Capture(0, output.encode(), b""))
    generated_sources(evidence, target_dir)
    if evidence.problems:
        raise ValueError("invalid example metadata check: " + str(evidence.problems))


def image_inputs() -> dict[str, bytes]:
    from config_build_source import SOURCE_PATHS

    return {path: (ROOT / path).read_bytes() for path in (*SOURCE_PATHS, "configs/default.eav")}


def inspect_image(
    job: Job, image: Path, target_dir: Path, before: dict[str, bytes], out: Path, index: int
) -> dict[str, object]:
    """Read linked bytes only. The existing CI capture and UF2 checks remain separate."""
    from ble_probe_image import capture_reservation, inspect_elf, linked_tool
    from check_memory_layout import geometry
    from check_program_image import inspect_program, linked_configuration
    from config_build_source import make_source_context, write_source_context
    from elf_image import ElfImage
    from practical_image import check

    if not image.resolve(strict=True).is_relative_to(target_dir.resolve()):
        raise ValueError(f"executable outside fresh Cargo output {image}")
    elf = ElfImage(image)
    mapping, program = inspect_program(elf)
    static, headroom = geometry(elf)
    report: dict[str, object] = {
        "elf_bytes": len(elf.data),
        "flash_bytes": sum(len(data) for _, data in mapping["fragments"]),
        "static_ram_bytes": static,
        "headroom": headroom,
        "program": program,
        "hardware_qualified": False,
        "profile": job.profile,
    }
    if job.package == PICO:
        if before != image_inputs():
            raise ValueError("firmware inputs changed during link")
        expected = before["configs/default.eav"]
        report["configuration"] = linked_configuration(elf, expected)
        if job.profile == "release":
            context = make_source_context(
                elf.data, f"matrix-{index}", json_line(job.record()).encode(), before
            )
            write_source_context(out / f"source-{index}.json", context)
            report["admission"] = check(elf, expected, context)
    else:
        (tool,) = job.images
        report["tool"] = linked_tool(elf, tool)
        report["reservation"] = capture_reservation(elf, mapping)
        if job.profile == "release":
            report["admission"] = inspect_elf(elf, tool)
    return report


@dataclass
class Receipts:
    tests: dict[str, Path] = field(default_factory=dict)
    checks: set[str] = field(default_factory=set)
    native: dict[tuple[str, str, str], Path] = field(default_factory=dict)


def example_receipt(job: Job, path: Path) -> str:
    """Reject exit-zero example checks without fresh, matching documentation evidence."""
    from rust_examples import PIN, coverage, read_bounded
    from script_values import object_fields

    report = object_fields(json.loads(read_bounded(path)), "missing example receipt")
    if report["pin"] != PIN or report["errors"] != [] or not report["commands"]:
        raise ValueError("unverified examples")
    if job.action == "markdown":
        if not isinstance(report["markdown"], list):
            raise ValueError("missing Markdown inventory")
    else:
        expected = ["--locked", *job.argv[2:6], "--message-format=json-render-diagnostics"]
        if job.profile == "release":
            expected.append("--release")
        expected.extend(arg for arg in job.argv[6:] if arg != "--release")
        if report["configuration"] != expected or report["edition"] != "2024":
            raise ValueError("example configuration mismatch")
        if not coverage(report):
            raise ValueError("no verified example contracts")
    return hashlib.sha256(path.read_bytes()).hexdigest()


def documentation_inputs(
    job: Job, env: dict[str, str], target_dir: Path, out: Path, index: int, diagnostics: TextIO
) -> tuple[tuple[str, ...], list[dict[str, object]]]:
    """Record each graph query and checked selector before invoking test or bench rustdoc."""
    commands: list[dict[str, object]] = []
    (source,) = job.expected

    def run(args: list[str]) -> str:
        command = (*job.argv[:2], *args)
        result = execute(command, job.cwd, env)
        record: dict[str, object] = {
            "argv": command,
            "exit": result.code,
            "error": result.error,
            "stdout": save_log(out, result.stdout),
            "stderr": save_log(out, result.stderr),
        }
        commands.append(record)
        if "--unit-graph" in args:
            problems = [
                line
                for line in result.stderr.decode("utf-8", "replace").splitlines()
                if WARNING.search(line)
            ]
        else:
            evidence = evaluate(replace(job, action="check-extern", argv=command), result)
            for diagnostic in evidence.diagnostics:
                diagnostics.write(json_line({"index": index, "step": "check-extern", **diagnostic}))
            record["generated"] = generated_sources(evidence, target_dir)
            problems = evidence.problems
        if result.code != 0 or problems:
            raise ValueError(
                f"failed documentation prerequisite: {result.error or problems or result.code}"
            )
        return result.stdout.decode("utf-8")

    try:
        # Keep the exact package, features, release option, target and selector.
        flags = list(job.argv[3 : job.argv.index("--")])
        resolved = documentation_externs(
            run, flags, ROOT / job.extern_manifest, ROOT / source, job.target, target_dir
        )
        return resolved, commands
    finally:
        with (out / f"extern-{index}.json").open("x", encoding="utf-8") as stream:
            stream.write(json_line(commands))


def execute_job(
    job: Job,
    index: int,
    env: dict[str, str],
    target_dir: Path,
    out: Path,
    diagnostics: TextIO,
    receipts: Receipts,
) -> dict[str, object]:
    """Only a successful test job may supply receipts to the documentation harness."""
    key = job.configuration
    native_key = (job.package, job.variant, job.profile)
    argv = list(job.argv)
    child_env = {**env, **job.env, "CARGO_TARGET_DIR": str(target_dir)}
    if job.extern_manifest:
        if key not in receipts.checks:
            raise ValueError("missing successful all-target receipt")
        externs, prerequisites = documentation_inputs(
            job, child_env, target_dir, out, index, diagnostics
        )
        argv.extend(externs)
    report_path: Path | None = None
    native_evidence = False
    if argv[0] == "python":
        argv[0] = sys.executable
        if job.action == "markdown":
            report_path = out / "markdown.json"
            argv += ["--reports-dir", str(out / "examples")]
        else:
            report_path = out / "examples" / f"{index}.json"
            if key in receipts.tests:
                argv += ["--test-results", str(receipts.tests[key])]
            elif job.target in {ARM, WASM} and native_key in receipts.native:
                # Only a shared package with identical features and profile.
                # Hardware-only behavior still requires its own observations.
                argv += ["--test-results", str(receipts.native[native_key])]
                native_evidence = True
        if report_path.exists() or report_path.is_symlink():
            raise ValueError("stale example receipt")
        argv += ["--report", str(report_path)]
    before = image_inputs() if job.package == PICO and job.images else {}
    started = time.monotonic()
    result = execute(argv, job.cwd, child_env)
    stdout = save_log(out, result.stdout)
    record: dict[str, object] = {
        "label": job.label,
        "index": index,
        "exit": result.code,
        "stdout": stdout,
        "stderr": save_log(out, result.stderr),
        "seconds": time.monotonic() - started,
        "argv": argv,
        "target_dir": str(target_dir),
    }
    if job.extern_manifest:
        record["documentation_inputs"] = prerequisites
    try:
        evidence = evaluate(job, result)
        for diagnostic in evidence.diagnostics:
            diagnostics.write(json_line({"index": index, **diagnostic}))
        record.update(
            tests=evidence.tests,
            compiled=sorted(evidence.targets),
            diagnostics=len(evidence.diagnostics),
            generated=generated_sources(evidence, target_dir),
        )
        problems = evidence.problems
        if job.action == "check-all" and not problems and result.code == 0:
            receipts.checks.add(key)
        if result.code == 0:
            if report_path is not None:
                record["example_sha256"] = example_receipt(job, report_path)
                record["host_scenarios_for_cross_build"] = native_evidence
            for name in job.images:
                record["image"] = inspect_image(
                    job, evidence.binaries[name], target_dir, before, out, index
                )
            if job.action == "test" and not problems:
                receipts.tests[key] = out / stdout
                receipts.native[native_key] = out / stdout
    except (AssertionError, KeyError, OSError, ValueError) as error:
        problems = [f"invalid or missing evidence: {type(error).__name__}: {error}"]
    record["problems"] = problems
    record["status"] = "blocked" if result.code is None else "failed" if problems else "passed"
    return record


def run(out: Path, env: dict[str, str], jobs: Sequence[Job], partial: bool, mode: str) -> int:
    # Keep MSVC command paths short and separate outputs for public/private docs
    # and same-named library/binary targets. No caches cross the run boundary.
    (ROOT / "target").mkdir(exist_ok=True)
    target_dir = Path(tempfile.mkdtemp(prefix="matrix-", dir=ROOT / "target"))
    (out / "examples").mkdir()
    receipts = Receipts()
    counts = {"passed": 0, "failed": 0, "blocked": 0}
    print(f"Fresh target directory {target_dir}", flush=True)
    with (
        (out / "results.jsonl").open("x", encoding="utf-8") as results,
        gzip.open(out / "diagnostics.jsonl.gz", "xt", encoding="utf-8") as diagnostics,
    ):
        for index, job in enumerate(jobs, 1):
            pool = target_dir / job.cwd / job.pool
            try:
                record = execute_job(job, index, env, pool, out, diagnostics, receipts)
            except (AssertionError, KeyError, OSError, ValueError) as error:
                record = {
                    "label": job.label,
                    "index": index,
                    "status": "blocked",
                    "exit": None,
                    "problems": [f"{type(error).__name__}: {error}"],
                }
            results.write(json_line(record))
            results.flush()
            status = str(record["status"])
            counts[status] += 1
            print(f"[{index}/{len(jobs)}] {status} {job.label}", flush=True)
    summary = {
        "mode": mode,
        "partial": partial,
        "jobs": len(jobs),
        "target_dir": str(target_dir),
        **counts,
    }
    (out / "summary.json").write_text(json_line(summary), encoding="utf-8")
    print(json_line(summary), end="")
    return int(counts["passed"] != len(jobs))


class Options(argparse.Namespace):
    mode: str
    pin: str | None
    out: Path | None
    only: list[str]
    shard: str


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("mode", choices=("plan", "baseline", "strict"))
    parser.add_argument("--out", type=Path, help="new report directory, never overwritten")
    parser.add_argument("--pin", help="dated nightly override for planning or initial baselines")
    parser.add_argument("--only", action="append", default=[], help="repeatable job label glob")
    parser.add_argument("--shard", default="1/1", help="one-based configuration shard I/N")
    args = parser.parse_args(argv, namespace=Options())
    if args.mode == "strict" and args.pin is not None:
        parser.error("strict verification requires the checked-in nightly")
    pin = toolchain(args.pin)
    stamp = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%S%fZ")
    reports = ROOT / ".superpowers/sdd/strict-nightly/matrix"
    out = (args.out or reports / f"{args.mode}-{stamp}").resolve()
    out.mkdir(parents=True, exist_ok=False)
    (out / "logs").mkdir()
    print(f"Rust {args.mode} {pin} in {out}", flush=True)
    env = environment(pin, os.environ)
    env["CARGO_TARGET_DIR"] = str(out / "metadata")
    host, packages = inventory(pin, out, env)
    partial = bool(args.only) or args.shard != "1/1"
    if args.mode != "baseline" and not partial:
        jobs = complete_plan(pin, host, packages)
    else:
        jobs = select(
            matrix(pin, host, packages, examples=args.mode != "baseline"), args.only, args.shard
        )
    plan(out, pin, host, packages, jobs, partial)
    print(f"Planned {len(jobs)} jobs, partial={partial}", flush=True)
    if args.mode == "plan":
        return 0
    return run(out, env, jobs, partial, args.mode)


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (AssertionError, KeyError, OSError, ValueError, subprocess.SubprocessError) as error:
        print(f"Rust matrix failed: {error}", file=sys.stderr)
        raise SystemExit(1) from error
