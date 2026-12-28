#![feature(
    marked_unchecked_type_aliases,
    multiple_supertrait_upcastable,
    must_not_suspend,
    non_exhaustive_omitted_patterns_lint,
    strict_provenance_lints,
    supertrait_item_shadowing,
    unqualified_local_imports
)]
#![cfg_attr(doc, feature(rustdoc_missing_doc_code_examples))]
#![cfg_attr(doc, deny(rustdoc::missing_doc_code_examples))]
#![doc(test(attr(deny(warnings))))]
#![deny(clippy::print_stderr, clippy::print_stdout, unsafe_code)]
//! Conservative configuration wire/JSON/RAM capacity checks; legacy filename retained.
#![cfg(feature = "json")]
#[cfg(test)]
pub mod support;

#[cfg(test)]
mod tests {
    //! Conservative configuration wire/JSON/RAM capacity checks; legacy filename retained.
    use std::io::Write;
    use std::path::Path;
    use std::{env, fs, io};

    use dashboard_config::*;
    use postcard::ser_flavors::Flavor;
    use serde::Serialize as _;
    use serde_json::ser::Formatter;
    use serde_json::{Serializer, Value, to_string, to_value};

    use super::support::{Checked as _, check, check_eq};

    /// One synthetic builder keeps all 64 instances independent, including hidden
    /// settings. Wider fixtures reduce cells but use full 24-byte labels/legends.
    ///
    /// Return a worst-case valid fixture for `span` `OneByOne` or `TwoByTwo`; other spans are outside this builder
    /// contract.
    ///
    /// # Errors
    ///
    /// Propagate any failed bounded conversion or exhausted fixture capacity.
    fn bound_config(span: Span) -> Result<Config, String> {
        let mut candidate = default_config();
        candidate.orientation = Orientation::LandscapeInverted;
        candidate.views.clear();
        candidate.widgets.clear();
        candidate.boot_view = 248;
        candidate.history_seconds = [900; 8];
        candidate.reduced_motion = true;
        candidate.warnings.page_ms = 10000;
        candidate.controls.hold_ms = 1500;
        candidate.controls.screens[0].buttons[0].tap = ControlAction::AcknowledgeWarnings;
        for pattern in [&mut candidate.led.normal, &mut candidate.led.warning] {
            pattern.kind = LedPatternKind::Breathe;
            pattern.color = Color(u16::MAX);
            pattern.brightness_percent = 100;
            pattern.period_ms = 10000;
            pattern.on_percent = 90;
        }
        candidate.led.sync_warning_blink = false;
        candidate.led.during_feedback = true;
        candidate.led.on_debug = true.into();
        candidate.led.on_logs = true.into();
        candidate.led.backlight_off = true;
        candidate.fuel = Fuel::ethanol_blend(Blend {
            percent: 100.0,
            density_reference: DensityReference::CommonCelsius(60.0),
            gasoline_stoich: 25.0,
            ethanol_stoich: 24.0,
            gasoline_density: 1.2,
            ethanol_density: 1.2,
            ..Blend::illustrative()
        });
        for view in 248..=255 {
            candidate
                .views
                .push(View {
                    id: view,
                    name: "\\\\\\\\\\\\\\\\\\\\\\\\\\\\".try_into().checked()?,
                    orientation: Some(Orientation::LandscapeInverted),
                })
                .checked()?;
            let cells = if span == Span::TwoByTwo { 2 } else { 8 };
            for cell in 0..cells {
                let id = u16::MAX
                    .checked_sub(u16::try_from(candidate.widgets.len()).checked()?)
                    .checked()?;
                let widget = capacity_widget(span, view, cell, id)?;
                candidate.widgets.push(widget).checked()?;
            }
        }
        for ch in Channel::ALL {
            let source = candidate.sources.get_mut(ch.index()).checked()?;
            source.route = Route::Physical11 {
                request: 2046,
                response: 2047,
            };
            source.poll = Poll::EveryMs(10000);
            source.freshness_ms = ch.freshness_cap();
        }
        Ok(candidate)
    }

    /// Return one maximum-entropy oil widget for `view` with identifier `id`.
    /// The zero-based `cell` is a widget ordinal in this `span` layout.
    ///
    /// # Errors
    ///
    /// Reject an unrepresentable coordinate, label, band list or warning message.
    fn capacity_widget(
        span: Span,
        view: u8,
        cell: u8,
        id: u16,
    ) -> Result<Widget, String> {
        let mut widget = default_widget(
            Channel::Oil,
            id,
            view,
            Placement {
                column: if span == Span::TwoByTwo {
                    cell.checked_mul(2).checked()?
                } else {
                    cell & 3
                },
                row: if span == Span::TwoByTwo { 0 } else { cell >> 2 },
                span,
            },
        );
        // Every colour consumes the maximum three-byte u16 varint while
        // white foreground on dark red retains required contrast.
        for role in ColorRole::ALL {
            role.set(&mut widget.colors, Color(0xFFFF));
        }
        widget.colors.background = Color(0x8000);
        widget.colors.track = Color(0x8000);
        widget.colors.warning.background = Color(0x8000);
        widget.label = if span == Span::TwoByTwo {
            "\\".repeat(24)
        } else {
            "\\".repeat(12)
        }
        .as_str()
        .try_into()
        .checked()?;
        widget.display.decimals = 3;
        widget.display.graph = true;
        widget.display.average = true;
        widget.display.extrema = true;
        widget.display.trend = true.into();
        widget.display.graph_range = GraphRange::Fixed {
            min: -99.12345,
            max: 1999.1234,
        };
        widget.gauge.kind = if span == Span::TwoByTwo {
            GaugeKind::Horizontal
        } else {
            GaugeKind::Numeric
        };
        widget.gauge.min = -99.12345;
        widget.gauge.max = 1999.1234;
        widget.gauge.expand = true;
        widget.advanced.readout = Readout::Fahrenheit;
        widget.advanced.reference = -98.12345;
        widget.advanced.reference_mode = ReferenceMode::Manual;
        widget.advanced.smoothing_ms = 5000;
        widget.advanced.peak_hold_ms = 60_000;
        widget.advanced.peak_mode = PeakSelection::Maximum;
        widget
            .advanced
            .set_bands(&[
                Band::new(-99.12345, 0.000_012_345, Color(0xFFFF), "\\\\\\\\\\").checked()?,
                Band::new(0.000_012_345, 999.1234, Color(0xFFFE), "\"\"\"\"\"").checked()?,
                Band::new(999.1234, 1999.1234, Color(0xFFFD), "\\\"\\\"\\").checked()?,
            ])
            .checked()?;
        widget.warning.mode = LimitMode::OutsideWindow;
        widget.warning.trigger = -99.12345;
        widget.warning.clear = -1.234_567;
        widget.warning.advanced.trigger_high = 1999.1234;
        widget.warning.advanced.clear_high = 1998.1234;
        widget.warning.min_load_percent = 99.12345;
        widget.warning.on_ms = 30_000;
        widget.warning.off_ms = 30_000;
        widget.warning.message = "\\".repeat(20).as_str().try_into().checked()?;
        widget.warning.advanced.priority = Priority::Critical;
        widget.warning.advanced.latch = true;
        widget.warning.advanced.snooze_s = 900;
        widget.warning.applicability = Applicability::VehicleAndDemo;
        Ok(widget)
    }

    /// Return a synthetic editor JSON wrapper for `candidate`, including maximum-width selection/version metadata.
    ///
    /// # Errors
    ///
    /// Return a JSON serialization error for an invalid fixture.
    fn saved(candidate: &Config) -> Result<String, String> {
        let wrapper = serde_json::json!({
            "editor_version": u16::MAX,
            "selected_view": u8::MAX,
            "selected_widget": u16::MAX,
            "config": candidate,
        });
        to_string(&wrapper).checked()
    }

    #[test]
    /// Populated small/large widgets fit binary/JSON/editor ceilings and decode identically; optional fixture output is
    /// explicit.
    ///
    /// # Errors
    ///
    /// Returns an error for incorrect round trips, editor size overruns or failed requested fixture writes.
    fn maximum_documents_fit_and_slot_matches_owned() -> Result<(), String> {
        for span in [Span::OneByOne, Span::TwoByTwo] {
            let expected = validate(bound_config(span)?).checked()?;
            let mut buffer = vec![0_u8; MAX_FILE_BYTES];
            let bytes = encode(&expected, &mut buffer).checked()?;
            let json = to_json(&expected).checked()?;
            let envelope = saved(expected.config())?;
            let label = if span == Span::OneByOne { "OneByOne" } else { "TwoByTwo" };
            check!(
                bytes.len() <= MAX_FILE_BYTES,
                "{label}: eav={} json={} saved={}",
                bytes.len(),
                json.len(),
                envelope.len()
            );
            check!(json.len() <= MAX_JSON_BYTES, "{label}: json={}", json.len());
            check!(envelope.len() <= MAX_JSON_BYTES, "{label}: saved={}", envelope.len());
            check_eq!(decode(bytes).checked()?, expected);
            check_eq!(ConfigSlot::new().load_at_boot(bytes).config, expected);
            check_eq!(from_json_bytes(json.as_bytes()).checked()?, expected);
            if let Some(directory) = env::var_os("V4_CAPACITY_OUTPUT") {
                let path = Path::new(&directory);
                fs::write(path.join(format!("v4-{label}.eav")), bytes).checked()?;
                fs::write(path.join(format!("v4-{label}.json")), &json).checked()?;
            }
        }
        Ok(())
    }

    // Structural upper count independent of particular f32 renderings. Every
    // finite f32 fits 24 bytes (including sign/exponent); printable free text can
    // at most double through quote/backslash escaping. Keys are serialized exactly.
    /// Return a conservative compact-size estimate for `value`; `key` selects bounded free-text escaping policy.
    ///
    /// # Errors
    ///
    /// Fail if a key cannot be encoded or a byte count exceeds the host address space.
    fn count_json(
        value: &Value,
        key: &str,
    ) -> Result<usize, String> {
        if value.is_null() {
            return Ok(4);
        }
        if value.is_boolean() {
            return Ok(5);
        }
        if let Some(number) = value.as_number() {
            return Ok(if number.is_f64() { 24 } else { number.to_string().len() });
        }
        if let Some(text) = value.as_str() {
            return if matches!(key, "name" | "label" | "message") {
                text.len().checked_mul(2).checked()?.checked_add(2).checked()
            } else if text.starts_with('#') {
                Ok(9)
            } else {
                text.len().max(20).checked_add(2).checked()
            };
        }
        if let Some(elements) = value.as_array() {
            let frame = elements.len().saturating_sub(1).checked_add(2).checked()?;
            return elements.iter().try_fold(frame, |size, element| {
                size.checked_add(count_json(element, key)?).checked()
            });
        }
        let fields = value.as_object().checked()?;
        let frame = fields.len().saturating_sub(1).checked_add(2).checked()?;
        fields.iter().try_fold(frame, |size, (field, member)| {
            let prefix = to_string(field).checked()?.len().checked_add(1).checked()?;
            size.checked_add(prefix)
                .checked()?
                .checked_add(count_json(member, field)?)
                .checked()
        })
    }

    /// Sink counting JSON bytes without allocating the deliberately inflated representation.
    struct CountWriter(
        /// Total bytes accepted; bounded by this fixture's serialization size.
        usize,
    );
    impl Write for CountWriter {
        /// Count the bytes in `buf` and return its length.
        ///
        /// # Errors
        ///
        /// Return an I/O error if the cumulative count overflows.
        fn write(
            &mut self,
            buf: &[u8],
        ) -> io::Result<usize> {
            self.0 = self
                .0
                .checked_add(buf.len())
                .ok_or_else(|| io::Error::other("JSON count overflow"))?;
            Ok(buf.len())
        }

        /// Return success without output because this writer only counts bytes.
        fn flush(&mut self) -> io::Result<()> { Ok(()) }
    }
    /// Serializer formatter replacing each f32 with its conservative 24-byte allowance.
    struct FloatBound;
    impl Formatter for FloatBound {
        /// Write 24 placeholder bytes to `writer` instead of the ignored float; return any writer failure.
        fn write_f32<W>(
            &mut self,
            writer: &mut W,
            _: f32,
        ) -> io::Result<()>
        where
            W: ?Sized + Write,
        {
            writer.write_all(&[b'0'; 24])
        }
    }
    /// Postcard flavor counting encoded bytes, seeded with the fixed envelope size.
    struct Counter(
        /// Accumulated wire bytes, bounded by this fixture's field counts.
        usize,
    );
    impl Flavor for Counter {
        /// Final binary byte count rather than an owned encoded buffer.
        type Output = usize;

        /// Count one serialized byte and return success.
        ///
        /// # Errors
        ///
        /// Return a capacity error if the byte counter overflows.
        fn try_push(
            &mut self,
            _: u8,
        ) -> postcard::Result<()> {
            self.0 = self.0.checked_add(1).ok_or(postcard::Error::SerializeBufferFull)?;
            Ok(())
        }

        /// Return the accumulated encoded byte count, including the initial envelope allowance.
        fn finalize(self) -> postcard::Result<usize> { Ok(self.0) }
    }

    #[test]
    /// Independent conservative counters cover maximal floats, text escapes, catalogue unions and fixed RAM budgets.
    ///
    /// # Errors
    ///
    /// Returns an error for counter overflow, insufficient per-source margins or a wire, JSON or RAM overrun.
    fn conservative_wire_and_json_count_covers_float_escape_and_varint_choices() -> Result<(), String> {
        let config = bound_config(Span::OneByOne)?;
        let value = to_value(&config).checked()?;
        // Non-widget alternatives: full explicit DID/route sources and the largest
        // fuel variant fit this extra 1024 bytes beyond this populated skeleton.
        let upper = count_json(&value, "")?.checked_add(1024 + 100).checked()?;
        check!(upper <= 123_585, "conservative compact saved JSON bound={upper}");
        check!(upper <= MAX_JSON_BYTES);
        let mut writer = CountWriter(0);
        config
            .serialize(&mut Serializer::with_formatter(&mut writer, FloatBound))
            .checked()?;
        check!(writer.0.checked_add(100).checked()? <= upper);
        // Enumerate all catalogue unions to verify the conservative per-source
        // allowance covers every documentary decoder/access/definition spelling.
        let mut source_json_max = 0;
        let mut source_binary_max = 0;
        for id in DEFINITIONS {
            for channel in Channel::ALL {
                let mut source = definition(id).source(channel);
                source.route = Route::Physical11 {
                    request: 2046,
                    response: 2047,
                };
                source.poll = Poll::EveryMs(10000);
                source.freshness_ms = channel.freshness_cap();
                source_json_max = source_json_max.max(count_json(&to_value(source).checked()?, "")?);
                let mut out = [0; 128];
                source_binary_max = source_binary_max.max(postcard::to_slice(&source, &mut out).checked()?.len());
            }
        }
        for source in config.sources {
            check!(
                source_json_max
                    <= count_json(&to_value(source).checked()?, "")?
                        .checked_add(128)
                        .checked()?
            );
            let mut out = [0; 128];
            check!(
                source_binary_max
                    <= postcard::to_slice(&source, &mut out)
                        .checked()?
                        .len()
                        .checked_add(16)
                        .checked()?
            );
        }
        // Count actual serializer output, then cover choices whose payload size
        // this skeleton does not maximize: source catalogue union (8*16 bytes),
        // boost Secondary and readout enums remain one-byte discriminants.
        // Largest labels across any layout consume <=64*12 bytes: wider
        // widgets occupy >=2 cells for 24 label bytes. All 64 IDs are >16383;
        // timing fields are at their highest admitted varint widths, and every
        // palette value is a 3-byte u16. f32 always consumes four binary bytes.
        let eav = postcard::serialize_with_flavor(&config, Counter(HEADER_BYTES)).checked()?;
        let bound = eav.checked_add(8 * 16).checked()?;
        check!(bound <= 14_937, "conservative EAV bound={bound}");
        check!(bound <= MAX_FILE_BYTES);
        check_eq!(size_of::<Band>(), 16);
        check_eq!(size_of::<AdvancedDisplay>(), 64);
        check_eq!(size_of::<AdvancedWarning>(), 12);
        Ok(())
    }
}
