"""Historical proof records, nested execution scope and immutable attempt identity."""

import json
import hashlib
import zipfile
from config_build_source import SourceContext
from image_test_support import (
    QualifiedImageFixture,
    fixture_fields as fixture_fields,
    fixture_items as fixture_items,
)
from script_values import integer_value, string_value
from pathlib import Path
import unittest
import tempfile
import subprocess
import sys
import io
from contextlib import redirect_stdout
from unittest.mock import patch
import proof_evidence as capture
from owned_process import run_checked


def fixture_json(raw: str | bytes) -> dict[str, object]:
    value: object = json.loads(raw)
    return fixture_fields(value)


def stack_policy(record: dict[str, object]) -> dict[str, object]:
    return fixture_fields(fixture_items(fixture_fields(record["stack"])["policies"])[0])


class CaptureMemoryQualification(unittest.TestCase):
    def setUp(self) -> None:
        self.stdout = io.StringIO()
        self.enterContext(redirect_stdout(self.stdout))

    def fixture(self) -> tuple[QualifiedImageFixture, bytes, dict[str, object]]:
        from test_validation_policy import MemoryQualification
        import check_memory_layout

        elf, eav, stack = MemoryQualification.owned_fixture(MemoryQualification())
        static, headroom = check_memory_layout.geometry(elf)
        return (
            elf,
            eav,
            dict(
                check_memory_layout._qualified_image(
                    stack, elf, static, headroom, source_context=elf.fixture_source_context
                )
            ),
        )

    @staticmethod
    def bound_context(
        destination: Path, elf: QualifiedImageFixture, record: dict[str, object]
    ) -> tuple[SourceContext, Path, dict[str, object]]:
        # Rebind supplied stage facts to the actual attempt's explicit source.
        from dataclasses import replace
        from config_build_source import write_source_context
        from config_platform import current_image_policy, _execution_receipt

        value = replace(elf.fixture_source_context, attempt=destination.name)
        path = destination / "source-context.json"
        write_source_context(path, value)
        record = fixture_json(json.dumps(record))
        policy = current_image_policy(stack_policy(record), elf)
        fixture_fields(record["stack"])["execution_scope"] = _execution_receipt(
            policy, value, elf
        ).to_record()
        return value, path, record

    def test_actual_child_result_is_retained_and_rechecked_against_current_input(self) -> None:
        elf, eav, record = self.fixture()
        with tempfile.TemporaryDirectory() as folder:
            destination = Path(folder).resolve()
            frozen = destination / "pico2.elf"
            frozen.write_bytes(elf.data)
            source, path, record = self.bound_context(destination, elf, record)

            def child(argv: list[str], **kwargs: object) -> subprocess.CompletedProcess[str]:
                self.assertEqual(Path(argv[argv.index("--source-context") + 1]), path.resolve())
                self.assertTrue(kwargs["check"])
                Path(argv[argv.index("--result-json") + 1]).write_text(json.dumps(record))
                return subprocess.CompletedProcess(argv, 0)

            with (
                patch.object(capture, "ElfImage", return_value=elf),
                patch.object(capture, "run_checked", side_effect=child) as run,
            ):
                evidence = capture.run_memory_gate(
                    frozen, destination, eav, source, path, gate="experimental-full"
                )
                self.assertEqual(evidence["record"], record)
                self.assertLessEqual((destination / "memory-layout.json").stat().st_size, 65536)
                self.assertEqual(
                    capture.read_memory_gate(
                        destination / "memory-layout.json",
                        frozen,
                        eav,
                        source,
                        gate="experimental-full",
                    ),
                    evidence,
                )
                self.assertEqual(run.call_count, 1)
                with self.assertRaises(AssertionError):
                    capture.read_memory_gate(
                        destination / "memory-layout.json",
                        frozen,
                        eav + b"changed",
                        source,
                        gate="experimental-full",
                    )
                with self.assertRaises(ValueError):
                    capture.run_memory_gate(
                        frozen, destination, eav, source, path, gate="experimental-full"
                    )

    def test_nonzero_missing_and_intermediate_child_output_never_admit(self) -> None:
        elf, eav, record = self.fixture()
        for kind in (
            "nonzero",
            "missing",
            "intermediate",
            "lost",
            "stale",
            "owned_lost",
            "owned_changed",
            "oversized",
        ):
            with self.subTest(kind=kind), tempfile.TemporaryDirectory() as folder:
                destination = Path(folder).resolve()
                frozen = destination / "pico2.elf"
                frozen.write_bytes(elf.data)
                source, path, record = self.bound_context(destination, elf, record)

                def child(argv: list[str], **kwargs: object) -> subprocess.CompletedProcess[str]:
                    value = fixture_json(
                        json.dumps(record["stack"] if kind == "intermediate" else record)
                    )
                    if kind == "lost":
                        value["status"] = "IMAGE_PASS"
                    if kind == "stale":
                        value["elf_sha256"] = "0" * 64
                    if kind == "owned_lost":
                        fixture_items(stack_policy(value)["owned_dependencies"]).pop()
                    if kind == "owned_changed":
                        dependency = fixture_fields(
                            fixture_items(stack_policy(value)["owned_dependencies"])[1]
                        )
                        dependency["receiver_start"] = (
                            integer_value(dependency["receiver_start"], "receiver") + 4
                        )
                    if kind != "missing":
                        Path(argv[argv.index("--result-json") + 1]).write_text(
                            json.dumps(value) + (" " * 65537 if kind == "oversized" else "")
                        )
                    if kind == "nonzero":
                        raise subprocess.CalledProcessError(7, argv)
                    return subprocess.CompletedProcess(argv, 0)

                with (
                    patch.object(capture, "ElfImage", return_value=elf),
                    patch.object(capture, "run_checked", side_effect=child),
                    self.assertRaises(
                        (
                            AssertionError,
                            ValueError,
                            FileNotFoundError,
                            subprocess.CalledProcessError,
                        )
                    ),
                ):
                    capture.run_memory_gate(
                        frozen, destination, eav, source, path, gate="experimental-full"
                    )

    def test_real_nonzero_child_preserves_file_without_admitting_it(self) -> None:
        elf, eav, record = self.fixture()
        real_run = run_checked
        with tempfile.TemporaryDirectory() as folder:
            destination = Path(folder).resolve()
            frozen = destination / "pico2.elf"
            frozen.write_bytes(elf.data)
            source, path, record = self.bound_context(destination, elf, record)

            def child(argv: list[str], **kwargs: object) -> subprocess.CompletedProcess[str]:
                return real_run(
                    [
                        sys.executable,
                        "-c",
                        "import pathlib,sys;pathlib.Path(sys.argv[1]).write_text(sys.argv[2]);sys.exit(7)",
                        argv[argv.index("--result-json") + 1],
                        json.dumps(record),
                    ],
                    check=bool(kwargs["check"]),
                    timeout=10,
                )

            with (
                patch.object(capture, "ElfImage", return_value=elf),
                patch.object(capture, "run_checked", side_effect=child),
                self.assertRaises(subprocess.CalledProcessError) as error,
            ):
                capture.run_memory_gate(
                    frozen, destination, eav, source, path, gate="experimental-full"
                )
            self.assertEqual(error.exception.returncode, 7)
            self.assertEqual(json.loads((destination / "memory-layout.json").read_text()), record)

    def test_actual_manifest_path_retains_qualifier_and_rejects_final_drift(self) -> None:
        # Build a historical experimental record in a disposable directory.
        # These supplied stages never stand in for a current linked-image proof.
        elf, eav, record = self.fixture()
        for drift in (
            None,
            "hardware",
            "source_bytes",
            "source_members",
            "options",
            "captured_sources",
            "program_gate",
            "source_scope",
            "gate",
            "partial",
            "receipt",
            "digest",
            "schema_type",
            "elf_bytes",
            "config_bytes",
            "proof_archive",
            "unknown",
        ):
            with self.subTest(drift=drift), tempfile.TemporaryDirectory() as folder:
                destination = Path(folder).resolve()
                frozen = destination / "pico2.elf"
                frozen.write_bytes(elf.data)
                context, path, candidate = self.bound_context(destination, elf, record)
                (destination / "dashboard.eav").write_bytes(eav)
                options = destination / "build-options.json"
                options.write_bytes(context.build_options)
                memory = destination / "memory-layout.json"
                memory.write_text(json.dumps(candidate))
                program = {
                    "test_only_program_gate": True,
                    "linked_configuration": {"test_only_linked_config": True},
                }
                with patch.object(capture, "ElfImage", return_value=elf):
                    evidence = capture.read_memory_gate(memory, frozen, eav, context)
                manifest: dict[str, object] = dict(
                    schema=2,
                    image_gate="experimental-full",
                    elf_sha256=hashlib.sha256(elf.data).hexdigest(),
                    build_options_sha256=hashlib.sha256(options.read_bytes()).hexdigest(),
                    program_image=program,
                    source_context=dict(
                        path=path.name,
                        binding=context.binding(),
                        sha256=hashlib.sha256(path.read_bytes()).hexdigest(),
                    ),
                    memory_layout=candidate,
                    memory_layout_json_sha256=hashlib.sha256(memory.read_bytes()).hexdigest(),
                )
                before = dict(context.sources)
                if drift == "captured_sources":
                    before["firmware/pico2/src/main.rs"] += b"\n// later source drift"
                with zipfile.ZipFile(destination / "source.zip", "w") as archive:
                    for name, body in before.items():
                        archive.writestr(name, body)
                    archive.writestr("build-config/source-context.json", path.read_bytes())
                    archive.writestr("build-config/build-options.json", options.read_bytes())
                    if drift != "proof_archive":
                        archive.writestr("build-config/dashboard.eav", eav)
                if drift == "hardware":
                    memory.write_text(json.dumps(dict(candidate, hardware_qualified=True)))
                elif drift == "source_bytes":
                    path.write_bytes(path.read_bytes() + b" ")
                elif drift == "source_members":
                    changed = fixture_json(path.read_bytes())
                    source = fixture_fields(fixture_items(changed["sources"])[0])
                    source["utf8"] = string_value(source["utf8"], "source") + "\n// late change"
                    raw = string_value(source["utf8"], "source").encode()
                    source["length"] = len(raw)
                    source["sha256"] = hashlib.sha256(raw).hexdigest()
                    path.write_text(json.dumps(changed))
                elif drift == "options":
                    options.write_bytes(options.read_bytes() + b" ")
                elif drift == "program_gate":
                    manifest["program_image"] = {"test_only_program_gate": False}
                elif drift == "source_scope":
                    manifest["source_context"] = {"binding": "lost"}
                elif drift == "gate":
                    manifest["image_gate"] = "practical"
                elif drift == "partial":
                    manifest["memory_layout"] = candidate["stack"]
                elif drift == "receipt":
                    fixture_fields(candidate["stack"]).pop("execution_scope")
                elif drift == "digest":
                    manifest["memory_layout_json_sha256"] = "0" * 64
                elif drift == "schema_type":
                    manifest["schema"] = 2.0
                elif drift == "elf_bytes":
                    frozen.write_bytes(elf.data + b"\0")
                elif drift == "config_bytes":
                    (destination / "dashboard.eav").write_bytes(eav + b"\0")
                elif drift == "unknown":
                    manifest["execution_scope"] = {}
                supplied = destination / "manifest.json"
                supplied.write_text(json.dumps(manifest))
                manifest = capture.json_object(supplied.read_bytes())
                with patch.object(capture, "ElfImage", return_value=elf):
                    if drift:
                        with self.assertRaises((AssertionError, ValueError)):
                            capture.check_manifest(
                                destination, context, eav, program, evidence, manifest
                            )
                    else:
                        capture.check_manifest(
                            destination, context, eav, program, evidence, manifest
                        )
                        self.assertEqual(manifest["schema"], 2)
                        self.assertEqual(manifest["program_image"], program)
                        self.assertEqual(manifest["memory_layout"], candidate)
                        nested = fixture_fields(fixture_fields(manifest["memory_layout"])["stack"])
                        self.assertEqual(fixture_fields(nested["execution_scope"])["schema"], 1)
                        self.assertNotIn("execution_scope", manifest)
                        self.assertNotIn(
                            "execution_scope", fixture_fields(manifest["memory_layout"])
                        )
                        self.assertEqual(
                            fixture_fields(manifest["source_context"])["binding"], context.binding()
                        )
                        self.assertEqual(
                            fixture_fields(manifest["source_context"])["sha256"],
                            hashlib.sha256(path.read_bytes()).hexdigest(),
                        )
                        with zipfile.ZipFile(destination / "source.zip") as archive:
                            self.assertEqual(
                                archive.read("build-config/source-context.json"), path.read_bytes()
                            )
                        self.assertEqual(
                            len(fixture_items(stack_policy(candidate)["owned_dependencies"])), 10
                        )
                        self.assertEqual(
                            manifest["memory_layout_json_sha256"],
                            hashlib.sha256(memory.read_bytes()).hexdigest(),
                        )

    def test_rejects_duplicate_members_and_non_research_gates_before_decoding(self) -> None:
        elf, eav, record = self.fixture()
        with tempfile.TemporaryDirectory() as folder:
            destination = Path(folder)
            frozen = destination / "pico2.elf"
            context, source, _ = self.bound_context(destination, elf, record)
            path = destination / "memory-layout.json"
            with patch.object(capture, "run_checked") as child:
                for gate in ("", "practical", "unknown"):
                    with (
                        self.subTest(gate=gate),
                        self.assertRaisesRegex(ValueError, "experimental"),
                    ):
                        capture.run_memory_gate(frozen, destination, eav, context, source, gate)
                    with (
                        self.subTest(gate=gate),
                        self.assertRaisesRegex(ValueError, "experimental"),
                    ):
                        capture.read_memory_gate(path, frozen, eav, context, gate)
                child.assert_not_called()
            for data in (b'{"schema":2,"schema":2}', b'{"stack":{"schema":2,"schema":2}}'):
                path.write_bytes(data)
                with self.subTest(data=data), self.assertRaisesRegex(ValueError, "duplicate"):
                    capture.read_memory_gate(path, frozen, eav, context)

    def test_explicit_source_sidecar_route_rejects_missing_changed_and_unproved_semantics(
        self,
    ) -> None:
        from config_build_source import SOURCE_PATHS, make_source_context, write_source_context

        elf, eav, record = self.fixture()
        for fault in (
            None,
            "missing_pair",
            "missing_context",
            "missing_both",
            "attempt",
            "changed_bytes",
            "semantics",
        ):
            with self.subTest(fault=fault), tempfile.TemporaryDirectory() as folder:
                destination = Path(folder).resolve()
                frozen = destination / "pico2.elf"
                frozen.write_bytes(elf.data)
                before = {name: (capture.REPO / name).read_bytes() for name in SOURCE_PATHS}
                if fault == "semantics":
                    before[SOURCE_PATHS[1]] += b" pub fn leak() { CONFIGURATION.take(); }"
                value = make_source_context(
                    elf.data, "other" if fault == "attempt" else destination.name, b"{}", before
                )
                path = destination / "source-context.json"
                write_source_context(path, value)
                from config_platform import current_image_policy, _execution_receipt

                fixture_fields(record["stack"])["execution_scope"] = _execution_receipt(
                    current_image_policy(stack_policy(record), elf), value, elf
                ).to_record()
                if fault == "changed_bytes":
                    path.write_bytes(path.read_bytes() + b"not JSON")

                def child(argv: list[str], **kwargs: object) -> subprocess.CompletedProcess[str]:
                    self.assertEqual(Path(argv[argv.index("--source-context") + 1]), path)
                    Path(argv[argv.index("--result-json") + 1]).write_text(json.dumps(record))
                    return subprocess.CompletedProcess(argv, 0)

                with (
                    patch.object(capture, "ElfImage", return_value=elf),
                    patch.object(capture, "run_checked", side_effect=child) as run,
                ):
                    if fault is None:
                        self.assertEqual(
                            capture.run_memory_gate(
                                frozen, destination, eav, value, path, gate="experimental-full"
                            )["record"],
                            record,
                        )
                        self.assertEqual(run.call_count, 1)
                    else:
                        with self.assertRaises((AssertionError, ValueError)):
                            capture.run_memory_gate(
                                frozen,
                                destination,
                                eav,
                                None if fault in ("missing_context", "missing_both") else value,
                                None if fault in ("missing_pair", "missing_both") else path,
                                gate="experimental-full",
                            )
                        run.assert_not_called()
                        self.assertFalse((destination / "memory-layout.json").exists())

    def test_real_python_child_reads_explicit_source_bytes_before_supplied_image_output(
        self,
    ) -> None:
        from config_build_source import SOURCE_PATHS, make_source_context, write_source_context

        elf, eav, record = self.fixture()
        real_run = run_checked
        with tempfile.TemporaryDirectory() as folder:
            destination = Path(folder).resolve()
            frozen = destination / "pico2.elf"
            frozen.write_bytes(elf.data)
            before = {name: (capture.REPO / name).read_bytes() for name in SOURCE_PATHS}
            value = make_source_context(elf.data, destination.name, b"{}", before)
            source = destination / "source-context.json"
            write_source_context(source, value)
            from config_platform import current_image_policy, _execution_receipt

            fixture_fields(record["stack"])["execution_scope"] = _execution_receipt(
                current_image_policy(stack_policy(record), elf), value, elf
            ).to_record()
            code = (
                "import sys;from pathlib import Path;from types import SimpleNamespace;"
                "sys.path.insert(0,sys.argv[1]);from config_build_source import load_source_context,inspect_source_context;"
                "elf=SimpleNamespace(data=Path(sys.argv[2]).read_bytes());"
                "context=load_source_context(sys.argv[3],elf,sys.argv[4],b'{}');"
                "inspect_source_context(context,elf);Path(sys.argv[5]).write_text(sys.argv[6])"
            )

            def child(argv: list[str], **kwargs: object) -> subprocess.CompletedProcess[str]:
                return real_run(
                    [
                        sys.executable,
                        "-B",
                        "-c",
                        code,
                        str(Path(capture.__file__).resolve().parent),
                        str(frozen),
                        argv[argv.index("--source-context") + 1],
                        destination.name,
                        argv[argv.index("--result-json") + 1],
                        json.dumps(record),
                    ],
                    check=bool(kwargs["check"]),
                    timeout=10,
                )

            with (
                patch.object(capture, "ElfImage", return_value=elf),
                patch.object(capture, "run_checked", side_effect=child),
            ):
                self.assertEqual(
                    capture.run_memory_gate(
                        frozen, destination, eav, value, source, gate="experimental-full"
                    )["record"],
                    record,
                )
            # The child verifies actual sidecar bytes, but its image stages are
            # supplied fixtures. This is not a linked-firmware/image proof.


if __name__ == "__main__":
    unittest.main()
