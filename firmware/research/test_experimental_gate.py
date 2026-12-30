"""Verify that the unfinished proof never admits a static bound as an execution receipt.

Use a supplied ELF with real stack metadata and the captured source pair.
Only the flash helper check is substituted.
"""

from contextlib import redirect_stderr, redirect_stdout
import io
import struct
import tempfile
import unittest
import zlib
from pathlib import Path
from image_test_support import ImageFixture
from elf_image import Section, SectionEntry
from config_build_source import SourceContext
from unittest.mock import patch
import check_memory_layout as image
from config_build_source import make_source_context, SOURCE_PATHS, write_source_context
import test_stack_budget


def fixture(version: int = 7, radio: bool = False) -> tuple[ImageFixture, bytes, SourceContext]:
    """Return a bounded synthetic ELF/EAV/source pair for schema `version`, optionally with radio frames."""
    B = 0x10000000
    data = bytearray(4096)
    data[0x100:0x114] = struct.pack("<5I", 0xFFFFDED3, 0x10210142, 0x000001FF, 0, 0xAB123579)
    payload = b"bounded fixture payload"
    eav = b"EAV1" + struct.pack("<HH", version, len(payload)) + bytes(4) + payload
    eav = eav[:8] + struct.pack("<I", zlib.crc32(eav[:8] + payload)) + payload
    data[512 : 512 + len(eav)] = eav
    functions, sizes = test_stack_budget.StackBudget().slot_fixture()
    if radio:
        captured, radio_sizes = test_stack_budget.StackBudget().ble_fixture()
        functions.update(
            {
                n: v
                for n, v in captured.items()
                if "dashboard_config" not in n and "from_utf8" not in n
            }
        )
        sizes.update(radio_sizes)
    names = [
        "TaskStorage4pollembassy_main_task",
        "TaskStorage4polldashboard_task_task",
        "TaskStorage4pollacquisition_task_task",
        "pico2view_configinitialize",
        "pico2publish_snapshot",
        "AcquisitionOwner8snapshot",
        "AcquisitionState8snapshot",
    ]
    for index, name in enumerate(names):
        address = B + 2048 + index * 4
        functions[name] = (address | 1, 4, 1)
        sizes[address] = 64
    metadata = bytearray()
    for address, size in sizes.items():
        metadata.extend(struct.pack("<I", address))
        while size >= 128:
            metadata.append((size & 127) | 128)
            size >>= 7
        metadata.append(size)
    data.extend(metadata)

    def section(kind: int, flags: int, address: int, offset: int, size: int) -> Section:
        return (
            0,
            kind,
            flags,
            address,
            offset,
            size,
            0,
            0,
            4,
            0,
        )

    entries: list[SectionEntry] = [
        (1, ".start_block", section(1, 2, B + 256, 256, 20)),
        (2, ".dashboard_config", section(1, 2, B + 512, 512, len(eav))),
        (3, ".data", section(1, 3, 0x20000000, 768, 128)),
        (4, ".bss", section(8, 3, 0x20000080, 0, 128)),
        (5, ".uninit", section(8, 3, 0x20000100, 0, 256)),
        (6, ".end_block", section(1, 2, B + 1024, 1024, 20)),
        (7, ".stack_sizes", section(1, 0, 0, 4096, len(metadata))),
    ]
    symbols = dict(
        __euninit=0x20000200,
        __sheap=0x20000200,
        _stack_end=0x20000200,
        _stack_start=0x20080000,
        SIO_IRQ_FIFO=0x20000101,
        sio_fifo_ram=0x20000109,
    )
    elf = ImageFixture(
        data=bytes(data),
        sections=[s for _, _, s in entries],
        section_entries=entries,
        named={n: s for _, n, s in entries},
        symbols=symbols,
        functions=functions,
        segments=[(1, 0, B, B, 4096, 4096, 5, 4)],
        symbol_entries=[
            ("DASHBOARD_EMBEDDED_CONFIG", B + 512, len(eav), 0x11, 2),
            ("__dashboard_config_start", B + 512, 0, 0x10, 2),
            ("__dashboard_config_end", B + 512 + len(eav), 0, 0x10, 2),
        ],
    )
    repo = Path(__file__).resolve().parents[2]
    context = make_source_context(
        elf.data,
        "practical-fixture",
        b"{}",
        {name: (repo / name).read_bytes() for name in SOURCE_PATHS},
    )
    return elf, eav, context


class ProofOnly(unittest.TestCase):
    def test_cli_requires_explicit_experimental_gate_and_never_downgrades(self) -> None:
        elf, _, context = fixture()
        with (
            tempfile.TemporaryDirectory() as folder,
            patch.object(image, "ElfImage", return_value=elf),
            patch.object(image, "check_flash_lockout"),
            redirect_stderr(io.StringIO()),
            redirect_stdout(io.StringIO()),
        ):
            source = Path(folder) / "source.json"
            write_source_context(source, context)
            output = Path(folder) / "proof-result.json"
            for selection in ([], ["--gate", "practical"], ["--gate", "unknown"]):
                with self.subTest(selection=selection), self.assertRaises(SystemExit) as error:
                    image.main(
                        [
                            "fixture.elf",
                            "--source-context",
                            str(source),
                            "--result-json",
                            str(output),
                            *selection,
                        ]
                    )
                self.assertEqual(error.exception.code, 2)
                self.assertFalse(output.exists())
            experimental = Path(folder) / "full.json"
            # The real stack child returns practical bounds, never a proof receipt.
            with self.assertRaisesRegex(
                AssertionError, "experimental instruction proof is unavailable.*complete producer"
            ):
                image.main(
                    [
                        "fixture.elf",
                        "--gate",
                        "experimental-full",
                        "--source-context",
                        str(source),
                        "--result-json",
                        str(experimental),
                    ]
                )
            self.assertFalse(experimental.exists())


if __name__ == "__main__":
    unittest.main()
