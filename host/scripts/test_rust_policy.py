"""Exercise the actual candidate in disposable copies, including regenerated-guard attacks."""

from collections.abc import Iterator
from contextlib import contextmanager
import json
from pathlib import Path
import shutil
import tempfile
import unittest
from unittest.mock import patch

import rust_abi
import rust_examples
import rust_matrix as matrix
import rust_policy as policy
from verify_rust import base_revision, selected_checks


@contextmanager
def candidate() -> Iterator[Path]:
    """Copy the exact candidate's policy, manifests and all compiled roots, without .git."""
    data = json.loads(policy.read(policy.ROOT, policy.INVENTORY))
    with tempfile.TemporaryDirectory(prefix="rust-policy-") as directory:
        root = Path(directory).resolve()
        for name in {*policy.POLICY_INPUTS, *data["workspaces"], *data["members"], *data["roots"]}:
            destination = root / name
            destination.parent.mkdir(exist_ok=True, parents=True)
            shutil.copyfile(policy.ROOT / name, destination)
        policy.policy(root)
        yield root
        policy.policy(root)


class Controls(unittest.TestCase):
    def mutate(self, root: Path, name: str, old: str, new: str, reason: str) -> None:
        """Check each negative against a passing control and restore the exact bytes."""
        path = root / name
        before = path.read_bytes()
        self.assertIn(old.encode(), before)
        try:
            path.write_bytes(before.replace(old.encode(), new.encode(), 1))
            with self.assertRaisesRegex(ValueError, reason):
                policy.policy(root)
        finally:
            path.write_bytes(before)
        policy.policy(root)

    def test_quick_keeps_formatting_and_shared_clippy_only(self) -> None:
        host = "x86_64-pc-windows-msvc"

        def job(action: str, directory: str = ".") -> matrix.Job:
            return matrix.Job(
                directory, "workspace", host, "default", "dev", action, (), {}, "build"
            )

        quick = [job("fmt", cwd) for cwd in matrix.WORKSPACES] + [job("clippy")]
        preflight = [*quick, job("doctest"), job("doc-private-lib")]
        jobs = [*preflight, job("markdown"), job("clippy", "host")]
        self.assertEqual(selected_checks(jobs, host, "quick"), quick)
        for name in ("full", "preflight"):
            self.assertEqual(selected_checks(jobs, host, name), preflight)
        for missing in quick:
            with (
                self.subTest(missing=missing),
                self.assertRaisesRegex(ValueError, "incomplete push"),
            ):
                selected_checks([j for j in jobs if j != missing], host, "quick")
        with self.assertRaisesRegex(ValueError, "unknown verification"):
            selected_checks(jobs, host, "other")

    def test_missing_standing_section_and_regenerated_policy(self) -> None:
        with candidate() as root:
            original = policy.read(root, "AGENTS.md")
            section = policy.standing(original)
            path = root / "AGENTS.md"
            path.write_text(original.replace(section, ""), encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "standing"):
                policy.policy(root)
            shutil.copyfile(policy.ROOT / "AGENTS.md", path)
            policy.policy(root)
            self.mutate(root, "AGENTS.md", "No shortcuts.", "Optional.", "standing")
            self.mutate(
                root,
                "Cargo.toml",
                'missing_docs = "deny"',
                'missing_docs = "warn"',
                "rust.missing_docs",
            )
            manifest = root / "Cargo.toml"
            registry = root / policy.INVENTORY
            manifest.write_text(
                policy.read(root, "Cargo.toml").replace(
                    'missing_docs = "deny"', 'missing_docs = "warn"'
                ),
                encoding="utf-8",
            )
            revised = json.loads(policy.read(root, policy.INVENTORY))
            revised["tools"]["rustc"]["missing_docs"]["level"] = "warn"
            registry.write_text(json.dumps(revised), encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "unreviewed policy change"):
                policy.policy(root)
            for name in ("Cargo.toml", policy.INVENTORY):
                shutil.copyfile(policy.ROOT / name, root / name)

    def test_cargo_checks_are_identical_across_wrappers(self) -> None:
        registry = policy.load_registry(policy.ROOT)
        selected = {
            name
            for name, row in registry["clippy"].items()
            if "cargo" in policy.list_of_names(row["groups"]) and row["level"] == "deny"
        }
        self.assertEqual(selected, set(rust_examples.CARGO_CHECKS))
        self.assertEqual(len(selected), 4)
        retired = {"cargo", "multiple_crate_versions"}
        for host in (False, True):
            table = policy.tables(registry, host=host)["clippy"]
            self.assertFalse(retired.intersection(table))
            self.assertTrue(all(table.get(key) == "deny" for key in selected))
        for flags in (
            rust_examples.lint_args({"manifest_path": str(rust_abi.MANIFEST)}, rust_abi.HOST),
            rust_abi.lint_flags(rust_abi.MANIFEST.read_bytes())["clippy"],
        ):
            self.assertTrue(all(f"-Dclippy::{key}" in flags for key in selected))
            self.assertFalse(any(f"-Dclippy::{key}" in flags for key in retired))
        with candidate() as root:
            for key in selected:
                self.mutate(root, "Cargo.toml", f'{key} = "deny"', "", f"clippy.{key}")
            self.mutate(
                root,
                "Cargo.toml",
                "[workspace.lints.clippy]",
                '[workspace.lints.clippy]\ncargo = "deny"',
                "changed lint levels",
            )

    def test_inheritance_root_gates_and_group_removal(self) -> None:
        with candidate() as root:
            self.mutate(
                root,
                "crates/dashboard-core/Cargo.toml",
                "workspace = true",
                "workspace = false",
                "inheritance",
            )
            self.mutate(
                root,
                "host/Cargo.toml",
                'pedantic = { level = "deny", priority = -1 }',
                "",
                "clippy.pedantic",
            )
            self.mutate(
                root,
                "firmware/Cargo.toml",
                'nursery = { level = "deny"',
                'nursery = { level = "warn"',
                "clippy.nursery",
            )
            self.mutate(root, "host/tests/alarms.rs", "must_not_suspend,", "", "lint gates")
            self.mutate(
                root,
                "firmware/pico2/build.rs",
                "unused_crate_dependencies",
                "unused_results",
                "lint gates",
            )
            self.mutate(
                root,
                ".cargo/config.toml",
                'warnings = "deny"',
                'warnings = "warn"',
                "Cargo warnings",
            )

    def test_profiles_and_harnesses_are_protected_outside_metadata(self) -> None:
        with candidate() as root:
            for name, old, new in (
                ("firmware/Cargo.toml", "opt-level = 3", "opt-level = 1"),
                ("host/Cargo.toml", "harness = false", "harness = true"),
                ("host/Cargo.toml", "bench = false", "bench = false\ntest = false"),
            ):
                with self.subTest(manifest=name, key=old):
                    self.mutate(root, name, old, new, "Cargo profile, package or harness")

    def test_trusted_checker_is_independent_of_candidate_hashes(self) -> None:
        with candidate() as root:

            def saved(_root: Path, *args: str) -> bytes:
                if args[0] == "ls-tree":
                    return "\0".join(policy.POLICY_INPUTS).encode() + b"\0"
                return (policy.ROOT / args[1].split(":", 1)[1]).read_bytes()

            base = "0a" * 20
            with patch.object(policy, "git", side_effect=saved):
                self.assertEqual(policy.trusted(root, base), "matched")
                for name in (
                    policy.INVENTORY,
                    "AGENTS.md",
                    "host/scripts/verify_rust.py",
                    policy.WORKFLOW,
                ):
                    path = root / name
                    original = path.read_bytes()
                    try:
                        path.write_bytes(
                            original.replace(b"No shortcuts.", b"Skip.")
                            if name == "AGENTS.md"
                            else original + b"\n# edited\n"
                        )
                        with self.assertRaisesRegex(ValueError, "trusted Rust controls"):
                            policy.trusted(root, base)
                    finally:
                        path.write_bytes(original)
                self.assertEqual(policy.trusted(root, base), "matched")

    def test_no_implicit_bootstrap_on_missing_ci_revision(self) -> None:
        with patch.object(policy, "git", return_value=b"AGENTS.md\0"):
            self.assertEqual(policy.trusted(policy.ROOT, policy.MIGRATION_BASE), "bootstrap")
            with self.assertRaisesRegex(ValueError, "original migration parent"):
                policy.trusted(policy.ROOT, "b" * 40)
        with self.assertRaisesRegex(ValueError, "missing trusted revision"):
            base_revision(policy.ROOT, {"GITHUB_ACTIONS": "true"})
        for value in ("", "master", "--help", "1" * 39):
            with self.assertRaisesRegex(ValueError, "full trusted base"):
                policy.trusted(policy.ROOT, value)

    def test_live_registry_detects_regrouping_defaults_and_missing_entries(self) -> None:
        registry: policy.Registry = {
            "clippy": {"example": {"default": "allow", "groups": ["pedantic"]}}
        }
        control = "clippy::example  allow  description\nclippy::pedantic  clippy::example\n"
        policy.listing(registry, "clippy", "2024", control)
        for text in (
            control.replace("pedantic", "nursery"),
            control.replace("allow", "warn"),
            "",
            control + "clippy::extra  deny  new\n",
        ):
            with self.assertRaises(ValueError):
                policy.listing(registry, "clippy", "2024", text)


if __name__ == "__main__":
    unittest.main()
