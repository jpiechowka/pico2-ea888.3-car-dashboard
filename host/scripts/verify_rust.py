"""Run the pinned Rust policy, negative controls and all compatible build jobs.

This entry point has no skip flags. Failed prerequisites block the remaining
matrix and the command exits nonzero. Use rust_matrix.py to investigate an
individual target. No command in this module invokes a firmware runner.
"""

from collections.abc import Mapping, Sequence
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import subprocess
import sys

import rust_matrix as matrix
import rust_policy as policy
import rust_suppressions


def base_revision(root: Path, env: Mapping[str, str]) -> str:
    """Resolve CI's trusted parent or the local upstream/master reference."""
    if "RUST_POLICY_BASE" in env:
        return env["RUST_POLICY_BASE"]
    if env.get("GITHUB_ACTIONS"):
        raise ValueError("missing trusted revision for CI")
    branches = (
        policy.git(root, "for-each-ref", "--format=%(refname)", "refs/remotes")
        .decode()
        .splitlines()
    )
    ref = "refs/remotes/origin/master" if "refs/remotes/origin/master" in branches else "HEAD"
    return policy.git(root, "rev-parse", "--verify", ref).decode().strip()


def control(out: Path, name: str, args: Sequence[str], env: Mapping[str, str]) -> bool:
    """Retain bounded raw streams and reject any uncompleted or failed child."""
    result = matrix.execute([sys.executable, *args], ".", env)
    record = {
        "argv": [sys.executable, *args],
        "exit": result.code,
        "error": result.error,
        "stdout": matrix.save_log(out, result.stdout),
        "stderr": matrix.save_log(out, result.stderr),
    }
    (out / (name + ".json")).write_text(matrix.json_line(record), encoding="utf-8")
    print(f"{name}: {result.code}", flush=True)
    if result.code != 0:
        print(
            result.error or (result.stdout + result.stderr).decode("utf-8", "replace")[-2000:],
            file=sys.stderr,
        )
        return False
    return True


def prerequisites(job: matrix.Job, host: str) -> bool:
    """Schedule shared builds, tests, docs and full-group diagnostics before consumers."""
    if job.action == "fmt":
        return True
    if job.cwd != "." or job.profile != "dev" or job.variant != "default" or job.target != host:
        return False
    if job.package == "workspace":
        return job.action in {"check-all", "clippy", "doc-public-lib", "doc-private-lib", "doctest"}
    return job.action in {"check", "test", "doctest"}


def verify(out: Path) -> int:
    """Require the same candidate bytes at both ends of a successful run."""
    root = matrix.ROOT
    before = policy.snapshot(root)
    policy.policy(root)
    base = base_revision(root, os.environ)
    status = policy.trusted(root, base)
    errors = rust_suppressions.audit(root)
    if errors:
        raise ValueError("\n".join(errors))
    print(f"Policy {status} against {base}. No approved exceptions.", flush=True)
    pin = matrix.toolchain(None)
    env = matrix.environment(pin, os.environ)
    env["CARGO_TARGET_DIR"] = str(out / "metadata")
    host, members = matrix.inventory(pin, out, env)
    policy.coverage(root, members)
    policy.live(out, host, env)
    jobs = matrix.complete_plan(pin, host, members)
    matrix.plan(out, pin, host, members, jobs, False)
    first = [job for job in jobs if prerequisites(job, host)]
    print(f"{len(jobs)} planned jobs, {len(first)} prerequisite jobs.", flush=True)
    records: dict[str, object] = {
        "base": base,
        "sha256": before,
        "planned": len(jobs),
        "complete": False,
    }
    success = False
    try:
        # Keep independent controls running even if one fails. A failed
        # shared build cannot establish coverage for its dependent images.
        controls = [
            control(
                out,
                "tests",
                ["-m", "unittest", "discover", "-s", "host/scripts", "-p", "test_rust*.py"],
                env,
            ),
            control(out, "abi", ["host/scripts/rust_abi.py", "--out", str(out / "abi")], env),
            control(
                out,
                "probes",
                ["host/scripts/rust_probes.py", "--report", str(out / "probe-results.json")],
                env,
            ),
        ]
        stage = out / "prerequisites"
        (stage / "logs").mkdir(parents=True)
        matrix.plan(stage, pin, host, members, first, True)
        prerequisite_status = matrix.run(stage, env, first, True, "strict")
        records.update(controls=controls, prerequisites=prerequisite_status)
        if prerequisite_status or not all(controls):
            records.update(unrun=len(jobs) - len(first))
            print(
                f"Prerequisites failed. {len(jobs) - len(first)} remaining jobs unverified.",
                file=sys.stderr,
            )
        else:
            # Fresh outputs ensure prerequisite artifacts cannot stand in
            # for the complete, ordered test and documentation receipts.
            status_code = matrix.run(out, env, jobs, False, "strict")
            records.update(matrix=status_code)
            success = status_code == 0
        if before != policy.snapshot(root):
            raise ValueError("candidate changed during verification")
        records["complete"] = success
    finally:
        (out / "verification.json").write_text(
            json.dumps(records, indent=2) + "\n", encoding="utf-8"
        )
    return int(not success)


def main() -> int:
    """Create new evidence outside source paths. Never replace a prior run."""
    if len(sys.argv) != 1:
        raise ValueError("the repository gate does not accept partial selectors")
    stamp = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%S%fZ")
    out = matrix.ROOT / "target" / ("rust-verification-" + stamp)
    (out / "logs").mkdir(parents=True, exist_ok=False)
    print(f"Verification evidence: {out}", flush=True)
    return verify(out)


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (
        AssertionError,
        KeyError,
        TypeError,
        OSError,
        RuntimeError,
        ValueError,
        subprocess.SubprocessError,
    ) as error:
        print(f"Rust verification failed: {error}", file=sys.stderr)
        raise SystemExit(1) from error
