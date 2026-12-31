"""Reject reviewed ARM stack-frame regressions using LLVM ELF metadata.

This is a conservative admission gate for named, source-reviewed call paths,
not a whole-program stack proof or a device high-water measurement. Changes to
those paths/dependencies require disassembly review of the child allowances.
See docs/configurator/configuration-storage.md. Never increase budgets to pass.
"""

from collections.abc import Callable, Mapping
from dataclasses import dataclass
from typing import NotRequired, TypeAlias, TypedDict
from config_build_source import SourceContext, inspect_source_context
from elf_image import InspectableImage
import hashlib
import os
import re
import struct
from validation import require

CORE1_BYTES = 32768
CORE1_RESERVE = 4096
CORE0_RESERVE = 8192


FunctionTable: TypeAlias = Mapping[str, tuple[int, int, int]]
FrameSizes: TypeAlias = Mapping[int, int]


class FrameBounds(TypedDict):
    boot: int
    constructor: int
    runtime: int
    dashboard: int
    radio: NotRequired[int]


class FrameRecord(TypedDict):
    schema: int
    method: str
    bounds: FrameBounds
    core0_reserve: int
    core1_bytes: int
    core1_reserve: int


@dataclass(frozen=True)
class FrameAdmission:
    """Conservative named paths only; never a complete execution proof."""

    boot: int
    constructor: int
    runtime: int
    dashboard: int
    radio: int | None = None

    def to_record(self) -> FrameRecord:
        values: FrameBounds = {
            "boot": self.boot,
            "constructor": self.constructor,
            "runtime": self.runtime,
            "dashboard": self.dashboard,
        }
        if self.radio is not None:
            values["radio"] = self.radio
        require(
            all(type(value) is int and 0 <= value <= 0xFFFFFFFF for value in values.values()),
            "invalid conservative stack bound",
        )
        return dict(
            schema=1,
            method="conservative_named_frames_v1",
            bounds=values,
            core0_reserve=CORE0_RESERVE,
            core1_bytes=CORE1_BYTES,
            core1_reserve=CORE1_RESERVE,
        )


def frames(data: bytes | bytearray) -> dict[int, int]:
    require(data, "missing stack frame metadata")
    result: dict[int, int] = {}
    cursor = 0
    while cursor < len(data):
        require(cursor + 4 <= len(data), "truncated stack function address")
        address = struct.unpack_from("<I", data, cursor)[0] & ~1
        cursor += 4
        size = 0
        for index in range(5):
            require(cursor < len(data), "truncated stack size")
            byte = data[cursor]
            cursor += 1
            size |= (byte & 127) << (index * 7)
            require(size <= 0xFFFFFFFF, "stack size overflow")
            if byte < 128:
                require(index == 0 or byte != 0, "noncanonical stack size")
                break
        else:
            raise AssertionError("unterminated stack size")
        require(address not in result or result[address] == size, "conflicting stack sizes")
        result[address] = size
    return result


def budgets(
    boot: int,
    constructor: int,
    runtime: int,
    dashboard: int,
    headroom: int,
    radio: int | None = None,
) -> None:
    require(boot + CORE0_RESERVE <= headroom, "boot stack path lacks 8 KiB reserve")
    require(dashboard + CORE0_RESERVE <= headroom, "dashboard stack path lacks 8 KiB reserve")
    require(
        constructor + CORE1_RESERVE <= CORE1_BYTES, "core1 constructor stack lacks 4 KiB reserve"
    )
    require(runtime + CORE1_RESERVE <= CORE1_BYTES, "core1 runtime stack lacks 4 KiB reserve")
    if radio is not None:
        require(radio + CORE0_RESERVE <= headroom, "radio stack path lacks 8 KiB reserve")


def task_frames(functions: FunctionTable, sizes: FrameSizes, name: str) -> int:
    matches = {
        address & ~1
        for symbol, (address, _, _) in functions.items()
        if name in symbol and "write_in_place" not in symbol
    }
    polls = [
        symbol
        for symbol in functions
        if name in symbol and "TaskStorage" in symbol and "4poll" in symbol
    ]
    require(len(polls) == 1, "missing or ambiguous task poll: " + name)
    require(all(address in sizes for address in matches), "missing task frame metadata: " + name)
    # LLVM may outline the future body behind a tiny TaskStorage::poll shim.
    # Count all task-associated bodies/closures conservatively, not only the shim.
    return sum(sizes[address] for address in matches)


# LLVM 23 / nightly 2026-10-16 ARM release: exact identities, only crate
# disambiguators normalized. No module-wide or generic unwrap exemption.
REVIEWED_STARTUP_FRAMES = {
    # Exact observed helpers: header parsing is inlined in new; u32_at is a
    # bounded leaf. Geometry assert adapter calls existing panic formatting.
    "_RNvMs1_NtCs_16dashboard_config13startup_assetNtB5_9Validator3new": 16,
    "_RNvNtCs_16dashboard_config13startup_asset6u32_at": 16,
    "_RINvNtCs_4core9panicking13assert_failedNtNtCs_16dashboard_config11orientation8GeometryBM_ECs_14dashboard_core": 32,
    # Oct17 portrait ELF: geometry-carrying frame return grows 24 -> 32 B.
    "_RNvMNtCs_16dashboard_config13startup_assetNtB2_5Asset5frame": 32,
    "_RNvNtCs_16dashboard_config13startup_asset10crc_update": 32,
    "_RINvNtCs_4core6result13unwrap_failedNtNtNtB4_3str5error9Utf8ErrorECs_16dashboard_config": 16,
    "_RINvNtCs_4core6result13unwrap_failedNtNtCs_16dashboard_config8validate15ValidationErrorEBN_": 16,
}


def startup_frames(functions: FunctionTable, sizes: FrameSizes) -> tuple[set[str], set[int]]:
    names: set[str] = set()
    addresses: set[int] = set()
    for identity, ceiling in REVIEWED_STARTUP_FRAMES.items():
        matches = {n for n in functions if re.sub(r"Cs[A-Za-z0-9]+_", "Cs_", n) == identity}
        entries = {functions[n][0] & ~1 for n in matches}
        require(len(entries) <= 1, "ambiguous reviewed startup helper: " + identity)
        for address in entries:
            size = sizes.get(address)
            if type(size) is not int or not 0 <= size <= ceiling:
                raise AssertionError("missing or enlarged startup helper frame: " + identity)
        names.update(matches)
        addresses.update(entries)
    return names, addresses


# December 2026 LLVM 23. The internal validator moved into ValidatedConfig.
# The compiler inlined the old visitor leaves and compare_canonical. At the
# boot loader, the surviving caller is postcard's serialize_with_flavor.
# Require the complete reviewed set. Never infer a missing boundary merely
# from a small frame or a matching substring in an unrelated callback type.
_ELEMENT = "_RINvYINtNtNtCs_8postcard2de12deserializer9SeqAccessNtNtB8_7flavors5SliceENtNtCs_10serde_core2de9SeqAccess12next_element"
_FIELD = "_RINvXs5_NtNtCs_8postcard3ser10serializerQINtB6_10SerializerNtNtCs_16dashboard_config5codec7CompareENtNtCs_10serde_core3ser15SerializeStruct15serialize_field"
_NEXT = "_RINvNtNtCs_16dashboard_config5codec15decode_in_place4next"
# The original borrowed snapshot was emitted by its defining crate (B7_)
# or pico2. The measurements module has only been observed in pico2.
# Match the raw owner before normalizing the single configuration boundary.
_SNAPSHOT_BASE = "_RNvMs8_NtCs_14dashboard_core11acquisitionINtB5_16AcquisitionOwnerRNtNtCs_16dashboard_config8validate15ValidatedConfigE8snapshot"
_SNAPSHOT_OWNER = re.compile(
    r"_RNvMs8_Nt(?P<dashboard>Cs[A-Za-z0-9]+_14dashboard_core)"
    r"(?P<module>11acquisition|12measurements)INtB5_16AcquisitionOwner"
    r"RNtNt(?P<config>Cs[A-Za-z0-9]+_16dashboard_config)8validate15ValidatedConfigE8snapshot"
    r"(?:B7_|(?P<pico>Cs[A-Za-z0-9]+_5pico2))"
)
_STATE_SNAPSHOT = "16AcquisitionState8snapshot"


def _snapshot_owner(name: str) -> re.Match[str] | None:
    """Return only a reviewed module and emitter pair for this exact Rust v0 symbol."""
    match = _SNAPSHOT_OWNER.fullmatch(name)
    if match is not None and match["module"] == "12measurements" and match["pico"] is None:
        return None
    return match


def _check_snapshot_tail(elf: InspectableImage, sizes: FrameSizes) -> None:
    """Check the exact Thumb load and direct tail to the same core crate's state snapshot."""
    owners = [name for name in elf.functions if "AcquisitionOwner" in name and "8snapshot" in name]
    require(len(owners) == 1, "missing or ambiguous owner snapshot")
    owner = owners[0]
    match = _snapshot_owner(owner)
    if match is None:
        raise AssertionError("unreviewed snapshot owner")
    if match["pico"] is not None:
        publisher = f"_RNvNtNt{match['pico']}{_PUBLISH}"
        publishers = [name for name in elf.functions if "5pico2" + _PUBLISH in name]
        require(publishers == [publisher], "snapshot emitter differs from its publisher")
    target = f"_RNvMs4_Nt{match['dashboard']}{match['module']}NtB5_{_STATE_SNAPSHOT}"
    states = [name for name in elf.functions if "AcquisitionState" in name and "8snapshot" in name]
    require(states == [target], "missing or ambiguous matching state snapshot")
    source, length, _ = elf.functions[owner]
    destination, body, _ = elf.functions[target]
    require(
        source & 1
        and destination & 1
        and (length, sizes.get(source & ~1)) == (10, 0)
        and (body, sizes.get(destination & ~1)) == (2174, 4208),
        "snapshot body or stack metadata changed",
    )
    # B.W T4 at offset 6 uses PC = source + 10. Thumb bits cancel.
    # Within this 2 MiB flash layout the signed displacement fits 22 bits,
    # so both encoded J bits must be one, for either sign of S:I1:I2.
    delta = destination - source - 10
    require(-(1 << 21) <= delta < (1 << 21), "snapshot branch leaves the flash window")
    branch = struct.pack("<HH", 0xF000 | ((delta >> 12) & 0x7FF), 0xB800 | ((delta >> 1) & 0x7FF))
    require(
        elf.function_bytes(owner) == bytes.fromhex("43f638728a58") + branch,
        "changed snapshot load or branch target",
    )


_DECEMBER_CONFIG = frozenset(
    {
        "_RINvNtCs_4core9panicking13assert_failedINtNtB4_6result6ResultuNtNtCs_16dashboard_config8validate15ValidationErrorEBM_EB1d_",
        "_RINvNtCs_4core9panicking13assert_failedNtNtCs_16dashboard_config11orientation8GeometryBM_ECs_14dashboard_core",
        "_RINvNtCs_8postcard3ser21serialize_with_flavorNtNtCs_16dashboard_config5model6ConfigNtNtBW_5codec7CompareuEBW_",
        "_RINvXs_NtNtCs_8postcard3ser10serializerQINtB5_10SerializerNtNtCs_16dashboard_config5codec7CompareENtNtCs_10serde_core3ser10Serializer25serialize_newtype_variantNtNtB19_5model5BlendEB19_",
        "_RNvMs2_NtCs_16dashboard_config8validateNtB5_15ValidatedConfig12validate_ref",
        _SNAPSHOT_BASE + "B7_",
        "_RNvMs_NtNtCs_16dashboard_config8validate4slotNtB4_10ConfigSlot12load_at_boot",
        "_RNvNtCs_16dashboard_config13startup_asset10crc_update",
        "_RNvNtCs_16dashboard_config13startup_asset6u16_at",
        "_RNvNtCs_16dashboard_config8validate18thresholds_ordered",
        "_RNvNtNtCs_4core3str8converts9from_utf8",
        *(
            _ELEMENT + suffix
            for suffix in (
                "INtNtCs_8heapless6string11StringInnerjINtNtNtB2k_3vec7storage15VecStorageInnerAINtNtNtCs_4core3mem12maybe_uninit11MaybeUninithEj14_EEECs_16dashboard_config",
                "NtNtCs_16dashboard_config10appearance12WidgetColorsEB2j_",
                "NtNtCs_16dashboard_config10appearance13WarningColorsEB2j_",
                "NtNtCs_16dashboard_config10appearance5ColorEB2j_",
                "NtNtCs_16dashboard_config10appearance5GaugeEB2j_",
                "NtNtCs_16dashboard_config3led10LedPatternEB2j_",
                "NtNtCs_16dashboard_config5model10GraphRangeEB2j_",
                "NtNtCs_16dashboard_config5model13ChannelSourceEB2j_",
                "NtNtCs_16dashboard_config5model15WarningSettingsEB2j_",
                "NtNtCs_16dashboard_config5model4ViewEB2j_",
                "NtNtCs_16dashboard_config8advanced13PeakSelectionEB2j_",
                "NtNtCs_16dashboard_config8advanced15AdvancedDisplayEB2j_",
                "NtNtCs_16dashboard_config8advanced27IgnitionWarningPresentationEB2j_",
                "NtNtCs_16dashboard_config8advanced8PriorityEB2j_",
                "NtNtCs_16dashboard_config8controls13ControlActionEB2j_",
                "NtNtCs_16dashboard_config8controls14ScreenBindingsEB2j_",
                "bECs_16dashboard_config",
            )
        ),
        *(
            _FIELD + suffix
            for suffix in (
                "ANtNtB1a_5model13ChannelSourcej8_EB1a_",
                "Atj8_EB1a_",
                "INtNtCs_8heapless3vec8VecInnerNtNtB1a_5model6WidgetjINtNtB34_7storage15VecStorageInnerAINtNtNtCs_4core3mem12maybe_uninit11MaybeUninitB3G_Ej40_EEEB1a_",
                "NtNtB1a_10appearance13WarningColorsEB1a_",
                "NtNtB1a_10appearance5ColorEB1a_",
                "NtNtB1a_11orientation11OrientationEB1a_",
                "NtNtB1a_3ble11BleSettingsEB1a_",
                "NtNtB1a_3led10LedPatternEB1a_",
                "NtNtB1a_3led11LedSettingsEB1a_",
                "NtNtB1a_5model13DisplayToggleEB1a_",
                "NtNtB1a_5model19WarningPresentationEB1a_",
                "NtNtB1a_5model4FuelEB1a_",
                "NtNtB1a_8advanced13PeakSelectionEB1a_",
                "NtNtB1a_8advanced27IgnitionWarningPresentationEB1a_",
                "NtNtB1a_8advanced7ReadoutEB1a_",
                "NtNtB1a_8controls10ControlMapEB1a_",
                "NtNtB1a_8controls13ControlActionEB1a_",
                "fEB1a_",
            )
        ),
        *(
            _NEXT + suffix
            for suffix in (
                "ANtNtB6_5model13ChannelSourcej8_INtNtNtCs_8postcard2de12deserializer9SeqAccessNtNtB1F_7flavors5SliceEEB6_",
                "Atj8_INtNtNtCs_8postcard2de12deserializer9SeqAccessNtNtB1e_7flavors5SliceEEB6_",
                "NtNtB6_10appearance13WarningColorsINtNtNtCs_8postcard2de12deserializer9SeqAccessNtNtB1H_7flavors5SliceEEB6_",
                "NtNtB6_11orientation11OrientationINtNtNtCs_8postcard2de12deserializer9SeqAccessNtNtB1G_7flavors5SliceEEB6_",
                "NtNtB6_3ble11BleSettingsINtNtNtCs_8postcard2de12deserializer9SeqAccessNtNtB1x_7flavors5SliceEEB6_",
                "NtNtB6_3led11LedSettingsINtNtNtCs_8postcard2de12deserializer9SeqAccessNtNtB1x_7flavors5SliceEEB6_",
                "NtNtB6_5model19WarningPresentationINtNtNtCs_8postcard2de12deserializer9SeqAccessNtNtB1H_7flavors5SliceEEB6_",
                "NtNtB6_5model4FuelINtNtNtCs_8postcard2de12deserializer9SeqAccessNtNtB1r_7flavors5SliceEEB6_",
                "NtNtB6_8controls10ControlMapINtNtNtCs_8postcard2de12deserializer9SeqAccessNtNtB1B_7flavors5SliceEEB6_",
                "bINtNtNtCs_8postcard2de12deserializer9SeqAccessNtNtB1a_7flavors5SliceEEB6_",
            )
        ),
    }
)
# LLVM assigns numeric suffixes only to these three additional formatters.
# Each copy has its own frame and must remain present. Generic formatter
# specializations differ between BLE, Longan and ordinary dashboard builds.
_DECEMBER_DEBUG = frozenset(
    {
        "_RNvXs0_NtCs_16dashboard_config8controlsNtB5_8ButtonIdNtNtCs_4core3fmt5Debug3fmt",
        "_RNvXs0_NtCs_16dashboard_config8controlsNtB5_8ButtonIdNtNtCs_4core3fmt5Debug3fmt.copy",
        "_RNvXs1g_NtCs_4core3fmtRINtNtB8_6option6OptionNtNtCs_16dashboard_config5model7ChannelENtB6_5Debug3fmtBW_",
        "_RNvXs1g_NtCs_4core3fmtRINtNtB8_6option6OptionNtNtCs_16dashboard_config5model7ChannelENtB6_5Debug3fmtCs_5pico2",
        "_RNvXs1g_NtCs_4core3fmtRINtNtB8_6result6ResultuNtNtCs_16dashboard_config8validate15ValidationErrorENtB6_5Debug3fmtBX_",
        "_RNvXs1g_NtCs_4core3fmtRNtNtCs_16dashboard_config10appearance9ColorRoleNtB6_5Debug3fmtBA_",
        "_RNvXs1g_NtCs_4core3fmtRNtNtCs_16dashboard_config11orientation8GeometryNtB6_5Debug3fmtCs_14dashboard_core",
        "_RNvXs1g_NtCs_4core3fmtRNtNtCs_16dashboard_config5model7ChannelNtB6_5Debug3fmtBA_",
        "_RNvXs1g_NtCs_4core3fmtRNtNtCs_16dashboard_config8controls11ControlPageNtB6_5Debug3fmtBA_",
        "_RNvXs1g_NtCs_4core3fmtRNtNtCs_16dashboard_config8controls11ControlPageNtB6_5Debug3fmtCs_5pico2",
        "_RNvXs1g_NtCs_4core3fmtRNtNtCs_16dashboard_config8controls12ControlErrorNtB6_5Debug3fmtBA_",
        "_RNvXs1g_NtCs_4core3fmtRNtNtCs_16dashboard_config8controls12ControlErrorNtB6_5Debug3fmtCs_5pico2",
        "_RNvXs1g_NtCs_4core3fmtRNtNtCs_16dashboard_config8validate15ValidationErrorNtB6_5Debug3fmtBA_",
        "_RNvXs1g_NtCs_4core3fmtRNtNtCs_16dashboard_config8validate15ValidationErrorNtB6_5Debug3fmtCs_5pico2",
        "_RNvXs2_NtCs_16dashboard_config5codecNtB5_11ConfigErrorNtNtCs_4core3fmt5Debug3fmt",
        "_RNvXs7_NtCs_16dashboard_config8controlsNtB5_11ControlPageNtNtCs_4core3fmt5Debug3fmt",
        "_RNvXs7_NtCs_16dashboard_config8controlsNtB5_11ControlPageNtNtCs_4core3fmt5Debug3fmt.copy",
        "_RNvXs7_NtCs_16dashboard_config8validateNtB5_9ErrorCodeNtNtCs_4core3fmt5Debug3fmt",
        "_RNvXsR_NtCs_4core6optionINtB5_6OptionhENtNtB7_3fmt5Debug3fmtCs_16dashboard_config",
        "_RNvXsR_NtCs_4core6optionINtB5_6OptiontENtNtB7_3fmt5Debug3fmtCs_16dashboard_config",
        "_RNvXse_NtCs_16dashboard_config8validateNtB5_5FieldNtNtCs_4core3fmt5Debug3fmt",
        "_RNvXse_NtCs_16dashboard_config8validateNtB5_5FieldNtNtCs_4core3fmt5Debug3fmt.copy",
    }
)
# LLVM may keep a shared formatter under any one of the linked monomorphization
# owners. Count it once at its actual address even when that owner is not
# dashboard_config. Require a reviewed complete owner tuple in b/h/t/u order.
_PRIMITIVE_FORMAT = re.compile(
    r"_RNvXs1g_NtCs_4core3fmtR([bhtu])NtB6_5Debug3fmtCs_(5pico2|12trouble_host|14dashboard_core|16dashboard_config|9const_oid)"
)
_PRIMITIVE_BOUNDS = {"b": (38, 0), "h": (288, 32), "t": (272, 32), "u": (16, 0)}
# ConfigError and ValidationError also reference these four formatting
# adapters through vtables. Keep them distinct from the Option copies owned
# by dashboard_config above. Text length and stack bytes are both required.
_SHARED_DEBUG_FRAMES = {
    "_RNvXs1g_NtCs_4core3fmtRjNtB6_5Debug3fmtCs_5pico2": (332, 40),
    "_RNvXsZ_NtNtCs_4core3fmt3numjNtB7_5Debug3fmt": (328, 40),
    "_RNvXsR_NtCs_4core6optionINtB5_6OptionhENtNtB7_3fmt5Debug3fmtCs_5pico2": (82, 24),
    "_RNvXsR_NtCs_4core6optionINtB5_6OptiontENtNtB7_3fmt5Debug3fmtCs_5pico2": (82, 24),
}
_FORMAT_OWNERS = {
    "5pico2": "p",
    "12trouble_host": "r",
    "14dashboard_core": "c",
    "16dashboard_config": "d",
    "9const_oid": "o",
}
# Separate archive paths and hosted LTO can select different copies even
# for one backend. Each tuple still requires all four exact specializations
# and all their body lengths and frame sizes. No missing entry is optional.
_REVIEWED_OWNERS = {
    # Both radio modes may place the u8 adapter in trouble-host. Keep the
    # observed full tuples separate even when one specialization is shared.
    "ble-obd": {"pcpp", "dddd", "dcdd", "drdd"},
    # The benchmark additionally requires the corresponding batch function.
    "ble-bench": {"pcpp", "pppp", "prpp"},
    # Traced Longan also selects the core u8 adapter beside three config
    # adapters. All four keep the reviewed byte and stack sizes above.
    "longan-rx12": {"dcdc", "dddd", "pppc", "pcpc", "pppd", "pcpd", "dcdd"},
    "local": {"pppd", "pcpd", "dcdd", "dddd"},
}


_PUBLISH = "5tasks11acquisition16publish_snapshot"
_BLE_TASK = "5pico25tasks3ble17___radio_task_task"
_BLE_OWNER_TASK = "5pico25tasks3ble5owner17___radio_task_task"
_BLE_TASKS = (_BLE_TASK, _BLE_OWNER_TASK)
_LONGAN_PORT = "5pico27drivers6longan12HardwarePort"
_BATCH = "12target_bench5batch"
_PRIMITIVE_TAG = re.compile(r"4core3fmtR[bhtu]NtB6_5Debug3fmt")


# The split dashboard emits two async children and moves both core1 launch
# frames out of the dashboard task's mangled namespace. Bind the complete
# reviewed families before counting their frames on their respective cores.
_OWNER_TASK = "5pico25owner21___dashboard_task_task36___dashboard_task_task_inner_function0"
_RUNTIME = "5pico27runtime"
_STARTUP_HEADER = "_RNvMNtCs_16dashboard_config13startup_assetNtB2_5Asset6header"
_OWNER_INDICATORS = (
    "5pico25owner",
    "5pico24boot21_____embassy_main_task",
    "5pico25tasks11acquisition5owner",
    _RUNTIME,
    _BLE_OWNER_TASK,
)
_STORE = "_RINvMNtNtCs_16embassy_executor3raw4utilINtB3_10UninitCellNCNvNvNt"
_POLL = "_RNvMs1_NtCs_16embassy_executor3rawINtB5_11TaskStorageNCNvNvNt"
_DASHBOARD_BODY = "_RNCNvNvNtCs_" + _OWNER_TASK + "B7_"


def _split_dashboard(functions: FunctionTable) -> bool:
    """Recognize the new owner independently of any one task or helper."""
    return any(token in name for name in functions for token in _OWNER_INDICATORS)


def _reviewed_frames(
    functions: FunctionTable,
    sizes: FrameSizes,
    selected: list[str],
    expected: Mapping[str, tuple[int, int] | None],
) -> dict[str, int]:
    """Bind each normalized body to one concrete crate, Thumb entry and stack record."""
    actual: dict[str, int] = {}
    ranges = []
    for symbol in selected:
        normalized = re.sub(r"Cs[A-Za-z0-9]+_", "Cs_", symbol)
        require(
            "Cs_" not in symbol and normalized in expected and normalized not in actual,
            "unreviewed or duplicate owner boundary: " + symbol,
        )
        entry, length, _ = functions[symbol]
        address = entry & ~1
        frame = sizes.get(address)
        if not (
            type(entry) is int
            and type(length) is int
            and type(frame) is int
            and 0 <= frame <= 0xFFFFFFFF
            and address > 0
            and entry & 1
            and length > 0
            and length % 2 == 0
            and (expected[normalized] is None or (length, frame) == expected[normalized])
        ):
            raise AssertionError("changed owner boundary: " + symbol)
        ranges.append((address, address + length))
        actual[normalized] = frame
    require(actual.keys() == expected.keys(), "missing owner boundaries")
    end = 0
    for start, stop in sorted(ranges):
        require(start >= end, "overlapping owner boundaries")
        end = stop
    return actual


def _owner_frames(functions: FunctionTable, sizes: FrameSizes, backend: str) -> tuple[int, int]:
    """Return additional dashboard and core1 bytes, preserving both child allowances."""
    runtime = "_RNCNvMs1_NtCs_5pico27runtimeNtB7_7Runtime"
    launch = "Cs_5pico27runtime18launch_acquisition0"
    start = "_RINvNvNtCs_10embassy_rp9multicore11spawn_core113core1_startupNCNvNt"
    dashboard = {
        runtime + "8complete0B9_": (2940, 656),
        runtime + "9draw_page0B9_": (25578 if backend == "ble-obd" else 25598, 2744),
    }
    wired = backend == "longan-rx12"
    core1 = {
        "_RNCNvNt" + launch + "B5_": (18, 8) if wired else (30, 24),
        start + launch + "EB1e_": (142, 24 if wired else 40),
    }
    # The task body varies with compile-time options. Its live stack size is
    # always charged by task_frames, including the separate TaskStorage poll.
    body = [n for n in functions if re.sub(r"Cs[A-Za-z0-9]+_", "Cs_", n) == _DASHBOARD_BODY]
    require(len(body) == 1, "missing or ambiguous owner dashboard task")
    entry, _, _ = functions[body[0]]
    frame = sizes.get(entry & ~1)
    if type(frame) is not int or frame <= 0 or frame % 8:
        raise AssertionError("invalid owner dashboard stack metadata")
    task: dict[str, tuple[int, int] | None] = {
        _DASHBOARD_BODY: None,
        _POLL + "Cs_" + _OWNER_TASK + "E4pollB18_": (34, 16),
        _STORE + "Cs_" + _OWNER_TASK + "E14write_in_placeNCNvB1a_14dashboard_task0EB1c_": (38, 0),
    }
    selected = [n for n in functions if _RUNTIME in n or "dashboard_task_task" in n]
    for crate in ("5pico2", "16embassy_executor", "10embassy_rp"):
        owners = {
            match[0] for n in functions for match in re.finditer(r"Cs[A-Za-z0-9]+_" + crate, n)
        }
        require(len(owners) == 1, "ambiguous dashboard owner crate: " + crate)
    actual = _reviewed_frames(functions, sizes, selected, dashboard | core1 | task)
    return sum(actual[n] for n in dashboard), sum(actual[n] for n in core1)


def _owner_startup_header(image: InspectableImage, sizes: FrameSizes, config: str) -> bool:
    """Bind the outlined leaf to the linked custom asset, never an ordinary build."""
    assets = [row for row in image.symbol_entries if row[0] == "DASHBOARD_STARTUP_ASSET"]
    require(len(assets) == 1, "missing or ambiguous owner startup asset")
    _, address, length, info, section_index = assets[0]
    require(
        info == 17 and 0 < section_index < len(image.sections),
        "invalid owner startup asset symbol",
    )
    section = image.sections[section_index]
    require(
        section == image.named.get(".startup_asset")
        and section[1:4] == (1, 0x200002, address)
        and section[5] == length
        and section[4] + length <= len(image.data),
        "invalid owner startup asset mapping",
    )
    start = section[4] + address - section[3]
    payload = image.data[start : start + length]
    if length == 1:
        require(payload == b"\0", "invalid empty owner startup asset")
        return False

    # This reviewed 1012-byte EASSET fixture is followed by the sentinel.
    # Its leaf materializes the asset address with Thumb MOVW/MOVT, writes
    # the slice and success tag, then returns directly without a stack frame.
    name = _STARTUP_HEADER.replace("Cs_16dashboard_config", config)
    require(
        length == 1013
        and hashlib.sha256(payload).hexdigest()
        == "8778a2a59ce3bfd9959d1f62b5e534a4dc4a6ddd2d43e0b9d604ab006d4852b6"
        and name in image.functions,
        "unreviewed or missing owner startup header",
    )
    entry, width, _ = image.functions[name]

    def move(opcode: int, value: int) -> bytes:
        return struct.pack(
            "<HH",
            opcode | ((value >> 12) & 15) | ((value >> 1) & 0x400),
            0x100 | ((value & 0x700) << 4) | (value & 0xFF),
        )

    require(
        (width, sizes.get(entry & ~1)) == (22, 0)
        and image.function_bytes(name)
        == move(0xF240, address)
        + move(0xF2C0, address >> 16)
        + bytes.fromhex("4ff47d72c0e90012002101727047"),
        "changed owner startup header",
    )
    return True


def _check_configuration_text(elf: InspectableImage, *, formatter_targets: bool = False) -> None:
    """Bind the reviewed symbols to distinct file-backed Thumb bodies in executable flash."""
    text = elf.named.get(".text")
    if text is None:
        raise AssertionError("missing configuration text")
    _, kind, flags, base, offset, length, *_ = text
    require(
        kind == 1
        and flags == 6
        and offset + length <= len(elf.data)
        and 0x10000000 <= base < base + length <= 0x101FE000,
        "invalid configuration text section",
    )
    loads = [
        (file_offset, virtual, physical, file_size, mode)
        for tag, file_offset, virtual, physical, file_size, memory_size, mode, _ in elf.segments
        if tag == 1 and virtual < base + length and base < virtual + memory_size
    ]
    require(len(loads) == 1, "ambiguous configuration text mapping")
    file_offset, virtual, physical, file_size, mode = loads[0]
    require(
        mode == 5
        and physical == virtual <= base
        and offset == file_offset + base - virtual
        and offset + length <= file_offset + file_size,
        "configuration text must map to executable flash",
    )
    # Include other function extents in the sweep to detect aliases and
    # partial overlaps, without requiring disjoint unrelated runtime aliases.
    split = _split_dashboard(elf.functions)
    end = selected_end = 0
    for name, (entry, size, index) in sorted(elf.functions.items(), key=lambda item: item[1][0]):
        start = entry & ~1
        require(start >= selected_end, "overlapping configuration body")
        if (
            _BATCH in name
            or "10microbench8workload" in name
            or any(task in name for task in _BLE_TASKS)
            or any(indicator in name for indicator in _OWNER_INDICATORS)
            or "12HardwarePort" in name
            or ("12embassy_sync" in name and split)
            or _LONGAN_PORT in name
            or _STATE_SNAPSHOT in name
            or "5pico2" + _PUBLISH in name
            or ("8RxRunner" in name and "9run_inner" in name)
            or _PRIMITIVE_TAG.search(name)
            or (
                formatter_targets
                and (
                    re.sub(r"Cs[A-Za-z0-9]+_", "Cs_", name) in _TARGETS.values()
                    or "9const_oid4arcs" in name
                )
            )
            or "dashboard_config" in name
            or "9from_utf8" in name
            or re.sub(r"Cs[A-Za-z0-9]+_", "Cs_", name).split(".", 1)[0] in _SHARED_DEBUG_FRAMES
        ):
            require(
                0 < index < len(elf.sections)
                and elf.sections[index] == text
                and entry & 1
                and start >= end
                and base <= start < start + size <= base + length,
                "invalid mapped configuration body: " + name,
            )
            selected_end = start + size
        end = max(end, start + size)


def _ble_owner(functions: FunctionTable) -> str | None:
    """Identify one old or single-task module spelling, never a mixture."""
    found = {marker for marker in _BLE_TASKS if any(marker in name for name in functions)}
    require(len(found) <= 1, "mixed BLE task ownership")
    return next(iter(found), None)


def _configuration_backend(functions: FunctionTable) -> str:
    """Distinguish linked transports independently of the optional Debug adapters."""
    ble = _ble_owner(functions) is not None
    longan = any(_LONGAN_PORT in name for name in functions)
    require(not (ble and longan), "mixed dashboard transport markers")
    return "ble-obd" if ble else "longan-rx12" if longan else "local"


def _benchmark_linked(functions: FunctionTable) -> str | None:
    """Require one unambiguous Thumb batch when the benchmark is linked."""
    matches = [name for name in functions if _BATCH in name]
    if not matches:
        return None
    name = matches[0]
    entry, length, _ = functions[name]
    require(
        len(matches) == 1
        and re.fullmatch(r"_RNvNtNtCs[A-Za-z0-9]+_5pico29profiling12target_bench5batch", name)
        and entry > 1
        and entry & 1
        and length > 0
        and all(
            (addr & ~1) != (entry & ~1)
            for other, (addr, _, _) in functions.items()
            if other != name
        ),
        "invalid or ambiguous dashboard benchmark marker",
    )
    return name


# target_bench.rs emits all six reports independently of the batch and
# workload function names. A config or artwork byte string is not a symbol.
_BENCH_REPORTS = {
    "BENCH1": 7,
    "BENCHBUILD1": 6,
    "BENCHCLOCK1": 6,
    "BENCHENV1": 8,
    "BENCHXIP1": 4,
    "BENCHEND1": 2,
}
_BENCH_SYMBOL = re.compile(
    r'\{"package":"dashboard-pico2","tag":"defmt_info","data":"(BENCH[A-Z]*1)((?:,\{\})+)",'
    r'"disambiguator":"[0-9]+","crate_name":"pico2"\}'
)


def _report_section(elf: InspectableImage) -> tuple[int, int, int]:
    """Return unique section index, address and size of nonloaded log metadata."""
    sections = [
        (index, section) for index, name, section in elf.section_entries if name == ".defmt"
    ]
    require(len(sections) == 1, "missing or ambiguous defmt report section")
    section_index, section = sections[0]
    _, kind, flags, base, offset, length, *_ = section
    require(
        kind == 1 and not flags & 2 and offset + length <= len(elf.data),
        "invalid defmt report section",
    )
    for segment, start, _, _, size, _, _, _ in elf.segments:
        if segment == 1 and size:
            require(
                offset + length <= start or start + size <= offset,
                "defmt report section overlaps a LOAD segment",
            )
    return section_index, base, length


def _check_benchmark_reports(elf: InspectableImage) -> None:
    """Bind the compiled report set to the batch independently of any captured recipe."""
    batch = _benchmark_linked(elf.functions)
    records = [row for row in elf.symbol_entries if '"data":"BENCH' in row[0]]
    if batch is None:
        require(not records, "benchmark reports without a linked batch")
        return
    section_index, base, length = _report_section(elf)
    values: set[int] = set()
    seen: set[str] = set()
    for symbol, value, width, info, index in records:
        match = _BENCH_SYMBOL.fullmatch(symbol)
        if match is None:
            raise AssertionError("invalid benchmark report")
        tag, fields = match.groups()
        require(
            tag not in seen
            and tag in _BENCH_REPORTS
            and fields == ",{}" * _BENCH_REPORTS[tag]
            and index == section_index
            and width == 1
            and info == 17
            and value not in values
            and base <= value < base + length,
            "inconsistent benchmark report",
        )
        values.add(value)
        seen.add(tag)
    require(seen == _BENCH_REPORTS.keys(), "missing benchmark reports")
    # Linker boundary labels can share an offset but have no storage. Each
    # one-byte report must own its slot even among non-benchmark symbols.
    for name, start, width, _, index in elf.symbol_entries:
        if index == section_index and width and not _BENCH_SYMBOL.fullmatch(name):
            require(
                all(value < start or value >= start + width for value in values),
                "overlapping benchmark report",
            )


# These links share codegen placements across backends or benchmark modes.
# Never qualify one from the formatter owners alone.
_PAIRED_OWNERS = {
    "local": {"pppc", "dddc"},
    "longan-rx12": {"dddc"},
    "ble-obd": {"prpp", "prpc", "drdc"},
    "ble-bench": {"drdc", "prpp", "prpc"},
}


# These are image identities, not additional terms in the stack sum. The task
# and constructor paths below already count their own live frames. Keep the
# full function tails to distinguish sibling poll and completion boundaries.
_JOIN_POLL = "00E0NCNvB4e_4host0ENtNtNtCs_4core6future6future6Future4pollB4i_"
# The poll and RX functions must come from the same logging configuration.
# Index exact layouts by benchmark presence, .defmt size, and SHA-256 of
# the linked debug/info/warn names with their numeric slots. A symbol move
# changes log decoding even if all the strings themselves are unchanged.
RadioFrames: TypeAlias = tuple[tuple[int, int], tuple[int, int]]
_FILTERED_RADIO = ((15428, 3488), (14452, 880))
_DEBUG_RADIO = ((15812, 3480), (14796, 928))
_OWNER_DEBUG_RADIO = ((16464, 3496), (14796, 928))
_OWNER_FILTERED_RADIO = ((16364, 3496), (14452, 880))
# Each row also binds the two frame telemetry slots, or their absence.
# Tracing off removes the info record before the warning group and the
# error after it. The benchmark contributes its own independent records.
_RADIO_LAYOUTS: dict[tuple[bool, int, str], tuple[RadioFrames, tuple[int, ...]]] = {
    (False, 260, "fd3bc1a5703fcba8abffe823f7d56d9e46d11421a5e68fd5ad18718d64e97320"): (
        _FILTERED_RADIO,
        (),
    ),
    (True, 267, "557d9493febfebc393470d9f90c7c7c755fac13bbfc85057a1bed4be38b49e06"): (
        _FILTERED_RADIO,
        (),
    ),
    (False, 347, "3c9eedfc57be852394468a7dd47467b104de4a3548c6dd99e01630cede57169c"): (
        _DEBUG_RADIO,
        (),
    ),
    (True, 353, "a9cd37c24b3a9b4df8935ef87962a5529054e348f610d1087ecaa382fe8d25f7"): (
        _DEBUG_RADIO,
        (),
    ),
    (
        False,
        262,
        "4e649810432de0f99790d117201ba637a3542dc4bc985948c4fcbcb758b5c68d",
    ): (_FILTERED_RADIO, (14, 85)),
    (
        True,
        269,
        "14dee2614807381a2d96ee5ef502b11332560e1584f033e63bbf32ef7d35fbb1",
    ): (_FILTERED_RADIO, (21, 92)),
    (False, 349, "11bb98f2ea7cf3adfb0c3a54f3fd331a37842b7748de6d33e838a9a9b031ab1e"): (
        _DEBUG_RADIO,
        (72, 156),
    ),
    (True, 355, "99709713a950dd03bb0cb6031839f578c3dbf4465162be7c84ea869a84985565"): (
        _DEBUG_RADIO,
        (78, 162),
    ),
}
# The revised Trouble call sites were measured only with the split radio owner.
# Each digest covers the entire ordered table. Filtered builds still require tracing.
_NGM_OWNER_LAYOUTS: dict[tuple[bool, int, str], tuple[RadioFrames, tuple[int, ...]]] = {
    (False, 347, "d9c3cfd9662c07f443e651dcfea370ecd19f6b296cf5abb7090177f0532247ba"): (
        _DEBUG_RADIO,
        (),
    ),
    (True, 353, "e2785536c387f1279ed8ffb8a07fa77760a3fde567cf27fdb90d142ce94ab3e4"): (
        _DEBUG_RADIO,
        (),
    ),
    (False, 349, "0a556528c2ed21f85fdec3d14d10bf92251e2bf01c99c364768f0dac8380e33f"): (
        _DEBUG_RADIO,
        (72, 156),
    ),
    (True, 355, "198fe8166e3d682b3531320a0c648c9f58825e86b9e224723dd28243fdda7354"): (
        _DEBUG_RADIO,
        (78, 162),
    ),
    (False, 262, "d28322ed69296acca0b6d167b2bac1fe82f9e8323915228964345795065a778b"): (
        _FILTERED_RADIO,
        (14, 85),
    ),
    (True, 269, "580d4cc183b565f1bf42ff1013e459ec5f88de04aff288ca56b0e62560672b62"): (
        _FILTERED_RADIO,
        (21, 92),
    ),
}
_RADIO_LOG = re.compile(r'^\{"package":"(?:cyw43|trouble-host)","tag":"defmt_(?:debug|info|warn)",')


# These two symbols are emitted together by profiling/telemetry_export.rs.
# defmt-macros hashes Span::call_site(), so even unchanged format strings
# can move together. Each pair is ordered (info, error) for one reviewed
# compilation. Never accept independent IDs or mix benchmark and ordinary logs.
_TRACE_IDS = {
    False: (
        ("8139115598645973815", "1048209544380672036"),
        ("10217406919184954215", "17500172050105733982"),
        ("15178528850356888731", "13104433717108714981"),
    ),
    True: (
        ("6744552359882309789", "7872802356533557141"),
        ("4168968253876649377", "4102104342082204075"),
        ("10267460805293432434", "3796112816933013983"),
    ),
}
_TRACE_PREFIXES = (
    '{"package":"dashboard-pico2","tag":"defmt_info","data":"{}",',
    '{"package":"dashboard-pico2","tag":"defmt_error","data":"Frame telemetry encoding failed",',
)


# Keep the owner-module expansion separate from all archived emitters.
_OWNER_TRACE_IDS: dict[bool, tuple[tuple[str, str], ...]] = {
    False: (("10386803724127510863", "10012134528989247119"),),
    True: (("18250425644482095743", "16890353987558132625"),),
}
# The stock and 280/70 radio traces retained different u8 emitters.
# Local clock variants also moved all four adapters together to dashboard_config.
# After the bitflags 2.13.3 update, traced ordinary BLE emitted drdd, the
# benchmark prpp and traced wired pppp. All placements still require the
# matching crates, widths, frames and report slots independently.
_OWNER_PLACEMENTS = {
    ("local", False, False): ("pppp", "dddd"),
    ("local", False, True): ("pppp", "dddd"),
    ("longan-rx12", False, False): ("pppp",),
    ("longan-rx12", False, True): ("dddd", "pppp"),
    ("ble-obd", False, False): ("pppp",),
    ("ble-obd", False, True): ("prpp", "pppp", "drdd"),
    ("ble-obd", True, True): ("pppp", "prpp"),
}


_OWNER_REPORTS = {
    # (section length, ordered dashboard reports starting at slot four).
    ("local", False): (17, ()),
    ("longan-rx12", False): (23, ()),
    ("local", True): (
        20,
        (
            (_TRACE_PREFIXES[0], "11862103497780467113"),
            (_TRACE_PREFIXES[1], "1760726815946113460"),
        ),
    ),
    ("longan-rx12", True): (
        28,
        (
            (_TRACE_PREFIXES[0], "14449491467741692754"),
            (_TRACE_PREFIXES[0], "9318206599648348695"),
            (
                '{"package":"dashboard-pico2","tag":"defmt_error","data":"Diagnostic telemetry encoding failed",',
                "13956385749444097022",
            ),
            (_TRACE_PREFIXES[1], "8004848170569098329"),
        ),
    ),
}


def _owner_reports(image: InspectableImage, backend: str, traced: bool) -> None:
    """Bind the non-radio owner to its exact report set, including Longan diagnostics."""
    index, base, length = _report_section(image)
    expected_length, records = _OWNER_REPORTS[backend, traced]
    require(base == 0 and length == expected_length, "unexpected owner report section")
    expected = [
        (prefix + '"disambiguator":"' + token + '","crate_name":"pico2"}', slot, 1, 17, index)
        for slot, (prefix, token) in enumerate(records, 4)
    ]
    linked = [
        row
        for row in image.symbol_entries
        if row[0].startswith('{"package":"dashboard-pico2"')
        or "telemetry encoding failed" in row[0]
        or (
            row[4] == index
            and row[2]
            and any(row[1] <= slot < row[1] + row[2] for _, slot, _, _, _ in expected)
        )
    ]
    require(sorted(linked) == sorted(expected), "unreviewed or overlapping owner reports")


def _check_frame_reports(
    elf: InspectableImage, index: int, benchmark: bool, positions: tuple[int, ...]
) -> None:
    """Require the complete log pair in its own slots, or neither when tracing is off."""
    records = [
        row
        for row in elf.symbol_entries
        if row[0].startswith(_TRACE_PREFIXES) or "Frame telemetry encoding failed" in row[0]
    ]
    require(len(records) == len(positions), "unexpected frame telemetry report count")
    if not positions:
        return
    pairs = _OWNER_TRACE_IDS if _ble_owner(elf.functions) == _BLE_OWNER_TASK else _TRACE_IDS
    names = []
    for (name, value, width, info, section), expected in zip(
        sorted(records, key=lambda row: row[1]), positions, strict=True
    ):
        require(
            (value, width, info, section) == (expected, 1, 17, index),
            "invalid frame telemetry slot",
        )
        names.append(name)
    require(
        any(
            names
            == [
                prefix + '"disambiguator":"' + token + '","crate_name":"pico2"}'
                for prefix, token in zip(_TRACE_PREFIXES, pair, strict=True)
            ]
            for pair in pairs[benchmark]
        ),
        "unreviewed frame telemetry symbols",
    )
    for name, start, width, _, owner in elf.symbol_entries:
        if owner == index and width and name not in names:
            require(
                all(value < start or value >= start + width for value in positions),
                "overlapping frame telemetry report",
            )


@dataclass(frozen=True)
class _RadioEvidence:
    """Keep the frame pair and exact split runner/watch inventories tied to one log table."""

    frames: RadioFrames
    sync: tuple[str, str] | None

    def check_sync(self, measured: tuple[str, str]) -> None:
        """Reject mixed runner and watch families, including a missing split log identity."""
        require(self.sync == measured, "unreviewed radio sync identities")


def _radio_log_identity(elf: InspectableImage, *, frame_trace: bool) -> RadioFrames:
    """Return only the poll and RX frames for callers replaying the log table in isolation."""
    return _radio_log_evidence(elf, frame_trace=frame_trace).frames


def _radio_log_evidence(elf: InspectableImage, *, frame_trace: bool) -> _RadioEvidence:
    """Bind the matching poll, RX and sync identities to independently emitted one-byte records."""
    index, base, length = _report_section(elf)
    require(base == 0, "relocated radio report section")
    slots: dict[int, str] = {}
    names: set[str] = set()
    for name, value, width, info, owner in elf.symbol_entries:
        if not _RADIO_LOG.match(name):
            continue
        require(
            len(names) < 140
            and len(name) <= 256
            and owner == index
            and width == 1
            and info == 17
            and value not in slots
            and base <= value < base + length
            and name not in names
            and name.isascii()
            and "\n" not in name
            and "\r" not in name,
            "inconsistent radio report",
        )
        slots[value] = name
        names.add(name)
    require(len(names) in (70, 140), "missing or unexpected radio reports")
    for name, start, width, _, owner in elf.symbol_entries:
        if owner == index and width and name not in names:
            require(
                all(value < start or value >= start + width for value in slots),
                "overlapping radio report",
            )
    encoded = "\n".join(f"{slot}:{name}" for slot, name in sorted(slots.items()))
    digest = hashlib.sha256(encoded.encode("ascii")).hexdigest()
    benchmark = _benchmark_linked(elf.functions) is not None
    split = _ble_owner(elf.functions) == _BLE_OWNER_TASK
    key = (benchmark, length, digest)
    result = _RADIO_LAYOUTS.get(key)
    runners = _SYNC_RADIO
    if result is None and split:
        result = _NGM_OWNER_LAYOUTS.get(key)
        runners = _NGM_SYNC_RADIO
    if result is None:
        raise AssertionError("unreviewed radio logging identity")
    layout, positions = result
    require(bool(positions) == frame_trace, "frame trace does not match linked radio logs")
    _check_frame_reports(elf, index, benchmark, positions)
    if split:
        if layout == _FILTERED_RADIO and frame_trace:
            frames_pair = _OWNER_FILTERED_RADIO
        else:
            require(layout == _DEBUG_RADIO, "unreviewed split radio logging layout")
            frames_pair = _OWNER_DEBUG_RADIO
        return _RadioEvidence(frames_pair, (runners[frames_pair], _SYNC_DASHBOARD[frame_trace]))
    return _RadioEvidence(layout, None)


_RADIO_MARKERS = {
    "0E14write_in_placeNCNvB1a_10radio_task0EB1e_": (64, 80),
    "00E0E11take_outputB4k_": (50, 8),
    "0E4pollB1a_": (4374, 776),
}
_LONGAN_MARKERS = {
    "E10boot_eventB1i_": (512, 56),
    "E11step_inputsB1i_": (1942, 160),
    "E12receive_byteB1i_": (932, 120),
    "E13session_eventB1i_": (398, 88),
    "E4failB1i_": (364, 32),
    "E7enqueueB1i_": (390, 40),
    "E8transmitB1i_": (1092, 136),
    "E8assembleB1q_": (1194, 23200),
}


# The owner module changes both the Rust v0 back-references and the
# generated poll bodies. These are a separate family, not interchangeable
# substitutions in a legacy link.
_OWNER_RADIO = "NtNtCs_" + _BLE_OWNER_TASK + "32___radio_task_task_inner_function0"
_OWNER_JOIN = (
    "_RNvXs5_NtCs_15embassy_futures4joinINtB5_4JoinNCINvMs0_NtCs_5cyw436runner"
    "INtB11_6RunnerINtNtB13_3spi6SpiBusNtNtCs_10embassy_rp4gpio6OutputINtCs_9cyw43_pio"
    "6PioSpiNtNtB26_11peripherals4PIO0Kj0_EEE17run_with_boundaryNCNCNvNvNt"
    + _OWNER_RADIO
    + "0E0NCNvB4g_4host0ENtNtNtCs_4core6future6future6Future4pollB4k_"
)
_OWNER_RX = (
    "_RNCINvMs7_NtCs_12trouble_host4hostINtB8_8RxRunnerINtNtCs_6bt_hci10controller"
    "18ExternalControllerNtNtCs_5cyw439bluetooth8BtDriverKj5_EINtNtBa_11packet_pool"
    "16StaticPacketPoolNtNtNtCs_12embassy_sync14blocking_mutex3raw23CriticalSectionRawMutex"
    "Kjfb_Kj8_EE9run_innerNtB8_12DummyHandlerE0Cs_5pico2"
)
_OWNER_OUTPUT = (
    "_RNvMNtCs_15embassy_futures4joinINtB2_9MaybeDoneNCINvMs0_NtCs_5cyw436runner"
    "INtB13_6RunnerINtNtB15_3spi6SpiBusNtNtCs_10embassy_rp4gpio6OutputINtCs_9cyw43_pio"
    "6PioSpiNtNtB28_11peripherals4PIO0Kj0_EEE17run_with_boundaryNCNCNvNvNt"
    + _OWNER_RADIO
    + "0E0E11take_outputB4m_"
)


# With owner modules, the vendored radio uses embassy-sync 0.8 while
# dashboard watches use 0.9. Never accept two arbitrary crates or mix their
# generic instantiations. Hash each complete sorted (symbol, width, frame)
# inventory independently, with only Rust v0 crate disambiguators normalized.
_SYNC_CRATE = re.compile(r"Cs[A-Za-z0-9]{1,11}_12embassy_sync")
_SYNC_RADIO: dict[RadioFrames, str] = {
    _OWNER_DEBUG_RADIO: "647627b99ecdf6f25bd870d9350f36f96d885f7266f624061648b6c4b1d4771a",
    _OWNER_FILTERED_RADIO: "18973872db650c14a2d8356ffffb69cbb960dc48fb6bc0ddd11c9872f987b93c",
}
# The revised receive-credit owner changed allocate_l2cap_packet from 200:32
# to 236:48 (code bytes:frame bytes). No other runner or watch row changed.
_NGM_SYNC_RADIO: dict[RadioFrames, str] = {
    _OWNER_DEBUG_RADIO: "43c4cb39f9929369f4736fcc49df263403e492636e37c8417f3c4c67730acd87",
    _OWNER_FILTERED_RADIO: "e9b8dd37994744e57bae642e2b51f6ea74d018c0f8bda18397cfaee51bffe314",
}
_SYNC_DASHBOARD = {
    False: "51ce6acca142a435e9e846f8dd5dd893f4c4a26fb13e720be60573282fe89a1b",
    True: "e03a94212cff5ea731d9591c340b8310e5292a661e412b4dcc0ab95c1933b3f7",
}


def _sync_families(functions: FunctionTable, sizes: FrameSizes) -> tuple[str, str]:
    """Return radio and dashboard identities, requiring two separate owners."""
    groups: dict[str, list[tuple[str, int, int]]] = {}
    runner: set[str] = set()
    watch: set[str] = set()
    for symbol, (entry, length, _) in functions.items():
        if "12embassy_sync" not in symbol:
            continue
        identifiers = _SYNC_CRATE.findall(symbol)
        frame = sizes.get(entry & ~1)
        if not (
            len(identifiers) == symbol.count("12embassy_sync") == 1
            and symbol.isascii()
            and symbol.isprintable()
            and "Cs_" not in symbol
            and entry > 1
            and entry & 1
            and length > 0
            and length % 2 == 0
            and type(frame) is int
            and 0 <= frame <= 0xFFFFFFFF
        ):
            raise AssertionError("invalid owner sync boundary")
        owner = identifiers[0]
        if "8RxRunner" in symbol:
            runner.add(owner)
        if "5Watch" in symbol:
            watch.add(owner)
        # A u64 disambiguator is at most eleven base-62 digits. Longer
        # matches can accidentally consume real name components such as CsLock.
        normalized = re.sub(r"Cs[A-Za-z0-9]{1,11}_", "Cs_", symbol)
        groups.setdefault(owner, []).append((normalized, length, frame))
    require(
        len(groups) == 2 and len(runner) == len(watch) == 1 and runner != watch,
        "ambiguous radio or dashboard sync owner",
    )

    def identity(owner: str) -> str:
        lines = "\n".join(f"{n}:{width}:{frame}" for n, width, frame in sorted(groups[owner]))
        return hashlib.sha256(lines.encode("ascii")).hexdigest()

    return identity(next(iter(runner))), identity(next(iter(watch)))


def _check_owner_transport(
    functions: FunctionTable, sizes: FrameSizes, backend: str, radio_frames_pair: RadioFrames | None
) -> None:
    """Bind the owner-specific poll, Join, completion and runner or the exact wired family."""
    if backend == "ble-obd":
        require(_ble_owner(functions) == _BLE_OWNER_TASK, "missing split radio owner")
        if radio_frames_pair is None or radio_frames_pair not in _SYNC_RADIO:
            raise AssertionError("unreviewed split radio logging layout")
        expected = {
            _STORE + _OWNER_RADIO + "E14write_in_placeNCNvB1a_10radio_task0EB1g_": (60, 88),
            _POLL + _OWNER_RADIO + "E4pollB1c_": (4382, 776),
            _OWNER_JOIN: radio_frames_pair[0],
            _OWNER_OUTPUT: (50, 8),
            _OWNER_RX: radio_frames_pair[1],
        }
        selected = [
            n
            for n in functions
            if "radio_task_task" in n or ("8RxRunner" in n and "9run_inner" in n)
        ]
    else:
        vehicle = "_RNvMs0_NtNtCs_14dashboard_core11diagnostics7serviceINtB5_7VehicleNtNtNtCs_"
        prepared = (
            "_RNvMs_NtNtCs_14dashboard_core11diagnostics7serviceINtB4_15PreparedVehicleNtNtNtCs_"
        )
        expected = {
            (prepared if key == "E8assembleB1q_" else vehicle) + _LONGAN_PORT + key: frame
            for key, frame in _LONGAN_MARKERS.items()
        }
        expected[vehicle + _LONGAN_PORT + "E8transmitB1i_"] = (1096, 136)
        expected[
            "_RNvXs_NtNtCs_5pico27drivers6longanNtB4_12HardwarePortNtNtNtCs_14dashboard_core"
            "11diagnostics7service4Port10poll_flush"
        ] = (198, 24)
        selected = [n for n in functions if "12HardwarePort" in n]
    _reviewed_frames(functions, sizes, selected, expected)


def _check_paired_emitters(
    functions: FunctionTable,
    sizes: FrameSizes,
    backend: str,
    owners: str,
    batch: str | None,
    radio_evidence: _RadioEvidence | None,
) -> None:
    """Bind b/h/t/u copies to the linked publisher, backend and library crates."""
    radio_frames_pair = radio_evidence.frames if radio_evidence is not None else None
    snapshots = [m for name in functions if (m := _snapshot_owner(name))]
    if len(snapshots) != 1 or snapshots[0]["pico"] is None:
        raise AssertionError(f"unreviewed or missing {backend} formatter snapshot publisher")
    snapshot = snapshots[0]
    pico, config, dashboard = snapshot["pico"], snapshot["config"], snapshot["dashboard"]
    emitters = {"p": pico, "c": dashboard, "d": config}

    def boundary(symbol: str, expected: tuple[int, int]) -> None:
        """Require a Thumb entry of the reviewed width and its own complete frame metadata."""
        if symbol not in functions:
            raise AssertionError("missing formatter boundary: " + symbol)
        entry, length, _ = functions[symbol]
        require(
            entry > 1 and entry & 1 and (length, sizes.get(entry & ~1)) == expected,
            "changed formatter boundary: " + symbol,
        )

    publisher = f"_RNvNtNt{pico}{_PUBLISH}"
    require([n for n in functions if "5pico2" + _PUBLISH in n] == [publisher], "publisher differs")
    boundary(publisher, (130, 4192))
    if batch is not None:
        require(batch == f"_RNvNtNt{pico}9profiling{_BATCH}", "benchmark publisher differs")
        workload = f"_RNvMs0_NtNt{dashboard}10microbench8workloadNtB5_7Fixture3run"
        require(
            [n for n in functions if "10microbench8workload" in n] == [workload],
            "benchmark workload differs",
        )
        # Current prpp and split-owner benchmarks emit a checked-add failure branch. Its own
        # frame remains 656 bytes. Keep the 3736-byte legacy and drdc checks.
        current = (owners == "prpp" or _split_dashboard(functions)) and snapshot[
            "module"
        ] == "12measurements"
        boundary(workload, (3776 if current else 3736, 656))
    boundary(f"_RNvMs2_Nt{config}8validateNtB5_15ValidatedConfig12validate_ref", (10770, 280))
    core = [
        match[1]
        for name in functions
        if (match := re.fullmatch(r"_RNvNtNt(Cs[A-Za-z0-9]+_4core)3str8converts9from_utf8", name))
    ]
    require(len(core) == 1, "missing or ambiguous formatter core")
    boundary(f"_RNvNtNt{core[0]}3str8converts9from_utf8", (550, 32))

    radio = backend == "ble-obd"
    if backend != "local" and _split_dashboard(functions):
        require(
            all(dashboard in n for n in functions if "12HardwarePort" in n),
            "different Longan owner",
        )
        require(
            all(core[0] in n for n in functions if _BLE_OWNER_TASK in n and "4Join" in n),
            "different Join core",
        )
        _check_owner_transport(functions, sizes, backend, radio_frames_pair)
        if radio:
            if radio_evidence is None:
                raise AssertionError("missing split radio logging evidence")
            rx = radio_evidence.frames[1]
            radio_evidence.check_sync(_sync_families(functions, sizes))
    elif backend != "local":
        marker = _ble_owner(functions) if radio else _LONGAN_PORT
        if marker is None:
            raise AssertionError("missing BLE task owner")
        # A standalone function-table replay has no independent report evidence.
        # It can check the original filtered fixture only. Every ELF admission
        # supplies its own image and must match its actual logging identity.
        expected = _LONGAN_MARKERS
        if radio:
            poll, rx = radio_frames_pair if radio_frames_pair is not None else _FILTERED_RADIO
            expected = _RADIO_MARKERS | {_JOIN_POLL: poll}
        token = pico + marker.removeprefix("5pico2")
        if radio:
            token += "32___radio_task_task_inner_function"
        seen: set[str] = set()
        for name in functions:
            if marker not in name:
                continue
            prefix, sep, suffix = name.partition(token)
            key = suffix.replace(core[0], "Cs_4core")
            require(sep and key in expected and key not in seen, "inconsistent transport marker")
            if not radio:
                require(dashboard + "11diagnostics7service" in prefix, "different Longan owner")
            boundary(name, expected[key])
            seen.add(key)
        require(seen == expected.keys(), "missing dashboard transport markers")
    if radio:
        for crate in (
            "16embassy_executor",
            "15embassy_futures",
            "12trouble_host",
            "6bt_hci",
            "5cyw43",
            "12embassy_sync",
            "10embassy_rp",
            "9cyw43_pio",
        ):
            if crate == "12embassy_sync" and _split_dashboard(functions):
                # The two complete disjoint sync inventories were verified above.
                continue
            ids = {m[0] for n in functions for m in re.finditer(r"Cs[A-Za-z0-9]+_" + crate, n)}
            require(len(ids) == 1, "ambiguous radio crate: " + crate)
        runners = [n for n in functions if "8RxRunner" in n and "9run_inner" in n]
        require(len(runners) == 1 and runners[0].endswith(pico), "missing radio owner")
        runner = runners[0]
        trouble = re.search(r"Cs[A-Za-z0-9]+_12trouble_host4host", runner)
        if trouble is None:
            raise AssertionError("missing formatter radio owner")
        boundary(runner, rx)
        emitters["r"] = trouble[0].removesuffix("4host")
        if "o" in owners:
            # The u8 Debug copy can be emitted by const-oid after updating
            # Trouble. Bind it to the same crate as the actual arcs iterator.
            issuer = _oid_issuer(functions)
            boundary(
                f"_RNvXs_Nt{issuer}4arcsNtB4_4ArcsNtNtNtNt{core[0]}4iter6traits8iterator8Iterator4next",
                (304, 32),
            )
            emitters["o"] = issuer
    for tag, owner in zip("bhtu", owners, strict=True):
        expected_name = f"_RNvXs1g_Nt{core[0]}3fmtR{tag}NtB6_5Debug3fmt{emitters[owner]}"
        require(expected_name in functions, "primitive formatter emitter differs: " + tag)


def _oid_issuer(functions: FunctionTable) -> str:
    """Identify a single const-oid issuer across the whole linked image."""
    issuers = {
        match[0] for name in functions for match in re.finditer(r"Cs[A-Za-z0-9]+_9const_oid", name)
    }
    require(len(issuers) == 1, "missing or ambiguous const-oid formatter issuer")
    return next(iter(issuers))


# Nine hosted links of c06a4a95 moved the unit adapter to dashboard-core.
# Permit that exact tuple only for the five observed recipes. Retain the
# paired emitter and frame checks. Additionally verify the complete four
# bodies, including relocated call targets and referenced format literals.
_HOSTED_RECIPES = frozenset(
    {
        ("local", False, False),
        ("local", False, True),
        ("longan-rx12", False, True),
        ("ble-obd", False, True),
        ("ble-obd", True, True),
    }
)


def _requires_fingerprint(recipe: tuple[str, bool, bool], owners: str) -> bool:
    """Only these observed recipes admit the extra placement with verified code and data."""
    return (
        (owners == "dddc" and recipe in _HOSTED_RECIPES)
        # Stock Windows and hosted 280/70 both retain complete checked bodies.
        # Windows traced Demo may keep only the unit formatter in dashboard-core.
        or (owners == "pppc" and recipe == ("local", False, True))
        or (owners in ("popp", "pppc") and recipe == ("ble-obd", False, True))
        or (owners == "dodd" and recipe == ("ble-obd", True, True))
    )


_FORMAT_HASHES = {
    "b": "b4572aca1b1530287e95bbd28007d3ca5691ecdaa1e21ce6df6626a58a74b99d",
    "h": "91f3ccf8dec8fd1fdd2748d80bf3f4d885b5c214d4b1df18c92bf83d2559ea9f",
    "t": "60c02adcbb304acce761b7e5466f0253200bc00449024a398a3790e20ac8f702",
    "u": "c8e00e742060d6857b193d98656460e57c71a9e52d508a37207403798919c7d2",
}
_HEX_LOWER = b"0123456789abcdef"
_HEX_UPPER = b"0123456789ABCDEF"
_LITERALS = {
    "b": (b"true", b"false"),
    "h": ("".join(f"{n:02}" for n in range(100)).encode("ascii"), _HEX_LOWER, _HEX_UPPER, b"0x"),
    "t": (_HEX_LOWER, _HEX_UPPER, b"0x"),
    "u": (b"()",),
}
_TARGET_FRAMES = {"pad": (460, 40), "integral": (488, 64), "display": (190, 32)}
_MOVES = {
    "b": ((10, 14), (24, 28)),
    "h": ((20, 26), (66, 74), (102, 110), (246, 250)),
    "t": ((30, 38), (106, 114), (228, 232)),
    "u": ((2, 6),),
}
_BRANCHES = {
    "b": ((20, "pad"), (34, "pad")),
    "h": ((214, "integral"), (264, "integral")),
    "t": ((24, "display"), (246, "integral")),
    "u": ((12, "pad"),),
}
_TARGETS = {
    "pad": "_RNvMsb_NtCs_4core3fmtNtB5_9Formatter3pad",
    "integral": "_RNvMsb_NtCs_4core3fmtNtB5_9Formatter17pad_integral_slow",
    "display": "_RNvXs3_NtNtNtCs_4core3fmt3num3imptNtB9_7Display3fmt",
}


@dataclass(frozen=True)
class FormatterFingerprint:
    """Bounded diagnostic text plus validated, still unqualified relocation evidence."""

    detail: str
    digest: str | None = None
    references: tuple[int, ...] = ()


def _formatter_digest(
    tag: str, address: int, raw: bytes, targets: Mapping[str, int]
) -> FormatterFingerprint:
    """Normalize only reviewed MOVW/MOVT pairs and exact Thumb branch destinations."""
    require(len(raw) == _PRIMITIVE_BOUNDS[tag][0], "wrong formatter diagnostic extent")
    normalized = bytearray(raw)
    details = [
        f"{tag}@{address:08x}/{len(raw)}/{_PRIMITIVE_BOUNDS[tag][1]} sha256={hashlib.sha256(raw).hexdigest()}"
    ]
    references = []
    for lower, upper in _MOVES[tag]:
        register = raw[lower + 3] & 15
        value = 0
        for offset, opcode, shift in ((lower, 0xF240, 0), (upper, 0xF2C0, 16)):
            first, second = struct.unpack_from("<HH", raw, offset)
            if first & 0xFBF0 != opcode or second & 0x8F00 != register << 8:
                return FormatterFingerprint(details[0] + f" unknown-move@{offset}")
            # Thumb-2 immediate imm4:i:imm3:imm8. Keep the register in the digest.
            immediate = (
                ((first & 15) << 12)
                | ((first & 0x400) << 1)
                | ((second & 0x7000) >> 4)
                | (second & 255)
            )
            value |= immediate << shift
            struct.pack_into("<HH", normalized, offset, opcode, register << 8)
        references.append(value)
    for offset, callee in _BRANCHES[tag]:
        target = targets.get(callee)
        if target is None:
            return FormatterFingerprint(details[0] + f" unknown-target@{offset}")
        delta = target - address - offset - 4
        # The same bounded Thumb displacement as the snapshot tail, with
        # BL for pad_integral_slow and B.W for the two tail-call targets.
        opcode = 0xF800 if callee == "integral" else 0xB800
        expected = (0xF000 | ((delta >> 12) & 0x7FF), opcode | ((delta >> 1) & 0x7FF))
        if (
            delta & 1
            or not -(1 << 21) <= delta < 1 << 21
            or struct.unpack_from("<HH", raw, offset) != expected
        ):
            return FormatterFingerprint(details[0] + f" unknown-branch@{offset}")
        struct.pack_into("<HH", normalized, offset, 0xF000, opcode)
        details.append(f"+{offset}->{callee}@{target:08x}")
    digest = hashlib.sha256(normalized).hexdigest()
    details.append("normalized=" + digest)
    return FormatterFingerprint(" ".join(details), digest, tuple(references))


def _formatter_bodies(
    image: InspectableImage, primitives: Mapping[str, str], sizes: FrameSizes | None
) -> dict[str, FormatterFingerprint]:
    """Collect fixed-size formatter evidence. Admission also requires exact callee frames."""
    _check_configuration_text(image, formatter_targets=sizes is not None)
    text = image.named[".text"]
    referenced = {
        match[0]
        for name in primitives.values()
        if (match := re.search(r"Cs[A-Za-z0-9]+_4core", name))
    }
    targets: dict[str, int] = {}
    for name, (entry, width, index) in image.functions.items():
        identity = re.sub(r"Cs[A-Za-z0-9]+_", "Cs_", name)
        for role, expected in _TARGETS.items():
            if identity == expected:
                require(role not in targets and entry & 1, "ambiguous formatter diagnostic target")
                address = entry & ~1
                if sizes is not None:
                    require(
                        len(referenced) == 1
                        and name == expected.replace("Cs_4core", next(iter(referenced)))
                        and 0 < index < len(image.sections)
                        and image.sections[index] == text
                        and text[3] <= address < address + width <= text[3] + text[5]
                        and (width, sizes.get(address)) == _TARGET_FRAMES[role],
                        "formatter call target changed",
                    )
                targets[role] = address
    return {
        tag: _formatter_digest(
            tag,
            image.functions[primitives[tag]][0] & ~1,
            image.function_bytes(primitives[tag]),
            targets,
        )
        for tag in "bhtu"
    }


def _verify_hosted_formatters(
    image: InspectableImage, primitives: Mapping[str, str], sizes: FrameSizes
) -> None:
    """Check code and literals for the reviewed split placements on any host."""
    data = image.named.get(".rodata")
    if data is None:
        raise AssertionError("missing formatter constants")
    _, kind, flags, base, offset, length, *_ = data
    require(
        kind == 1
        and flags == 0x32
        and 0 <= offset
        and 0x10000000 <= base < base + length <= 0x101FE000
        and offset + length <= len(image.data),
        "invalid formatter constants",
    )
    loads = [
        (start, virtual, physical, file_size, mode)
        for tag, start, virtual, physical, file_size, memory_size, mode, _ in image.segments
        if tag == 1 and virtual < base + length and base < virtual + memory_size
    ]
    require(len(loads) == 1, "ambiguous formatter constants")
    start, virtual, physical, file_size, mode = loads[0]
    require(
        mode == 4
        and physical == virtual <= base
        and offset == start + base - virtual
        and offset + length <= start + file_size,
        "unmapped formatter constants",
    )
    bodies = _formatter_bodies(image, primitives, sizes)
    require(bodies.keys() == _FORMAT_HASHES.keys(), "missing formatter fingerprints")
    for tag, fingerprint in bodies.items():
        require(fingerprint.digest == _FORMAT_HASHES[tag], "changed formatter instructions: " + tag)
        for address, expected in zip(fingerprint.references, _LITERALS[tag], strict=True):
            at = offset + address - base
            require(
                base <= address
                and address + len(expected) <= base + length
                and image.data[at : at + len(expected)] == expected,
                "changed formatter reference: " + tag,
            )


def _formatter_evidence(image: InspectableImage, primitives: Mapping[str, str]) -> str:
    """Only public Linux workflow failures receive fixed-field code fingerprints."""
    repo = "jpiechowka/pico2-ea888.3-car-dashboard"
    if not (
        os.environ.get("GITHUB_ACTIONS") == "true"
        and os.environ.get("RUNNER_OS") == "Linux"
        and os.environ.get("GITHUB_REPOSITORY") == repo
        and os.environ.get("GITHUB_WORKFLOW_REF", "").startswith(
            repo + "/.github/workflows/ci.yml@"
        )
    ):
        return ""
    return "".join(
        "\n" + item.detail for item in _formatter_bodies(image, primitives, None).values()
    )


def _december_configuration_frames(
    functions: FunctionTable,
    sizes: FrameSizes,
    context: SourceContext | None,
    image: InspectableImage | None,
) -> int:
    """Sum every reviewed configuration, formatting and UTF-8 frame, even siblings.

    The caller adds the unchanged executor, memory builtins and panic allowance.
    Keep the startup helper ceilings and count the generic owner snapshot here
    as well as on its separate core1 publication path. Any new outlining,
    missing body, conflicting alias or absent frame requires another review.
    """
    identities: set[str] = set()
    debug: set[str] = set()
    shared: set[str] = set()
    primitive_owners: dict[str, str] = {}
    primitives: dict[str, str] = {}
    measurements_owner = False
    addresses: set[int] = set()
    for name, (entry, length, _) in functions.items():
        primitive = _PRIMITIVE_TAG.search(name)
        identity = re.sub(r"Cs[A-Za-z0-9]+_", "Cs_", name)
        if "AcquisitionOwner" in name and "8snapshot" in name:
            snapshot = _snapshot_owner(name)
            if snapshot is None:
                raise AssertionError("unreviewed snapshot owner")
            measurements_owner = snapshot["module"] == "12measurements"
            identity = _SNAPSHOT_BASE + "B7_"
        shared_name = identity.split(".", 1)[0]
        if (
            not primitive
            and "dashboard_config" not in name
            and "9from_utf8" not in name
            and shared_name not in _SHARED_DEBUG_FRAMES
        ):
            continue
        address = entry & ~1
        require(address > 0 and length > 0 and entry & 1 == 1, "invalid config function")
        require(address not in addresses, "aliased config boundaries: " + name)
        addresses.add(address)
        frame = sizes.get(address)
        require(
            type(frame) is int and 0 <= frame <= 0xFFFFFFFF,
            "missing or invalid config frame metadata: " + name,
        )
        if shared_name in _SHARED_DEBUG_FRAMES:
            require(
                identity == shared_name and identity not in shared,
                "ambiguous shared config formatter: " + name,
            )
            require(
                (length, frame) == _SHARED_DEBUG_FRAMES[identity],
                "changed shared config formatter: " + name,
            )
            shared.add(identity)
            continue
        if primitive:
            match = _PRIMITIVE_FORMAT.fullmatch(identity)
            if match is None:
                raise AssertionError("unreviewed primitive formatter: " + name)
            tag, owner = match.groups()
            require(tag not in primitive_owners, "duplicate primitive formatter: " + name)
            require(
                (length, frame) == _PRIMITIVE_BOUNDS[tag], "primitive formatter changed: " + name
            )
            primitive_owners[tag] = _FORMAT_OWNERS[owner]
            primitives[tag] = name
            continue
        if "5Debug3fmt" in identity:
            require(not identity.endswith(".copy"), "invalid formatter suffix")
            identity = re.sub(r"\.[0-9]+$", ".copy", identity)
            require(sizes[address] <= 112, "config panic formatting frame changed")
            names = debug
        else:
            names = identities
        require(identity not in names, "ambiguous config helper: " + name)
        names.add(identity)
        if "13assert_failed" in identity:
            require(sizes[address] <= 32, "config assertion adapter growth")
        if "13startup_asset6u16_at" in identity:
            require(sizes[address] <= 8, "config startup reader growth")
    split = _split_dashboard(functions)
    required = _DECEMBER_CONFIG
    if split:
        if context is None or image is None:
            raise AssertionError("missing split dashboard recipe or image")
        require(measurements_owner, "missing split dashboard measurements owner")
        snapshot = next(match for n in functions if (match := _snapshot_owner(n)))
        if _owner_startup_header(image, sizes, snapshot["config"]):
            required = required | {_STARTUP_HEADER}
    require(
        identities == required,
        f"unreviewed or missing config helpers: {sorted(identities ^ required)}",
    )
    backend = _configuration_backend(functions)
    require(shared == _SHARED_DEBUG_FRAMES.keys(), "missing shared config formatter")
    owners = "".join(primitive_owners.get(tag, "?") for tag in "bhtu")
    batch = _benchmark_linked(functions)
    profile = "ble-bench" if backend == "ble-obd" and batch is not None else backend
    # Loss of the batch or transport marker can leave a tuple previously
    # reviewed for a different build. Reject contradictory implementation
    # symbols even in older captures without a paired build recipe.
    require(
        batch is not None or not any("10microbench8workload" in n for n in functions),
        "benchmark workload contradicts missing batch",
    )
    require(
        backend == "longan-rx12" or not any("11diagnostics7service" in n for n in functions),
        "diagnostic service contradicts missing Longan port",
    )
    require(
        backend == "ble-obd"
        or not any("12trouble_host" in n and not _PRIMITIVE_TAG.search(n) for n in functions),
        "radio code contradicts missing BLE task",
    )
    shared_bench = profile == "ble-bench" and owners == "drdd"
    paired = (batch is None or profile == "ble-bench") and owners in _PAIRED_OWNERS.get(
        profile, set()
    )
    # Bind every real BLE image to its recipe, including older placements
    # without the newer code-generation boundaries. A standalone function
    # table has no section or log evidence and cannot qualify an image.
    radio_evidence = None
    placement_error = ""
    if context is not None:
        captured_backend, benchmark, frame_trace = context.dashboard_recipe(
            require_benchmark_flag=shared_bench or paired or split
        )
        require(
            captured_backend == backend, "captured features disagree with linked dashboard backend"
        )
        require(
            benchmark == (batch is not None), "captured features disagree with linked benchmark"
        )
        if split:
            recipe = (backend, benchmark, frame_trace)
            if _requires_fingerprint(recipe, owners):
                if image is None or image.functions != functions:
                    raise AssertionError("missing paired formatter image")
                _verify_hosted_formatters(image, primitives, sizes)
            elif owners not in _OWNER_PLACEMENTS.get(recipe, ()):
                placement_error = (
                    f"unreviewed split dashboard formatter placement: backend={backend} "
                    f"benchmark={benchmark} trace={frame_trace} owners={owners}"
                )
                require(
                    "?" not in owners
                    and (not set("ro").intersection(owners) or backend == "ble-obd"),
                    placement_error,
                )
            paired = True
        try:
            if split and image is not None and backend != "ble-obd":
                _owner_reports(image, backend, frame_trace)
            if backend == "ble-obd" and image is not None:
                radio_evidence = _radio_log_evidence(image, frame_trace=frame_trace)
            if batch is not None:
                entry, length, _ = functions[batch]
                require(
                    (length, sizes.get(entry & ~1)) == (220, 48),
                    "changed or missing benchmark batch metadata",
                )
        except AssertionError as issue:
            if placement_error:
                raise AssertionError(placement_error + " reports-or-batch=failed") from issue
            raise
    elif backend == "ble-obd" and image is not None:
        raise AssertionError("missing recipe for BLE image")
    # Ordinary Linux BLE can retain the same four pico2 copies as a benchmark.
    # Require the paired build options to distinguish it from a lost batch.
    captured_ordinary = context is not None and profile == "ble-obd" and owners == "pppp"
    # The Linux target-bench link can retain the ordinary drdd bodies. Admit
    # that placement only for a paired BLE benchmark with a verified 220/48
    # batch from the same Pico binary as the unique snapshot publisher.
    captured_bench = False
    if shared_bench and context is not None and batch is not None:
        suffix = "5pico2" + _PUBLISH
        publisher = batch.removesuffix("5pico29profiling" + _BATCH) + suffix
        require(
            [name for name in functions if suffix in name] == [publisher],
            "benchmark and snapshot publisher differ",
        )
        captured_bench = True
    # An ordinary BLE build can also keep all four formatters in pico2.
    # Require exact Join/RX widths and frames for that measurements-era
    # placement, too. Legacy acquisition builds include a different Join body.
    if context is not None and (paired or (captured_ordinary and measurements_owner)):
        try:
            _check_paired_emitters(functions, sizes, backend, owners, batch, radio_evidence)
        except AssertionError as issue:
            if placement_error:
                raise AssertionError(placement_error + " paired=failed") from issue
            raise
    require(
        owners in _REVIEWED_OWNERS[profile]
        or captured_ordinary
        or captured_bench
        or (paired and context is not None),
        f"unreviewed or missing {profile} primitive formatters: {owners}",
    )
    require(debug == _DECEMBER_DEBUG, "unreviewed or missing config formatters for " + backend)
    startup_frames(functions, sizes)
    if placement_error:
        if image is None or image.functions != functions:
            raise AssertionError(placement_error)
        raise AssertionError(
            placement_error + " paired=passed" + _formatter_evidence(image, primitives)
        )
    return sum(sizes[address] for address in addresses)


def _current_validator(functions: FunctionTable) -> bool:
    """Identify the December call tree even if a single required boundary was lost."""
    return any(
        "15ValidatedConfig12validate_ref" in n or "8validate18thresholds_ordered" in n
        for n in functions
    )


def configuration_frames(
    functions: FunctionTable,
    sizes: FrameSizes,
    *,
    context: SourceContext | None = None,
    image: InspectableImage | None = None,
) -> int:
    """Reviewed slot call tree, with sibling branches taking their maximum.

    Required emitted boundaries come from the traced LLVM 23 ARM captures.
    Header/ConfigSeed/VecSeed/default filling are inlined in the slot loader;
    if emitted, their frames are added at their source call-tree positions.
    Unknown config helpers, including validation descendants, require review.
    This is intentionally a named-path gate, not an instruction decoder.
    """
    if _current_validator(functions):
        return _december_configuration_frames(functions, sizes, context, image)

    covered: set[str] = set()

    def select(*tokens: str, optional: bool = False) -> set[int]:
        names = [n for n in functions if all(t in n for t in tokens)]
        addresses = {functions[n][0] & ~1 for n in names}
        require(
            optional or len(addresses) == 1,
            "missing or ambiguous config stack path: " + str(tokens),
        )
        require(optional or bool(names), "missing config stack path")
        require(all(a in sizes for a in addresses), "missing config frame metadata: " + str(tokens))
        covered.update(names)
        return addresses

    def weight(path: set[int]) -> int:
        return sum(sizes[a] for a in path)

    def branch(parent: set[int], *children: set[int]) -> set[int]:
        # Deduplicate aliases across the complete simultaneously resident path.
        return max((parent | c for c in children), key=weight) if children else parent

    def dec(token: str) -> set[int]:
        return select("dashboard_config", "12next_element", token)

    def ser(token: str) -> set[int]:
        return select("dashboard_config", "15serialize_field", token)

    def outlined(*tokens: str) -> set[int]:
        return select("dashboard_config", *tokens, optional=True)

    # Oct17 v5 demo280 source/ELF review: Widget decoding is inlined into
    # load_at_boot (1280 B observed); Secondary serialization is folded into
    # the emitted Orientation serializer called by Widget (72 B). Only these
    # wrappers may disappear; their required
    # children and actual parent frames still contribute. A later outline is
    # counted, with multiple distinct boundaries rejected. This is not a
    # general exemption for missing helpers or an instruction-effects proof.
    orientation = any("11orientation11Orientation" in n for n in functions)
    ble = any("3ble11BleSettings" in n for n in functions)
    ignition = any("27IgnitionWarningPresentation" in n for n in functions)

    def reviewed_inline(*tokens: str) -> set[int]:
        addresses = select("dashboard_config", *tokens, optional=True)
        require(len(addresses) <= 1, "ambiguous reviewed inline stack path: " + str(tokens))
        return addresses

    def reviewed_method(identity: str) -> set[int]:
        """Count an optional exact mangled method, normalizing only crate disambiguators."""
        names = {n for n in functions if re.sub(r"Cs[A-Za-z0-9]+_", "Cs_", n) == identity}
        addresses = {functions[n][0] & ~1 for n in names}
        require(len(addresses) <= 1, "ambiguous reviewed inline stack path: " + identity)
        require(all(a in sizes for a in addresses), "missing config frame metadata: " + identity)
        covered.update(names)
        return addresses

    loader = select("dashboard_config", "ConfigSlot", "12load_at_boot")
    # Shared generic helpers embed validate_ref in their callback type names.
    # Match the actual free-function entry rather than those child symbols.
    validate = select("dashboard_config", "8validate12validate_ref")
    canonical = select("dashboard_config", "17compare_canonical")
    utf8 = select("4core", "9from_utf8")
    # The only boot children without .stack_sizes are compiler-builtins memory
    # routines: memcpy 72 B, memcpy4 <=16 B then tail-calls memcpy, memcmp 32 B.
    # They and panic formatting/entry/executor children fit the separate 1024 B
    # allowance in check(). UTF-8 has metadata and is counted explicitly here.
    view = branch(dec("4View"), utf8)
    text = branch(dec("11StringInner"), utf8)
    color = dec("5ColorE")
    warning_colors = dec("13WarningColors")
    v4 = any("15AdvancedDisplay" in n for n in functions)
    warning_children = [text, color]
    if v4:
        warning_children.extend([dec("8Priority"), dec("12next_elementb")])
    warning = branch(dec("15WarningSettings"), *warning_children)
    widget_colors = branch(dec("12WidgetColors"), color, warning_colors)
    widget_children = [utf8, warning, widget_colors, dec("10GraphRange"), dec("5Gauge")]
    if v4:
        advanced_children = [utf8, dec("13PeakSelection")]
        if ignition:
            # Oct27 schema7 LLVM23: AdvancedDisplay384 -> popup decoder16.
            # The selector is a leaf; it is not a sibling of AdvancedDisplay.
            advanced_children.append(dec("27IgnitionWarningPresentation"))
        widget_children.append(branch(dec("15AdvancedDisplay"), *advanced_children))
    widget_parent = (
        reviewed_inline("12next_element", "6WidgetE") if orientation else dec("6WidgetE")
    )
    widget = branch(widget_parent, *widget_children)
    source = branch(select("dashboard_config", "12next_elementNt", "13ChannelSource"), color)
    # LLVM outlines the v4 array in ConfigSeed::next instead of SeqAccess.
    # Both reviewed entry points are accepted; a missing/ambiguous one fails.
    array_token = "15decode_in_place4nextA" if v4 else "12next_elementA"
    sources = branch(select("dashboard_config", array_token, "13ChannelSource"), source)
    controls = branch(
        select("dashboard_config", "15decode_in_place4next", "10ControlMap"),
        branch(dec("14ScreenBindings"), dec("13ControlAction")),
    )
    fields = [sources, controls]
    if ble:
        # LLVM folds BleSettings u16 decoding into the emitted Color decoder.
        # Compact ELF 0x10087a66 calls Color at0x10084d8c; keep that child.
        fields.append(
            branch(
                select("dashboard_config", "15decode_in_place4next", "3ble11BleSettings"),
                dec("5ColorE"),
            )
        )
    if orientation:
        fields.append(
            select("dashboard_config", "15decode_in_place4next", "11orientation11Orientation")
        )
    if v4:
        fields.extend(
            [
                select("dashboard_config", "15decode_in_place4nextAtj8_"),
                branch(
                    select("dashboard_config", "15decode_in_place4nextb"), dec("12next_elementb")
                ),
                branch(
                    select("dashboard_config", "15decode_in_place4next", "11LedSettings"),
                    dec("10LedPattern"),
                    dec("12next_elementb"),
                ),
            ]
        )
    for token in ("19WarningPresentation", "4Fuel", "13WarningColors"):
        fields.append(select("dashboard_config", "15decode_in_place4next", token))
    # ConfigSeed and VecSeed may each emit deserialize and visit_seq frames.
    # The two vector instantiations are siblings, never simultaneous.
    fields.extend(
        [branch(outlined("VecSeed", "4View"), view), branch(outlined("VecSeed", "6Widget"), widget)]
    )
    seed = branch(outlined("ConfigSeed"), *fields)
    header = outlined("16inspect_envelope") | outlined("9crc_parts")
    serial_widget_children = [ser("5ColorE"), ser("13WarningColors")]
    orientation_serializer = ser("11orientation11Orientation") if orientation else set()
    if orientation:
        # Frozen ELF: Widget at0x1004888a calls Orientation at0x10049bd4
        # for AdvancedDisplay::secondary. Preserve this folded child under
        # Widget even if Secondary has no symbol. Address sets deduplicate
        # any retained alias; distinct emitted Secondary remains counted.
        serial_widget_children.append(orientation_serializer)
    if v4:
        secondary = (
            reviewed_inline("15serialize_field", "9Secondary") if orientation else ser("9Secondary")
        )
        serial_widget_children.extend([utf8, ser("7Readout"), secondary, ser("13PeakSelection")])
    if ignition:
        # Oct27: compare_canonical56 -> Widget72 -> popup serializer8.
        serial_widget_children.append(ser("27IgnitionWarningPresentation"))
    serial_widget = branch(ser("6Widget"), *serial_widget_children)
    serial_fuel = branch(ser("4Fuel"), ser("serialize_fieldf"))
    serial_controls = branch(ser("10ControlMap"), ser("13ControlAction"))
    serial_children = [
        serial_widget,
        serial_fuel,
        serial_controls,
        ser("13ChannelSource"),
        ser("19WarningPresentation"),
        ser("13WarningColors"),
    ]
    if v4:
        serial_children.extend(
            [
                ser("serialize_fieldAtj8_"),
                branch(ser("11LedSettings"), ser("10LedPattern"), ser("serialize_fieldb")),
            ]
        )
    if orientation:
        serial_children.append(orientation_serializer)
    if ble:
        # Same folding for u16 serialization: BleSettings calls Color twice.
        serial_children.append(branch(ser("3ble11BleSettings"), ser("5ColorE")))
    canonical = branch(canonical, *serial_children)
    guarded = any(
        "19visit_invalid_roles" in n or "19visit_stoichiometry" in n
        for n in functions
        if "dashboard_config" in n
    )
    if guarded:
        # Traced Oct12 ARM: visit_validation/visit_controls and callback bodies
        # inline into validate_ref. Colour/fuel visitors emit leaf siblings
        # (contrast is inlined in the colour leaf), not a nested visitor frame.
        # A newly outlined visitor is intentionally still an unknown helper.
        colour_validation = select("dashboard_config", "12WidgetColors19visit_invalid_roles")
        fuel_validation = select("dashboard_config", "4fuel19visit_stoichiometry")
    else:
        # Retain admission for frozen predecessor captures.
        colour_validation = select("dashboard_config", "12WidgetColors12invalid_role")
        fuel_validation = select("dashboard_config", "4fuel13stoichiometry")
    if ignition:
        # Oct27 ig27-d2 validate_ref312 directly calls compatible_widget8.
        # Gauge::valid_domain finite/range/span checks inline into validate_ref
        # at0x100476d0..0x1004772c. Count that exact method if later outlined;
        # unknown descendants still fail below. Frozen shapes retain Gauge::valid.
        gauge_validation = reviewed_method(
            "_RNvMs0_NtCs_16dashboard_config10appearanceNtB5_5Gauge12valid_domain"
        )
        readout_validation = select("dashboard_config", "7Readout17compatible_widget")
    else:
        gauge_validation = select("dashboard_config", "5Gauge5valid")
        readout_validation = set()
    validation = branch(
        validate,
        colour_validation,
        fuel_validation,
        gauge_validation,
        readout_validation,
        outlined("8controls17validate_controls"),
        outlined("8validate10text_valid"),
        *[
            select("dashboard_config", token)
            for token in (
                "9Placement11occupied_in" if orientation else "9Placement8occupied",
                "5Color9contrasts",
                "7catalog10definition",
                "6AccessNt",
            )
        ],
    )
    decoding = branch(outlined("19decode_current_into"), header, seed, canonical, validation)
    fallback = branch(
        outlined("19fill_default_config"),
        outlined("14default_widget"),
        select("dashboard_config", "7catalog10definition"),
    )
    # Validation follows decode/canonical or refill after their children return.
    result = branch(loader, decoding, validation, fallback)
    # Error Debug formatting is already covered by check()'s reviewed 1024 B
    # panic/entry allowance. Still require metadata and retain its observed
    # maximum single frame (80 B); changes require re-review of that allowance.
    debug = outlined("5Debug3fmt")
    # V4 Field diagnostics enlarge ValidationError Debug to112 B. Its reviewed
    # nested formatting path still fits the unchanged1024 B panic allowance.
    require(
        all(sizes[a] <= (112 if v4 else 80) for a in debug),
        "config panic formatting frame changed; review allowance",
    )
    # These three equality implementations serve dashboard cache comparisons,
    # not the boot tree. Access equality above IS a validation child. Do not
    # broadly exempt PartialEq, whole modules or names containing "validate".
    covered.update(
        n
        for n in functions
        if "dashboard_config" in n
        and "3cmp9PartialEq2eq" in n
        and any(t in n for t in ("14DisplayOptionsNt", "15WarningSettingsNt", "12WidgetColorsNt"))
    )
    # This one runtime snapshot contains dashboard_config in its generic pointee.
    # It is a required/countable publication boundary below, not a boot child.
    # Do not exempt other owner methods or unknown config helpers.
    covered.update(
        n
        for n in functions
        if all(
            token in n
            for token in (
                "14dashboard_core11acquisitionI",
                "16AcquisitionOwnerR",
                "16dashboard_config8validate15ValidatedConfigE8snapshot",
            )
        )
    )
    # CRC is a leaf; frame() only calls bounds/slice panic children. The two
    # unwrap adapters call unwrap_failed_inner. Panic descendants retain the
    # existing 1024 B allowance. Conservatively add all emitted frames even
    # though CRC/render/validation branches are not simultaneously resident.
    startup_names, startup_addresses = startup_frames(functions, sizes)
    covered.update(startup_names)
    result |= startup_addresses
    relevant = [n for n in functions if "dashboard_config" in n]
    require(
        all(n in covered for n in relevant),
        "unreviewed config stack helpers: " + str([n for n in relevant if n not in covered]),
    )
    return weight(result)


def radio_frames(functions: FunctionTable, sizes: FrameSizes) -> int | None:
    """Optional core0 radio poll bound, reviewed against the compact BLE ELF.

    Async future storage is already static RAM. These are synchronous frames
    resident while polling. Host RX/control, serial, security initiation and
    CYW initialization/receive branches are alternatives, not a sum of every
    radio function. Radio initialization runs inside this task, not main;
    PIO/State/Bluetooth initialization inline into its counted body, with the
    emitted CYW Runner::init future counted separately below.
    Aliases are deduplicated across each path; missing boundaries fail closed.

    LLVM23: retain frozen P2560.13 Double/fe_mul captures; nightly2026-10-18
    supplies the reviewed 0.14 capture. Its shape counts multiplication, SEC1 decoding
    and safegcd inversion alternatives. Its double is inlined into Mul.
    Peripheral transition remains emitted in this central-only host build;
    initiation conservatively retains the same pairing/crypto tree.

    4096 B covers other reviewed children: CMAC/AES/RNG, bounded ATT/GATT/ELM
    and bus helpers, logging, memory builtins, executor/entry and panic
    formatting. New SEC1 decoding is counted explicitly, not hidden here.
    IRQ/preemption remains within the separate unchanged 8192 B reserve.
    Dependency/source changes still require child-allowance review. This does
    not establish indirect-call closure, recursion absence or device high-water.
    """
    if not any("radio_task_task" in n or "pico25tasks3ble" in n for n in functions):
        return None
    task = task_frames(functions, sizes, "radio_task_task")

    def select(*tokens: str) -> set[int]:
        entries = {
            a & ~1
            for n, (a, _, _) in functions.items()
            if "drop_glue" not in n and all(t in n for t in tokens)
        }
        require(len(entries) == 1, "missing or ambiguous radio stack path: " + str(tokens))
        require(all(a in sizes for a in entries), "missing radio frame metadata: " + str(tokens))
        return entries

    def weight(path: set[int]) -> int:
        return sum(sizes[a] for a in path)

    def branch(parent: set[int], *children: set[int]) -> set[int]:
        return max((parent | child for child in children), key=weight)

    if any("3ble4host" in n and "Future4poll" in n for n in functions):
        host = select("embassy_futures", "3ble4host", "Future4poll")
    else:
        # Mutex capture: host select inlines into Join::poll(3080 B), called
        # from TaskStorage::poll(768 B). Both already counted by task_frames.
        # Require that exact alternative boundary rather than allowing an
        # arbitrary missing host frame. Re-emission above remains additive.
        select("embassy_futures", "4Join", "radio_task_task", "Future4poll")
        host = set()
    connected = select("embassy_futures", "3ble17connection_events", "Future4poll")
    modern_crypto = any("field_impl17montgomery_reduce" in n or "safegcd" in n for n in functions)
    legacy_crypto = any("6Double6double" in n or "6fe_mul" in n for n in functions)
    require(not (modern_crypto and legacy_crypto), "mixed legacy/current radio crypto shape")
    dh_key = select("trouble_host", "9SecretKey6dh_key")
    multiply = select("primeorder", "ProjectivePoint", "3Mul", "3mul")
    if modern_crypto:
        # Exact source/LLVM review: cpubits promotes this M33's v7 feature to
        # four64-bit limbs. Product and reduction are sequential, not nested.
        public_key = select("trouble_host", "9SecretKey10public_key")
        field_add = select("p256", "field_impl3add")
        field_sub = select("p256", "field_impl3sub")
        wide = select("crypto_bigint", "18widening_mul_fixed", "p256")
        reduce = select("p256", "field_impl17montgomery_reduce")
        subtle = select("subtle", "9black_box", "crypto_bigint")
        field = branch(set(), field_add, field_sub, wide, reduce, subtle)
        add = select("primeorder", "EquationAIsMinusThree", "10add_assign")
        lookup = select("primeorder", "LookupTable", "6select")
        scalar = branch(multiply, add | field, branch(lookup, field_sub, subtle))
        from_repr = select("p256", "FieldElement", "9from_repr") | subtle
        montgomery = select("crypto_bigint", "19mul_montgomery_form", "p256")
        decompress = branch(
            select("primeorder", "AffinePoint", "10decompress"),
            field,
            from_repr,
            montgomery,
        )
        sec1 = branch(
            select("elliptic_curve", "PublicKey", "15from_sec1_point"),
            decompress,
            field,
            from_repr,
        )
        inversion = branch(
            select("p256", "FieldElement", "5Field6invert"),
            branch(
                select("crypto_bigint", "11lincomb_int"),
                select("crypto_bigint", "28lincomb_int_reduce_shift_mod"),
                select("crypto_bigint", "24lincomb_int_reduce_shift"),
            ),
            subtle,
        )
        crypto = branch(
            set(),
            branch(dh_key, scalar, sec1, inversion, field),
            branch(public_key, scalar, inversion, field),
        )
        # The caller-owned pinned guards inline into host/task polling. Require
        # the reviewed emitted worker bodies, rather than accepting absent old names.
        rx = select("trouble_host", "8RxRunner", "9run_inner")
        control = select("trouble_host", "13ControlRunner", "9run_inner0")
    else:
        crypto = (
            dh_key
            | multiply
            | select("primeorder", "ProjectivePoint", "6Double6double")
            | select("p256", "6fe_mul")
        )
        rx = select("trouble_host", "8RxRunner", "16run_with_handler")
        control = select("trouble_host", "13ControlRunner", "3run0")
    pairing = (
        select("trouble_host", "7Pairing12handle_input")
        | select("trouble_host", "10peripheral", "7Pairing10transition")
        | crypto
    )
    security = branch(
        select("trouble_host", "23handle_security_channel") | pairing,
        rx,
        control,
    )
    serial = branch(
        select("pico25tasks3ble", "6Serial7receive"),
        select("pico25tasks3ble", "6Serial8transact"),
        select("pico25tasks3ble", "6Serial3gap"),
    )
    application = branch(connected, serial, select("trouble_host", "16request_security") | pairing)
    bus = select("5cyw43", "6Runner", "2rx")
    initialize = select("5cyw43", "6Runner", "4init0")
    return task + weight(branch(set(), host | security, host | application, bus, initialize)) + 4096


def publication_frames(functions: FunctionTable, sizes: FrameSizes) -> int:
    # Nested path: firmware publication -> immutable owner -> private storage
    # -> sensor snapshot. Retain legacy capture support for baseline comparison.
    split = any("AcquisitionOwner" in n or "AcquisitionState" in n for n in functions)
    boundaries = [("pico2", "publish_snapshot")]
    boundaries += (
        [("AcquisitionOwner", "8snapshot"), ("AcquisitionState", "8snapshot")]
        if split
        else [("AcquisitionModel", "8snapshot")]
    )
    for tokens in boundaries:
        boundary = {
            address & ~1
            for name, (address, _, _) in functions.items()
            if all(token in name for token in tokens)
        }
        require(len(boundary) == 1, "missing or ambiguous publication boundary: " + str(tokens))
    matches = {
        address & ~1
        for name, (address, _, _) in functions.items()
        if ("pico2" in name and "publish_snapshot" in name)
        or (
            any(
                token in name
                for token in (
                    "AcquisitionModel",
                    "AcquisitionOwner",
                    "AcquisitionState",
                    "Session",
                    "Vehicle",
                    "SensorState",
                )
            )
            and any(
                token in name
                for token in ("8snapshot", "tracked_snapshot", "snapshot_with_identity")
            )
        )
    }
    require(all(address in sizes for address in matches), "missing publication frame metadata")
    return sum(sizes[address] for address in matches)


def constructor_frames(functions: FunctionTable, sizes: FrameSizes) -> int:
    # Constructors may inline. Every emitted owner/storage/policy frame must be
    # counted, including the extra owner boundary; aliases count once by address.
    matches = {
        address & ~1
        for name, (address, _, _) in functions.items()
        if "configured_vehicle" in name
        or "configured_model" in name
        or ("OriginIssuer" in name and ("5issue" in name or "_5issue" in name))
        or (
            all(token in name for token in ("dashboard_config", "7catalog"))
            and any(token in name for token in ("14resolve_source", "10definition"))
        )
        or ("PreparedSession" in name and "8assemble" in name)
        or ("Vehicle" in name and any(token in name for token in ("8assemble", "13prepare_inner")))
        or (
            any(
                token in name
                for token in (
                    "AcquisitionModel",
                    "AcquisitionOwner",
                    "AcquisitionState",
                    "Session",
                    "Vehicle",
                    "RuleEngine",
                    "RuleEngineState",
                )
            )
            and any(
                token in name
                for token in (
                    "new_inner",
                    "with_policy",
                    "assemble_variant",
                    "session_base",
                    "construction_base",
                    "initialize_for_session",
                    "initialize_bound_policy",
                    "initialize_measurements",
                    "4base",
                    "with_configuration",
                    "configured",
                    "legacy",
                    "3new",
                )
            )
        )
    }
    require(all(address in sizes for address in matches), "missing constructor frame metadata")
    return sum(sizes[address] for address in matches)


def check(elf: InspectableImage, headroom: int, source_context: object = None) -> FrameAdmission:
    if source_context is not None:
        inspect_source_context(source_context, elf)
        if type(source_context) is not SourceContext:
            raise AssertionError("missing source context for dashboard backend")
    if _current_validator(elf.functions):
        _check_configuration_text(elf)
        _check_benchmark_reports(elf)
    require(".stack_sizes" in elf.named, "build with -Z emit-stack-sizes")
    section = elf.named[".stack_sizes"]
    require(section[1] == 1 and not section[2] & 2, "stack metadata must not be allocated")
    for kind, offset, _, _, size, _, _, _ in elf.segments:
        if kind == 1 and size:
            require(
                section[4] + section[5] <= offset or offset + size <= section[4],
                "stack metadata overlaps a LOAD segment",
            )
    sizes = frames(elf.section_bytes(".stack_sizes"))
    if _current_validator(elf.functions):
        _check_snapshot_tail(elf, sizes)

    def selected(predicate: Callable[[str], bool], required: bool = False) -> int:
        matches = {elf.functions[name][0] & ~1 for name in elf.functions if predicate(name)}
        if required:
            require(len(matches) == 1, "missing or ambiguous stack path: " + str(matches))
        values = []
        for address in matches:
            require(address in sizes, "missing frame metadata for " + hex(address))
            values.append(sizes[address])
        return sum(values)

    def task(name: str) -> int:
        return task_frames(elf.functions, sizes, name)

    boot_poll = task("embassy_main_task")
    dashboard = task("dashboard_task_task")
    acquisition = task("acquisition_task_task")
    split = _split_dashboard(elf.functions)
    if _current_validator(elf.functions) and type(source_context) is SourceContext:
        require(
            split == (b"pub mod runtime;" in source_context.documents()["main.rs"]),
            "dashboard ownership disagrees with source",
        )
    if split:
        require(_current_validator(elf.functions), "missing split dashboard validator")
        # Drawing and completion are siblings. Charge both above the existing
        # allowance. The startup and launch closures are resident on core1.
        rendering, launch = _owner_frames(
            elf.functions, sizes, _configuration_backend(elf.functions)
        )
        dashboard += rendering
        acquisition += launch
    initializer = selected(lambda n: "view_config" in n and "initialize" in n, True)
    configuration = configuration_frames(elf.functions, sizes, context=source_context, image=elf)
    constructor = constructor_frames(elf.functions, sizes)
    snapshots = publication_frames(elf.functions, sizes)
    # 1024 includes resident executor/entry frames, ordinary constructors'
    # memcpy/memclr, boot validation/contrast and snapshot memory helpers.
    # Vehicle step/reset/telemetry paths have an independently reviewed 8KiB
    # child allowance. Runtime and construction are different poll branches.
    boot_bound = boot_poll + initializer + configuration + 1024
    constructor_bound = acquisition + constructor + 1024
    runtime_bound = acquisition + max(snapshots + 1024, 8192)
    dashboard_bound = dashboard + 16384  # drawing/formatting, flush, startup children
    radio_bound = radio_frames(elf.functions, sizes)
    budgets(boot_bound, constructor_bound, runtime_bound, dashboard_bound, headroom, radio_bound)
    print(
        f"Frame admission: boot {boot_bound} B, core1 construct {constructor_bound} B, "
        f"core1 runtime {runtime_bound} B, dashboard {dashboard_bound} B, radio {radio_bound} B; "
        "excludes unqualified hardware high-water use"
    )
    return FrameAdmission(
        boot_bound, constructor_bound, runtime_bound, dashboard_bound, radio_bound
    )
