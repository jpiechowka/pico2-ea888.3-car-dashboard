"""Verify Rust matrix admission and failure accounting without invoking a device."""

from dataclasses import replace
import gzip
import io
import json
from pathlib import Path
import tempfile
import tomllib
import unittest
from unittest.mock import patch

import rust_matrix as matrix

PIN = matrix.toolchain(None)
HOST = "x86_64-pc-windows-msvc"
LIB = matrix.Target("lib", "demo", "src/lib.rs", (), True, True, True)
TEST = matrix.Target("test", "resolver", "tests/resolver.rs", (), False, False, True)
PACKAGE = matrix.Package(".", "demo", "2024", "Cargo.toml", {}, (LIB, TEST))
CHECK = next(matrix.configuration(PIN, [PACKAGE], HOST, matrix.Features()))
FINISH = b'{"reason":"build-finished","success":true}\n'


def firmware(name: str) -> matrix.Package:
    """Read the real feature declarations and binary selection rules."""
    manifest = f"firmware/{name}/Cargo.toml"
    with (matrix.ROOT / manifest).open("rb") as stream:
        data = tomllib.load(stream)
    binaries = tuple(
        matrix.Target(
            "bin",
            item["name"],
            item["path"],
            tuple(item.get("required-features", ())),
            True,
            False,
            item.get("test", True),
        )
        for item in data["bin"]
    )
    targets = (LIB, *binaries) if "lib" in data else binaries
    return matrix.Package(
        "firmware",
        data["package"]["name"],
        data["package"]["edition"],
        manifest,
        {key: tuple(value) for key, value in data["features"].items()},
        targets,
    )


def artifact(path: str) -> bytes:
    return matrix.json_line(
        {"reason": "compiler-artifact", "target": {"src_path": str(matrix.ROOT / path)}}
    ).encode()


class Coverage(unittest.TestCase):
    def test_inventory_and_plan_preserve_conditional_binary_and_edition(self) -> None:
        manifest = matrix.ROOT / "firmware/ble-probe/Cargo.toml"
        source = manifest.parent / "src/bin/ngm_identity.rs"
        raw = {
            "version": 1,
            "workspace_root": str(matrix.ROOT / "firmware"),
            "workspace_members": ["probe-id"],
            "workspace_default_members": [],
            "packages": [
                {
                    "name": matrix.PROBE,
                    "manifest_path": str(manifest),
                    "id": "probe-id",
                    "edition": "2024",
                    "features": {"ngm-identity": []},
                    "targets": [
                        {
                            "name": "ngm-identity",
                            "kind": ["bin"],
                            "required-features": ["ngm-identity"],
                            "doc": True,
                            "doctest": False,
                            "test": False,
                            "src_path": str(source),
                        }
                    ],
                }
            ],
        }
        (package,) = matrix.metadata("firmware", matrix.json_line(raw).encode())
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp)
            jobs = list(
                matrix.configuration(PIN, [package], matrix.ARM, matrix.Features(("ngm-identity",)))
            )
            matrix.plan(out, PIN, HOST, [package], jobs, partial=True)
            report = json.loads((out / "plan.json").read_text(encoding="utf-8"))
            self.assertEqual(report["packages"][0]["edition"], "2024")
            self.assertEqual(report["packages"][0]["targets"][0]["required"], ["ngm-identity"])
            self.assertEqual(report["jobs"][0]["argv"], list(jobs[0].argv))
            self.assertTrue(report["partial"])
            with self.assertRaises(FileExistsError):
                matrix.plan(out, PIN, HOST, [package], jobs, partial=True)
        with self.assertRaisesRegex(ValueError, "changed default workspace member"):
            matrix.metadata(
                "firmware",
                matrix.json_line({**raw, "workspace_default_members": ["probe-id"]}).encode(),
            )

    def test_dashboard_excludes_only_incompatible_feature_sets(self) -> None:
        device = firmware("pico2")
        rows = list(matrix.variants(device, matrix.ARM))
        # 8 named clocks, implicit stock and a custom clock control.
        self.assertEqual(len(set(rows)), 10 * 4 * 2 * 32)
        self.assertEqual(len(rows), len(set(rows)))
        for row in rows:
            self.assertLessEqual(len(set(row.enabled).intersection(matrix.BACKENDS)), 1)
            clocks = [key for key in row.enabled if key.startswith("cpu")]
            self.assertLessEqual(len(clocks) + int(row.custom), 1)
        self.assertIn(matrix.Features(("demo", "frame-trace", "te-trace"), no_default=True), rows)
        self.assertIn(
            matrix.Features(("ble-obd", "cpu280-spi70-1v30", "frame-trace", "te-trace")), rows
        )
        self.assertIn(matrix.Features(("serial-display", "full-frame")), rows)
        extra = replace(device, features={**device.features, "unreviewed": ()})
        with self.assertRaisesRegex(ValueError, "constraints"):
            list(matrix.variants(extra, matrix.ARM))

    def test_probe_aliases_select_each_eligible_binary_in_both_profiles(self) -> None:
        probe = firmware("ble-probe")
        variants = list(matrix.variants(probe, matrix.ARM))
        self.assertEqual(len(variants), 6)
        for variant in variants:
            tools = {"ble-probe"}
            if "ngm-collector" in variant.enabled:
                tools.update(("ngm-collector", "ngm-identity"))
            if "ngm-identity" in variant.enabled:
                tools.add("ngm-identity")
            jobs = list(matrix.configuration(PIN, [probe], matrix.ARM, variant))
            for profile in ("dev", "release"):
                links = [j for j in jobs if j.profile == profile and j.images]
                self.assertEqual({name for j in links for name in j.images}, tools)
                for job in links:
                    self.assertEqual(job.argv[job.argv.index("--bin") + 1], job.images[0])
                    self.assertEqual(
                        "llvm-args=--inline-threshold=100000" in job.argv, profile == "release"
                    )
            self.assertTrue(
                all("ble-obd" not in j.argv and matrix.PICO not in j.argv for j in jobs)
            )

    def test_embedded_jobs_keep_compiler_settings_and_never_run_a_test_runner(self) -> None:
        for name in ("pico2", "ble-probe"):
            jobs = list(matrix.configuration(PIN, [firmware(name)], matrix.ARM, matrix.Features()))
            for job in jobs:
                self.assertNotIn(job.argv[2], {"test", "run", "bench"})
                self.assertFalse(
                    {"--workspace", "--all-targets", "--all-features"}.intersection(job.argv)
                )
                self.assertIn(matrix.ARM, job.argv)
                self.assertNotIn("RUSTFLAGS", job.env)
                self.assertIn("target-cpu=cortex-m33", job.env["RUSTDOCFLAGS"])
                self.assertIn("-D warnings", job.env["RUSTDOCFLAGS"])
                self.assertEqual(job.env["CARGO_PROFILE_RELEASE_STRIP"], "none")
        arm = next(matrix.configuration(PIN, [PACKAGE], matrix.ARM, matrix.Features()))
        self.assertEqual(arm.env["RUSTFLAGS"], "-C target-cpu=cortex-m33")

    def test_host_targets_and_private_docs_do_not_collide(self) -> None:
        binary = matrix.Target("bin", "demo", "src/main.rs", (), True, False, True)
        example = matrix.Target("example", "sample", "examples/sample.rs", (), False, False, False)
        bench = replace(TEST, kind="bench", path="benches/resolver.rs")
        pkg = replace(PACKAGE, targets=(LIB, binary, example, TEST, bench))
        jobs = list(matrix.configuration(PIN, [pkg], HOST, matrix.Features()))
        self.assertEqual(jobs[0].action, "check")
        self.assertNotIn("--all-targets", jobs[0].argv)
        for profile in ("dev", "release"):
            group = {j.action: j for j in jobs if j.profile == profile}
            self.assertIn("--all-targets", group["check-all"].argv)
            self.assertIn("--all-targets", group["test"].argv)
            self.assertIn("--no-fail-fast", group["test"].argv)
            self.assertIn("--doc", group["doctest"].argv)
            self.assertEqual(group["clippy"].argv[-3:], ("--", "-D", "warnings"))
            self.assertIn("--keep-going", group["clippy"].argv)
            self.assertEqual(
                len({j.pool for j in group.values() if j.action.startswith("doc-")}), 10
            )
            self.assertEqual(
                len([j for j in group.values() if j.action.startswith("examples-")]), 5
            )
            for job in group.values():
                self.assertIn(HOST, job.argv)
                self.assertEqual("--release" in job.argv, profile == "release")
                if job.argv[0] == "cargo":
                    self.assertIn("--locked", job.argv)

    def test_shards_are_disjoint_complete_and_keep_configuration_dependencies(self) -> None:
        jobs = [
            row
            for feature in ["a", "b", "c", "d", "e", "f", "g", "h"]
            for row in matrix.configuration(PIN, [PACKAGE], HOST, matrix.Features((feature,)))
        ]
        shards = [matrix.select(jobs, [], f"{part}/2") for part in (1, 2)]
        left, right = [{job.configuration for job in group} for group in shards]
        self.assertFalse(left & right)
        self.assertEqual({job.configuration for job in jobs}, left | right)
        focused = matrix.select(jobs, ["*/default+a/dev/doc-private-test-resolver"], "1/1")
        self.assertEqual([j.action for j in focused], ["check-all", "doc-private-test-resolver"])
        for patterns, shard in ((["missing"], "1/1"), (["*", "missing"], "1/1"), ([], "0/2")):
            with self.assertRaises(ValueError):
                matrix.select(jobs, patterns, shard)
        with self.assertRaisesRegex(ValueError, "duplicate"):
            matrix.select([CHECK, CHECK], [], "1/1")

    def test_overrides_do_not_survive_or_mutate_the_caller(self) -> None:
        original = {
            "PATH": "tools",
            "CARGO_TARGET_DIR": "old",
            "RUSTC_WRAPPER": "cache",
            "CARGO_BUILD_BUILD_DIR": "old",
            "RUSTDOCFLAGS": "external",
            "CARGO_TARGET_THUMBV8M_MAIN_NONE_EABIHF_RUSTFLAGS": "external",
            "CARGO_ENCODED_RUSTFLAGS": "external",
            "RUSTFLAGS": "external",
            "CARGO_PROFILE_RELEASE_STRIP": "true",
            "CLIPPY_CONF_DIR": "external",
            "DASHBOARD_CPU_HZ": "changed",
            "RUST_TEST_THREADS": "1",
        }
        got = matrix.environment(PIN, original)
        self.assertEqual(original["RUSTC_WRAPPER"], "cache")
        self.assertEqual(got["RUSTC_WRAPPER"], "")
        self.assertEqual(got["RUSTC_WORKSPACE_WRAPPER"], "")
        self.assertEqual(got["CARGO_INCREMENTAL"], "0")
        self.assertEqual(got["RUSTUP_TOOLCHAIN"], PIN)
        self.assertEqual(set(got).intersection(original), {"PATH", "RUSTC_WRAPPER"})


class Results(unittest.TestCase):
    def test_generated_sources_bound_to_the_actual_package_and_fresh_target(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            generated = root / "build" / "out"
            generated.mkdir(parents=True)
            generator = "firmware/pico2/build.rs"
            output = generated / "clock_profile.rs"
            output.write_text(
                "/// Requested SPI rate in Hz.\npub const SPI: u32 = 125000;\n", encoding="utf-8"
            )
            build = {
                "reason": "compiler-artifact",
                "package_id": "dashboard",
                "target": {"kind": ["custom-build"], "src_path": str(matrix.ROOT / generator)},
            }
            emitted = {
                "reason": "build-script-executed",
                "package_id": "dashboard",
                "out_dir": str(generated),
            }
            data = (
                (matrix.json_line(build) + matrix.json_line(emitted)).encode()
                + artifact(LIB.path)
                + FINISH
            )
            row = replace(CHECK, cwd="firmware", package=matrix.PICO)
            evidence = matrix.evaluate(row, matrix.Capture(0, data, b""))
            digests = matrix.generated_sources(evidence, root)
            self.assertEqual(set(digests), {"firmware/pico2/build.rs/clock_profile.rs"})
            self.assertFalse(evidence.problems)
            with self.assertRaisesRegex(ValueError, "outside"):
                matrix.generated_sources(evidence, root / "another")
            output.write_text("/*", encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "unterminated"):
                matrix.generated_sources(evidence, root)
            missing = matrix.evaluate(row, matrix.Capture(0, artifact(LIB.path) + FINISH, b""))
            self.assertIn(f"missing build script {generator}", missing.problems)

    def test_lint_warnings_and_cargo_warnings_are_failures_even_at_exit_zero(self) -> None:
        healthy = artifact(LIB.path) + FINISH
        self.assertFalse(matrix.evaluate(CHECK, matrix.Capture(0, healthy, b"")).problems)
        for warning in (
            b"warning: cargo problem",
            b"Warning: bad rustfmt key",
            b"LINK : warning LNK9999: message",
        ):
            self.assertTrue(matrix.evaluate(CHECK, matrix.Capture(0, healthy, warning)).problems)
        warning_json = {
            "reason": "compiler-message",
            "message": {
                "level": "warning",
                "code": {"code": "missing_docs"},
                "message": "undocumented",
                "spans": [
                    {
                        "file_name": "src/lib.rs",
                        "line_start": 7,
                        "column_start": 3,
                        "is_primary": True,
                    }
                ],
            },
        }
        evidence = matrix.evaluate(
            CHECK, matrix.Capture(0, matrix.json_line(warning_json).encode() + healthy, b"")
        )
        self.assertTrue(evidence.problems)
        self.assertEqual(evidence.diagnostics[0]["lint"], "missing_docs")
        self.assertEqual(
            evidence.diagnostics[0]["spans"],
            [{"file_name": "src/lib.rs", "line_start": 7, "column_start": 3}],
        )

    def test_missing_targets_partial_output_and_nonzero_exit_cannot_pass(self) -> None:
        for result in (
            matrix.Capture(0, artifact(LIB.path), b""),
            matrix.Capture(0, artifact(TEST.path) + FINISH, b""),
            matrix.Capture(101, artifact(LIB.path) + FINISH, b""),
            matrix.Capture(None, b"", b"", "timeout"),
        ):
            self.assertTrue(matrix.evaluate(CHECK, result).problems)
        with self.assertRaises(ValueError):
            matrix.evaluate(CHECK, matrix.Capture(0, b"{bad\n" + FINISH, b""))

    def test_ignored_filtered_failed_or_missing_test_results_cannot_pass(self) -> None:
        doctest = replace(CHECK, action="doctest")
        output = artifact(LIB.path) + FINISH
        counts = b"test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out"
        self.assertFalse(matrix.evaluate(doctest, matrix.Capture(0, output + counts, b"")).problems)
        for invalid in (
            b"",
            counts.replace(b"1 passed", b"0 passed"),
            counts.replace(b"0 failed", b"1 failed"),
            counts.replace(b"0 ignored", b"1 ignored"),
            counts.replace(b"0 measured", b"30 measured"),
            counts.replace(b"0 filtered", b"1 filtered"),
        ):
            self.assertTrue(
                matrix.evaluate(doctest, matrix.Capture(0, output + invalid, b"")).problems
            )

    def test_a_passing_suite_cannot_replace_another_suites_missing_tests(self) -> None:
        job = replace(CHECK, action="test", package="dashboard-build-profiles")
        programs = {
            "crates/dashboard-build-profiles/src/lib.rs": Path("lib.exe"),
            "crates/dashboard-build-profiles/tests/resolver.rs": Path("resolve.exe"),
        }
        runs = ["resolve.exe", "lib.exe"]
        counts = [{"passed": 14}, {"passed": 2}]
        self.assertEqual(matrix.check_suites(job, programs, runs, counts), [])
        self.assertIn("resolver.rs", matrix.check_suites(job, programs, runs[::-1], counts)[0])
        self.assertTrue(matrix.check_suites(job, programs, runs, counts[:1]))
        self.assertTrue(matrix.check_suites(job, programs, runs * 2, counts * 2))
        self.assertTrue(matrix.check_suites(job, {}, [], []))
        self.assertEqual(
            set(matrix.ROOT_SUITES["dashboard-config"]), set(matrix.CONFIG_WITHOUT_JSON)
        )
        self.assertEqual(sum(matrix.CONFIG_WITHOUT_JSON.values()), 85)
        self.assertEqual(sum(matrix.ROOT_SUITES["dashboard-config"].values()), 137)

    def test_artifacts_alone_do_not_prove_execution(self) -> None:
        job = replace(CHECK, action="test", expected=(LIB.path, TEST.path))

        def harness(target: matrix.Target) -> bytes:
            row = json.loads(artifact(target.path))
            row["target"]["name"] = target.name
            row.update(profile={"test": True}, executable=str(matrix.ROOT / target.name))
            return matrix.json_line(row).encode()

        build = harness(LIB) + harness(TEST) + FINISH
        run = b"test named ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\n"
        stderr = b"Running lib (demo)\nRunning test (resolver)\n"
        self.assertFalse(
            matrix.evaluate(job, matrix.Capture(0, build + run + run, stderr)).problems
        )
        for out, err in [
            (build + run, stderr),
            (build + run + run, b""),
            (build + run + run, stderr.replace(b"resolver", b"other")),
            (build + run + run.replace(b"named ... ok", b"invalid"), stderr),
        ]:
            self.assertTrue(matrix.evaluate(job, matrix.Capture(0, out, err)).problems)

    def test_success_without_matching_example_receipt_fails(self) -> None:
        job = next(
            row
            for row in matrix.configuration(PIN, [PACKAGE], HOST, matrix.Features())
            if row.action.startswith("examples-")
        )
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp)
            (out / "logs").mkdir()
            (out / "examples").mkdir()
            with patch.object(matrix, "execute", return_value=matrix.Capture(0, b"", b"")):
                record = matrix.execute_job(job, 1, {}, out, out, io.StringIO(), matrix.Receipts())
            self.assertEqual(record["status"], "failed")
            receipt = out / "examples/1.json"
            receipt.write_text(
                json.dumps(
                    {"pin": PIN, "errors": [], "commands": [{}], "configuration": ["other"]}
                ),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(ValueError, "configuration mismatch"):
                matrix.example_receipt(job, receipt)
            with self.assertRaisesRegex(ValueError, "stale example receipt"):
                matrix.execute_job(job, 1, {}, out, out, io.StringIO(), matrix.Receipts())

    def test_test_rustdoc_requires_the_real_library_and_transitive_metadata(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            manifest = root / "Cargo.toml"
            lib = root / "libdemo.rmeta"
            dep = root / "dependency" / "serde.rmeta"
            dep.parent.mkdir()
            lib.touch()
            dep.touch()

            def message(file: Path, test: bool) -> bytes:
                return matrix.json_line(
                    {
                        "reason": "compiler-artifact",
                        "manifest_path": str(file.parent / "Cargo.toml"),
                        "profile": {"test": test},
                        "filenames": [str(file)],
                        "target": {"name": file.stem, "kind": ["lib"]},
                    }
                ).encode()

            good = message(lib, False)
            stream = good + message(lib, True) + message(dep, False)
            self.assertEqual(
                matrix.rustdoc_extern(stream, manifest),
                ("--extern", f"libdemo={lib}", f"-Ldependency={dep.parent}"),
            )
            for invalid in (b"", message(lib, True), good + good, message(dep, False)):
                with self.assertRaises(ValueError):
                    matrix.rustdoc_extern(invalid, manifest)

    def test_documentation_inputs_require_direct_edges_and_matching_artifacts(self) -> None:
        """A renamed dev dependency is direct, while an indirect dependency is search-only."""
        with tempfile.TemporaryDirectory() as tmp:
            pool = Path(tmp).resolve()
            manifest = pool / "Cargo.toml"
            source = pool / "bench.rs"
            compiled = pool / HOST / "release"
            compiled.mkdir(parents=True)
            selected = {"kind": ["bench"], "name": "demo", "src_path": str(source)}
            profile = dict(
                panic="abort",
                opt_level="3",
                debuginfo=0,
                overflow_checks=False,
                debug_assertions=False,
            )
            root = dict(
                pkg_id="local", platform=HOST, target=selected, profile=profile, features=["a"]
            )
            units = [
                dict(
                    pkg_id=package,
                    platform=HOST,
                    mode="check",
                    features=["a"] if package == "local" else [],
                    profile=profile,
                    target={"kind": ["lib"], "name": package},
                )
                for package in ["local", "serde", "criterion"]
            ]
            edges = [
                dict(index=i, extern_crate_name=alias, noprelude=False)
                for i, alias in enumerate(["local", "serde", "timing"])
            ]

            def graph(mode: str, **edits: object) -> str:
                chosen = dict(
                    root, mode=mode, dependencies=edges if mode == "check" else edges[1:2]
                )
                return matrix.json_line(dict(version=1, roots=[3], units=[*units, chosen | edits]))

            def artifact_line(name: str, **edits: object) -> str:
                folder = compiled / name
                folder.mkdir(exist_ok=True)
                path = folder / ("lib" + name + ".rmeta")
                path.touch()
                return matrix.json_line(
                    dict(
                        reason="compiler-artifact",
                        target={"name": name, "kind": ["lib"]},
                        manifest_path=str(manifest if name == "local" else folder / "Cargo.toml"),
                        package_id=name,
                        profile=profile | {"test": False},
                        features=["a"] if name == "local" else [],
                        filenames=[str(path)],
                    )
                    | edits
                )

            stub = compiled / "libdemo-123.rmeta"
            stub.touch()

            def selected_line(**edits: object) -> str:
                return matrix.json_line(
                    dict(
                        reason="compiler-artifact",
                        target=selected,
                        manifest_path=str(manifest),
                        package_id="local",
                        features=["a"],
                        profile=profile | {"test": True},
                        filenames=[str(stub)],
                    )
                    | edits
                )

            def build() -> str:
                return (
                    "".join(
                        artifact_line(name) for name in ("local", "serde", "criterion", "hidden")
                    )
                    + selected_line()
                    + FINISH.decode()
                )

            def run(doc: str, check: str, output: str) -> tuple[str, ...]:
                inputs = iter((doc, check, output))
                return matrix.documentation_externs(
                    lambda args: next(inputs), ["--bench", "demo"], manifest, source, HOST, pool
                )

            doc, checked, raw = graph("doc"), graph("check"), build()
            units[0]["features"] = []
            with self.assertRaises(ValueError):
                run(
                    doc,
                    graph("check"),
                    raw.replace(artifact_line("local"), artifact_line("local", features=[])),
                )
            units[0]["features"] = ["a"]
            self.assertEqual(
                run(doc, checked, raw),
                (
                    "--extern",
                    f"local={compiled / 'local/liblocal.rmeta'}",
                    f"--extern=timing={compiled / 'criterion/libcriterion.rmeta'}",
                    *(
                        f"-Ldependency={compiled / name}"
                        for name in ("criterion", "hidden", "local", "serde")
                    ),
                ),
            )
            for invalid in (
                graph("check", platform="foreign"),
                graph("check", profile=profile | {"panic": "unwind"}),
                graph("check", features=[]),
                graph("check", dependencies=edges + [edges[1]]),
                graph("check", dependencies=edges[:1]),
                graph("check", dependencies=edges + [dict(index=-1)]),
                graph("check", target=selected | {"kind": ["test"]}),
                graph("check", pkg_id="foreign"),
                graph("check", dependencies=[edges[0], edges[1] | {"index": 2}, edges[2]]),
                graph("check", dependencies=[*edges[:2], edges[2] | {"noprelude": True}]),
            ):
                with self.subTest(case=invalid), self.assertRaises(ValueError):
                    run(doc, invalid, raw)
            for invalid in (
                raw + FINISH.decode(),
                raw.removesuffix(FINISH.decode()),
                raw + artifact_line("local"),
                raw.replace(selected_line(), selected_line(profile=profile | {"test": False})),
                raw.replace(
                    selected_line(),
                    selected_line(profile=profile | {"test": True, "opt_level": "0"}),
                ),
                raw.replace(selected_line(), selected_line(features=[])),
                raw.replace(selected_line(), selected_line(filenames=[])),
                raw.replace(
                    selected_line(), selected_line(filenames=[str(pool / "missing.rmeta")])
                ),
                raw.replace(selected_line(), selected_line(manifest_path=str(pool / "other"))),
                matrix.json_line({"reason": "compiler-message", "message": {"level": "error"}})
                + raw,
                matrix.json_line({"reason": "compiler-message", "message": {"level": "warning"}})
                + raw,
                raw.replace(artifact_line("criterion"), ""),
                raw.replace(artifact_line("local"), artifact_line("local", features=["other"])),
                raw.replace(
                    artifact_line("local"),
                    artifact_line("local", manifest_path=str(pool / "other")),
                ),
                raw.replace(
                    artifact_line("local"),
                    artifact_line("local", filenames=[str(pool.parent / "outside.rmeta")]),
                ),
            ):
                with (
                    self.subTest(output=invalid),
                    self.assertRaises((ValueError, FileNotFoundError)),
                ):
                    run(doc, checked, invalid)

    def test_rustdoc_prerequisite_failure_records_receipt_and_blocks_execution(self) -> None:
        """Never document an integration target after a failed or missing metadata check."""
        job = next(
            row
            for row in matrix.configuration(PIN, [PACKAGE], HOST, matrix.Features())
            if row.action == "doc-public-test-resolver"
        )
        with tempfile.TemporaryDirectory() as tmp:
            pool = Path(tmp)
            (pool / "logs").mkdir()
            receipts = matrix.Receipts()
            with patch.object(
                matrix, "execute", return_value=matrix.Capture(101, b"", b"error: failed")
            ) as run:
                with self.assertRaisesRegex(ValueError, "all-target"):
                    matrix.execute_job(job, 1, {}, pool, pool, io.StringIO(), receipts)
                run.assert_not_called()
                receipts.checks.add(job.configuration)
                with self.assertRaisesRegex(ValueError, "documentation prerequisite"):
                    matrix.execute_job(job, 2, {}, pool, pool, io.StringIO(), receipts)
                run.assert_called_once()
                (attempt,) = json.loads((pool / "extern-2.json").read_text())
                self.assertEqual(attempt["exit"], 101)
                self.assertIn("--unit-graph", attempt["argv"])
                self.assertIn("--test", attempt["argv"])
                self.assertNotIn("-Zpanic-abort-tests", attempt["argv"])

    def test_log_reuse_keeps_raw_streams_and_failure_codes(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "logs").mkdir()
            result = matrix.Capture(101, FINISH, b"error: failed prerequisite")
            with patch.object(matrix, "execute", return_value=result):
                record = matrix.execute_job(
                    CHECK, 1, {}, root, root, io.StringIO(), matrix.Receipts()
                )
            self.assertEqual(record["exit"], 101)
            self.assertEqual(record["status"], "failed")
            self.assertEqual(record["stderr"], matrix.save_log(root, result.stderr))
            self.assertEqual(
                gzip.decompress((root / str(record["stderr"])).read_bytes()), result.stderr
            )
            self.assertEqual(len(list((root / "logs").iterdir())), 2)


if __name__ == "__main__":
    unittest.main()
