"""Read experimental execution receipts from frozen, source-bound research inputs.

Firmware building, practical image checks and capture publication are Rust commands.
This reader handles the separate historical proof contract. No production capture
can become a proof by substitution, even if its ELF and configuration match.
"""

from collections.abc import Mapping
from typing import TypedDict
import hashlib
import json
from pathlib import Path
import sys
import zipfile

from owned_process import run_checked
from elf_image import ElfImage
from check_memory_layout import FullImageRecord, read_image_result
from config_build_source import SourceContext, load_source_context, inspect_source_context
from script_values import object_fields

FIRMWARE = Path(__file__).resolve().parents[1]
REPO = FIRMWARE.parent


class MemoryEvidence(TypedDict):
    record: FullImageRecord
    sha256: str


def fields(value: object) -> dict[str, object]:
    try:
        return object_fields(value, "capture value must be an object")
    except AssertionError as error:
        raise ValueError(str(error)) from error


def unique(pairs: list[tuple[str, object]]) -> dict[str, object]:
    result: dict[str, object] = {}
    for key, value in pairs:
        if key in result:
            raise ValueError("duplicate capture JSON key")
        result[key] = value
    return result


def json_object(raw: str | bytes | bytearray) -> dict[str, object]:
    return fields(json.loads(raw, object_pairs_hook=unique))


def read_memory_gate(
    path: Path,
    frozen: Path,
    config_bytes: bytes,
    source_context: SourceContext | None = None,
    gate: str = "experimental-full",
) -> MemoryEvidence:
    """Retain the explicitly selected successful image result, bound to this immutable input."""
    if gate != "experimental-full":
        raise ValueError("not an experimental execution proof")
    with path.open("rb") as stream:
        raw = stream.read(65537)
    if len(raw) > 65536:
        raise ValueError("oversized image gate result")

    record = json_object(raw)
    checked = read_image_result(
        record, ElfImage(frozen), config_bytes, source_context=source_context
    )
    return dict(record=checked, sha256=hashlib.sha256(raw).hexdigest())


def run_memory_gate(
    frozen: Path,
    destination: Path,
    config_bytes: bytes,
    source_context: SourceContext | None = None,
    source_context_path: Path | None = None,
    gate: str = "experimental-full",
) -> MemoryEvidence:
    if source_context is None or source_context_path is None:
        raise ValueError(
            "image gate requires an explicit source context and owned sidecar before launching child"
        )
    path = destination / "memory-layout.json"
    if path.exists():
        raise ValueError("image result path already exists")
    if gate != "experimental-full":
        raise ValueError("not an experimental execution proof")
    command = [
        sys.executable,
        "-B",
        *(["-O"] if sys.flags.optimize else []),
        str(Path(__file__).with_name("check_memory_layout.py").resolve()),
        str(frozen.resolve()),
        "--gate",
        gate,
    ]
    current = load_source_context(
        source_context_path, ElfImage(frozen), destination.name, source_context.build_options
    )
    if current != source_context:
        raise ValueError("source sidecar differs from the owned attempt")
    inspect_source_context(current, ElfImage(frozen))
    command.extend(["--source-context", str(source_context_path.resolve())])
    command.extend(["--result-json", str(path.resolve())])
    run_checked(command, cwd=FIRMWARE, check=True)
    return read_memory_gate(path, frozen, config_bytes, source_context, gate)


def _matches(path: Path, expected: bytes) -> bool:
    """Compare exact bytes through EOF without allocating beyond the admitted member plus one."""
    with path.open("rb") as stream:
        return stream.read(len(expected) + 1) == expected


def check_manifest(
    destination: Path,
    source: SourceContext,
    config_bytes: bytes,
    program: Mapping[str, object],
    evidence: MemoryEvidence,
    manifest: Mapping[str, object],
) -> None:
    """Check the execution-scope portion of a historical experimental manifest.

    The caller supplies independent program and proof results for the same
    attempt. Recheck frozen input identities before accepting nested claims.
    This does not publish an artifact or certify the complete source archive.
    """
    frozen = destination / "pico2.elf"
    sidecar = destination / "source-context.json"
    elf = ElfImage(frozen)
    if (
        load_source_context(sidecar, elf, destination.name, source.build_options) != source
        or not _matches(sidecar, source.to_bytes())
        or not _matches(destination / "build-options.json", source.build_options)
        or not _matches(destination / "dashboard.eav", config_bytes)
        or not _matches(frozen, elf.data)
    ):
        raise ValueError("captured source sidecar changed during the gate")
    inspect_source_context(source, elf)
    if (
        read_memory_gate(destination / "memory-layout.json", frozen, config_bytes, source)
        != evidence
    ):
        raise ValueError("experimental result changed during the gate")
    if (
        type(manifest.get("schema")) is not int
        or manifest["schema"] != 2
        or manifest.get("image_gate") != "experimental-full"
        or "execution_scope" in manifest
        or manifest.get("elf_sha256") != source.elf_sha256
        or manifest.get("build_options_sha256") != hashlib.sha256(source.build_options).hexdigest()
    ):
        raise ValueError("different proof scope or immutable input")
    expected = dict(
        program_image=program,
        source_context=dict(
            path=sidecar.name,
            sha256=hashlib.sha256(source.to_bytes()).hexdigest(),
            binding=source.binding(),
        ),
        memory_layout=evidence["record"],
        memory_layout_json_sha256=evidence["sha256"],
    )
    for key, value in expected.items():
        # JSON encoding distinguishes true from 1 and 1 from 1.0.
        if json.dumps(manifest.get(key), sort_keys=True) != json.dumps(value, sort_keys=True):
            raise ValueError(f"experimental manifest changed field {key}")
    members = {
        **dict(source.sources),
        "build-config/source-context.json": source.to_bytes(),
        "build-config/build-options.json": source.build_options,
        "build-config/dashboard.eav": config_bytes,
    }
    with zipfile.ZipFile(destination / "source.zip") as archive:
        names = archive.namelist()
        for name, body in members.items():
            if names.count(name) != 1:
                raise ValueError("missing or duplicate proof member")
            with archive.open(name) as member:
                if member.read(len(body) + 1) != body:
                    raise ValueError("archived proof inputs changed")
