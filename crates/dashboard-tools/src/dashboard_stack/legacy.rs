//! Frozen pre-December slot call trees. Optional wrappers can inline, but
//! required children remain charged at their original call-tree positions.
use alloc::collections::BTreeSet;

use super::{Scope, any, contains, frames, names};

/// Feature indicators and the exact names already covered by this slot analysis.
struct Slot<'image> {
    /// Full emitted names bound to a reviewed call-tree position.
    covered: BTreeSet<&'image str>,
    /// Presence of the extended widget, LED and history format.
    advanced: bool,
    /// Presence of the orientation serializer and inlined widget decoder.
    orientation: bool,
    /// Presence of the BLE settings codec.
    ble: bool,
}

impl<'image> Slot<'image> {
    /// Select addresses in `scope` matching every `token`, limited to dashboard
    /// configuration symbols when `config` is set. `required` demands one address.
    /// Return unique Thumb-cleared instruction addresses.
    ///
    /// The archived slot path retains each reviewed child even if a later build outlines another decoder. See
    /// [`slot_boundaries`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/config.rs).
    ///
    /// # Errors
    /// Reject absent or ambiguous required entries and all missing metadata.
    fn select(
        &mut self,
        scope: &Scope<'image>,
        token: &[&str],
        config: bool,
        required: bool,
    ) -> Result<BTreeSet<u32>, String> {
        let mut result = BTreeSet::new();
        for body in scope
            .elf
            .functions()
            .filter(|body| (!config || body.name.contains("dashboard_config")) && contains(&body.name, token))
        {
            let _frame = scope.frame(body)?;
            let _name = self.covered.insert(body.name.as_str());
            let _new = result.insert(body.value & !1);
        }
        if required && result.len() != 1 {
            return Err(format!("missing or ambiguous config stack path {}", token.join(" + ")));
        }
        Ok(result)
    }

    /// Require the configuration body matching `tokens` in `scope`.
    /// Return its single measured address.
    ///
    /// The archived slot path retains each reviewed child even if a later build outlines another decoder. See
    /// [`slot_boundaries`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/config.rs).
    ///
    /// # Errors
    /// Reject absent, ambiguous or unmeasured entries.
    fn needed(
        &mut self,
        scope: &Scope<'image>,
        tokens: &[&str],
    ) -> Result<BTreeSet<u32>, String> {
        self.select(scope, tokens, true, true)
    }

    /// Count all optional outlines matching `tokens` in `scope`.
    /// Return an empty set for an inlined path.
    ///
    /// The archived slot path retains each reviewed child even if a later build outlines another decoder. See
    /// [`slot_boundaries`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/config.rs).
    ///
    /// # Errors
    /// Reject missing frame metadata.
    fn outlines(
        &mut self,
        scope: &Scope<'image>,
        tokens: &[&str],
    ) -> Result<BTreeSet<u32>, String> {
        self.select(scope, tokens, true, false)
    }

    /// Count a reviewed wrapper matching `tokens` in `scope`, allowing inlining.
    /// Return its unique addresses, if emitted.
    ///
    /// Orientation and ignition layouts must retain the parent frame when field decoding moves between helpers.
    /// See
    /// [`frozen_field_shapes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/config.rs).
    ///
    /// # Errors
    /// Reject multiple emitted addresses or missing frame metadata.
    fn inline(
        &mut self,
        scope: &Scope<'image>,
        tokens: &[&str],
    ) -> Result<BTreeSet<u32>, String> {
        let result = self.outlines(scope, tokens)?;
        if result.len() > 1 {
            return Err("ambiguous reviewed inline stack path".into());
        }
        Ok(result)
    }

    /// Resolve the `field` element decoder from `scope`.
    /// Return its measured addresses.
    ///
    /// Orientation and ignition layouts must retain the parent frame when field decoding moves between helpers.
    /// See
    /// [`frozen_field_shapes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/config.rs).
    ///
    /// # Errors
    /// Reject absent, ambiguous or unmeasured entries.
    fn decode(
        &mut self,
        scope: &Scope<'image>,
        field: &str,
    ) -> Result<BTreeSet<u32>, String> {
        self.needed(scope, &["12next_element", field])
    }

    /// Resolve the `field` serializer from `scope`.
    /// Return its measured addresses.
    ///
    /// A serializer outline must include its parent frame before sibling path costs are compared. See
    /// [`advanced_display_and_visitor_siblings`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/config.rs).
    ///
    /// # Errors
    /// Reject absent, ambiguous or unmeasured entries.
    fn encode(
        &mut self,
        scope: &Scope<'image>,
        field: &str,
    ) -> Result<BTreeSet<u32>, String> {
        self.needed(scope, &["15serialize_field", field])
    }

    /// Return the heaviest widget path in `scope`, including nested `utf8` and `color` frames.
    ///
    /// Orientation and ignition layouts must retain the parent frame when field decoding moves between helpers.
    /// See
    /// [`frozen_field_shapes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/config.rs).
    ///
    /// # Errors
    /// Reject unreviewed shapes, missing metadata or overflowing sums.
    fn widget(
        &mut self,
        scope: &Scope<'image>,
        utf8: &BTreeSet<u32>,
        color: &BTreeSet<u32>,
    ) -> Result<BTreeSet<u32>, String> {
        let text = &self.decode(scope, "11StringInner")? | utf8;
        let mut warnings = vec![text, color.clone()];
        if self.advanced {
            warnings.extend([self.decode(scope, "8Priority")?, self.decode(scope, "12next_elementb")?]);
        }
        let warning = scope.branch(&self.decode(scope, "15WarningSettings")?, &warnings)?;
        let colors = scope.branch(
            &self.decode(scope, "12WidgetColors")?,
            &[color.clone(), self.decode(scope, "13WarningColors")?],
        )?;
        let mut children = vec![
            utf8.clone(),
            warning,
            colors,
            self.decode(scope, "10GraphRange")?,
            self.decode(scope, "5Gauge")?,
        ];
        if self.advanced {
            let mut display = vec![utf8.clone(), self.decode(scope, "13PeakSelection")?];
            if scope.has(&["27IgnitionWarningPresentation"]) {
                display.push(self.decode(scope, "27IgnitionWarningPresentation")?);
            }
            children.push(scope.branch(&self.decode(scope, "15AdvancedDisplay")?, &display)?);
        }
        let parent = if self.orientation {
            self.inline(scope, &["12next_element", "6WidgetE"])?
        } else {
            self.decode(scope, "6WidgetE")?
        };
        scope.branch(&parent, &children)
    }

    /// Return the maximum resident seed path from `scope` including `utf8` where called.
    ///
    /// Orientation and ignition layouts must retain the parent frame when field decoding moves between helpers.
    /// See
    /// [`frozen_field_shapes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/config.rs).
    ///
    /// # Errors
    /// Reject absent required children, unmeasured bodies or overflow.
    fn seed(
        &mut self,
        scope: &Scope<'image>,
        utf8: &BTreeSet<u32>,
    ) -> Result<BTreeSet<u32>, String> {
        let color = self.decode(scope, "5ColorE")?;
        let view = &self.decode(scope, "4View")? | utf8;
        let widget = self.widget(scope, utf8, &color)?;
        let source = &self.needed(scope, &["12next_elementNt", "13ChannelSource"])? | &color;
        let array = if self.advanced {
            "15decode_in_place4nextA"
        } else {
            "12next_elementA"
        };
        let sources = &self.needed(scope, &[array, "13ChannelSource"])? | &source;
        let next = "15decode_in_place4next";
        let bindings = &self.decode(scope, "14ScreenBindings")? | &self.decode(scope, "13ControlAction")?;
        let controls = &self.needed(scope, &[next, "10ControlMap"])? | &bindings;
        let mut fields = vec![sources, controls];
        if self.ble {
            fields.push(&self.needed(scope, &[next, "3ble11BleSettings"])? | &color);
        }
        if self.orientation {
            fields.push(self.needed(scope, &[next, "11orientation11Orientation"])?);
        }
        if self.advanced {
            fields.push(self.needed(scope, &["15decode_in_place4nextAtj8_"])?);
            let boolean = self.decode(scope, "12next_elementb")?;
            fields.push(&self.needed(scope, &["15decode_in_place4nextb"])? | &boolean);
            fields.push(scope.branch(
                &self.needed(scope, &[next, "11LedSettings"])?,
                &[self.decode(scope, "10LedPattern")?, boolean],
            )?);
        }
        for field in ["19WarningPresentation", "4Fuel", "13WarningColors"] {
            fields.push(self.needed(scope, &[next, field])?);
        }
        fields.push(&self.outlines(scope, &["VecSeed", "4View"])? | &view);
        fields.push(&self.outlines(scope, &["VecSeed", "6Widget"])? | &widget);
        scope.branch(&self.outlines(scope, &["ConfigSeed"])?, &fields)
    }

    /// Charge the largest serialization path in `scope`, retaining a folded orientation
    /// serializer under the widget and including `utf8` on advanced widgets.
    /// Return the resident address set.
    ///
    /// A serializer outline must include its parent frame before sibling path costs are compared. See
    /// [`advanced_display_and_visitor_siblings`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/config.rs).
    ///
    /// # Errors
    /// Reject unreviewed outlines, absent metadata or an overflowing path.
    fn canonical(
        &mut self,
        scope: &Scope<'image>,
        utf8: &BTreeSet<u32>,
    ) -> Result<BTreeSet<u32>, String> {
        let mut widget = vec![self.encode(scope, "5ColorE")?, self.encode(scope, "13WarningColors")?];
        let mut orientation = BTreeSet::new();
        if self.orientation {
            orientation = self.encode(scope, "11orientation11Orientation")?;
            widget.push(orientation.clone());
        }
        if self.advanced {
            let secondary = if self.orientation {
                self.inline(scope, &["15serialize_field", "9Secondary"])?
            } else {
                self.encode(scope, "9Secondary")?
            };
            widget.extend([
                utf8.clone(),
                self.encode(scope, "7Readout")?,
                secondary,
                self.encode(scope, "13PeakSelection")?,
            ]);
        }
        if scope.has(&["27IgnitionWarningPresentation"]) {
            widget.push(self.encode(scope, "27IgnitionWarningPresentation")?);
        }
        let mut paths = vec![
            scope.branch(&self.encode(scope, "6Widget")?, &widget)?,
            &self.encode(scope, "4Fuel")? | &self.encode(scope, "serialize_fieldf")?,
            &self.encode(scope, "10ControlMap")? | &self.encode(scope, "13ControlAction")?,
            self.encode(scope, "13ChannelSource")?,
            self.encode(scope, "19WarningPresentation")?,
            self.encode(scope, "13WarningColors")?,
        ];
        if self.advanced {
            paths.push(self.encode(scope, "serialize_fieldAtj8_")?);
            paths.push(scope.branch(
                &self.encode(scope, "11LedSettings")?,
                &[
                    self.encode(scope, "10LedPattern")?,
                    self.encode(scope, "serialize_fieldb")?,
                ],
            )?);
        }
        if self.orientation {
            paths.push(orientation);
        }
        if self.ble {
            paths.push(&self.encode(scope, "3ble11BleSettings")? | &self.encode(scope, "5ColorE")?);
        }
        scope.branch(&self.needed(scope, &["17compare_canonical"])?, &paths)
    }

    /// Bind exactly the reviewed gauge-domain method in `scope` if it was outlined.
    /// Return the optional method address set.
    ///
    /// A separately emitted gauge validator adds its frame to the active parent path. See
    /// [`frozen_field_shapes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/config.rs).
    ///
    /// # Errors
    /// Reject multiple bodies or any missing metadata.
    fn gauge(
        &mut self,
        scope: &Scope<'image>,
    ) -> Result<BTreeSet<u32>, String> {
        let mut result = BTreeSet::new();
        for body in scope.elf.functions().filter(|body| {
            scope.normal(&body.name) == "_RNvMs0_NtCs_16dashboard_config10appearanceNtB5_5Gauge12valid_domain"
        }) {
            let _size = scope.frame(body)?;
            let _name = self.covered.insert(body.name.as_str());
            let _added = result.insert(body.value & !1);
        }
        if result.len() > 1 {
            return Err("ambiguous gauge validation body".into());
        }
        Ok(result)
    }

    /// Select the heaviest validation branch from `scope`, preserving historical guard shapes.
    /// Return the resident address set.
    ///
    /// A separately emitted gauge validator adds its frame to the active parent path. See
    /// [`frozen_field_shapes`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/config.rs).
    ///
    /// # Errors
    /// Reject ambiguous or missing required frames and overflow.
    fn validation(
        &mut self,
        scope: &Scope<'image>,
    ) -> Result<BTreeSet<u32>, String> {
        let guarded = scope.elf.functions().any(|body| {
            body.name.contains("dashboard_config")
                && any(&body.name, &["19visit_invalid_roles", "19visit_stoichiometry"])
        });
        let (colors, fuel) = if guarded {
            ("12WidgetColors19visit_invalid_roles", "4fuel19visit_stoichiometry")
        } else {
            ("12WidgetColors12invalid_role", "4fuel13stoichiometry")
        };
        let mut paths = vec![self.needed(scope, &[colors])?, self.needed(scope, &[fuel])?];
        if scope.has(&["27IgnitionWarningPresentation"]) {
            paths.extend([
                self.gauge(scope)?,
                self.needed(scope, &["7Readout17compatible_widget"])?,
            ]);
        } else {
            paths.push(self.needed(scope, &["5Gauge5valid"])?);
        }
        paths.extend([
            self.outlines(scope, &["8controls17validate_controls"])?,
            self.outlines(scope, &["8validate10text_valid"])?,
        ]);
        let placement = if self.orientation {
            "9Placement11occupied_in"
        } else {
            "9Placement8occupied"
        };
        for token in [placement, "5Color9contrasts", "7catalog10definition", "6AccessNt"] {
            paths.push(self.needed(scope, &[token])?);
        }
        scope.branch(&self.needed(scope, &["8validate12validate_ref"])?, &paths)
    }
}

/// Return whether `name` belongs to the reviewed runtime-only comparisons or snapshot.
///
/// The archived slot path retains each reviewed child even if a later build outlines another decoder. See
/// [`slot_boundaries`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/config.rs).
fn runtime(name: &str) -> bool {
    (name.contains("3cmp9PartialEq2eq")
        && any(name, &["14DisplayOptionsNt", "15WarningSettingsNt", "12WidgetColorsNt"]))
        || contains(
            name,
            &[
                "14dashboard_core11acquisitionI",
                "16AcquisitionOwnerR",
                "16dashboard_config8validate15ValidatedConfigE8snapshot",
            ],
        )
}

/// Return the largest reviewed slot path in `scope` plus all optional startup frames, in bytes.
///
/// The archived slot path retains each reviewed child even if a later build outlines another decoder. See
/// [`slot_boundaries`](https://github.com/jpiechowka/pico2-ea888.3-car-dashboard/blob/master/crates/dashboard-tools/src/dashboard_stack/tests/config.rs).
///
/// # Errors
/// Reject missing, unmeasured, enlarged or unknown configuration boundaries and overflow.
pub(super) fn configuration(scope: &Scope<'_>) -> Result<u32, String> {
    let mut slot = Slot {
        covered: BTreeSet::new(),
        advanced: scope.has(&["15AdvancedDisplay"]),
        orientation: scope.has(&["11orientation11Orientation"]),
        ble: scope.has(&["3ble11BleSettings"]),
    };
    let loader = slot.needed(scope, &["ConfigSlot", "12load_at_boot"])?;
    let utf8 = slot.select(scope, &["4core", "9from_utf8"], false, true)?;
    let seed = slot.seed(scope, &utf8)?;
    let header = &slot.outlines(scope, &["16inspect_envelope"])? | &slot.outlines(scope, &["9crc_parts"])?;
    let canonical = slot.canonical(scope, &utf8)?;
    let validation = slot.validation(scope)?;
    let decoding = scope.branch(
        &slot.outlines(scope, &["19decode_current_into"])?,
        &[header, seed, canonical, validation.clone()],
    )?;
    let fallback = scope.branch(
        &slot.outlines(scope, &["19fill_default_config"])?,
        &[
            slot.outlines(scope, &["14default_widget"])?,
            slot.needed(scope, &["7catalog10definition"])?,
        ],
    )?;
    let result = scope.branch(&loader, &[decoding, validation, fallback])?;
    for address in slot.outlines(scope, &["5Debug3fmt"])? {
        if scope
            .sizes
            .get(&address)
            .is_none_or(|&bytes| bytes > if slot.advanced { 112 } else { 80 })
        {
            return Err("config panic formatting frame changed".into());
        }
    }
    let startup = names::startup(scope)?;
    slot.covered.extend(startup.names);
    if scope.elf.functions().any(|body| {
        body.name.contains("dashboard_config") && !runtime(&body.name) && !slot.covered.contains(body.name.as_str())
    }) {
        return Err("unreviewed config stack helpers".into());
    }
    frames::charge(scope.sizes, &(&result | &startup.addresses))
}
