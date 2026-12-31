"""Frame metadata and cumulative-budget regressions, including rejected fixes."""

import json
from pathlib import Path
import struct
import unittest
from typing import TypeAlias
from unittest.mock import patch
from config_build_source import SOURCE_PATHS, SourceContext, make_source_context
from elf_image import Symbol
from image_test_support import ImageFixture
from script_values import array_items, integer_value, object_fields, string_value
from check_stack_budget import (
    frames,
    budgets,
    task_frames,
    configuration_frames,
    radio_frames,
    FrameAdmission,
    REVIEWED_STARTUP_FRAMES,
)


# The practical Rust checker independently exercises these same immutable captures.
STACK_FIXTURES = Path(__file__).resolve().parents[1] / "scripts" / "fixtures"

StackFixture: TypeAlias = tuple[dict[str, tuple[int, int, int]], dict[int, int]]


def load_fixture(path: Path) -> StackFixture:
    record = object_fields(json.loads(path.read_text()), "stack fixture object")
    functions: dict[str, tuple[int, int, int]] = {}
    sizes: dict[int, int] = {}
    for member in array_items(record["functions"], "stack fixture functions"):
        row = object_fields(member, "stack fixture row")
        name = string_value(row["name"], "stack fixture name")
        address = integer_value(row["address"], "stack fixture address")
        frame = integer_value(row["frame"], "stack fixture frame")
        functions[name] = (address | 1, 4, 0)
        sizes[address] = frame
    return functions, sizes


# Literal .stack_sizes/symbol evidence from slot2-demo280-probe2.
SLOT_CAPTURE = """
10034e74 36 _RNvNtNtCs6m2Zc6X1WBq_4core3str8converts9from_utf8
100416c4 768 _RNvMNtNtCsfF7AG8So2wt_16dashboard_config8validate4slotNtB2_10ConfigSlot12load_at_boot
1003add0 200 _RNvNtCsfF7AG8So2wt_16dashboard_config8validate12validate_ref
1003d090 24 _RNvMs0_NtCsfF7AG8So2wt_16dashboard_config5modelNtB5_9Placement8occupied
1003d12c 132 _RNvMs7_NtCsfF7AG8So2wt_16dashboard_config10appearanceNtB5_12WidgetColors12invalid_role
1003d3d8 8 _RNvMs0_NtCsfF7AG8So2wt_16dashboard_config10appearanceNtB5_5Gauge5valid
1003d454 24 _RNvMs8_NtCsfF7AG8So2wt_16dashboard_config10appearanceNtB5_5Color9contrasts
1003d7d4 56 _RNvNtCsfF7AG8So2wt_16dashboard_config7catalog10definition
1003db4c 8 _RNvXs1I_NtCsfF7AG8So2wt_16dashboard_config5modelNtB6_6AccessNtNtCs6m2Zc6X1WBq_4core3cmp9PartialEq2eq
1003d504 16 _RNvNtCsfF7AG8So2wt_16dashboard_config4fuel13stoichiometry
1003dbc0 40 _RINvYINtNtNtCshsQS6kZK4q9_8postcard2de12deserializer9SeqAccessNtNtB8_7flavors5SliceENtNtCscTQNy2XXAKm_10serde_core2de9SeqAccess12next_elementNtNtCsfF7AG8So2wt_16dashboard_config5model4ViewEB2j_
1003dce0 296 _RINvYINtNtNtCshsQS6kZK4q9_8postcard2de12deserializer9SeqAccessNtNtB8_7flavors5SliceENtNtCscTQNy2XXAKm_10serde_core2de9SeqAccess12next_elementNtNtCsfF7AG8So2wt_16dashboard_config5model6WidgetEB2j_
10040d88 16 _RINvYINtNtNtCshsQS6kZK4q9_8postcard2de12deserializer9SeqAccessNtNtB8_7flavors5SliceENtNtCscTQNy2XXAKm_10serde_core2de9SeqAccess12next_elementNtNtCsfF7AG8So2wt_16dashboard_config5model10GraphRangeEB2j_
10040e88 144 _RINvYINtNtNtCshsQS6kZK4q9_8postcard2de12deserializer9SeqAccessNtNtB8_7flavors5SliceENtNtCscTQNy2XXAKm_10serde_core2de9SeqAccess12next_elementNtNtCsfF7AG8So2wt_16dashboard_config5model15WarningSettingsEB2j_
100410e8 16 _RINvYINtNtNtCshsQS6kZK4q9_8postcard2de12deserializer9SeqAccessNtNtB8_7flavors5SliceENtNtCscTQNy2XXAKm_10serde_core2de9SeqAccess12next_elementNtNtCsfF7AG8So2wt_16dashboard_config10appearance5GaugeEB2j_
100411f8 88 _RINvYINtNtNtCshsQS6kZK4q9_8postcard2de12deserializer9SeqAccessNtNtB8_7flavors5SliceENtNtCscTQNy2XXAKm_10serde_core2de9SeqAccess12next_elementNtNtCsfF7AG8So2wt_16dashboard_config10appearance12WidgetColorsEB2j_
1003e1d8 424 _RINvYINtNtNtCshsQS6kZK4q9_8postcard2de12deserializer9SeqAccessNtNtB8_7flavors5SliceENtNtCscTQNy2XXAKm_10serde_core2de9SeqAccess12next_elementANtNtCsfF7AG8So2wt_16dashboard_config5model13ChannelSourcej8_EB2k_
100406b8 72 _RINvYINtNtNtCshsQS6kZK4q9_8postcard2de12deserializer9SeqAccessNtNtB8_7flavors5SliceENtNtCscTQNy2XXAKm_10serde_core2de9SeqAccess12next_elementNtNtCsfF7AG8So2wt_16dashboard_config5model13ChannelSourceEB2j_
1003e458 24 _RINvYINtNtNtCshsQS6kZK4q9_8postcard2de12deserializer9SeqAccessNtNtB8_7flavors5SliceENtNtCscTQNy2XXAKm_10serde_core2de9SeqAccess12next_elementNtNtCsfF7AG8So2wt_16dashboard_config10appearance13WarningColorsEB2j_
1003e52c 56 _RINvNtCsfF7AG8So2wt_16dashboard_config5codec17compare_canonicalNtNtB4_5model6ConfigEB4_
1003e820 56 _RINvXs5_NtNtCshsQS6kZK4q9_8postcard3ser10serializerQINtB6_10SerializerNtNtCsfF7AG8So2wt_16dashboard_config5codec7CompareENtNtCscTQNy2XXAKm_10serde_core3ser15SerializeStruct15serialize_fieldINtNtCs7NMQQ0HDubs_8heapless3vec8VecInnerNtNtB1a_5model6WidgetjINtNtB34_7storage15VecStorageInnerAINtNtNtCs6m2Zc6X1WBq_4core3mem12maybe_uninit11MaybeUninitB3G_Ej40_EEEB1a_
1003f378 40 _RINvXs5_NtNtCshsQS6kZK4q9_8postcard3ser10serializerQINtB6_10SerializerNtNtCsfF7AG8So2wt_16dashboard_config5codec7CompareENtNtCscTQNy2XXAKm_10serde_core3ser15SerializeStruct15serialize_fieldANtNtB1a_5model13ChannelSourcej8_EB1a_
1003fa4c 32 _RINvXs5_NtNtCshsQS6kZK4q9_8postcard3ser10serializerQINtB6_10SerializerNtNtCsfF7AG8So2wt_16dashboard_config5codec7CompareENtNtCscTQNy2XXAKm_10serde_core3ser15SerializeStruct15serialize_fieldNtNtB1a_5model19WarningPresentationEB1a_
1003fb24 32 _RINvXs5_NtNtCshsQS6kZK4q9_8postcard3ser10serializerQINtB6_10SerializerNtNtCsfF7AG8So2wt_16dashboard_config5codec7CompareENtNtCscTQNy2XXAKm_10serde_core3ser15SerializeStruct15serialize_fieldNtNtB1a_5model4FuelEB1a_
1003fcb4 40 _RINvXs5_NtNtCshsQS6kZK4q9_8postcard3ser10serializerQINtB6_10SerializerNtNtCsfF7AG8So2wt_16dashboard_config5codec7CompareENtNtCscTQNy2XXAKm_10serde_core3ser15SerializeStruct15serialize_fieldNtNtB1a_10appearance13WarningColorsEB1a_
1003fdac 40 _RINvXs5_NtNtCshsQS6kZK4q9_8postcard3ser10serializerQINtB6_10SerializerNtNtCsfF7AG8So2wt_16dashboard_config5codec7CompareENtNtCscTQNy2XXAKm_10serde_core3ser15SerializeStruct15serialize_fieldNtNtB1a_8controls10ControlMapEB1a_
10040388 32 _RINvXs5_NtNtCshsQS6kZK4q9_8postcard3ser10serializerQINtB6_10SerializerNtNtCsfF7AG8So2wt_16dashboard_config5codec7CompareENtNtCscTQNy2XXAKm_10serde_core3ser15SerializeStruct15serialize_fieldNtNtB1a_10appearance5ColorEB1a_
10040354 12 _RINvXs5_NtNtCshsQS6kZK4q9_8postcard3ser10serializerQINtB6_10SerializerNtNtCsfF7AG8So2wt_16dashboard_config5codec7CompareENtNtCscTQNy2XXAKm_10serde_core3ser15SerializeStruct15serialize_fieldfEB1a_
100401b0 8 _RINvXs5_NtNtCshsQS6kZK4q9_8postcard3ser10serializerQINtB6_10SerializerNtNtCsfF7AG8So2wt_16dashboard_config5codec7CompareENtNtCscTQNy2XXAKm_10serde_core3ser15SerializeStruct15serialize_fieldNtNtB1a_8controls13ControlActionEB1a_
10040418 64 _RINvYINtNtNtCshsQS6kZK4q9_8postcard2de12deserializer9SeqAccessNtNtB8_7flavors5SliceENtNtCscTQNy2XXAKm_10serde_core2de9SeqAccess12next_elementNtNtCsfF7AG8So2wt_16dashboard_config8controls14ScreenBindingsEB2j_
100405fc 16 _RINvYINtNtNtCshsQS6kZK4q9_8postcard2de12deserializer9SeqAccessNtNtB8_7flavors5SliceENtNtCscTQNy2XXAKm_10serde_core2de9SeqAccess12next_elementNtNtCsfF7AG8So2wt_16dashboard_config8controls13ControlActionEB2j_
1004153c 16 _RINvYINtNtNtCshsQS6kZK4q9_8postcard2de12deserializer9SeqAccessNtNtB8_7flavors5SliceENtNtCscTQNy2XXAKm_10serde_core2de9SeqAccess12next_elementNtNtCsfF7AG8So2wt_16dashboard_config10appearance5ColorEB2j_
100415bc 48 _RINvYINtNtNtCshsQS6kZK4q9_8postcard2de12deserializer9SeqAccessNtNtB8_7flavors5SliceENtNtCscTQNy2XXAKm_10serde_core2de9SeqAccess12next_elementINtNtCs7NMQQ0HDubs_8heapless6string11StringInnerjINtNtNtB2k_3vec7storage15VecStorageInnerAINtNtNtCs6m2Zc6X1WBq_4core3mem12maybe_uninit11MaybeUninithEj14_EEECsfF7AG8So2wt_16dashboard_config
10042288 28 _RINvNtCsfF7AG8So2wt_16dashboard_config15decode_in_place4nextNtNtB4_5model19WarningPresentationINtNtNtCshsQS6kZK4q9_8postcard2de12deserializer9SeqAccessNtNtB1z_7flavors5SliceEEB4_
1004249c 36 _RINvNtCsfF7AG8So2wt_16dashboard_config15decode_in_place4nextNtNtB4_5model4FuelINtNtNtCshsQS6kZK4q9_8postcard2de12deserializer9SeqAccessNtNtB1j_7flavors5SliceEEB4_
10042830 24 _RINvNtCsfF7AG8So2wt_16dashboard_config15decode_in_place4nextNtNtB4_10appearance13WarningColorsINtNtNtCshsQS6kZK4q9_8postcard2de12deserializer9SeqAccessNtNtB1z_7flavors5SliceEEB4_
10042918 120 _RINvNtCsfF7AG8So2wt_16dashboard_config15decode_in_place4nextNtNtB4_8controls10ControlMapINtNtNtCshsQS6kZK4q9_8postcard2de12deserializer9SeqAccessNtNtB1t_7flavors5SliceEEB4_
"""


class StackBudget(unittest.TestCase):
    def december_fixture(self) -> StackFixture:
        """Read the recorded BLE build independently of the gate's reviewed names."""
        functions, sizes = load_fixture(STACK_FIXTURES / "config-stack-december.json")
        # Backend marker is independent of the selected config frame evidence.
        functions["5pico25tasks3ble17___radio_task_task"] = (0x10000003, 2, 1)
        # Literal vtable targets in both Windows and Linux reference links.
        for index, (name, length, size) in enumerate(
            (
                ("_RNvXs1g_NtCs_4core3fmtRjNtB6_5Debug3fmtCs_5pico2", 332, 40),
                ("_RNvXsZ_NtNtCs_4core3fmt3numjNtB7_5Debug3fmt", 328, 40),
                ("_RNvXsR_NtCs_4core6optionINtB5_6OptionhENtNtB7_3fmt5Debug3fmtCs_5pico2", 82, 24),
                ("_RNvXsR_NtCs_4core6optionINtB5_6OptiontENtNtB7_3fmt5Debug3fmtCs_5pico2", 82, 24),
            )
        ):
            address = 0x20000000 + 512 * index
            functions[name] = (address | 1, length, 1)
            sizes[address] = size
        self.add_primitive_formatters(functions, sizes, "pcpp")
        return functions, sizes

    @staticmethod
    def add_primitive_formatters(
        functions: dict[str, tuple[int, int, int]], sizes: dict[int, int], owners: str
    ) -> list[str]:
        """Populate the b/h/t/u copies retained by LLVM and return their exact names."""
        names: list[str] = []
        for i, (tag, owner, length, frame) in enumerate(
            zip("bhtu", owners, (38, 288, 272, 16), (0, 32, 32, 0), strict=True)
        ):
            crate = {
                "p": "5pico2",
                "c": "14dashboard_core",
                "d": "16dashboard_config",
                "r": "12trouble_host",
            }[owner]
            name = f"_RNvXs1g_NtCsLocal_4core3fmtR{tag}NtB6_5Debug3fmtCsTarget_{crate}"
            address = 0x30000000 + 512 * i
            functions[name] = (address | 1, length, 1)
            sizes[address] = frame
            names.append(name)
        return names

    def test_december_config_all_frames_count_and_reject_missing_evidence(self) -> None:
        """The inlined validation and encoding paths have no uncounted sibling allowance."""
        functions, sizes = self.december_fixture()
        self.assertEqual(len(functions), 87)
        self.assertEqual(configuration_frames(functions, sizes), 5048)
        for name, (entry, length, section) in functions.items():
            if "___radio_task_task" in name:
                continue
            address = entry & ~1
            with self.subTest(name=name):
                missing = dict(sizes)
                del missing[address]
                with self.assertRaises(AssertionError):
                    configuration_frames(functions, missing)
                partial = dict(functions)
                del partial[name]
                with self.assertRaises(AssertionError):
                    configuration_frames(partial, sizes)
                changed = dict(sizes)
                changed[address] = -1
                with self.assertRaises(AssertionError):
                    configuration_frames(functions, changed)
                changed[address] = sizes[address] + 8
                if "5Debug3fmt" in name or "13startup_asset" in name or "13assert_failed" in name:
                    if "CsTarget_" in name or 0x20000000 <= address < 0x20001000:
                        ceiling = sizes[address]
                    else:
                        ceiling = 112 if "5Debug3fmt" in name else 8 if "6u16_at" in name else 32
                    changed[address] = ceiling
                    self.assertEqual(
                        configuration_frames(functions, changed), 5048 + ceiling - sizes[address]
                    )
                    changed[address] = ceiling + 1
                    with self.assertRaises(AssertionError):
                        configuration_frames(functions, changed)
                else:
                    self.assertEqual(configuration_frames(functions, changed), 5056)
                duplicate = dict(functions)
                duplicate[name + ".42"] = (0x31000001, length, section)
                with self.assertRaises(AssertionError):
                    configuration_frames(duplicate, sizes | {0x31000000: 0})

    def test_december_config_requires_exact_linked_backend_formatters(self) -> None:
        """Losing any Longan/ordinary formatter must never select the smaller BLE set."""
        functions, sizes = self.december_fixture()
        radio = "5pico25tasks3ble17___radio_task_task"
        longan = "5pico27drivers6longan12HardwarePort"
        del functions[radio]
        functions = {n: row for n, row in functions.items() if "CsTarget_" not in n}
        for backend, owners in (
            (radio, "pcpp"),
            (radio, "dddd"),
            (radio, "dcdd"),
            (radio, "drdd"),
            (longan, "pppd"),
            (longan, "pppc"),
            (longan, "pcpc"),
            (longan, "pcpd"),
            (longan, "dcdc"),
            (longan, "dcdd"),
            (longan, "dddd"),
            ("", "pppd"),
            ("", "pcpd"),
            ("", "dcdd"),
            ("", "dddd"),
        ):
            profile = dict(functions)
            if backend:
                profile[backend] = (0x10000003, 2, 1)
            metadata = dict(sizes)
            added = self.add_primitive_formatters(profile, metadata, owners)
            self.assertEqual(configuration_frames(profile, metadata), 5048)
            for tag in added:
                with self.subTest(backend=backend, lost=tag), self.assertRaises(AssertionError):
                    configuration_frames({k: v for k, v in profile.items() if k != tag}, metadata)
                address, length, section = profile[tag]
                with self.assertRaisesRegex(AssertionError, "primitive formatter changed"):
                    configuration_frames(
                        profile, metadata | {address & ~1: metadata[address & ~1] + 4}
                    )
                with self.assertRaises(AssertionError):
                    configuration_frames(profile | {tag: (address, length + 2, section)}, metadata)
                with self.assertRaises(AssertionError):
                    configuration_frames(
                        profile | {tag + ".1": (0x31000001, length, section)},
                        metadata | {0x31000000: 0},
                    )
            with self.assertRaises(AssertionError):
                configuration_frames({k: v for k, v in profile.items() if k not in added}, metadata)
            if backend:
                profile[longan] = (0x10000005, 2, 1)
                profile[radio] = (0x10000003, 2, 1)
                with self.assertRaises(AssertionError):
                    configuration_frames(profile, metadata)

    def test_linux_emission_does_not_transfer_between_backends(self) -> None:
        """A Longan pcpd observation cannot admit the four ordinary BLE drdd bodies or vice versa."""
        functions, sizes = self.december_fixture()
        radio = "5pico25tasks3ble17___radio_task_task"
        longan = "5pico27drivers6longan12HardwarePort"
        marker = "_RNvNtNtCsTest_5pico29profiling12target_bench5batch"
        shared = {n: row for n, row in functions.items() if "CsTarget_" not in n and n != radio}
        for owners, transport, benchmark in (
            ("pcpd", radio, False),
            ("dcdd", radio, True),
            ("dcpd", longan, False),
            ("drdd", longan, False),
            ("drdd", radio, True),
            ("drdd", "", False),
        ):
            profile = shared.copy()
            if transport:
                profile[transport] = (0x10000003, 2, 1)
            if benchmark:
                profile[marker] = (0x10000009, 220, 1)
            self.add_primitive_formatters(profile, sizes, owners)
            with (
                self.subTest(owners=owners, transport=transport, benchmark=benchmark),
                self.assertRaisesRegex(AssertionError, "primitive formatters"),
            ):
                configuration_frames(profile, sizes)

    def test_ble_bench_debug_symbols_do_not_qualify_an_ordinary_ble_image(self) -> None:
        """A bench-only emitter requires the linked batch and all four real bodies."""
        functions, sizes = self.december_fixture()
        for owners in ("pcpp", "prpp", "pppp"):
            profile = {n: row for n, row in functions.items() if "CsTarget_" not in n}
            tags = self.add_primitive_formatters(profile, sizes, owners)
            if owners != "pcpp":
                with self.assertRaisesRegex(AssertionError, "unreviewed or missing ble-obd"):
                    configuration_frames(profile, sizes)
            profile["_RNvNtNtCsTest_5pico29profiling12target_bench5batch"] = (0x10000009, 4, 1)
            self.assertEqual(configuration_frames(profile, sizes), 5048)
            for tag in tags:
                with self.subTest(owners=owners, tag=tag), self.assertRaises(AssertionError):
                    configuration_frames({n: row for n, row in profile.items() if n != tag}, sizes)
                address, length, section = profile[tag]
                with self.assertRaisesRegex(AssertionError, "primitive formatter changed"):
                    configuration_frames(profile | {tag: (address, length + 2, section)}, sizes)
                with self.assertRaisesRegex(AssertionError, "primitive formatter changed"):
                    configuration_frames(profile, sizes | {address & ~1: sizes[address & ~1] + 4})

    def test_captured_formatter_owners_require_independent_benchmark_evidence(self) -> None:
        """Ordinary BLE and target-bench both emit pppp. Neither can stand in for the other."""
        functions, sizes = self.december_fixture()
        profile = {n: row for n, row in functions.items() if "CsTarget_" not in n}
        names = self.add_primitive_formatters(profile, sizes, "pppp")
        marker = "_RNvNtNtCsTest_5pico29profiling12target_bench5batch"
        batch = (0x10000009, 220, 1)
        bench = profile | {marker: batch}
        metadata = sizes | {0x10000008: 48}

        def captured(features: list[str], benchmark: object) -> SourceContext:
            return make_source_context(
                b"elf",
                "feature-test",
                json.dumps({"features": features, "benchmark": benchmark}).encode(),
                dict.fromkeys(SOURCE_PATHS, b"source"),
            )

        from image_test_support import ImageFixture

        ordinary = captured(["ble-obd"], False)
        measured = captured(["ble-obd", "target-bench"], True)
        # A reviewed formatter placement still needs real radio symbols when
        # an image is supplied. Exercise both ordinary and benchmark pppp.
        for table, options in ((profile, ordinary), (bench, measured)):
            image = ImageFixture(functions=table)
            with self.assertRaisesRegex(AssertionError, "defmt report section"):
                configuration_frames(table, metadata, context=options, image=image)
            with self.assertRaisesRegex(AssertionError, "missing recipe"):
                configuration_frames(table, metadata, image=image)
        self.assertEqual(configuration_frames(profile, sizes, context=ordinary), 5048)
        self.assertEqual(configuration_frames(bench, metadata, context=measured), 5048)
        for tag in names:
            address, length, section = profile[tag]
            with (
                self.subTest(tag=tag),
                self.assertRaisesRegex(AssertionError, "primitive formatter"),
            ):
                configuration_frames(
                    profile | {tag: (address, length + 2, section)}, sizes, context=ordinary
                )
            with (
                self.subTest(tag=tag),
                self.assertRaisesRegex(AssertionError, "primitive formatter"),
            ):
                configuration_frames(
                    profile, sizes | {address & ~1: sizes[address & ~1] + 4}, context=ordinary
                )
        for wrong in (True, 0, "false", None):
            with self.subTest(wrong=wrong), self.assertRaisesRegex(AssertionError, "benchmark"):
                configuration_frames(profile, sizes, context=captured(["ble-obd"], wrong))
        for mismatch in (captured([], False), captured(["longan-rx12"], False)):
            with self.assertRaisesRegex(AssertionError, "dashboard backend"):
                configuration_frames(profile, sizes, context=mismatch)
        with self.assertRaisesRegex(AssertionError, "benchmark"):
            configuration_frames(bench, metadata, context=ordinary)
        with self.assertRaisesRegex(AssertionError, "benchmark"):
            configuration_frames(profile, sizes, context=measured)
        with self.assertRaisesRegex(AssertionError, "benchmark"):
            configuration_frames(bench, sizes, context=measured)
        with self.assertRaisesRegex(AssertionError, "benchmark"):
            configuration_frames(bench, metadata | {0x10000008: 52}, context=measured)
        for invalid in (
            profile | {marker + ".42": batch},
            bench | {marker.replace("CsTest_", "CsOther_"): (0x10002001, 220, 1)},
            bench | {marker: (0x10000008, 220, 1)},
            bench | {marker: (0x10000009, 0, 1)},
            bench | {marker: (0x10000009, 222, 1)},
            bench | {marker: profile[names[0]]},
        ):
            with self.assertRaisesRegex(AssertionError, "benchmark"):
                configuration_frames(invalid, metadata, context=measured)
        for owners in ("prpp", "pppc"):
            other = {n: row for n, row in profile.items() if n not in names}
            self.add_primitive_formatters(other, sizes, owners)
            with self.assertRaisesRegex(AssertionError, "unreviewed or missing ble-obd"):
                configuration_frames(other, sizes, context=ordinary)

    def test_ordinary_profiles_reject_lost_transport_and_benchmark_markers(self) -> None:
        """A missing marker must not reclassify a build with contradictory code still linked."""
        functions, sizes = self.december_fixture()
        local = {
            name: row
            for name, row in functions.items()
            if "CsTarget_" not in name and "___radio_task_task" not in name
        }
        self.add_primitive_formatters(local, sizes, "pppd")
        for table, token in (
            (functions, "10microbench8workloadNtB5_7Fixture3run"),
            (local, "11diagnostics7serviceINtB5_7Vehicle"),
            (local, "12trouble_host4host"),
        ):
            self.assertEqual(configuration_frames(table, sizes), 5048)
            broken = table | {token: (0x10002001, 2, 1)}
            with self.subTest(token=token), self.assertRaisesRegex(AssertionError, "contradicts"):
                configuration_frames(broken, sizes)

    def test_paired_dashboard_formatters(self) -> None:
        """Reviewed Linux links require a non-benchmark recipe and matching emitters."""
        functions, base_sizes = self.december_fixture()
        radio = "5pico25tasks3ble17___radio_task_task"
        path = STACK_FIXTURES / "dashboard-transport-december.json"
        records = object_fields(json.loads(path.read_text()), "captured dashboard markers")
        publisher = "_RNvNtNtCsPanel_5pico25tasks11acquisition16publish_snapshot"
        owner = next(name for name in functions if "AcquisitionOwner" in name)
        base = {
            name: value
            for name, value in functions.items()
            if "CsTarget_" not in name and name not in {owner, radio}
        }
        base[owner.removesuffix("B7_") + "CsPanel_5pico2"] = functions[owner]
        base[publisher] = (0x10001001, 130, 1)
        core_id = "CsaeW3OrKzK5s_"
        for key, (address, _, index) in base.items():
            if key.endswith("12validate_ref"):
                base[key] = (address, 10770, index)
            if key.endswith("9from_utf8"):
                base[key] = (address, 550, index)

        def captured(features: list[str], flag: bool | None) -> SourceContext:
            data: dict[str, object] = {"features": features}
            if flag is not None:
                data["benchmark"] = flag
            return make_source_context(
                b"elf",
                "arm-replay",
                json.dumps(data).encode(),
                dict.fromkeys(SOURCE_PATHS, b"source"),
            )

        for backend, placement in (
            ("local", "pppc"),
            ("local", "dddc"),
            ("longan-rx12", "dddc"),
            ("ble-obd", "prpp"),
            ("ble-obd", "prpc"),
            ("ble-obd", "drdc"),
        ):
            with self.subTest(backend=backend, placement=placement):
                profile = base.copy()
                sizes = base_sizes | {0x10001000: 4192}
                features = [] if backend == "local" else [backend]
                markers = []
                for item in array_items(records.get(backend, []), "transport markers"):
                    marker = object_fields(item, "marker")
                    # Rebind the real radio/Longan symbols to the shared test publisher.
                    raw = string_value(marker["name"], "symbol")
                    symbol = (
                        raw.replace("CsaRxgEuyvCGq_", "CsPanel_")
                        .replace("CskhykiUVVCp3_", "CsPanel_")
                        .replace("Cs3AUszCLE1ng_", "Cs3eCHQHIWV2h_")
                        .replace("Cs6DlSSsE0Kov_", "CsRadio_")
                    )
                    markers.append(symbol)
                    address = integer_value(marker["address"], "address")
                    profile[symbol] = (address | 1, integer_value(marker["length"], "length"), 1)
                    sizes[address] = integer_value(marker["frame"], "frame")
                names = []
                for item, letter in zip(
                    self.add_primitive_formatters(profile, sizes, placement), placement, strict=True
                ):
                    emitter = {"p": "Panel", "d": "l80SaAkDhWF", "c": "3eCHQHIWV2h", "r": "Radio"}[
                        letter
                    ]
                    name = item.replace("CsTarget_", f"Cs{emitter}_").replace("CsLocal_", core_id)
                    profile[name] = profile.pop(item)
                    names.append(name)
                paired = captured(features, False)
                self.assertEqual(configuration_frames(profile, sizes, context=paired), 5048)
                with self.assertRaisesRegex(AssertionError, "primitive formatters"):
                    configuration_frames(profile, sizes)
                if placement in ("prpp", "prpc", "drdc"):
                    batch = "_RNvNtNtCsPanel_5pico29profiling12target_bench5batch"
                    run = "_RNvMs0_NtNtCs3eCHQHIWV2h_14dashboard_core10microbench8workloadNtB5_7Fixture3run"
                    bench = profile | {batch: (0x10010001, 220, 1), run: (0x10011001, 3736, 1)}
                    frames = sizes | {0x10010000: 48, 0x10011000: 656}
                    bench_context = captured(["ble-obd", "target-bench"], True)
                    self.assertEqual(
                        configuration_frames(bench, frames, context=bench_context), 5048
                    )
                    for evidence in (captured(["ble-obd", "target-bench"], None), paired):
                        with self.assertRaises(AssertionError):
                            configuration_frames(bench, frames, context=evidence)
                    if placement != "prpp":
                        with self.assertRaises(AssertionError):
                            configuration_frames(bench, frames)
                    else:
                        # Current Windows prpp grew by 40 bytes of instructions
                        # but still has the same 656-byte stack frame.
                        migrated = {
                            n.replace("11acquisitionINtB5_", "12measurementsINtB5_"): row
                            for n, row in bench.items()
                        }
                        current = migrated | {run: (0x10011001, 3776, 1)}
                        self.assertEqual(
                            configuration_frames(current, frames, context=bench_context), 5048
                        )
                        for altered in (migrated, bench | {run: (0x10011001, 3776, 1)}):
                            with self.assertRaisesRegex(AssertionError, "formatter boundary"):
                                configuration_frames(altered, frames, context=bench_context)
                        with self.assertRaisesRegex(AssertionError, "formatter boundary"):
                            configuration_frames(
                                current, frames | {0x10011000: 664}, context=bench_context
                            )
                    for symbol in (batch, run):
                        lost = {key: value for key, value in bench.items() if key != symbol}
                        changed = symbol.replace("Cs", "CsOther")
                        entry, width, section = bench[symbol]
                        for altered in (
                            lost,
                            lost | {changed: bench[symbol]},
                            bench | {symbol: (entry, width + 2, section)},
                        ):
                            with self.assertRaises(AssertionError):
                                configuration_frames(altered, frames, context=bench_context)
                        with self.assertRaises(AssertionError):
                            configuration_frames(
                                bench, frames | {entry & ~1: 0}, context=bench_context
                            )
                if backend == "ble-obd":
                    if placement == "prpp":
                        # LLVM can retain the u8 adapter in pico2 instead.
                        # The measurements-era owner still requires both radio
                        # bodies at exactly the widths selected by the log table.
                        ordinary = {
                            (
                                name.replace("11acquisitionINtB5_", "12measurementsINtB5_").replace(
                                    "CsRadio_12trouble_host", "CsPanel_5pico2"
                                )
                                if name in names or "AcquisitionOwner" in name
                                else name
                            ): row
                            for name, row in profile.items()
                        }
                        self.check_radio_layouts(ordinary, sizes, paired)
                    self.check_radio_layouts(profile, sizes, paired)
                    if placement in ("prpp", "prpc", "drdc"):
                        self.check_radio_layouts(bench, frames, bench_context)
                for wrong in (
                    captured(features, None),
                    captured(features, True),
                    captured(["ble-obd"] if backend == "local" else [], False),
                    captured(sorted([*features, "target-bench"]), True),
                ):
                    with self.assertRaises(AssertionError):
                        configuration_frames(profile, sizes, context=wrong)
                contradictions = ["10microbench8workloadNtB5_7Fixture3run"]
                if backend != "longan-rx12":
                    contradictions.append("11diagnostics7serviceINtB5_7Vehicle")
                if backend != "ble-obd":
                    contradictions.append("12trouble_host4host")
                for token in contradictions:
                    with self.subTest(token=token), self.assertRaises(AssertionError):
                        configuration_frames(
                            profile | {token: (0x10002001, 2, 1)}, sizes, context=paired
                        )
                if backend == "ble-obd":
                    for crate in (
                        "6bt_hci",
                        "5cyw43",
                        "12embassy_sync",
                        "10embassy_rp",
                        "9cyw43_pio",
                    ):
                        conflict = profile | {"_RNvCsForeign_" + crate: (0x10003001, 2, 1)}
                        with (
                            self.subTest(crate=crate),
                            self.assertRaisesRegex(AssertionError, "ambiguous radio crate"),
                        ):
                            configuration_frames(conflict, sizes, context=paired)
                for item in [*names, publisher, *markers]:
                    entry, length, section = profile[item]
                    lost = {key: value for key, value in profile.items() if key != item}
                    with self.assertRaises(AssertionError):
                        configuration_frames(lost, sizes, context=paired)
                    prefix, suffix = item.rsplit("Cs", 1)
                    changed = prefix + "CsMismatch_" + suffix.split("_", 1)[1]
                    with self.assertRaises(AssertionError):
                        configuration_frames(lost | {changed: profile[item]}, sizes, context=paired)
                    with self.subTest(size=item), self.assertRaises(AssertionError):
                        configuration_frames(
                            profile | {item: (entry, length + 2, section)}, sizes, context=paired
                        )
                    with self.subTest(frame=item), self.assertRaises(AssertionError):
                        configuration_frames(
                            profile, sizes | {entry & ~1: sizes[entry & ~1] + 8}, context=paired
                        )

    def check_radio_layouts(
        self,
        profile: dict[str, tuple[int, int, int]],
        sizes: dict[int, int],
        recipe: SourceContext,
    ) -> None:
        """Neither poll, RX, nor log evidence can independently change the selected layout."""
        from check_stack_budget import _RadioEvidence
        from image_test_support import ImageFixture

        # Substitute only the log decoder. The owner, frame, profile, workload
        # and recipe checks below run unchanged for every combination.
        debug = ((15812, 3480), (14796, 928))
        filtered = ((15428, 3488), (14452, 880))
        (poll,) = (name for name in profile if "radio_task_task" in name and "4Join" in name)
        (rx,) = (name for name in profile if "8RxRunner" in name and "9run_inner" in name)
        for mask in range(32):
            functions = profile.copy()
            frames_by_address = sizes.copy()
            for field, name, length, frame in ((1, poll, 15812, 3480), (4, rx, 14796, 928)):
                entry, old, section = functions[name]
                if mask & field:
                    functions[name] = (entry, length, section)
                else:
                    self.assertNotEqual(length, old)
                if mask & (field << 1):
                    frames_by_address[entry & ~1] = frame
            image = ImageFixture(functions=functions)
            with (
                self.subTest(layout=mask),
                patch(
                    "check_stack_budget._radio_log_evidence",
                    return_value=_RadioEvidence(debug if mask & 16 else filtered, None),
                ) as labels,
            ):
                if mask in (0, 31):
                    self.assertEqual(
                        configuration_frames(
                            functions, frames_by_address, context=recipe, image=image
                        ),
                        5048,
                    )
                else:
                    with self.assertRaisesRegex(AssertionError, "changed formatter boundary"):
                        configuration_frames(
                            functions, frames_by_address, context=recipe, image=image
                        )
                labels.assert_called_once_with(image, frame_trace=False)

    def test_normalized_frame_trace_and_recipe_must_agree(self) -> None:
        """A normalized stock clock can differ, but trace intent must survive normalization."""
        for enabled in (False, True):
            flags = ["frame-trace"] if enabled else []
            normalized = ["ble-obd", "cpu150-spi62-1v10", *flags]

            def read(features: list[str], requested: object) -> tuple[str, bool, bool]:
                """Decode a synthetic schema-2 BLE benchmark with independent TE sampling."""
                data = dict(
                    schema_version=2,
                    benchmark=True,
                    features=["ble-obd", *flags, "target-bench", "te-trace"],
                    normalized=dict(features=features, requested=dict(frame_trace=requested)),
                )
                return make_source_context(
                    b"elf",
                    "trace",
                    json.dumps(data).encode(),
                    dict.fromkeys(SOURCE_PATHS, b"source"),
                ).dashboard_recipe(require_benchmark_flag=True)

            self.assertEqual(read(normalized, enabled), ("ble-obd", True, enabled))
            for invalid in (None, not enabled, int(enabled)):
                with self.assertRaisesRegex(AssertionError, "frame trace"):
                    read(normalized, invalid)
            for wrong in (
                ["ble-obd"] if enabled else ["ble-obd", "frame-trace"],
                ["frame-trace"] * 2,
            ):
                with self.assertRaisesRegex(AssertionError, "frame trace"):
                    read(wrong, enabled)

    def test_formatter_issuer_and_feature_pairs_are_exact(self) -> None:
        from itertools import product
        from check_stack_budget import _requires_fingerprint, _oid_issuer

        reviewed = {
            ("local", False, False, "dddc"),
            ("local", False, True, "dddc"),
            ("local", False, True, "pppc"),
            ("longan-rx12", False, True, "dddc"),
            ("ble-obd", False, True, "dddc"),
            ("ble-obd", True, True, "dddc"),
            ("ble-obd", False, True, "popp"),
            ("ble-obd", False, True, "pppc"),
            ("ble-obd", True, True, "dodd"),
        }
        actual = {
            (backend, bench, trace, "".join(tags))
            for backend, bench, trace, tags in product(
                ("local", "longan-rx12", "ble-obd", "unknown"),
                (False, True),
                (False, True),
                product("pcdor", repeat=4),
            )
            if _requires_fingerprint((backend, bench, trace), "".join(tags))
        }
        self.assertEqual(actual, reviewed)
        names = {"aCsABC_9const_oid": (0x101, 4, 1), "bCsABC_9const_oid": (0x201, 4, 1)}
        self.assertEqual(_oid_issuer(names), "CsABC_9const_oid")
        with self.assertRaisesRegex(AssertionError, "ambiguous const-oid"):
            _oid_issuer(names | {"otherCsDEF_9const_oid": (0x301, 4, 1)})
        with self.assertRaisesRegex(AssertionError, "missing"):
            _oid_issuer({})

    def test_formatter_branch_targets_cannot_have_overlapping_aliases(self) -> None:
        from check_stack_budget import _check_configuration_text, _TARGETS
        from image_test_support import ImageFixture

        image = ImageFixture(data=bytes(1024))
        text = (0, 1, 6, 0x10000000, 0, 1024, 0, 0, 4, 0)
        image.sections = [text, text]
        image.named = {".text": text}
        image.segments = [(1, 0, 0x10000000, 0x10000000, 1024, 1024, 5, 4)]
        for name in _TARGETS.values():
            image.functions = {name: (0x10000011, 12, 1)}
            _check_configuration_text(image, formatter_targets=True)
            for address in (0x1000000F, 0x10000011, 0x10000013):
                image.functions["other"] = (address, 4, 1)
                with (
                    self.subTest(target=name, entry=address),
                    self.assertRaisesRegex(AssertionError, "overlapping|mapped configuration"),
                ):
                    _check_configuration_text(image, formatter_targets=True)
            image.functions["other"] = (0x1000001D, 4, 1)
            _check_configuration_text(image, formatter_targets=True)

    def test_formatter_diagnostic_normalizes_only_reviewed_relocations(self) -> None:
        """Known M33 instructions and tail destination must match before normalization."""
        from check_stack_budget import _formatter_digest

        raw = bytes.fromhex("084647f6ac31c1f211010222f8f740bb")
        targets = {"pad": 0x10089B44}
        detail = _formatter_digest("u", 0x100914B4, raw, targets)
        self.assertIn("+12->pad@10089b44", detail.detail)
        self.assertEqual(
            "c8e00e742060d6857b193d98656460e57c71a9e52d508a37207403798919c7d2", detail.digest
        )
        self.assertNotIn(raw.hex(), detail.detail)
        moved = bytearray(raw)
        moved[4] ^= 1
        other = _formatter_digest("u", 0x100914B4, bytes(moved), targets)
        self.assertNotEqual(detail, other)
        self.assertEqual(detail.digest, other.digest)
        self.assertNotEqual(detail.references, other.references)
        self.assertEqual(detail.references, (0x10117BAC,))
        self.assertIsNone(_formatter_digest("u", 0x100914B4, raw, {"pad": 0x10089B45}).digest)
        self.assertIsNone(_formatter_digest("u", 0x100914B4, raw, {}).digest)
        self.assertNotEqual(
            detail.digest, _formatter_digest("u", 0x100914B4, b"\x00" + raw[1:], targets).digest
        )
        for offset in (3, 7, 12, 15):
            altered = bytearray(raw)
            altered[offset] ^= 1
            self.assertNotIn(
                "normalized=", _formatter_digest("u", 0x100914B4, bytes(altered), targets).detail
            )
        self.assertNotIn(
            "normalized=", _formatter_digest("u", 0x100914B4, raw, {"pad": 0x10089B46}).detail
        )
        with self.assertRaises(AssertionError):
            _formatter_digest("u", 0x100914B4, raw + b"private", targets)

    def test_formatter_references_are_checked_after_normalization(self) -> None:
        """A changed address can keep the code hash but must still reach the right literal."""
        from check_stack_budget import (
            _verify_hosted_formatters,
            _formatter_digest,
            _FORMAT_HASHES,
            _LITERALS,
            FormatterFingerprint,
        )
        from image_test_support import ImageFixture

        raw = bytes.fromhex("084647f6ac31c1f211010222f8f740bb")
        base = 0x10117BAC
        data = bytearray()
        bodies: dict[str, FormatterFingerprint] = {}
        for tag in "ubht":
            addresses = []
            for literal in _LITERALS[tag]:
                addresses.append(base + len(data))
                data.extend(literal)
            bodies[tag] = FormatterFingerprint("", _FORMAT_HASHES[tag], tuple(addresses))
        bodies["u"] = _formatter_digest("u", 0x100914B4, raw, {"pad": 0x10089B44})
        image = ImageFixture(data=bytes(data))
        section = (0, 1, 0x32, base, 0, len(data), 0, 0, 4, 0)
        image.named = {".rodata": section}
        load = (1, 0, base, base, len(data), len(data), 4, 4)
        image.segments = [load]
        with patch("check_stack_budget._formatter_bodies", return_value=bodies):
            _verify_hosted_formatters(image, {}, {})
            for tag, original in list(bodies.items()):
                for i, address in enumerate(original.references):
                    with self.subTest(tag=tag, ref=i):
                        bad = list(original.references)
                        bad[i] = address + 1
                        bodies[tag] = FormatterFingerprint("", original.digest, tuple(bad))
                        with self.assertRaisesRegex(AssertionError, "changed formatter reference"):
                            _verify_hosted_formatters(image, {}, {})
                bodies[tag] = FormatterFingerprint("", None, original.references)
                with self.assertRaisesRegex(AssertionError, "changed formatter instructions"):
                    _verify_hosted_formatters(image, {}, {})
                bodies[tag] = original
            image.segments = [load, load]
            with self.assertRaisesRegex(AssertionError, "ambiguous formatter constants"):
                _verify_hosted_formatters(image, {}, {})
            image.segments = [(1, 0, base, base + 4, len(data), len(data), 4, 4)]
            with self.assertRaisesRegex(AssertionError, "unmapped formatter constants"):
                _verify_hosted_formatters(image, {}, {})

    def test_formatter_fingerprints_require_public_linux_workflow_and_mapped_text(self) -> None:
        """No local, fork, other workflow or non-text evidence reaches public diagnostics."""
        import os
        from check_stack_budget import _formatter_evidence
        from image_test_support import ImageFixture

        repo = "jpiechowka/pico2-ea888.3-car-dashboard"
        env = {
            "GITHUB_ACTIONS": "true",
            "GITHUB_REPOSITORY": repo,
            "GITHUB_WORKFLOW_REF": repo + "/.github/workflows/ci.yml@refs/heads/master",
            "RUNNER_OS": "Linux",
        }
        image = ImageFixture(data=b"private")
        for key in env:
            with patch.dict(os.environ, env | {key: "other"}):
                self.assertEqual(_formatter_evidence(image, {}), "")
        with patch.dict(os.environ, env):
            with self.assertRaisesRegex(AssertionError, "missing configuration text"):
                _formatter_evidence(image, {})
            text = (0, 1, 6, 0x10000000, 0, 1024, 0, 0, 4, 0)
            image.data = bytes(1024) + b"private"
            image.sections = [text, text]
            image.named = {".text": text}
            image.segments = [(1, 0, 0x10000000, 0x10000000, 1024, 1024, 5, 4)]
            tags = self.add_primitive_formatters(image.functions, {}, "pppp")
            for i, (tag, length) in enumerate(zip(tags, (38, 288, 272, 16), strict=True)):
                image.functions[tag] = (0x10000001 + 300 * i, length, 1)
            evidence = _formatter_evidence(image, dict(zip("bhtu", tags, strict=True)))
            self.assertEqual(evidence.count("sha256="), 4)
            self.assertLess(len(evidence), 1024)
            self.assertNotIn("private", evidence)
            self.assertNotIn("00000000" * 4, evidence)

    def test_owner_runtime_requires_matching_modules_and_all_outlined_children(self) -> None:
        """Replay the split traced demo, including both core1 launch frames."""
        from check_stack_budget import _owner_frames

        runtime = "_RNCNvMs1_NtCsPanel_5pico27runtimeNtB7_7Runtime"
        launch = "CsPanel_5pico27runtime18launch_acquisition0"
        body = (
            "CsPanel_5pico25owner21___dashboard_task_task36___dashboard_task_task_inner_function0"
        )
        poll = "_RNvMs1_NtCsExec_16embassy_executor3rawINtB5_11TaskStorageNCNvNvNt"
        symbols = (
            (runtime + "8complete0B9_", 2940, 656),
            (runtime + "9draw_page0B9_", 25598, 2744),
            ("_RNCNvNt" + launch + "B5_", 30, 24),
            (
                "_RINvNvNtCsRp_10embassy_rp9multicore11spawn_core113core1_startupNCNvNt"
                + launch
                + "EB1e_",
                142,
                40,
            ),
            ("_RNCNvNvNt" + body + "B7_", 88054, 7848),
            (poll + body + "E4pollB18_", 34, 16),
            (
                "_RINvMNtNtCsExec_16embassy_executor3raw4utilINtB3_10UninitCellNCNvNvNt"
                + body
                + "E14write_in_placeNCNvB1a_14dashboard_task0EB1c_",
                38,
                0,
            ),
        )
        functions: dict[str, tuple[int, int, int]] = {}
        sizes: dict[int, int] = {}
        for i, (name, width, frame) in enumerate(symbols):
            address = 0x10000000 + 0x20000 * i
            functions[name] = (address | 1, width, 3)
            sizes[address] = frame
        self.assertEqual(_owner_frames(functions, sizes, "local"), (3400, 64))
        for name, (entry, length, section) in functions.items():
            omitted = functions.copy()
            del omitted[name]
            for bad in (
                omitted,
                functions | {name + ".1": (0x10100001, length, section)},
                omitted | {name + ".1": functions[name]},
                omitted | {name.replace("CsPanel_", "CsOther_"): functions[name]},
                functions | {name: (entry - 1, length, section)},
                functions | {name: (entry, 0, section)},
                functions | {name: (entry, length + 1, section)},
            ):
                with self.subTest(name=name), self.assertRaises(AssertionError):
                    _owner_frames(bad, sizes | {0x10100000: sizes[entry - 1]}, "local")
            incomplete = sizes.copy()
            del incomplete[entry - 1]
            with self.subTest(missing=name), self.assertRaises(AssertionError):
                _owner_frames(functions, incomplete, "local")
            if "runtime" in name:
                with self.subTest(growth=name), self.assertRaises(AssertionError):
                    _owner_frames(functions, sizes | {entry - 1: sizes[entry - 1] + 8}, "local")
        for backend in ("ble-obd", "longan-rx12"):
            with self.subTest(backend=backend), self.assertRaises(AssertionError):
                _owner_frames(functions, sizes, backend)

    def test_owner_header_references_only_the_exact_linked_asset(self) -> None:
        """Replay the 22-byte leaf, reject changed loads, payloads or stack evidence."""
        from check_stack_budget import _owner_startup_header
        from image_test_support import ImageFixture

        cfg = "CsConfig_16dashboard_config"
        name = f"_RNvMNt{cfg}13startup_assetNtB2_5Asset6header"
        payload = (
            Path(__file__).resolve().parents[2]
            / "crates/dashboard-config/tests/fixtures/red-landscape-v1.easa"
        ).read_bytes() + b"\0"
        leaf = bytes.fromhex("45f62861c1f208014ff47d72c0e90012002101727047")
        section = (0, 1, 0x200002, 0x10085E28, len(leaf), len(payload), 0, 0, 4, 0)
        text = (0, 1, 6, 0x10000140, 0, len(leaf), 0, 0, 4, 0)
        image = ImageFixture(
            data=leaf + payload,
            sections=[text, text, section],
            named={".startup_asset": section},
            functions={name: (0x10000141, len(leaf), 1)},
            symbol_entries=[("DASHBOARD_STARTUP_ASSET", section[3], len(payload), 17, 2)],
        )
        sizes = {0x10000140: 0}
        self.assertTrue(_owner_startup_header(image, sizes, cfg))
        for index in (*range(len(leaf)), len(leaf), len(leaf) + len(payload) - 1):
            changed = bytearray(leaf + payload)
            changed[index] ^= 1
            image.data = bytes(changed)
            with self.subTest(index=index), self.assertRaises(AssertionError):
                _owner_startup_header(image, sizes, cfg)
        image.data = leaf + payload
        for wrong in ({}, {0x10000140: 8}):
            with self.assertRaises(AssertionError):
                _owner_startup_header(image, wrong, cfg)
        with self.assertRaises(AssertionError):
            _owner_startup_header(image, sizes, "CsOther_16dashboard_config")
        image.symbol_entries *= 2
        with self.assertRaises(AssertionError):
            _owner_startup_header(image, sizes, cfg)
        image.symbol_entries.clear()
        with self.assertRaises(AssertionError):
            _owner_startup_header(image, sizes, cfg)

    def test_owner_radio_keeps_poll_and_rx_together(self) -> None:
        """Only matching full radio sets survive the module move and logging changes."""
        from check_stack_budget import _check_owner_transport

        # Measured Windows ordinary BLE bodies, using the original v0 crate disambiguators.
        symbols = (
            (
                "_RINvMNtNtCs2VVN4GPvtMg_16embassy_executor3raw4utilINtB3_10UninitCellNCNvNvNt"
                "NtNtCsase60g0afHD_5pico25tasks3ble5owner17___radio_task_task32___radio_task_t"
                "ask_inner_function0E14write_in_placeNCNvB1a_10radio_task0EB1g_",
                60,
                88,
            ),
            (
                "_RNCINvMs7_NtCs6Qc3n9GRUAj_12trouble_host4hostINtB8_8RxRunnerINtNtCs9id6CKV19"
                "ZL_6bt_hci10controller18ExternalControllerNtNtCsanbvQcqwOf1_5cyw439bluetooth8"
                "BtDriverKj5_EINtNtBa_11packet_pool16StaticPacketPoolNtNtNtCseKbSfRerVT8_12emb"
                "assy_sync14blocking_mutex3raw23CriticalSectionRawMutexKjfb_Kj8_EE9run_innerNt"
                "B8_12DummyHandlerE0Csase60g0afHD_5pico2",
                14796,
                928,
            ),
            (
                "_RNvMs1_NtCs2VVN4GPvtMg_16embassy_executor3rawINtB5_11TaskStorageNCNvNvNtNtNt"
                "Csase60g0afHD_5pico25tasks3ble5owner17___radio_task_task32___radio_task_task_"
                "inner_function0E4pollB1c_",
                4382,
                776,
            ),
            (
                "_RNvMNtCsdEWyWw7spGN_15embassy_futures4joinINtB2_9MaybeDoneNCINvMs0_NtCsanbvQ"
                "cqwOf1_5cyw436runnerINtB13_6RunnerINtNtB15_3spi6SpiBusNtNtCsjr1zwrrZVcu_10emb"
                "assy_rp4gpio6OutputINtCs59uo0liHJSK_9cyw43_pio6PioSpiNtNtB28_11peripherals4PI"
                "O0Kj0_EEE17run_with_boundaryNCNCNvNvNtNtNtCsase60g0afHD_5pico25tasks3ble5owne"
                "r17___radio_task_task32___radio_task_task_inner_function00E0E11take_outputB4m"
                "_",
                50,
                8,
            ),
            (
                "_RNvXs5_NtCsdEWyWw7spGN_15embassy_futures4joinINtB5_4JoinNCINvMs0_NtCsanbvQcq"
                "wOf1_5cyw436runnerINtB11_6RunnerINtNtB13_3spi6SpiBusNtNtCsjr1zwrrZVcu_10embas"
                "sy_rp4gpio6OutputINtCs59uo0liHJSK_9cyw43_pio6PioSpiNtNtB26_11peripherals4PIO0"
                "Kj0_EEE17run_with_boundaryNCNCNvNvNtNtNtCsase60g0afHD_5pico25tasks3ble5owner1"
                "7___radio_task_task32___radio_task_task_inner_function00E0NCNvB4g_4host0ENtNt"
                "NtCsaeW3OrKzK5s_4core6future6future6Future4pollB4k_",
                16464,
                3496,
            ),
        )
        functions: dict[str, tuple[int, int, int]] = {}
        sizes: dict[int, int] = {}
        for i, (name, width, frame) in enumerate(symbols):
            address = 0x10000000 + 0x10000 * i
            functions[name] = (address | 1, width, 3)
            sizes[address] = frame
        debug = ((16464, 3496), (14796, 928))
        filtered = ((16364, 3496), (14452, 880))
        _check_owner_transport(functions, sizes, "ble-obd", debug)
        for marker in functions:
            entry, length, section = functions[marker]
            remaining = functions.copy()
            del remaining[marker]
            for bad in (
                remaining,
                remaining | {marker + ".1": functions[marker]},
                functions | {marker + ".1": (0x10100001, length, section)},
                functions | {marker: (entry - 1, length, section)},
                functions | {marker: (entry, length - 2, section)},
            ):
                with self.subTest(marker=marker), self.assertRaises(AssertionError):
                    _check_owner_transport(bad, sizes, "ble-obd", debug)
            with self.assertRaises(AssertionError):
                _check_owner_transport(
                    functions, sizes | {entry - 1: sizes[entry - 1] + 8}, "ble-obd", debug
                )
        for mode in range(8):
            modified = functions.copy()
            measured = sizes.copy()
            for bit, token, (width, frame) in (
                (1, "4Join", filtered[0]),
                (2, "8RxRunner", filtered[1]),
            ):
                if mode & bit:
                    (role,) = [name for name in modified if token in name]
                    entry, _, section = modified[role]
                    modified[role] = (entry, width, section)
                    measured[entry - 1] = frame
            evidence = filtered if mode & 4 else debug
            with self.subTest(mode=mode):
                if mode in (0, 7):
                    _check_owner_transport(modified, measured, "ble-obd", evidence)
                else:
                    with self.assertRaises(AssertionError):
                        _check_owner_transport(modified, measured, "ble-obd", evidence)
        for unsupported in (None, ((15812, 3480), (14796, 928)), ((15428, 3488), (14452, 880))):
            with self.assertRaises(AssertionError):
                _check_owner_transport(functions, sizes, "ble-obd", unsupported)

    def test_owner_sync_families_keep_distinct_rx_and_watch_evidence(self) -> None:
        """Independent identities include every width, frame and generic instantiation."""
        from check_stack_budget import _sync_families

        radio = "8RxRunnerCsRadio_12embassy_sync14blocking_mutex"
        watch = "CsApp_12embassy_sync5watch5Watch"
        sizes = {0x100: 928, 0x200: 40, 0x300: 8}
        functions = {radio: (0x101, 100, 1), watch: (0x201, 60, 1)}
        expected = _sync_families(functions, sizes)
        self.assertNotEqual(*expected)
        for bad in (
            {radio: functions[radio]},
            {watch: functions[watch]},
            functions | {"CsThird_12embassy_sync": (0x301, 8, 1)},
            functions | {"CsRadio_12embassy_sync5watch5Watch": (0x301, 8, 1)},
            functions | {"CsApp_12embassy_sync8RxRunner": (0x301, 8, 1)},
            functions | {"Cs_12embassy_sync": (0x301, 8, 1)},
            functions | {radio + watch: (0x301, 8, 1)},
            functions | {radio: (0x100, 100, 1)},
            functions | {radio: (0x101, 101, 1)},
        ):
            with self.subTest(bad=bad), self.assertRaises(AssertionError):
                _sync_families(bad, sizes)
        with self.assertRaises(AssertionError):
            _sync_families(functions, {0x100: 928})
        for owner in (radio, watch):
            entry, width, section = functions[owner]
            self.assertNotEqual(
                _sync_families(functions | {owner: (entry, width + 2, section)}, sizes), expected
            )
            self.assertNotEqual(_sync_families(functions, sizes | {entry - 1: 8}), expected)
            self.assertNotEqual(
                _sync_families(functions | {owner + ".copy": (0x301, 8, 1)}, sizes), expected
            )

    def test_owner_local_telemetry_rejects_replaced_or_overlapping_slots(self) -> None:
        """A traced local image cannot stand in for a wired or untraced dashboard."""
        from check_stack_budget import _owner_reports
        from image_test_support import ImageFixture

        section = (0, 1, 0x200000, 0, 0, 20, 0, 0, 1, 0)
        image = ImageFixture(data=bytes(20), section_entries=[(1, ".defmt", section)])
        info = (
            '{"package":"dashboard-pico2","tag":"defmt_info","data":"{}",'
            '"disambiguator":"11862103497780467113","crate_name":"pico2"}'
        )
        error = (
            '{"package":"dashboard-pico2","tag":"defmt_error","data":"Frame telemetry encoding failed",'
            '"disambiguator":"1760726815946113460","crate_name":"pico2"}'
        )
        reports = [(info, 4, 1, 17, 1), (error, 5, 1, 17, 1)]
        image.symbol_entries = reports
        _owner_reports(image, "local", True)
        for backend, traced in (("local", False), ("longan-rx12", True)):
            with self.assertRaises(AssertionError):
                _owner_reports(image, backend, traced)
        for broken in (
            reports[:-1],
            reports * 2,
            reports + [("alias", 3, 2, 17, 1)],
            [(info + "x", 4, 1, 17, 1), reports[1]],
            [(info, 5, 1, 17, 1), (error, 4, 1, 17, 1)],
        ):
            image.symbol_entries = broken
            with self.assertRaises(AssertionError):
                _owner_reports(image, "local", True)

    def test_radio_owner_spellings_cannot_be_mixed(self) -> None:
        """An original owner cannot supply any missing split-owner markers."""
        from check_stack_budget import _configuration_backend

        old = "5pico25tasks3ble17___radio_task_task"
        new = "5pico25tasks3ble5owner17___radio_task_task"
        wired = "5pico27drivers6longan12HardwarePort"
        for marker in (old, new):
            self.assertEqual(_configuration_backend({marker: (1, 2, 1)}), "ble-obd")
            with self.assertRaisesRegex(AssertionError, "mixed dashboard transport"):
                _configuration_backend({marker: (1, 2, 1), wired: (3, 2, 1)})
        with self.assertRaisesRegex(AssertionError, "mixed BLE task ownership"):
            _configuration_backend({old: (1, 2, 1), new: (3, 2, 1)})

    @staticmethod
    def radio_reports(names: list[object], debug: bool, info: int, traced: bool) -> list[Symbol]:
        """Insert benchmark and frame slots into the ordered ordinary radio symbols."""
        reports: list[Symbol] = []
        for n, value in enumerate(names):
            slot = 15 + n if debug and n < 57 else info + int(traced) + n - (57 if debug else 0)
            reports.append((string_value(value, "symbol"), slot, 1, 17, 1))
        return reports

    def test_radio_trace_recipe_matches_both_report_slots(self) -> None:
        """Replay the eight measured combinations and reject contradictory trace evidence."""
        from check_stack_budget import _radio_log_identity
        from image_test_support import ImageFixture

        # Real ELF symbol names in increasing order for ordinary untraced builds.
        # Frame and batch reports insert slots before the trailing warning group.
        path = STACK_FIXTURES / "dashboard-radio-december.json"
        records = object_fields(json.loads(path.read_text()), "radio symbols")
        for family, bench, traced, length, info, error in (
            ("debug", False, False, 347, 72, 156),
            ("debug", False, True, 349, 72, 156),
            ("debug", True, False, 353, 78, 162),
            ("debug", True, True, 355, 78, 162),
            ("filtered", False, False, 260, 14, 85),
            ("filtered", False, True, 262, 14, 85),
            ("filtered", True, False, 267, 21, 92),
            ("filtered", True, True, 269, 21, 92),
        ):
            names = array_items(records[family], "radio record array")
            debug = family == "debug"
            self.assertEqual(len(names), 140 if debug else 70)
            reports = self.radio_reports(names, debug, info, traced)
            batch = "_RNvNtNtCsTest_5pico29profiling12target_bench5batch"
            line = '{"package":"dashboard-pico2","tag":"defmt_info","data":"{}",'
            failure = '{"package":"dashboard-pico2","tag":"defmt_error","data":"Frame telemetry encoding failed",'
            info_id, error_id = (
                ("4168968253876649377", "4102104342082204075")
                if bench
                else ("10217406919184954215", "17500172050105733982")
            )
            suffix = '","crate_name":"pico2"}'
            extras = [
                (line + '"disambiguator":"' + info_id + suffix, info, 1, 17, 1),
                (failure + '"disambiguator":"' + error_id + suffix, error, 1, 17, 1),
            ]
            image = ImageFixture(
                data=bytes(length),
                functions={batch: (1 + 256, 220, 1)} if bench else {},
                section_entries=[(1, ".defmt", (0, 1, 0x200000, 0, 0, length, 0, 0, 1, 0))],
                symbol_entries=reports + (extras if traced else []),
            )
            with self.subTest(family=family, bench=bench, traced=traced):
                actual = _radio_log_identity(image, frame_trace=traced)
                self.assertEqual(
                    actual,
                    ((15812, 3480), (14796, 928)) if debug else ((15428, 3488), (14452, 880)),
                )
                with self.assertRaises(AssertionError):
                    _radio_log_identity(image, frame_trace=not traced)
                saved = image.symbol_entries
                if traced:
                    new_info, new_error = (
                        ("10267460805293432434", "3796112816933013983")
                        if bench
                        else ("15178528850356888731", "13104433717108714981")
                    )
                    new_pair = [
                        (extras[0][0].replace(info_id, new_info), info, 1, 17, 1),
                        (extras[1][0].replace(error_id, new_error), error, 1, 17, 1),
                    ]
                    image.symbol_entries = reports + new_pair
                    self.assertEqual(_radio_log_identity(image, frame_trace=True), actual)
                    for mixed in ([new_pair[0], extras[1]], [extras[0], new_pair[1]]):
                        image.symbol_entries = reports + mixed
                        with self.assertRaisesRegex(AssertionError, "unreviewed frame"):
                            _radio_log_identity(image, frame_trace=True)
                    owner = "5pico25tasks3ble5owner17___radio_task_task"
                    normal = ("10386803724127510863", "10012134528989247119")
                    benchmark = ("18250425644482095743", "16890353987558132625")
                    accepted, other = (benchmark, normal) if bench else (normal, benchmark)
                    split_pair = [
                        (extras[0][0].replace(info_id, accepted[0]), info, 1, 17, 1),
                        (extras[1][0].replace(error_id, accepted[1]), error, 1, 17, 1),
                    ]
                    image.symbol_entries = reports + split_pair
                    with self.assertRaisesRegex(AssertionError, "unreviewed frame"):
                        _radio_log_identity(image, frame_trace=True)
                    image.functions[owner] = (513, 2, 1)
                    self.assertEqual(
                        _radio_log_identity(image, frame_trace=True),
                        ((16464, 3496), (14796, 928)) if debug else ((16364, 3496), (14452, 880)),
                    )
                    for mismatched in (
                        new_pair,
                        extras,
                        [split_pair[0], new_pair[1]],
                        [new_pair[0], split_pair[1]],
                        [
                            (extras[0][0].replace(info_id, other[0]), info, 1, 17, 1),
                            (extras[1][0].replace(error_id, other[1]), error, 1, 17, 1),
                        ],
                    ):
                        image.symbol_entries = reports + mismatched
                        with self.assertRaisesRegex(AssertionError, "unreviewed frame"):
                            _radio_log_identity(image, frame_trace=True)
                    del image.functions[owner]
                    image.symbol_entries = saved
                for mutation in (
                    reports + [(extras[0][0].replace(info_id, "123"), info, 1, 17, 1), extras[1]],
                    reports + extras[:1],
                    reports + extras[1:],
                    saved + [extras[0]],
                    saved + [("alias", info, 1, 17, 1)] if traced else reports + extras,
                    reports + [extras[0], (failure + suffix, error + 1, 1, 17, 1)],
                    reports + [extras[0], (failure + suffix, error, 1, 17, 2)],
                    [(reports[0][0] + "x", reports[0][1], 1, 17, 1), *saved[1:]],
                ):
                    image.symbol_entries = mutation
                    with self.assertRaises(AssertionError):
                        _radio_log_identity(image, frame_trace=traced)
                image.symbol_entries = saved
                image.functions = {} if bench else {batch: (257, 220, 1)}
                with self.assertRaises(AssertionError):
                    _radio_log_identity(image, frame_trace=traced)

    def check_split_sync_pair(
        self, image: ImageFixture, historical: list[Symbol], debug: bool, traced: bool
    ) -> None:
        """Check both measured generations and reject crossed runner and watch inventories."""
        from check_stack_budget import _radio_log_evidence

        current = _radio_log_evidence(image, frame_trace=traced)
        saved = image.symbol_entries
        image.symbol_entries = historical
        try:
            previous = _radio_log_evidence(image, frame_trace=traced)
        finally:
            image.symbol_entries = saved
        self.assertEqual(current.frames, previous.frames)
        runners = (
            "647627b99ecdf6f25bd870d9350f36f96d885f7266f624061648b6c4b1d4771a",
            "18973872db650c14a2d8356ffffb69cbb960dc48fb6bc0ddd11c9872f987b93c",
            "43c4cb39f9929369f4736fcc49df263403e492636e37c8417f3c4c67730acd87",
            "e9b8dd37994744e57bae642e2b51f6ea74d018c0f8bda18397cfaee51bffe314",
        )
        watches = (
            "51ce6acca142a435e9e846f8dd5dd893f4c4a26fb13e720be60573282fe89a1b",
            "e03a94212cff5ea731d9591c340b8310e5292a661e412b4dcc0ab95c1933b3f7",
        )
        for generation, evidence in enumerate((previous, current)):
            expected = (runners[2 * generation + int(not debug)], watches[int(traced)])
            for runner in runners:
                for watch in watches:
                    if (runner, watch) == expected:
                        evidence.check_sync((runner, watch))
                    else:
                        with self.assertRaisesRegex(AssertionError, "unreviewed radio sync"):
                            evidence.check_sync((runner, watch))

    def test_ngm_radio_log_sets_require_the_exact_split_owner(self) -> None:
        """Keep measured radio sets indivisible across owner, filter and benchmark variants."""
        from check_stack_budget import _radio_log_identity

        current = object_fields(
            json.loads((STACK_FIXTURES / "dashboard-radio-ngm.json").read_text()),
            "NGM symbols",
        )
        prior = object_fields(
            json.loads((STACK_FIXTURES / "dashboard-radio-december.json").read_text()),
            "old symbols",
        )
        unknown = "unreviewed radio logging identity"
        owner = "5pico25tasks3ble5owner17___radio_task_task"
        legacy = "5pico25tasks3ble17___radio_task_task"
        batch = "_RNvNtNtCsTest_5pico29profiling12target_bench5batch"
        line = '{"package":"dashboard-pico2","tag":"defmt_info","data":"{}",'
        failure = '{"package":"dashboard-pico2","tag":"defmt_error","data":"Frame telemetry encoding failed",'
        suffix = '","crate_name":"pico2"}'
        for family, bench, traced, length, info, error in (
            ("debug", False, False, 347, 72, 156),
            ("debug", False, True, 349, 72, 156),
            ("debug", True, False, 353, 78, 162),
            ("debug", True, True, 355, 78, 162),
            ("filtered", False, False, 260, 14, 85),
            ("filtered", False, True, 262, 14, 85),
            ("filtered", True, False, 267, 21, 92),
            ("filtered", True, True, 269, 21, 92),
        ):
            with self.subTest(family=family, bench=bench, traced=traced):
                debug = family == "debug"
                names = array_items(current[family], "current radio reports")
                archived = array_items(prior[family], "archived radio reports")
                self.assertEqual(len(names), 140 if debug else 70)
                self.assertEqual(len(names), len(archived))
                reports = self.radio_reports(names, debug, info, traced)
                historical = self.radio_reports(archived, debug, info, traced)
                info_id, error_id = (
                    ("18250425644482095743", "16890353987558132625")
                    if bench
                    else ("10386803724127510863", "10012134528989247119")
                )
                extras: list[Symbol] = []
                if traced:
                    extras = [
                        (line + '"disambiguator":"' + info_id + suffix, info, 1, 17, 1),
                        (failure + '"disambiguator":"' + error_id + suffix, error, 1, 17, 1),
                    ]
                image = ImageFixture(
                    data=bytes(length),
                    functions={batch: (257, 220, 1)} if bench else {},
                    section_entries=[(1, ".defmt", (0, 1, 0x200000, 0, 0, length, 0, 0, 1, 0))],
                    symbol_entries=reports + extras,
                )
                with self.assertRaisesRegex(AssertionError, unknown):
                    _radio_log_identity(image, frame_trace=traced)
                image.functions[legacy] = (513, 2, 1)
                with self.assertRaisesRegex(AssertionError, unknown):
                    _radio_log_identity(image, frame_trace=traced)
                del image.functions[legacy]
                image.functions[owner] = (513, 2, 1)
                if not debug and not traced:
                    with self.assertRaises(AssertionError):
                        _radio_log_identity(image, frame_trace=False)
                    continue
                self.assertEqual(
                    _radio_log_identity(image, frame_trace=traced),
                    ((16464, 3496), (14796, 928)) if debug else ((16364, 3496), (14452, 880)),
                )
                self.check_split_sync_pair(image, historical + extras, debug, traced)
                with self.assertRaises(AssertionError):
                    _radio_log_identity(image, frame_trace=not traced)
                changed = [i for i, row in enumerate(reports) if row != historical[i]]
                self.assertEqual(len(changed), 79 if debug else 45)
                for position in changed:
                    image.symbol_entries[position] = historical[position]
                    with self.assertRaisesRegex(AssertionError, unknown):
                        _radio_log_identity(image, frame_trace=traced)
                    image.symbol_entries[position] = reports[position]

    def test_radio_reports_are_independent_bounded_symbols(self) -> None:
        """Bad tag sets, coincident addresses and foreign symbols cannot supply radio evidence."""
        from check_stack_budget import _radio_log_identity
        from image_test_support import ImageFixture

        section = (0, 1, 0x200000, 0, 16, 300, 0, 0, 1, 0)
        reports = [
            (f'{{"package":"cyw43","tag":"defmt_warn","data":"test{n}"}}', n, 1, 17, 1)
            for n in range(70)
        ]
        image = ImageFixture(
            data=bytes(316), section_entries=[(1, ".defmt", section)], symbol_entries=reports
        )
        with self.assertRaisesRegex(AssertionError, "unreviewed radio logging identity"):
            _radio_log_identity(image, frame_trace=False)
        image.symbol_entries = reports[:-1]
        with self.assertRaisesRegex(AssertionError, "missing or unexpected"):
            _radio_log_identity(image, frame_trace=False)
        tag = reports[0][0]
        for altered in [
            (tag, 1, 1, 17, 1),
            (tag, 300, 1, 17, 1),
            (tag, 0, 2, 17, 1),
            (tag, 0, 1, 17, 2),
            (tag, 0, 1, 16, 1),
            (tag + "\n", 0, 1, 17, 1),
            (reports[1][0], 0, 1, 17, 1),
        ]:
            image.symbol_entries = [altered, *reports[1:]]
            with (
                self.subTest(altered=altered),
                self.assertRaisesRegex(AssertionError, "inconsistent radio report"),
            ):
                _radio_log_identity(image, frame_trace=False)
        image.symbol_entries = [*reports, ("unrelated", 40, 2, 17, 1)]
        with self.assertRaisesRegex(AssertionError, "overlapping radio report"):
            _radio_log_identity(image, frame_trace=False)

    def test_paired_linux_benchmark_retains_trouble_host_byte_formatter(self) -> None:
        """A drdd benchmark needs the captured mode, matching publisher and all frame evidence."""
        functions, sizes = self.december_fixture()
        profile = {n: row for n, row in functions.items() if "CsTarget_" not in n}
        names = self.add_primitive_formatters(profile, sizes, "drdd")
        publisher = "_RNvNtNtCsTest_5pico25tasks11acquisition16publish_snapshot"
        marker = "_RNvNtNtCsTest_5pico29profiling12target_bench5batch"
        other = publisher.replace("CsTest_", "CsOther_")
        bench = profile | {publisher: (0x10001001, 130, 1), marker: (0x10002001, 220, 1)}
        metadata = sizes | {0x10001000: 4192, 0x10002000: 48}

        def captured(measured: bool) -> SourceContext:
            features = ["ble-obd", "target-bench"] if measured else ["ble-obd"]
            return make_source_context(
                b"elf",
                "bench-owners",
                json.dumps({"features": features, "benchmark": measured}).encode(),
                dict.fromkeys(SOURCE_PATHS, b"source"),
            )

        measured = captured(True)
        self.assertEqual(configuration_frames(bench, metadata, context=measured), 5048)
        feature_only = make_source_context(
            b"elf",
            "bench-owners",
            b'{"features":["ble-obd","target-bench"]}',
            dict.fromkeys(SOURCE_PATHS, b"source"),
        )
        with self.assertRaisesRegex(AssertionError, "benchmark"):
            configuration_frames(bench, metadata, context=feature_only)
        with self.assertRaisesRegex(AssertionError, "primitive formatters"):
            configuration_frames(bench, metadata)
        with self.assertRaisesRegex(AssertionError, "benchmark"):
            configuration_frames(bench, metadata, context=captured(False))
        with self.assertRaisesRegex(AssertionError, "benchmark"):
            configuration_frames(profile, metadata, context=measured)
        for tag in names:
            address, length, section = profile[tag]
            with self.subTest(tag=tag):
                with self.assertRaisesRegex(AssertionError, "primitive formatters"):
                    configuration_frames(
                        {n: row for n, row in bench.items() if n != tag}, metadata, context=measured
                    )
                with self.assertRaisesRegex(AssertionError, "primitive formatter changed"):
                    configuration_frames(
                        bench | {tag: (address, length + 2, section)}, metadata, context=measured
                    )
                with self.assertRaisesRegex(AssertionError, "primitive formatter changed"):
                    configuration_frames(
                        bench,
                        metadata | {address & ~1: metadata[address & ~1] + 4},
                        context=measured,
                    )
        for invalid in (
            {n: row for n, row in bench.items() if n != publisher},
            profile | {marker: bench[marker], other: bench[publisher]},
            bench | {other: (0x10003001, 130, 1)},
            bench | {marker: (0x10002001, 222, 1)},
        ):
            with self.assertRaisesRegex(AssertionError, "benchmark"):
                configuration_frames(invalid, metadata, context=measured)
        with self.assertRaisesRegex(AssertionError, "benchmark"):
            configuration_frames(bench, metadata | {0x10002000: 52}, context=measured)

    def test_december_owner_snapshot_is_unique_in_either_emitting_crate(self) -> None:
        """A linker may move the wrapper into pico2, but never drop or duplicate it."""
        functions, sizes = self.december_fixture()
        original = next(name for name in functions if "AcquisitionOwner" in name)
        record = functions.pop(original)
        alternate = original.removesuffix("B7_") + "CsExample_5pico2"
        moved = functions | {alternate: record}
        self.assertEqual(configuration_frames(moved, sizes), 5048)
        for suffix in ("CsExample_5pico2.1", "CsExample_5other", "B8_"):
            with self.assertRaises(AssertionError):
                configuration_frames(
                    functions | {original.removesuffix("B7_") + suffix: record}, sizes
                )
        with self.assertRaises(AssertionError):
            configuration_frames(moved | {original: (0x31000001, 10, 1)}, sizes | {0x31000000: 0})

    def test_measurement_snapshot_is_one_exact_pico_specialization(self) -> None:
        """Only the observed emission can occupy the same required configuration boundary."""
        functions, sizes = self.december_fixture()
        original = next(name for name in functions if "AcquisitionOwner" in name)
        record = functions.pop(original)
        measured = original.replace("11acquisition", "12measurements").removesuffix("B7_")
        owner = measured + "CsExample_5pico2"
        current = functions | {owner: record}
        self.assertEqual(configuration_frames(current, sizes), 5048)
        for invalid in (
            measured + "B7_",
            measured + "Cs_5pico2",
            measured + "CsExample_5other",
            original.replace("NtCs", "NtCs_", 1),
            owner + ".1",
            owner.replace("12measurements", "11measurements"),
            owner.replace("12measurements", "12measurementx"),
            owner.replace("Ms8_", "Ms7_"),
            owner.replace("NtB5_", "NtB6_"),
        ):
            with self.subTest(invalid=invalid), self.assertRaises(AssertionError):
                configuration_frames(functions | {invalid: record}, sizes)
        with self.assertRaisesRegex(AssertionError, "ambiguous config helper"):
            configuration_frames(current | {original: (0x31000001, 10, 1)}, sizes | {0x31000000: 0})

    def test_december_snapshot_tail_uses_exact_state_and_not_a_linking_call(self) -> None:
        """Preserve the 10-byte load and B.W, including its resolved target after relocation."""
        from image_test_support import ImageFixture
        from check_stack_budget import _check_snapshot_tail

        functions, _ = self.december_fixture()
        original = next(name for name in functions if "AcquisitionOwner" in name)
        core = original.split("_14dashboard_core", 1)[0].split("_NtCs", 1)[1]
        base = 0x10000000
        for module, suffix, displacement, branch in (
            ("11acquisition", "B7_", 2, "00f001b8"),
            ("11acquisition", "CsExample_5pico2", 0x29196, "29f0cbb8"),
            ("12measurements", "CsExample_5pico2", 0x21906, "21f083bc"),
        ):
            state = f"_RNvMs4_NtCs{core}_14dashboard_core{module}NtB5_16AcquisitionState8snapshot"
            name = original.replace("11acquisition", module).removesuffix("B7_") + suffix
            destination = base + 10 + displacement
            size = destination - base + 2174
            text = (1, 1, 6, base, 0, size, 0, 0, 8, 0)
            code = bytes.fromhex("43f638728a58" + branch)
            image = ImageFixture(
                data=code + bytes(size - 10),
                sections=[text],
                functions={name: (base | 1, 10, 0), state: (destination | 1, 2174, 0)},
            )
            publish = "_RNvNtNtCsExample_5pico25tasks11acquisition16publish_snapshot"
            image.functions[publish] = (base + size + 1, 4, 0)
            sizes = {base: 0, destination: 4208}
            _check_snapshot_tail(image, sizes)
            other = "11acquisition" if module == "12measurements" else "12measurements"
            mixed = state.replace(module, other)
            image.functions[mixed] = image.functions.pop(state)
            with self.assertRaisesRegex(AssertionError, "state snapshot"):
                _check_snapshot_tail(image, sizes)
            image.functions[state] = image.functions[mixed]
            with self.assertRaisesRegex(AssertionError, "state snapshot"):
                _check_snapshot_tail(image, sizes)
            del image.functions[mixed]
            if module == "12measurements":
                impostor = name.removesuffix(suffix) + "B7_"
                image.functions[impostor] = image.functions.pop(name)
                with self.assertRaisesRegex(AssertionError, "snapshot owner"):
                    _check_snapshot_tail(image, sizes)
                image.functions[name] = image.functions.pop(impostor)
            if suffix.startswith("Cs"):
                unexpected = publish.replace("CsExample_", "CsOther_")
                image.functions[unexpected] = image.functions[publish]
                with self.assertRaisesRegex(AssertionError, "publisher"):
                    _check_snapshot_tail(image, sizes)
                del image.functions[unexpected]
                impostor = name.replace("CsExample_", "CsWrong_")
                image.functions[impostor] = image.functions.pop(name)
                with self.assertRaisesRegex(AssertionError, "publisher"):
                    _check_snapshot_tail(image, sizes)
                image.functions[name] = image.functions.pop(impostor)
            for offset in range(10):
                for bit in range(8):
                    changed = bytearray(code)
                    changed[offset] ^= 1 << bit
                    image.data = bytes(changed) + bytes(size - 10)
                    with self.subTest(offset=offset, bit=bit), self.assertRaises(AssertionError):
                        _check_snapshot_tail(image, sizes)
            image.data = code + bytes(size - 10)
            for invalid in ({base: 4}, {destination: 4204}):
                with self.assertRaises(AssertionError):
                    _check_snapshot_tail(image, sizes | invalid)
            for label in (name, state):
                entry, length, section = image.functions[label]
                for bad in ((entry + 2, length, section), (entry, length - 2, section)):
                    image.functions[label] = bad
                    with self.assertRaises(AssertionError):
                        _check_snapshot_tail(image, sizes)
                image.functions[label] = (entry, length, section)
            image.functions[state.replace(core, "Wrong")] = image.functions.pop(state)
            with self.assertRaises(AssertionError):
                _check_snapshot_tail(image, sizes)

    def test_compiled_benchmark_reports_and_batch_agree(self) -> None:
        """Dropping the batch and workload symbols must not turn a benchmark into a normal link."""
        from check_stack_budget import _check_benchmark_reports
        from image_test_support import ImageFixture

        batch = "_RNvNtNtCsTest_5pico29profiling12target_bench5batch"
        section = (0, 1, 0x200000, 0, 16, 300, 0, 0, 1, 0)
        tags = {
            "BENCH1": 7,
            "BENCHBUILD1": 6,
            "BENCHCLOCK1": 6,
            "BENCHENV1": 8,
            "BENCHXIP1": 4,
            "BENCHEND1": 2,
        }
        symbols = []
        for ordinal, (tag, count) in enumerate(tags.items(), 15):
            name = json.dumps(
                dict(
                    package="dashboard-pico2",
                    tag="defmt_info",
                    data=tag + ",{}" * count,
                    disambiguator=str(ordinal),
                    crate_name="pico2",
                ),
                separators=(",", ":"),
            )
            symbols.append((name, ordinal, 1, 17, 1))
        image = ImageFixture(
            data=bytes(316),
            section_entries=[(1, ".defmt", section)],
            functions={batch: (0x10000001, 220, 1)},
            symbol_entries=symbols,
        )
        _check_benchmark_reports(image)
        image.segments = [(1, 0, 0, 0, 17, 17, 5, 1)]
        with self.assertRaisesRegex(AssertionError, "overlaps"):
            _check_benchmark_reports(image)
        image.segments = [(1, 0, 0, 0, 16, 16, 5, 1)]
        for position, width in ((15, 1), (12, 4), (20, 1)):
            image.symbol_entries = [*symbols, ("unrelated", position, width, 17, 1)]
            with self.assertRaisesRegex(AssertionError, "overlapping"):
                _check_benchmark_reports(image)
        image.symbol_entries = [*symbols, ("__DEFMT_MARKER_INFO_END", 15, 0, 16, 1)]
        _check_benchmark_reports(image)
        for index, (name, value, size, info, identity) in enumerate(symbols):
            for bad in [
                (name, value, size, info, identity + 1),
                (name, 300, size, info, identity),
                (name, value, 0, info, identity),
                (name, value, size, 18, identity),
                (name.replace("pico2", "pico3"), value, size, info, identity),
                (name.replace(",{}", "", 1), value, size, info, identity),
                symbols[index - 1],
            ]:
                image.symbol_entries = [*symbols[:index], bad, *symbols[index + 1 :]]
                with self.assertRaisesRegex(AssertionError, "benchmark"):
                    _check_benchmark_reports(image)
            image.symbol_entries = [*symbols[:index], *symbols[index + 1 :]]
            with self.assertRaisesRegex(AssertionError, "benchmark"):
                _check_benchmark_reports(image)
        image.symbol_entries = symbols
        image.functions.clear()
        with self.assertRaisesRegex(AssertionError, "benchmark"):
            _check_benchmark_reports(image)
        image.data = b"target-bench" + bytes(304)
        image.symbol_entries = []
        _check_benchmark_reports(image)

    def test_stack_evidence_must_name_distinct_mapped_thumb_code(self) -> None:
        """A valid name and frame size cannot relocate code to metadata, data or another body."""
        from check_stack_budget import _check_configuration_text
        from image_test_support import ImageFixture
        from elf_image import Segment

        batch = "_RNvNtNtCsTest_5pico29profiling12target_bench5batch"
        fmt = "_RNvXs1g_NtCsLocal_4core3fmtRhNtB6_5Debug3fmtCsTarget_5pico2"
        base = 0x10000000
        segment = (1, 16, base, base, 512, 512, 5, 8)
        text = (1, 1, 6, base, 16, 512, 0, 0, 8, 0)
        metadata = (2, 1, 0, 0, 528, 32, 0, 0, 4, 0)
        image = ImageFixture(
            data=bytes(560),
            segments=[segment],
            sections=[(0, 0, 0, 0, 0, 0, 0, 0, 0, 0), text, metadata],
            named={".text": text, ".stack_sizes": metadata},
            functions={batch: (base + 1, 220, 1), fmt: (base + 221, 288, 1)},
        )
        _check_configuration_text(image)
        for name in (fmt, batch):
            entry, size, index = image.functions[name]
            for bad in (
                (entry, size, 0),
                (entry, size, 2),
                (entry, size, 0xFFF1),
                (entry, size, -1),
                (entry, size, 3),
                (entry + 512, size, index),
                (entry - 1, size, index),
                (entry, 0, index),
            ):
                image.functions[name] = bad
                with self.subTest(name=name, bad=bad), self.assertRaises(AssertionError):
                    _check_configuration_text(image)
            image.functions[name] = (entry, size, index)
        image.functions["other"] = (base + 219, 4, 1)
        with self.assertRaises(AssertionError):
            _check_configuration_text(image)
        del image.functions["other"]
        invalid_segments: list[list[Segment]] = [
            [],
            [segment, segment],
            [(1, 16, base, base, 512, 512, 4, 8)],
            [(1, 16, base, base, 500, 512, 5, 8)],
            [(1, 0, base, base, 512, 512, 5, 8)],
        ]
        for invalid in invalid_segments:
            image.segments = invalid
            with self.assertRaises(AssertionError):
                _check_configuration_text(image)

    def test_dashboard_matrix_receipt_matches_exact_release_command(self) -> None:
        """Matrix Job.record stores argv and a variant, distinct from CaptureOptions.features."""
        target = "thumbv8m.main-none-eabihf"

        def selection(job: dict[str, object], attempt: str = "matrix-1") -> tuple[str, bool]:
            return make_source_context(
                b"elf", attempt, json.dumps(job).encode(), dict.fromkeys(SOURCE_PATHS, b"source")
            ).dashboard_selection()

        for variant, flags, expected in (
            ("default", [], ("local", False)),
            ("no-default", ["--no-default-features"], ("local", False)),
            ("default+longan-rx12", ["--features", "longan-rx12"], ("longan-rx12", False)),
            (
                "no-default+ble-obd+te-trace+target-bench",
                ["--no-default-features", "--features", "ble-obd,te-trace,target-bench"],
                ("ble-obd", True),
            ),
        ):
            argv = [
                "cargo",
                "+nightly-2026-12-27",
                "build",
                "--locked",
                "--keep-going",
                "--message-format=json",
                "-p",
                "dashboard-pico2",
                "--target",
                target,
                *flags,
                "--release",
            ]
            job: dict[str, object] = dict(
                label=f"firmware/dashboard-pico2/{target}/{variant}/release/build",
                action="build",
                argv=argv,
                cwd="firmware",
                package="dashboard-pico2",
                env={
                    "CARGO_PROFILE_RELEASE_STRIP": "none",
                    "RUSTDOCFLAGS": "-D warnings -C target-cpu=cortex-m33",
                },
                expected=["firmware/pico2/src/lib.rs", "firmware/pico2/src/main.rs"],
                extern_manifest="",
                images=["pico2"],
                pool="build",
                profile="release",
                target=target,
                variant=variant,
            )
            self.assertEqual(selection(job), expected)
            if expected == ("ble-obd", True):
                # Matrix jobs have no duplicate benchmark field. Their matched
                # release command and independent variant bind the feature.
                receipt = make_source_context(
                    b"elf",
                    "matrix-1",
                    json.dumps(job).encode(),
                    dict.fromkeys(SOURCE_PATHS, b"source"),
                )
                self.assertEqual(receipt.dashboard_selection(require_benchmark_flag=True), expected)
            with self.assertRaises(AssertionError):
                selection(job, "not-a-matrix-job")
            missing = {key: value for key, value in job.items() if key != "argv"}
            with self.assertRaises(AssertionError):
                selection(missing | {"features": []})
            mutations: list[dict[str, object]] = [
                dict(argv=[argv[0], "+nightly-1999-12-01", *argv[2:]]),
                dict(env={}),
                dict(env={"RUSTFLAGS": "-Ctarget-cpu=other"}),
                dict(argv=argv[:-1]),
                dict(argv=[*argv, "--features", "demo"]),
                dict(argv=[*argv[:-1], "--all-features", "--release"]),
                dict(features=[]),
                dict(benchmark=False),
                dict(action="check"),
                dict(package="dashboard-ble-probe"),
                dict(images=["ble-probe"]),
                dict(target="wasm32-unknown-unknown"),
                dict(profile="dev"),
                dict(label="other"),
                dict(variant="default+demo"),
            ]
            for mutation in mutations:
                with (
                    self.subTest(variant=variant, mutation=mutation),
                    self.assertRaises(AssertionError),
                ):
                    selection(job | mutation)
            if variant == "default":
                for invalid in ("bogus", "cpu280-spi70-1v30,cpu250-spi62-1v10", "demo,demo"):
                    altered = "default+" + invalid.replace(",", "+")
                    with self.subTest(invalid=invalid), self.assertRaises(AssertionError):
                        selection(
                            job
                            | dict(
                                argv=[*argv[:-1], "--features", invalid, "--release"],
                                variant=altered,
                                label=f"firmware/dashboard-pico2/{target}/{altered}/release/build",
                            )
                        )

    def test_unreviewed_complete_formatter_set_still_fails(self) -> None:
        """Even equal total frame bytes cannot qualify a foreign formatter set."""
        functions, sizes = self.december_fixture()
        profile = {n: row for n, row in functions.items() if "CsTarget_" not in n}
        self.add_primitive_formatters(profile, sizes, "pppc")
        with self.assertRaisesRegex(AssertionError, "unreviewed or missing ble-obd"):
            configuration_frames(profile, sizes)

    def test_captured_backend_selector_rejects_conflicts_and_malformed_features(self) -> None:
        """Capture the actual build feature selection, including the no-transport profile."""

        def context_backend(features: object) -> str:
            return make_source_context(
                b"elf",
                "feature-test",
                json.dumps({"features": features}).encode(),
                dict.fromkeys(SOURCE_PATHS, b"source"),
            ).dashboard_backend()

        for features, expected in (
            ([], "local"),
            (["demo", "frame-trace"], "local"),
            (["ble-obd", "target-bench"], "ble-obd"),
            (["longan-rx12"], "longan-rx12"),
        ):
            self.assertEqual(context_backend(features), expected)
        for invalid in (
            None,
            1,
            "demo",
            ["ble-obd", "demo"],
            ["demo", "longan-rx12"],
            ["ble-obd", "longan-rx12"],
            ["demo", "demo"],
            ["foo", "bar"],
            [False],
            ["ble_obd"],
            [str(index) for index in range(10, 27)],
        ):
            with self.subTest(invalid=invalid), self.assertRaises((ValueError, AssertionError)):
                context_backend(invalid)

    def test_december_config_mixed_or_aliased_bodies_are_rejected(self) -> None:
        """Mixing validator generations, forging addresses or adding children needs review."""
        functions, sizes = self.december_fixture()
        legacy, _ = self.ignition_fixture()
        old = next(n for n in legacy if "8validate12validate_ref" in n)
        new = next(n for n in functions if "15ValidatedConfig12validate_ref" in n)
        child = next(n for n in functions if "18thresholds_ordered" in n)
        for extra in (old, child + "_helper", new.replace("Csl80SaAkDhWF_", "CsOther_")):
            with self.subTest(extra=extra), self.assertRaises(AssertionError):
                configuration_frames(
                    functions | {extra: (0x30000001, 4, 0)}, sizes | {0x30000000: 8}
                )
        with self.assertRaises(AssertionError):
            configuration_frames(functions | {new: functions[child]}, sizes)
        with self.assertRaises(AssertionError):
            configuration_frames(functions | {child: (1, 0, 0)}, sizes | {0: 0})

    def ignition_fixture(self) -> StackFixture:
        """Return literal schema7 configuration symbols and byte-sized frame metadata."""
        return load_fixture(STACK_FIXTURES / "config-stack-schema7.json")

    def test_ignition_capture_and_nested_children_remain_counted(self) -> None:
        """Each new child retains its simultaneously resident parent frames."""
        functions, sizes = self.ignition_fixture()
        baseline = configuration_frames(functions, sizes)
        self.assertEqual(baseline, 2296)
        for child_tokens, parent_tokens in (
            (
                ("12next_element", "27IgnitionWarningPresentation"),
                ("12next_element", "15AdvancedDisplay"),
            ),
            (
                ("15serialize_field", "27IgnitionWarningPresentation"),
                ("15serialize_field", "6Widget"),
            ),
            (("7Readout17compatible_widget",), ("8validate12validate_ref",)),
        ):
            child = next(
                a & ~1 for n, (a, _, _) in functions.items() if all(t in n for t in child_tokens)
            )
            parent = next(
                a & ~1 for n, (a, _, _) in functions.items() if all(t in n for t in parent_tokens)
            )
            changed = dict(sizes)
            changed[child] = 10000
            enlarged = configuration_frames(functions, changed)
            self.assertGreater(enlarged, baseline + 7000)
            changed[parent] += 1000
            self.assertEqual(configuration_frames(functions, changed), enlarged + 1000)

    def test_ignition_required_boundaries_fail_closed(self) -> None:
        """Missing metadata, missing symbols and distinct aliases reject every new boundary."""
        functions, sizes = self.ignition_fixture()
        for tokens in (
            ("12next_element", "27IgnitionWarningPresentation"),
            ("15serialize_field", "27IgnitionWarningPresentation"),
            ("7Readout17compatible_widget",),
        ):
            name = next(n for n in functions if all(t in n for t in tokens))
            address, length, section = functions[name]
            for fault in ("missing", "metadata", "ambiguous"):
                with self.subTest(tokens=tokens, fault=fault):
                    changed, metadata = dict(functions), dict(sizes)
                    if fault == "missing":
                        del changed[name]
                    elif fault == "metadata":
                        del metadata[address & ~1]
                    else:
                        changed[name + "distinct"] = (0x30000001, length, section)
                        metadata[0x30000000] = 8
                    with self.assertRaises(AssertionError):
                        configuration_frames(changed, metadata)

    def test_ignition_inlined_gauge_reoutline_is_counted_without_broad_exemption(self) -> None:
        """Only the exact source method may re-outline; its parent and metadata remain required."""
        functions, sizes = self.ignition_fixture()
        name = "_RNvMs0_NtCskEXN1BWdwEP_16dashboard_config10appearanceNtB5_5Gauge12valid_domain"
        functions[name] = (0x30000001, 4, 0)
        sizes[0x30000000] = 10000
        enlarged = configuration_frames(functions, sizes)
        parent = next(
            a & ~1 for n, (a, _, _) in functions.items() if "8validate12validate_ref" in n
        )
        sizes[parent] += 1000
        self.assertEqual(configuration_frames(functions, sizes), enlarged + 1000)
        del sizes[0x30000000]
        with self.assertRaisesRegex(AssertionError, "metadata"):
            configuration_frames(functions, sizes)
        sizes[0x30000000] = 8
        alias = name.replace("CskEXN1BWdwEP_", "CsOther_")
        functions[alias] = (0x30000005, 4, 0)
        sizes[0x30000004] = 8
        with self.assertRaisesRegex(AssertionError, "ambiguous"):
            configuration_frames(functions, sizes)
        del functions[alias]
        del functions[name]
        functions[name + "_unreviewed_child"] = (0x30000001, 4, 0)
        with self.assertRaisesRegex(AssertionError, "unreviewed config"):
            configuration_frames(functions, sizes)

    def test_ignition_shape_cannot_hide_missing_legacy_gauge_or_unknown_helpers(self) -> None:
        """Current shape detection preserves frozen schema requirements and rejects new helpers."""
        functions, sizes = self.ble_fixture()
        del functions[next(n for n in functions if "5Gauge5valid" in n)]
        with self.assertRaises(AssertionError):
            configuration_frames(functions, sizes)
        functions, sizes = self.ignition_fixture()
        for name in list(functions):
            if "27IgnitionWarningPresentation" in name:
                del functions[name]
        with self.assertRaises(AssertionError):
            configuration_frames(functions, sizes)
        functions, sizes = self.ignition_fixture()
        functions["dashboard_config_new_validation_child"] = (0x30000001, 4, 0)
        sizes[0x30000000] = 8
        with self.assertRaisesRegex(AssertionError, "unreviewed config"):
            configuration_frames(functions, sizes)

    def ble_fixture(self, name: str = "compact") -> StackFixture:
        return load_fixture(STACK_FIXTURES / f"ble-stack-{name}.json")

    def radio_bound(self, functions: dict[str, tuple[int, int, int]], sizes: dict[int, int]) -> int:
        result = radio_frames(functions, sizes)
        if result is None:
            self.fail("fixture must include radio stack paths")
        return result

    def test_ble_config_capture_and_large_fields_remain_counted(self) -> None:
        functions, sizes = self.ble_fixture()
        baseline = configuration_frames(functions, sizes)
        self.assertGreater(baseline, 0)
        for token in ("15decode_in_place4next", "15serialize_field"):
            address = next(
                a & ~1
                for n, (a, _, _) in functions.items()
                if token in n and "3ble11BleSettings" in n
            )
            changed = dict(sizes)
            changed[address] = 10000
            large = configuration_frames(functions, changed)
            self.assertGreater(large, baseline + 7000)
            child_token = "12next_element" if "decode" in token else token
            child = next(
                a & ~1 for n, (a, _, _) in functions.items() if child_token in n and "5ColorE" in n
            )
            changed[child] += 1000
            self.assertEqual(configuration_frames(functions, changed), large + 1000)
            del changed[address]
            with self.assertRaisesRegex(AssertionError, "metadata"):
                configuration_frames(functions, changed)
        functions["dashboard_config3ble7BlePeer5valid"] = (0x30000001, 4, 0)
        sizes[0x30000000] = 8
        with self.assertRaisesRegex(AssertionError, "unreviewed config"):
            configuration_frames(functions, sizes)

    def test_radio_capture_bound_and_legacy_record_compatibility(self) -> None:
        functions, sizes = self.ble_fixture()
        bound = self.radio_bound(functions, sizes)
        self.assertEqual(bound, 16856)
        self.assertIsNone(radio_frames(*self.orientation_fixture()))
        old = FrameAdmission(1, 2, 3, 4).to_record()
        new = FrameAdmission(1, 2, 3, 4, bound).to_record()
        self.assertNotIn("radio", old["bounds"])
        self.assertEqual(new["bounds"].pop("radio"), bound)
        self.assertEqual(old, new)
        for bad in (-1, True, 2**32):
            with self.assertRaises(AssertionError):
                FrameAdmission(1, 2, 3, 4, bad).to_record()

    def test_radio_named_frames_grow_or_reject_missing_and_ambiguous(self) -> None:
        functions, sizes = self.ble_fixture()
        baseline = self.radio_bound(functions, sizes)
        for token in (
            "9SecretKey6dh_key",
            "6Double6double",
            "7Pairing12handle_input",
            "23handle_security_channel",
            "6Serial8transact",
            "4init0",
        ):
            name = next(n for n in functions if token in n and "drop_glue" not in n)
            address, length, section = functions[name]
            for fault in ("growth", "metadata", "missing", "ambiguous"):
                changed = dict(functions)
                metadata = dict(sizes)
                if fault == "growth":
                    metadata[address & ~1] += 20000
                elif fault == "metadata":
                    del metadata[address & ~1]
                elif fault == "missing":
                    del changed[name]
                else:
                    changed[name + ".extra"] = (0x30000001, length, section)
                    metadata[0x30000000] = 4
                with self.subTest(token=token, fault=fault):
                    if fault == "growth":
                        self.assertGreater(self.radio_bound(changed, metadata), baseline + 10000)
                    else:
                        with self.assertRaises(AssertionError):
                            radio_frames(changed, metadata)
        # Symbol aliases must not count the same resident frame twice.
        name = next(n for n in functions if "9SecretKey6dh_key" in n)
        functions[name + ".alias"] = functions[name]
        self.assertEqual(radio_frames(functions, sizes), baseline)

    def test_partial_radio_symbols_cannot_silently_select_non_radio_admission(self) -> None:
        functions, sizes = self.ble_fixture()
        functions = {n: v for n, v in functions.items() if "radio_task_task" not in n}
        with self.assertRaisesRegex(AssertionError, "task poll"):
            radio_frames(functions, sizes)

    def test_radio_serial_poll_siblings_take_maximum_not_sum(self) -> None:
        functions, sizes = self.ble_fixture()
        transaction = next(a & ~1 for n, (a, _, _) in functions.items() if "6Serial8transact" in n)
        gap = next(a & ~1 for n, (a, _, _) in functions.items() if "6Serial3gap" in n)
        sizes[transaction] = 20000
        bound = self.radio_bound(functions, sizes)
        sizes[gap] = 20000
        self.assertEqual(radio_frames(functions, sizes), bound)
        sizes[gap] += 256
        self.assertEqual(radio_frames(functions, sizes), bound + 256)

    def test_radio_mutex_capture_counts_join_with_inlined_host_select(self) -> None:
        functions, sizes = self.ble_fixture("mutex")
        bound = self.radio_bound(functions, sizes)
        self.assertEqual(bound, 16656)
        name = next(n for n in functions if "4Join" in n and "Future4poll" in n)
        address = functions[name][0] & ~1
        sizes[address] += 1024
        self.assertEqual(radio_frames(functions, sizes), bound + 1024)
        del functions[name]
        with self.assertRaises(AssertionError):
            radio_frames(functions, sizes)

    def test_radio_reserve_is_additive_and_unchanged(self) -> None:
        budgets(0, 0, 0, 0, 65536, radio=65536 - 8192)
        with self.assertRaisesRegex(AssertionError, "radio.*8 KiB"):
            budgets(0, 0, 0, 0, 65536, radio=65536 - 8192 + 1)

    def test_radio_p256_014_actual_capture_is_admitted(self) -> None:
        # The reviewed 0.14 image inlines Double and splits field multiplication.
        # Requiring the old emitted Double/fe_mul incorrectly rejects this image.
        functions, sizes = self.ble_fixture("p256-014")
        # Hand-checked resident maximum: task4272 + connected4088 +
        # request1376 + input1560 + transition1440 + crypto4192 + allowance4096.
        self.assertEqual(self.radio_bound(functions, sizes), 21024)

    def test_radio_p256_014_boundaries_fail_closed_and_count_growth(self) -> None:
        functions, sizes = self.ble_fixture("p256-014")
        baseline = self.radio_bound(functions, sizes)
        boundaries = (
            ("trouble_host", "9SecretKey6dh_key"),
            ("trouble_host", "9SecretKey10public_key"),
            ("primeorder", "ProjectivePoint", "3Mul", "3mul"),
            ("primeorder", "EquationAIsMinusThree", "10add_assign"),
            ("primeorder", "LookupTable", "6select"),
            ("p256", "field_impl3add"),
            ("p256", "field_impl3sub"),
            ("p256", "field_impl17montgomery_reduce"),
            ("crypto_bigint", "18widening_mul_fixed"),
            ("elliptic_curve", "PublicKey", "15from_sec1_point"),
            ("primeorder", "AffinePoint", "10decompress"),
            ("p256", "FieldElement", "9from_repr"),
            ("subtle", "9black_box", "crypto_bigint"),
            ("crypto_bigint", "19mul_montgomery_form"),
            ("p256", "FieldElement", "5Field6invert"),
            ("crypto_bigint", "28lincomb_int_reduce_shift_mod"),
            ("crypto_bigint", "24lincomb_int_reduce_shift"),
            ("crypto_bigint", "11lincomb_int"),
            ("trouble_host", "8RxRunner", "9run_inner"),
            ("trouble_host", "13ControlRunner", "9run_inner0"),
            ("trouble_host", "23handle_security_channel"),
            ("trouble_host", "7Pairing12handle_input"),
            ("trouble_host", "10peripheral", "7Pairing10transition"),
            ("trouble_host", "16request_security"),
            ("embassy_futures", "3ble17connection_events", "Future4poll"),
            ("pico25tasks3ble", "6Serial7receive"),
            ("pico25tasks3ble", "6Serial8transact"),
            ("pico25tasks3ble", "6Serial3gap"),
            ("5cyw43", "6Runner", "2rx"),
            ("5cyw43", "6Runner", "4init0"),
        )
        for tokens in boundaries:
            name = next(
                n for n in functions if "drop_glue" not in n and all(token in n for token in tokens)
            )
            address, length, section = functions[name]
            for fault in ("missing", "metadata", "ambiguous", "growth", "alias"):
                changed, metadata = dict(functions), dict(sizes)
                if fault == "missing":
                    del changed[name]
                elif fault == "metadata":
                    del metadata[address & ~1]
                elif fault == "ambiguous":
                    changed[name + ".extra"] = (0x30000001, length, section)
                    metadata[0x30000000] = 4
                elif fault == "growth":
                    metadata[address & ~1] += 30000
                else:
                    changed[name + ".alias"] = functions[name]
                with self.subTest(tokens=tokens, fault=fault):
                    if fault == "growth":
                        self.assertGreater(self.radio_bound(changed, metadata), baseline + 10000)
                    elif fault == "alias":
                        self.assertEqual(self.radio_bound(changed, metadata), baseline)
                    else:
                        with self.assertRaises(AssertionError):
                            radio_frames(changed, metadata)

    def test_radio_p256_014_crypto_siblings_take_maximum_not_sum(self) -> None:
        functions, original = self.ble_fixture("p256-014")
        # Child frames below are literal values from the independent emitted review.
        # Equalize alternative resident paths, then make the second path larger.
        for first, second, adjustment in (
            ("9SecretKey6dh_key", "9SecretKey10public_key", 0),
            ("10add_assign", "6select", 72),  # add+wide160 vs lookup+sub88
            ("19mul_montgomery_form", "9from_repr", -12),  # from_repr calls subtle12
            ("28lincomb_int_reduce_shift_mod", "24lincomb_int_reduce_shift", 0),
        ):
            sizes = dict(original)
            a = next(a & ~1 for n, (a, _, _) in functions.items() if first in n)
            b = next(
                a & ~1
                for n, (a, _, _) in functions.items()
                if second in n and (second != "6select" or "LookupTable" in n)
            )
            sizes[a] = 20000
            bound = self.radio_bound(functions, sizes)
            sizes[b] = 20000 + adjustment
            with self.subTest(first=first, second=second):
                self.assertEqual(self.radio_bound(functions, sizes), bound)
                sizes[b] += 256
                self.assertEqual(self.radio_bound(functions, sizes), bound + 256)

    def test_radio_crypto_shapes_cannot_be_mixed(self) -> None:
        modern, modern_sizes = self.ble_fixture("p256-014")
        legacy, legacy_sizes = self.ble_fixture()
        for source, metadata, destination, destination_sizes, tokens in (
            (legacy, legacy_sizes, modern, modern_sizes, ("6Double6double",)),
            (legacy, legacy_sizes, modern, modern_sizes, ("6fe_mul",)),
            (modern, modern_sizes, legacy, legacy_sizes, ("field_impl17montgomery_reduce",)),
            (modern, modern_sizes, legacy, legacy_sizes, ("28lincomb_int_reduce_shift_mod",)),
        ):
            name = next(n for n in source if all(token in n for token in tokens))
            changed, sizes = dict(destination), dict(destination_sizes)
            address = source[name][0] & ~1
            changed[name] = source[name]
            sizes[address] = metadata[address]
            with self.subTest(tokens=tokens), self.assertRaisesRegex(AssertionError, "mixed"):
                radio_frames(changed, sizes)

    def slot_fixture(self) -> StackFixture:
        rows = [line.split(maxsplit=2) for line in SLOT_CAPTURE.splitlines() if line]
        return (
            {n: (int(a, 16) | 1, 4, 0) for a, _, n in rows},
            {int(a, 16): int(size) for a, size, _ in rows},
        )

    def orientation_fixture(self) -> StackFixture:
        # Literal linked symbols/.stack_sizes from ELF SHA in this fixture.
        return load_fixture(STACK_FIXTURES / "orientation-stack-demo280.json")

    def test_orientation_capture_inlined_widget_and_exact_children(self) -> None:
        functions, sizes = self.orientation_fixture()
        self.assertEqual(configuration_frames(functions, sizes), 2288)
        self.assertFalse(any("12next_element" in n and "6WidgetE" in n for n in functions))
        # Parent-frame growth is always included, without relaxing reserves.
        loader = next(a & ~1 for n, (a, _, _) in functions.items() if "12load_at_boot" in n)
        sizes[loader] += 4096
        self.assertEqual(configuration_frames(functions, sizes), 6384)

    def test_orientation_serializer_folded_secondary_keeps_widget_parent(self) -> None:
        functions, sizes = self.orientation_fixture()
        child = next(
            a & ~1
            for n, (a, _, _) in functions.items()
            if "15serialize_field" in n and "11orientation11Orientation" in n
        )
        # Frozen ELF 0x1004888a in Widget calls this shared enum serializer.
        # Growing the child must retain loader1280 + canonical56 + Widget72,
        # plus the160-byte conservative startup-helper sum.
        sizes[child] = 4096
        self.assertEqual(configuration_frames(functions, sizes), 5664)
        # If LLVM retains both names for that address, do not double-count it.
        functions["dashboard_config_15serialize_field_9Secondary"] = (child | 1, 4, 0)
        self.assertEqual(configuration_frames(functions, sizes), 5664)

    def test_orientation_required_boundaries_fail_missing_ambiguous_or_metadata(self) -> None:
        functions, sizes = self.orientation_fixture()
        for tokens in [
            ("12load_at_boot",),
            ("15decode_in_place4next", "11Orientation"),
            ("15serialize_field", "11Orientation"),
            ("9Placement11occupied_in",),
            ("12next_element", "15AdvancedDisplay"),
            ("12next_element", "15WarningSettings"),
        ]:
            name = next(n for n in functions if all(t in n for t in tokens))
            address, length, section = functions[name]
            for fault in ("missing", "metadata", "ambiguous"):
                changed = dict(functions)
                frames = dict(sizes)
                if fault == "missing":
                    del changed[name]
                elif fault == "metadata":
                    del frames[address & ~1]
                else:
                    changed[name + ".extra"] = (0x30000001, length, section)
                    frames[0x30000000] = 4
                with self.subTest(tokens=tokens, fault=fault), self.assertRaises(AssertionError):
                    configuration_frames(changed, frames)
        for token in ("12next_element_6WidgetE", "15serialize_field_9Secondary"):
            changed = dict(functions)
            frames = dict(sizes)
            changed["dashboard_config_" + token] = (0x30000001, 4, 0)
            frames[0x30000000] = 4096
            self.assertGreater(configuration_frames(changed, frames), 4096)
            changed["dashboard_config_" + token + ".other"] = (0x30000005, 4, 0)
            frames[0x30000004] = 4
            with self.assertRaisesRegex(AssertionError, "ambiguous"):
                configuration_frames(changed, frames)
        functions["dashboard_config_orientation_unreviewed_child"] = (0x30000001, 4, 0)
        sizes[0x30000000] = 8
        with self.assertRaisesRegex(AssertionError, "unreviewed config stack helpers"):
            configuration_frames(functions, sizes)

    def test_exact_startup_helpers_count_and_reject_drift(self) -> None:
        functions, sizes = self.slot_fixture()
        baseline = configuration_frames(functions, sizes)
        for index, (name, ceiling) in enumerate(REVIEWED_STARTUP_FRAMES.items()):
            name = name.replace("Cs_", "CsReviewed_")
            address = 0x11000000 + index * 1024
            functions[name] = (address | 1, 42, 0)
            sizes[address] = ceiling
        self.assertEqual(configuration_frames(functions, sizes), baseline + 160)
        for name in list(functions):
            if "CsReviewed_" not in name:
                continue
            address = functions[name][0] & ~1
            old = sizes[address]
            for invalid in [old + 4, -1, True, None]:
                # Deliberately corrupt the typed fixture at its runtime boundary.
                with patch.dict(sizes, {address: invalid}), self.assertRaises(AssertionError):
                    configuration_frames(functions, sizes)
            del sizes[address]
            with self.assertRaises(AssertionError):
                configuration_frames(functions, sizes)
            sizes[address] = old
            entry = functions.pop(name)
            functions[name + "unreviewed"] = entry
            with self.assertRaises(AssertionError):
                configuration_frames(functions, sizes)
            del functions[name + "unreviewed"]
            functions[name] = entry
            functions[name.replace("CsReviewed_", "CsOther_")] = (address + 513, 42, 0)
            with self.assertRaises(AssertionError):
                configuration_frames(functions, sizes)
            del functions[name.replace("CsReviewed_", "CsOther_")]

    def guarded_fixture(self) -> StackFixture:
        functions, sizes = self.slot_fixture()
        replacements = {
            "12WidgetColors12invalid_role": (
                "_RINvMs7_NtCsfF7AG8So2wt_16dashboard_config10appearanceNtB6_12WidgetColors19visit_invalid_rolesNCINvNtB8_8validate16visit_validationNCNvB1z_12validate_ref0Es8_0EB8_",
                140,
            ),
            "4fuel13stoichiometry": (
                "_RINvNtCsfF7AG8So2wt_16dashboard_config4fuel19visit_stoichiometryNCINvNtB4_8validate16visit_validationNCNvB15_12validate_ref0Esc_0EB4_",
                24,
            ),
        }
        for token, (new, frame) in replacements.items():
            old = next(n for n in functions if token in n)
            address, length, section = functions.pop(old)
            functions[new] = (address, length, section)
            sizes[address & ~1] = frame
        adapter = next(
            a & ~1 for n, (a, _, _) in functions.items() if "8validate12validate_ref" in n
        )
        sizes[adapter] = 288
        return functions, sizes

    def test_guarded_helpers_embedding_adapter_name_are_counted_as_siblings(self) -> None:
        functions, sizes = self.guarded_fixture()
        self.assertEqual(configuration_frames(functions, sizes), 1292)
        color = next(a & ~1 for n, (a, _, _) in functions.items() if "19visit_invalid_roles" in n)
        fuel = next(a & ~1 for n, (a, _, _) in functions.items() if "19visit_stoichiometry" in n)
        sizes[color] = 2000
        self.assertEqual(configuration_frames(functions, sizes), 3056)
        sizes[fuel] = 2400
        # loader768 + adapter288 + max(colour2000, fuel2400), not their sum.
        self.assertEqual(configuration_frames(functions, sizes), 3456)

    def test_guarded_helpers_require_exact_symbols_metadata_and_review_new_outlining(self) -> None:
        functions, sizes = self.guarded_fixture()
        for token in ["8validate12validate_ref", "19visit_invalid_roles", "19visit_stoichiometry"]:
            name = next(n for n in functions if token in n)
            without_symbol = dict(functions)
            del without_symbol[name]
            with self.assertRaisesRegex(AssertionError, "missing or ambiguous"):
                configuration_frames(without_symbol, sizes)
            without_frame = dict(sizes)
            del without_frame[functions[name][0] & ~1]
            with self.assertRaisesRegex(AssertionError, "missing config frame metadata"):
                configuration_frames(functions, without_frame)
        # A newly outlined visitor is not silently exempted as a validation helper.
        functions["dashboard_config8validate16visit_validation"] = (1, 4, 0)
        sizes[0] = 2000
        with self.assertRaisesRegex(AssertionError, "unreviewed config stack helpers"):
            configuration_frames(functions, sizes)

    def test_v4_visitors_led_history_and_serializer_children_are_counted(self) -> None:
        functions, sizes = self.slot_fixture()
        old = next(n for n in functions if "12next_elementA" in n)
        address, _, _ = functions.pop(old)
        functions["dashboard_config_15decode_in_place4nextA_13ChannelSource"] = (address, 4, 0)
        sizes[address & ~1] = 760
        additions = {
            "12next_element_15AdvancedDisplay": 384,
            "12next_element_13PeakSelection": 16,
            "12next_element_8Priority": 16,
            "12next_elementb": 8,
            "15decode_in_place4nextAtj8_": 56,
            "15decode_in_place4nextb": 8,
            "15decode_in_place4next_11LedSettings": 80,
            "12next_element_10LedPattern": 32,
            "15serialize_fieldAtj8_": 40,
            "15serialize_field_11LedSettings": 16,
            "15serialize_field_10LedPattern": 40,
            "15serialize_fieldb": 8,
            "15serialize_field_7Readout": 8,
            "15serialize_field_9Secondary": 8,
            "15serialize_field_13PeakSelection": 8,
        }
        for i, (name, size) in enumerate(additions.items()):
            address = 0x30000000 + 4 * i
            functions["dashboard_config_" + name] = (address | 1, 4, 0)
            sizes[address] = size
        # Existing loader768 + v4 source array760 + element72 + scalar16.
        self.assertEqual(configuration_frames(functions, sizes), 1616)
        child = next(a & ~1 for n, (a, _, _) in functions.items() if "15AdvancedDisplay" in n)
        sizes[child] = 2000
        self.assertEqual(configuration_frames(functions, sizes), 3100)
        # A newly emitted primitive remains a checked child, not an exemption.
        missing = dict(sizes)
        del missing[child]
        with self.assertRaisesRegex(AssertionError, "missing config frame metadata"):
            configuration_frames(functions, missing)

    def test_runtime_generic_snapshot_is_not_a_boot_config_child(self) -> None:
        functions, sizes = self.slot_fixture()
        # Exact new runtime symbol, whose generic config pointee appears in its name.
        owner = "_RNvMs6_NtCsd7SjC8HJ0mV_14dashboard_core11acquisitionINtB5_16AcquisitionOwnerRNtNtCsfF7AG8So2wt_16dashboard_config8validate15ValidatedConfigE8snapshotB7_"
        functions[owner] = (1, 4, 0)
        sizes[0] = 8
        self.assertEqual(configuration_frames(functions, sizes), 1292)
        # The exemption is one runtime method, not the owner type or config module.
        functions[owner.replace("E8snapshot", "E6new_op")] = (9, 4, 0)
        sizes[8] = 8
        with self.assertRaisesRegex(AssertionError, "unreviewed config stack helpers"):
            configuration_frames(functions, sizes)

    def test_slot_capture_counts_nested_children_and_sibling_maximum(self) -> None:
        functions, sizes = self.slot_fixture()
        # 768 loader + 296 Widget + 144 warning + 48 text + 36 UTF-8.
        self.assertEqual(configuration_frames(functions, sizes), 1292)
        # A larger alternate source-array child must compete with that branch.
        source = next(a for n, (a, _, _) in functions.items() if "next_elementA" in n)
        sizes[source & ~1] = 1000
        self.assertEqual(configuration_frames(functions, sizes), 1856)

    def test_each_required_slot_child_needs_a_symbol_and_frame(self) -> None:
        functions, sizes = self.slot_fixture()
        for name, (address, _, _) in functions.items():
            with self.subTest(name=name):
                without_frame = sizes.copy()
                del without_frame[address & ~1]
                with self.assertRaisesRegex(AssertionError, "missing config frame metadata"):
                    configuration_frames(functions, without_frame)
                without_symbol = functions.copy()
                del without_symbol[name]
                with self.assertRaisesRegex(AssertionError, "missing or ambiguous"):
                    configuration_frames(without_symbol, sizes)

    def test_emitted_seed_and_fallback_frames_are_counted(self) -> None:
        for symbol, frame, expected in (
            ("dashboard_config_ConfigSeed_visit_seq", 64, 1356),
            ("dashboard_config_VecSeed_6Widget_visit_seq", 64, 1356),
            ("dashboard_config_19fill_default_config", 2000, 2824),
        ):
            with self.subTest(symbol=symbol):
                functions, sizes = self.slot_fixture()
                functions[symbol] = (1, 4, 0)
                with self.assertRaisesRegex(AssertionError, "missing config frame metadata"):
                    configuration_frames(functions, sizes)
                sizes[0] = frame
                self.assertEqual(configuration_frames(functions, sizes), expected)

    def test_outlined_decode_wraps_canonical_and_validation_too(self) -> None:
        functions, sizes = self.slot_fixture()
        functions["dashboard_config_19decode_current_into"] = (1, 4, 0)
        sizes[0] = 64
        validator = next(a for n, (a, _, _) in functions.items() if "12validate_ref" in n)
        sizes[validator & ~1] = 2000
        self.assertEqual(configuration_frames(functions, sizes), 2964)

    def test_emitted_validation_children_require_metadata_and_count_with_parent(self) -> None:
        for symbol in (
            "_RNvNtCsfF7AG8So2wt_16dashboard_config8controls17validate_controls",
            "_RNvNtCsfF7AG8So2wt_16dashboard_config8validate10text_valid",
        ):
            for frame in (None, 9000):
                with self.subTest(symbol=symbol, frame=frame):
                    functions, sizes = self.slot_fixture()
                    functions[symbol] = (0x20000001, 4, 0)
                    if frame is None:
                        with self.assertRaisesRegex(
                            AssertionError, "missing config frame metadata"
                        ):
                            configuration_frames(functions, sizes)
                    else:
                        sizes[0x20000000] = frame
                        # Loader 768 + validator 200 + its emitted child 9000.
                        self.assertEqual(configuration_frames(functions, sizes), 9968)

    def test_unreviewed_validation_descendants_cannot_hide_by_module_or_name(self) -> None:
        for suffix in (
            "8validate8in_range",
            "8controls13ControlAction10allowed_on",
            "10appearance5Color9luminance",
            "7catalog14minimum_period",
            "5model7Channel13freshness_cap",
            "4fuel10new_helper",
        ):
            for frame in (None, 9000):
                with self.subTest(suffix=suffix, frame=frame):
                    functions, sizes = self.slot_fixture()
                    functions["_RNvNtCsfF7AG8So2wt_16dashboard_config" + suffix] = (1, 4, 0)
                    if frame is not None:
                        sizes[0] = frame
                    with self.assertRaisesRegex(AssertionError, "unreviewed config stack helpers"):
                        configuration_frames(functions, sizes)

    def test_explicit_runtime_comparisons_and_bounded_panic_formatting(self) -> None:
        functions, sizes = self.slot_fixture()
        runtime = (
            "_RNvXsS_NtCsfF7AG8So2wt_16dashboard_config5modelNtB5_14DisplayOptions"
            "NtNtCs6m2Zc6X1WBq_4core3cmp9PartialEq2eq"
        )
        functions[runtime] = (1, 4, 0)
        # This comparator belongs to the dashboard runtime, not boot loading.
        self.assertEqual(configuration_frames(functions, sizes), 1292)
        debug = (
            "_RNvXsh_NtCsfF7AG8So2wt_16dashboard_config8validateNtB5_15ValidationError"
            "NtNtCs6m2Zc6X1WBq_4core3fmt5Debug3fmt"
        )
        functions[debug] = (101, 4, 0)
        with self.assertRaisesRegex(AssertionError, "missing config frame metadata"):
            configuration_frames(functions, sizes)
        sizes[100] = 80
        self.assertEqual(configuration_frames(functions, sizes), 1292)
        sizes[100] = 9000
        with self.assertRaisesRegex(AssertionError, "config panic formatting frame"):
            configuration_frames(functions, sizes)

    def test_aliases_deduplicate_but_unknown_or_ambiguous_paths_fail(self) -> None:
        functions, sizes = self.slot_fixture()
        name = next(n for n in functions if "12load_at_boot" in n)
        functions[name + ".alias"] = functions[name]
        self.assertEqual(configuration_frames(functions, sizes), 1292)
        functions[name + ".alias"] = (1, 4, 0)
        sizes[0] = 64
        with self.assertRaisesRegex(AssertionError, "ambiguous"):
            configuration_frames(functions, sizes)
        del functions[name + ".alias"]
        functions["dashboard_config_decode_in_place_unreviewed_child"] = (1, 4, 0)
        with self.assertRaisesRegex(AssertionError, "unreviewed config stack helpers"):
            configuration_frames(functions, sizes)

    def test_outlined_future_body_cannot_hide_behind_small_poll_shim(self) -> None:
        functions = {
            "TaskStorage_dashboard_task_4poll": (101, 1, 0),
            "dashboard_task_body": (201, 1, 0),
            "dashboard_task_alias": (201, 1, 0),
            "dashboard_task_write_in_place": (301, 1, 0),
        }
        self.assertEqual(task_frames(functions, {100: 16, 200: 17936}, "dashboard_task"), 17952)
        with self.assertRaises(AssertionError):
            task_frames(functions, {100: 16}, "dashboard_task")
        with self.assertRaises(AssertionError):
            task_frames({}, {}, "dashboard_task")

    def test_metadata_decodes_thumb_addresses_and_variable_sizes(self) -> None:
        self.assertEqual(frames(struct.pack("<I", 0x10000101) + b"\xac\x02"), {0x10000100: 300})

    def test_metadata_rejects_truncation_overflow_and_conflicting_duplicates(self) -> None:
        for data in (
            b"",
            b"abc",
            struct.pack("<I", 1),
            struct.pack("<I", 1) + b"\x80",
            struct.pack("<I", 1) + b"\xff\xff\xff\xff\x10",
            struct.pack("<I", 1) + b"\x80\x00",
            struct.pack("<IBIB", 1, 2, 1, 3),
        ):
            with self.subTest(data=data), self.assertRaises(AssertionError):
                frames(data)

    def test_original_overflow_and_incomplete_helper_fix_are_rejected(self) -> None:
        for poll, constructor in ((38576, 0), (22528, 31808), (5400, 31520)):
            with self.subTest(poll=poll), self.assertRaises(AssertionError):
                budgets(50344, poll + constructor + 1024, 10056, 30000, 68648)

    def test_boot_nested_decode_regression_is_rejected(self) -> None:
        with self.assertRaises(AssertionError):
            budgets(87124, 25456, 10056, 30000, 68648)

    def test_final_candidate_and_exact_reserve_boundaries(self) -> None:
        budgets(50344, 25456, 10056, 30000, 68648)
        budgets(65536 - 8192, 32768 - 4096, 32768 - 4096, 65536 - 8192, 65536)
        for boot, construct, runtime, dashboard, headroom in (
            (65536 - 8192 + 1, 0, 0, 0, 65536),
            (0, 32768 - 4096 + 1, 0, 0, 65536),
            (0, 0, 32768 - 4096 + 1, 0, 65536),
            (0, 0, 0, 65536 - 8192 + 1, 65536),
        ):
            with self.assertRaises(AssertionError):
                budgets(boot, construct, runtime, dashboard, headroom)


class PublicationFrames(unittest.TestCase):
    def test_outlined_publication_counts_nested_snapshot_helpers_and_requires_metadata(
        self,
    ) -> None:
        from check_stack_budget import publication_frames

        functions = {
            "pico2_tasks_acquisition_publish_snapshot": (0x101, 4, 0),
            "dashboard_core_AcquisitionModel_8snapshot": (0x201, 4, 0),
            "dashboard_core_SensorState_22snapshot_with_identity": (0x301, 4, 0),
        }
        # Literal cache5-vehicle280-traced nested frames.
        sizes = {0x100: 3792, 0x200: 4400, 0x300: 168}
        self.assertEqual(publication_frames(functions, sizes), 8360)
        for address in sizes:
            reduced = dict(sizes)
            del reduced[address]
            with self.assertRaisesRegex(AssertionError, "missing publication frame metadata"):
                publication_frames(functions, reduced)

        for name in list(functions)[:2]:
            without = dict(functions)
            del without[name]
            with self.assertRaisesRegex(
                AssertionError, "missing or ambiguous publication boundary"
            ):
                publication_frames(without, sizes)


class OwnerPublicationFrames(unittest.TestCase):
    def test_fixed_variants_and_measured_source_origin_children_are_counted(self) -> None:
        from check_stack_budget import constructor_frames

        functions = {
            "dashboard_core_PreparedVehicle_16assemble_variant_const_true": (0x101, 4, 0),
            "dashboard_core_PreparedVehicle_16assemble_variant_const_false": (0x201, 4, 0),
            "dashboard_core_PreparedSession_16assemble_variant_const_true": (0x301, 4, 0),
            "dashboard_core_OriginIssuer_5issue": (0x401, 4, 0),
            "dashboard_config_7catalog_14resolve_source": (0x501, 4, 0),
            "dashboard_config_7catalog_10definition": (0x601, 4, 0),
        }
        sizes = {0x100: 20000, 0x200: 20000, 0x300: 200, 0x400: 8, 0x500: 72, 0x600: 52}
        # Both siblings remain in the conservative address sum.
        self.assertEqual(constructor_frames(functions, sizes), 40332)
        for address in sizes:
            reduced = dict(sizes)
            del reduced[address]
            with (
                self.subTest(missing=address),
                self.assertRaisesRegex(AssertionError, "constructor frame metadata"),
            ):
                constructor_frames(functions, reduced)
            increased = dict(sizes)
            increased[address] += 32
            self.assertEqual(constructor_frames(functions, increased), 40364)

    def test_borrowed_initialization_and_constant_base_frames_require_metadata(self) -> None:
        from check_stack_budget import constructor_frames

        functions = {
            "dashboard_core_AcquisitionOwner_session_base": (0x101, 4, 0),
            "dashboard_core_AcquisitionOwner_initialize_for_session": (0x201, 4, 0),
            "dashboard_core_AcquisitionOwner_configured_sources": (0x301, 4, 0),
            "dashboard_core_AcquisitionOwner_initialize_bound_policy": (0x401, 4, 0),
            "dashboard_core_RuleEngineState_initialize_bound_policy": (0x501, 4, 0),
            "dashboard_core_PreparedSession_construction_base": (0x601, 4, 0),
            "dashboard_core_Session_initialize_measurements": (0x701, 4, 0),
            "dashboard_core_AcquisitionState_4base": (0x801, 4, 0),
        }
        sizes = {address & ~1: 32 for address, _, _ in functions.values()}
        self.assertEqual(constructor_frames(functions, sizes), 256)
        for address in sizes:
            reduced = dict(sizes)
            del reduced[address]
            with (
                self.subTest(missing=address),
                self.assertRaisesRegex(AssertionError, "constructor frame metadata"),
            ):
                constructor_frames(functions, reduced)

    def test_demo_and_unavailable_constructor_boundary_is_counted_and_requires_metadata(
        self,
    ) -> None:
        from check_stack_budget import constructor_frames

        functions = {"pico2_tasks_acquisition_configured_model": (0x101, 4, 0)}
        self.assertEqual(constructor_frames(functions, {0x100: 24000}), 24000)
        with self.assertRaisesRegex(AssertionError, "missing constructor frame metadata"):
            constructor_frames(functions, {})

    def test_prepared_session_assembly_is_counted_and_requires_metadata(self) -> None:
        from check_stack_budget import constructor_frames

        functions = {"dashboard_core_diagnostics_session_PreparedSession_8assemble": (0x101, 4, 0)}
        self.assertEqual(constructor_frames(functions, {0x100: 17000}), 17000)
        with self.assertRaisesRegex(AssertionError, "missing constructor frame metadata"):
            constructor_frames(functions, {})

    def test_whole_vehicle_preparation_and_assembly_are_counted(self) -> None:
        from check_stack_budget import constructor_frames

        functions = {
            "dashboard_core_diagnostics_service_PreparedVehicle_8assemble": (0x101, 4, 0),
            "dashboard_core_diagnostics_service_Vehicle_13prepare_inner": (0x201, 4, 0),
        }
        self.assertEqual(constructor_frames(functions, {0x100: 20000, 0x200: 400}), 20400)
        for address in [0x100, 0x200]:
            reduced = {0x100: 20000, 0x200: 400}
            del reduced[address]
            with self.assertRaisesRegex(AssertionError, "missing constructor frame metadata"):
                constructor_frames(functions, reduced)

    def fixture(self) -> StackFixture:
        functions = {
            "pico2_tasks_acquisition_publish_snapshot": (0x101, 4, 0),
            "dashboard_core_AcquisitionOwner_8snapshot": (0x201, 4, 0),
            "dashboard_core_AcquisitionState_8snapshot": (0x301, 4, 0),
            "dashboard_core_SensorState_22snapshot_with_identity": (0x401, 4, 0),
            "dashboard_core_Session_8snapshot": (0x501, 4, 0),
        }
        return functions, {0x100: 100, 0x200: 8, 0x300: 4000, 0x400: 168, 0x500: 16}

    def test_owner_and_storage_nested_frames_include_forwarders_once(self) -> None:
        from check_stack_budget import publication_frames

        functions, sizes = self.fixture()
        functions["dashboard_core_Vehicle_8snapshot"] = functions[
            "dashboard_core_Session_8snapshot"
        ]
        self.assertEqual(publication_frames(functions, sizes), 4292)

    def test_owner_storage_boundaries_and_every_frame_fail_closed(self) -> None:
        from check_stack_budget import publication_frames

        functions, sizes = self.fixture()
        for name in list(functions)[:3]:
            without = dict(functions)
            del without[name]
            with (
                self.subTest(missing=name),
                self.assertRaisesRegex(AssertionError, "publication boundary"),
            ):
                publication_frames(without, sizes)
            duplicate = dict(functions)
            duplicate[name + "_other_instance"] = (0x601, 4, 0)
            with (
                self.subTest(ambiguous=name),
                self.assertRaisesRegex(AssertionError, "publication boundary"),
            ):
                publication_frames(duplicate, sizes)
        for address in sizes:
            without_frame = dict(sizes)
            del without_frame[address]
            with (
                self.subTest(metadata=address),
                self.assertRaisesRegex(AssertionError, "publication frame metadata"),
            ):
                publication_frames(functions, without_frame)

    def test_emitted_owner_storage_policy_constructors_all_require_metadata(self) -> None:
        from check_stack_budget import constructor_frames

        functions = {
            "pico2_configured_vehicle": (0x101, 4, 0),
            "dashboard_core_AcquisitionOwner_with_configuration": (0x201, 4, 0),
            "dashboard_core_AcquisitionState_with_policy": (0x301, 4, 0),
            "dashboard_core_RuleEngineState_3new": (0x401, 4, 0),
            "dashboard_core_Session_new_inner": (0x501, 4, 0),
        }
        sizes = {0x100: 100, 0x200: 80, 0x300: 200, 0x400: 40, 0x500: 10}
        self.assertEqual(constructor_frames(functions, sizes), 430)
        functions["dashboard_core_Vehicle_configured"] = functions[
            "dashboard_core_Session_new_inner"
        ]
        self.assertEqual(constructor_frames(functions, sizes), 430)
        for address in sizes:
            without = dict(sizes)
            del without[address]
            with (
                self.subTest(metadata=address),
                self.assertRaisesRegex(AssertionError, "constructor frame metadata"),
            ):
                constructor_frames(functions, without)


if __name__ == "__main__":
    unittest.main()
