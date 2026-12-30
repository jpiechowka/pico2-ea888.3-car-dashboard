//! Exact reviewed LLVM 23 symbol identities and byte ceilings. Keep each complete
//! identity, including copy suffixes and Rust v0 back-references.
use alloc::collections::{BTreeMap, BTreeSet};

use super::Scope;

/// Accepted optional startup helpers and inclusive maximum frame bytes.
pub(super) const STARTUP:&[(&str,u32)]=&[("_RNvMs1_NtCs_16dashboard_config13startup_assetNtB5_9Validator3new", 16),
("_RNvNtCs_16dashboard_config13startup_asset6u32_at", 16),
("_RINvNtCs_4core9panicking13assert_failedNtNtCs_16dashboard_config11orientation8GeometryBM_ECs_14dashboard_core", 32),
("_RNvMNtCs_16dashboard_config13startup_assetNtB2_5Asset5frame", 32),
("_RNvNtCs_16dashboard_config13startup_asset10crc_update", 32),
("_RINvNtCs_4core6result13unwrap_failedNtNtNtB4_3str5error9Utf8ErrorECs_16dashboard_config", 16),
("_RINvNtCs_4core6result13unwrap_failedNtNtCs_16dashboard_config8validate15ValidationErrorEBN_", 16)];
/// Shared formatting adapters with exact code lengths and emitted frame sizes in bytes.
pub(super) const SHARED: &[(&str, (u32, u32))] = &[
    ("_RNvXs1g_NtCs_4core3fmtRjNtB6_5Debug3fmtCs_5pico2", (332, 40)),
    ("_RNvXsZ_NtNtCs_4core3fmt3numjNtB7_5Debug3fmt", (328, 40)),
    (
        "_RNvXsR_NtCs_4core6optionINtB5_6OptionhENtNtB7_3fmt5Debug3fmtCs_5pico2",
        (82, 24),
    ),
    (
        "_RNvXsR_NtCs_4core6optionINtB5_6OptiontENtNtB7_3fmt5Debug3fmtCs_5pico2",
        (82, 24),
    ),
];
/// Normalized snapshot boundary after checking the raw emitter and source module.
pub(super) const SNAPSHOT:&str="_RNvMs8_NtCs_14dashboard_core11acquisitionINtB5_16AcquisitionOwnerRNtNtCs_16dashboard_config8validate15ValidatedConfigE8snapshotB7_";
/// Additional linked startup helper present only with the approved custom asset.
pub(super) const HEADER: &str = "_RNvMNtCs_16dashboard_config13startup_assetNtB2_5Asset6header";
/// Required configuration methods other than the snapshot and generic instantiations.
const REQUIRED:&[&str]=&["_RINvNtCs_4core9panicking13assert_failedINtNtB4_6result6ResultuNtNtCs_16dashboard_config8validate15ValidationErrorEBM_EB1d_",
"_RINvNtCs_4core9panicking13assert_failedNtNtCs_16dashboard_config11orientation8GeometryBM_ECs_14dashboard_core",
"_RINvNtCs_8postcard3ser21serialize_with_flavorNtNtCs_16dashboard_config5model6ConfigNtNtBW_5codec7CompareuEBW_",
"_RINvXs_NtNtCs_8postcard3ser10serializerQINtB5_10SerializerNtNtCs_16dashboard_config5codec7CompareENtNtCs_10serde_core3ser10Serializer25serialize_newtype_variantNtNtB19_5model5BlendEB19_",
"_RNvMs2_NtCs_16dashboard_config8validateNtB5_15ValidatedConfig12validate_ref",
"_RNvMs_NtNtCs_16dashboard_config8validate4slotNtB4_10ConfigSlot12load_at_boot",
"_RNvNtCs_16dashboard_config13startup_asset10crc_update",
"_RNvNtCs_16dashboard_config13startup_asset6u16_at",
"_RNvNtCs_16dashboard_config8validate18thresholds_ordered",
"_RNvNtNtCs_4core3str8converts9from_utf8"];
/// Reviewed deserialize, serialize and field-reader prefixes with all required specializations.
const GENERIC:&[(&str,&[&str])]=&[("_RINvYINtNtNtCs_8postcard2de12deserializer9SeqAccessNtNtB8_7flavors5SliceENtNtCs_10serde_core2de9SeqAccess12next_element",&[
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
]),
("_RINvXs5_NtNtCs_8postcard3ser10serializerQINtB6_10SerializerNtNtCs_16dashboard_config5codec7CompareENtNtCs_10serde_core3ser15SerializeStruct15serialize_field",&[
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
]),
("_RINvNtNtCs_16dashboard_config5codec15decode_in_place4next",&[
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
])];
/// Complete debug helper inventory after replacing numeric copy suffixes.
pub(super) const DEBUG:&[&str]=&[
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
];

/// Build the required normalized configuration inventory for a linked `custom` startup helper.
/// Return the expected name set.
///
/// A missing or extra current configuration helper invalidates the recorded inventory. See
/// [`current_inventory`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/config.rs).
pub(super) fn required(custom: bool) -> BTreeSet<String> {
    let mut result: BTreeSet<_> = REQUIRED.iter().copied().chain([SNAPSHOT]).map(String::from).collect();
    if custom {
        let _added = result.insert(HEADER.into());
    }
    for &(prefix, suffixes) in GENERIC {
        result.extend(suffixes.iter().map(|suffix| format!("{prefix}{suffix}")));
    }
    result
}

/// Optional reviewed startup identities and their deduplicated Thumb-cleared frame addresses.
pub(super) struct Startup<'image> {
    /// Full concrete names, preserving explicit aliases.
    pub names: BTreeSet<&'image str>,
    /// Addresses charged in addition to the selected configuration path.
    pub addresses: BTreeSet<u32>,
}

/// Validate each startup identity in `scope` and return all its emitted boundaries.
///
/// A startup callback must retain its parent frame and remain within its own reviewed ceiling. See
/// [`startup_ceilings`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/config.rs).
///
/// # Errors
/// Reject multiple distinct addresses, missing metadata or growth beyond the reviewed ceiling.
pub(super) fn startup<'image>(scope: &Scope<'image>) -> Result<Startup<'image>, String> {
    let mut result = Startup {
        names: BTreeSet::new(),
        addresses: BTreeSet::new(),
    };
    let mut seen = BTreeMap::new();
    for body in scope.elf.functions() {
        let identity = scope.normal(&body.name);
        if let Some(&(_, ceiling)) = STARTUP.iter().find(|row| row.0 == identity) {
            let address = body.value & !1;
            if seen.insert(identity, address).is_some_and(|prior| prior != address) {
                return Err("ambiguous reviewed startup helper".into());
            }
            if scope.frame(body)? > ceiling {
                return Err("enlarged startup helper frame".into());
            }
            let _alias = result.names.insert(body.name.as_str());
            let _distinct = result.addresses.insert(address);
        }
    }
    Ok(result)
}
