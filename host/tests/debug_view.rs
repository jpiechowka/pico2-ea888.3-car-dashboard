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
//! Independent Debug pixel oracles, unavailable-data semantics and per-row clipping.
#[cfg(test)]
#[path = "../../crates/dashboard-config/tests/support/checks.rs"]
pub mod checks;
#[cfg(test)]
mod tests {
    //! Independent Debug pixel oracles, unavailable-data semantics and per-row clipping.
    use core::convert::Infallible;

    use dashboard_config::{ControlMap, Geometry};
    use dashboard_host_validation::AlignedFrame;
    use dashboard_host_validation::backlight::Brightness;
    use dashboard_host_validation::colors::*;
    use dashboard_host_validation::debug_view::{DebugData, DebugLine, DebugPage};
    use dashboard_host_validation::display::St7789Renderer;
    use dashboard_host_validation::display::pipeline::{BufferId, FrameToken};
    use dashboard_host_validation::display::telemetry::{FrameTrace, RenderTrace};
    use dashboard_host_validation::ui::LABEL_FONT;
    use embedded_graphics::mono_font::MonoTextStyle;
    use embedded_graphics::pixelcolor::Rgb565;
    use embedded_graphics::prelude::*;
    use embedded_graphics::primitives::Rectangle;
    use embedded_graphics::text::Text;

    use super::checks::{Checked as _, check, check_eq};

    /// Returns a synthetic fully populated Debug fixture with valid zero work/timing,
    /// 290.4MHz configured CPU metadata and two production-sized framebuffers.
    ///
    /// # Errors
    /// Returns an error for a rejected zero-time frame trace.
    fn measured() -> Result<DebugData<'static>, String> {
        Ok(DebugData {
            reset_cause: Some("POR"),
            source_status: Some("DATA"),
            config_fault: Some(false),
            current_fps: Some(0.),
            average_fps: Some(0.),
            frame_count: Some(0),
            trace: Some(
                FrameTrace::finish(
                    FrameToken {
                        buffer: BufferId::First,
                        sequence: 1,
                    },
                    RenderTrace {
                        sample_us: Some(0),
                        ..RenderTrace::instant(0)
                    },
                    0,
                    0,
                    2,
                )
                .checked()?,
            ),
            brightness: Some(Brightness::Full),
            settings_status: Some("SAVED"),
            buffer_swaps: Some(0),
            buffer_waits: Some(0),
            render_buffer_idx: Some(0),
            flush_buffer_idx: Some(1),
            core0_stack_used_kb: Some(0),
            core0_stack_total_kb: Some(64),
            core1_stack_used_kb: Some(0),
            core1_stack_total_kb: Some(32),
            static_ram_kb: Some(448),
            ram_total_kb: Some(512),
            cpu0_util_percent: Some(0),
            cpu1_util_percent: Some(0),
            frame_cycles: Some(0),
            requested_cpu_hz: Some(290_000_000),
            configured_cpu_hz: Some(290_400_000),
            requested_spi_hz: Some(72_000_000),
            configured_spi_hz: Some(72_600_000),
            requested_voltage_mv: Some(1300),
            vreg_setting_mv: Some(1300),
            framebuffer_count: Some(2),
            framebuffer_bytes: Some(153_600),
            ..Default::default()
        })
    }

    /// Clears/draws the independent literal `text` oracle in `frame`, clipped to
    /// pixel x=`x`, baseline `y`, `width` and ten-pixel row height using `color`.
    ///
    /// Callers supply representable panel coordinates; the framebuffer target is infallible.
    ///
    /// # Errors
    /// Returns an error for row-coordinate underflow or an unexpected baseline after drawing.
    fn literal(
        frame: &mut AlignedFrame,
        x: i32,
        y: i32,
        width: u32,
        text: &str,
        color: Rgb565,
    ) -> Result<(), String> {
        let mut display = St7789Renderer::new(&mut frame.0);
        let mut row = display.clipped(&Rectangle::new(
            Point::new(x, y.checked_sub(7).checked()?),
            Size::new(width, 10),
        ));
        row.clear(BLACK).checked()?;
        check_eq!(
            Text::new(text, Point::new(x, y), MonoTextStyle::new(LABEL_FONT, color),)
                .draw(&mut row)
                .map(|cursor| cursor.y),
            Ok(y)
        );
        Ok(())
    }

    /// Every measured Debug line matches fixed independent text/baselines, including valid zeros and the scanout
    /// qualification.
    ///
    /// # Errors
    /// Returns an error for a difference from the literal Debug bitmap.
    #[test]
    fn complete_measured_screen_matches_independent_literal_bitmap() -> Result<(), String> {
        let data = measured()?;
        let map = ControlMap::default();
        let mut actual = AlignedFrame::boxed();
        actual.0.fill(0xCC);
        DebugPage::new(&data, &map).draw(&mut St7789Renderer::new(&mut actual.0));
        let mut expected = AlignedFrame::boxed();
        for (x, y, text, color) in [
            (4_i32, 12_i32, "SOFTWARE TIMING", GREEN),
            (4_i32, 26_i32, "Done FPS: 0.0", YELLOW),
            (4_i32, 40_i32, "Avg. FPS: 0.0", YELLOW),
            (4_i32, 54_i32, "Frame: 0", WHITE),
            (4_i32, 68_i32, "Render: 0 us", WHITE),
            (4_i32, 82_i32, "Flush*: 0 us", WHITE),
            (4_i32, 96_i32, "Frame: 0 us", YELLOW),
            (4_i32, 110_i32, "Age*: 0 ms", WHITE),
            (4_i32, 128_i32, "BUFFERS", GREEN),
            (4_i32, 142_i32, "Swaps: 0", WHITE),
            (4_i32, 156_i32, "Waits: 0", WHITE),
            (4_i32, 170_i32, "Render: buf0", WHITE),
            (4_i32, 184_i32, "Flush:  buf1", WHITE),
            (164_i32, 12_i32, "CORE 0", GREEN),
            (164_i32, 26_i32, "UI work: 0.0%", WHITE),
            (164_i32, 40_i32, "Cycles: 0K", WHITE),
            (164_i32, 54_i32, "SP now: 0K/64K", WHITE),
            (164_i32, 72_i32, "CORE 1", GREEN),
            (164_i32, 86_i32, "Acq work: 0.0%", WHITE),
            (164_i32, 100_i32, "SP seen: 0K/32K", WHITE),
            (164_i32, 118_i32, "SYSTEM", GREEN),
            (164_i32, 132_i32, "CPU:290.4/290M", WHITE),
            (164_i32, 146_i32, "Vset:1300/1300mV", WHITE),
            (164_i32, 160_i32, "SPI:72.6/72.0M", WHITE),
            (164_i32, 174_i32, "Static: 448K/512K", WHITE),
            (164_i32, 188_i32, "FB: 2x150K", WHITE),
            (164_i32, 202_i32, "BL: FULL SAVED", WHITE),
            (4_i32, 198_i32, "Reset: POR", WHITE),
            (4_i32, 212_i32, "DATA", YELLOW),
            (164_i32, 212_i32, "", YELLOW),
            (4_i32, 226_i32, "*HAL return, not scanout", GREEN),
            (4_i32, 236_i32, "Y tap:Logs | Y hold 2s:Dash/Full", GREEN),
        ] {
            literal(&mut expected, x, y, if y >= 226 { 316 } else { 156 }, text, color)?;
        }
        check!(actual.0 == expected.0);
        Ok(())
    }

    /// Missing work/cycle/SP observations produce unavailable glyphs while separately known capacity remains visible.
    ///
    /// # Errors
    /// Returns an error for an unavailable counter shown as measured zero.
    #[test]
    fn unavailable_work_and_stack_observations_are_not_rendered_as_zero() -> Result<(), String> {
        let map = ControlMap::default();
        let data = DebugData {
            core0_stack_total_kb: Some(64),
            ..Default::default()
        };
        for (line, y, text) in [
            (DebugLine::Core0Utilization, 26_i32, "UI work: --"),
            (DebugLine::FrameCycles, 40_i32, "Cycles: --K"),
            (DebugLine::Core0Stack, 54_i32, "SP now: --K/64K"),
            (DebugLine::Core1Utilization, 86_i32, "Acq work: --"),
        ] {
            let mut actual = AlignedFrame::boxed();
            let mut expected = AlignedFrame::boxed();
            DebugPage::new(&data, &map).draw_line(&mut St7789Renderer::new(&mut actual.0), line);
            literal(&mut expected, 164, y, 156, text, WHITE)?;
            check!(actual.0 == expected.0, "{text}");
        }
        Ok(())
    }

    /// CPU Hz formatting retains exact fractional MHz down to one Hz and distinguishes absent metadata from zero.
    ///
    /// # Errors
    /// Returns an error for lost clock precision or an incorrect low-frequency label.
    #[test]
    fn exact_hz_preserves_fractional_and_sub100mhz_clocks_without_overflow() -> Result<(), String> {
        let map = ControlMap::default();
        for (configured, requested, expected) in [
            (Some(290_400_000), Some(290_000_000), "CPU:290.4/290M"),
            (Some(12_345_678), Some(12_000_000), "CPU:12.345678/12M"),
            (Some(0), Some(0), "CPU:0/0M"),
            (None, Some(0), "CPU:--/0M"),
            (Some(u32::MAX), Some(1), "CPU:4294.967295/0.000001M"),
        ] {
            let data = DebugData {
                configured_cpu_hz: configured,
                requested_cpu_hz: requested,
                ..Default::default()
            };
            let mut actual = AlignedFrame::boxed();
            let mut wanted = AlignedFrame::boxed();
            DebugPage::new(&data, &map).draw_line(&mut St7789Renderer::new(&mut actual.0), DebugLine::CpuClock);
            literal(&mut wanted, 164, 132, 156, expected, WHITE)?;
            check!(actual.0 == wanted.0, "{expected}");
        }
        Ok(())
    }

    /// Independent row repaint removes cleared faults and bounds/sanitizes labels without corrupting UTF-8.
    ///
    /// # Errors
    /// Returns an error for stale fault pixels or an unsanitized label.
    #[test]
    fn per_line_replay_clears_fault_and_sanitizes_bounded_utf8_labels() -> Result<(), String> {
        let map = ControlMap::default();
        let label = "ABCDE\nFGHIJ\rKLMNO\tPQRSTUVWX\u{1f980}\u{1f980}\u{1f980}";
        for (line, x, y, prefix, wanted) in [
            (
                DebugLine::SourceStatus,
                4_i32,
                212_i32,
                "",
                "ABCDE?FGHIJ?KLMNO?PQRSTUVWX",
            ),
            (
                DebugLine::ConfigFault,
                164_i32,
                212_i32,
                "",
                "ABCDE?FGHIJ?KLMNO?PQRSTUVWX",
            ),
            (
                DebugLine::ResetCause,
                4_i32,
                198_i32,
                "Reset: ",
                "Reset: ABCDE?FGHIJ?KLMNO?PQ",
            ),
        ] {
            let data = DebugData {
                reset_cause: Some(label),
                source_status: Some(label),
                config_fault: Some(true),
                config_fault_label: Some(label),
                ..Default::default()
            };
            let mut actual = AlignedFrame::boxed();
            let mut expected = AlignedFrame::boxed();
            DebugPage::new(&data, &map).draw_line(&mut St7789Renderer::new(&mut actual.0), line);
            literal(&mut expected, x, y, 156, wanted, YELLOW)?;
            if !prefix.is_empty() {
                literal(&mut expected, x, y, 156, wanted, WHITE)?;
            }
            check!(actual.0 == expected.0, "{line:?}");
        }
        let mut actual = AlignedFrame::boxed();
        let fault = DebugData {
            config_fault: Some(true),
            config_fault_label: Some(label),
            ..Default::default()
        };
        DebugPage::new(&fault, &map).draw_line(&mut St7789Renderer::new(&mut actual.0), DebugLine::ConfigFault);
        let ok = DebugData {
            config_fault: Some(false),
            ..Default::default()
        };
        DebugPage::new(&ok, &map).draw_line(&mut St7789Renderer::new(&mut actual.0), DebugLine::ConfigFault);
        check!(actual.0 == AlignedFrame::boxed().0);
        let unicode = DebugData {
            source_status: Some("\u{e9}\u{1f980}"),
            ..Default::default()
        };
        let mut expected = AlignedFrame::boxed();
        DebugPage::new(&unicode, &map).draw_line(&mut St7789Renderer::new(&mut actual.0), DebugLine::SourceStatus);
        literal(&mut expected, 4, 212, 156, "\u{e9}\u{1f980}", YELLOW)?;
        check!(actual.0 == expected.0);
        Ok(())
    }

    /// Returns independent expected landscape pixel bounds for `line`, including
    /// full-width footer rows; does not call the production position helper.
    fn bounds(line: DebugLine) -> Rectangle {
        use DebugLine::*;
        let (x, y, w) = match line {
            TimingHeader => (4_i32, 12_i32, 156),
            DoneFps => (4_i32, 26_i32, 156),
            AverageFps => (4_i32, 40_i32, 156),
            CompletedFrames => (4_i32, 54_i32, 156),
            RenderTime => (4_i32, 68_i32, 156),
            TransferTime => (4_i32, 82_i32, 156),
            FrameTime => (4_i32, 96_i32, 156),
            SampleAge => (4_i32, 110_i32, 156),
            BuffersHeader => (4_i32, 128_i32, 156),
            Swaps => (4_i32, 142_i32, 156),
            Waits => (4_i32, 156_i32, 156),
            RenderBuffer => (4_i32, 170_i32, 156),
            FlushBuffer => (4_i32, 184_i32, 156),
            Core0Header => (164_i32, 12_i32, 156),
            Core0Utilization => (164_i32, 26_i32, 156),
            FrameCycles => (164_i32, 40_i32, 156),
            Core0Stack => (164_i32, 54_i32, 156),
            Core1Header => (164_i32, 72_i32, 156),
            Core1Utilization => (164_i32, 86_i32, 156),
            Core1Stack => (164_i32, 100_i32, 156),
            SystemHeader => (164_i32, 118_i32, 156),
            CpuClock => (164_i32, 132_i32, 156),
            VregSetting => (164_i32, 146_i32, 156),
            SpiClock => (164_i32, 160_i32, 156),
            Ram => (164_i32, 174_i32, 156),
            Framebuffers => (164_i32, 188_i32, 156),
            BrightnessSettings => (164_i32, 202_i32, 156),
            ResetCause => (4_i32, 198_i32, 156),
            SourceStatus => (4_i32, 212_i32, 156),
            ConfigFault => (164_i32, 212_i32, 156),
            TransferNote => (4_i32, 226_i32, 316),
            ControlsHint => (4_i32, 236_i32, 316),
        };
        Rectangle::new(Point::new(x, y.strict_sub(7)), Size::new(w, 10))
    }

    /// Write-counting target that retains the first out-of-bounds pixel.
    struct Guard {
        /// Actual target bounds exposed to the renderer, possibly translated or oversized.
        target: Rectangle,
        /// Intersection where this operation is permitted to emit pixels.
        allowed: Rectangle,
        /// Total emitted pixels, including overdraw, used to reject silently empty rows.
        pixels: usize,
        /// First pixel emitted outside the operation clip, if any.
        escaped: Option<Point>,
    }
    impl Dimensions for Guard {
        /// Returns the synthetic target bounds used to exercise intersection clipping.
        fn bounding_box(&self) -> Rectangle { self.target }
    }
    impl DrawTarget for Guard {
        /// Production panel pixel format.
        type Color = Rgb565;
        /// The guard records violations even if the caller ignores the draw result.
        type Error = Infallible;

        /// Counts `pixels` after checking every coordinate against the allowed area.
        /// Returns `Ok(())`; the first escaped pixel remains available for diagnosis.
        fn draw_iter<I>(
            &mut self,
            pixels: I,
        ) -> Result<(), Self::Error>
        where
            I: IntoIterator<Item = Pixel<Rgb565>>,
        {
            for Pixel(point, _) in pixels {
                if !self.allowed.contains(point) && self.escaped.is_none() {
                    self.escaped = Some(point);
                }
                self.pixels = self.pixels.strict_add(1);
            }
            Ok(())
        }
    }

    /// Validate every fresh row against independent bounds and its standalone
    /// replacement, including an empty fault row and fully populated observations.
    ///
    /// # Errors
    /// Returns the first changed row, escaped pixel, missing clear or invalid ordinal write.
    #[test]
    fn fresh_ordinal_walk_keeps_all_debug_lanes_and_omits_only_row_erasure() -> Result<(), String> {
        let map = ControlMap::default();
        let mut fresh = AlignedFrame::boxed();
        let mut replacement = AlignedFrame::boxed();
        for geometry in [Geometry::Portrait, Geometry::Landscape] {
            let target = Rectangle::new(
                Point::zero(),
                Size::new(geometry.width().into(), geometry.height().into()),
            );
            for data in [DebugData::default(), measured()?] {
                let page = DebugPage::new(&data, &map);
                for (index, line) in DebugLine::ALL.into_iter().enumerate() {
                    let allowed = match geometry {
                        Geometry::Landscape => bounds(line),
                        Geometry::Portrait => {
                            Rectangle::new(
                                Point::new(4, i32::try_from(index).checked()?.strict_mul(9).strict_add(4)),
                                Size::new(232, 7),
                            )
                        }
                    };
                    let mut guard = Guard {
                        target,
                        allowed,
                        pixels: 0,
                        escaped: None,
                    };
                    page.draw_fresh_row(&mut guard, index);
                    check_eq!(guard.escaped, None, "{geometry:?} fresh {line:?}");
                    let ink = guard.pixels;
                    guard.pixels = 0;
                    page.draw_line(&mut guard, line);
                    check_eq!(guard.escaped, None, "{geometry:?} replacement {line:?}");
                    let erased = usize::try_from(allowed.size.width.strict_mul(allowed.size.height)).checked()?;
                    check_eq!(guard.pixels, ink.strict_add(erased), "{geometry:?} {line:?}");
                    fresh.0.fill(0);
                    replacement.0.fill(0);
                    page.draw_fresh_row(&mut St7789Renderer::with_geometry(&mut fresh.0, geometry), index);
                    page.draw_line(&mut St7789Renderer::with_geometry(&mut replacement.0, geometry), line);
                    check!(fresh.0 == replacement.0, "{geometry:?} {line:?}");
                }
                let mut invalid = Guard {
                    target,
                    allowed: target,
                    pixels: 0,
                    escaped: None,
                };
                for index in [DebugLine::ALL.len(), usize::MAX] {
                    page.draw_fresh_row(&mut invalid, index);
                }
                check_eq!(invalid.pixels, 0);
            }
        }
        Ok(())
    }

    /// Maximal numbers/labels cannot escape each row, column, panel or translated actual target bounds.
    ///
    /// # Errors
    /// Returns an error for a write outside the row, column, panel or target.
    #[test]
    fn every_operation_clips_maximum_values_to_row_column_panel_and_actual_target() -> Result<(), String> {
        let mut data = measured()?;
        data.current_fps = Some(f32::MAX);
        data.average_fps = Some(-f32::MAX);
        data.frame_count = Some(u32::MAX);
        data.buffer_swaps = Some(u32::MAX);
        data.buffer_waits = Some(u32::MAX);
        data.render_buffer_idx = Some(usize::MAX);
        data.flush_buffer_idx = Some(usize::MAX);
        data.core0_stack_used_kb = Some(u32::MAX);
        data.core0_stack_total_kb = Some(u32::MAX);
        data.core1_stack_used_kb = Some(u32::MAX);
        data.core1_stack_total_kb = Some(u32::MAX);
        data.cpu0_util_percent = Some(u32::MAX);
        data.cpu1_util_percent = Some(u32::MAX);
        data.frame_cycles = Some(u32::MAX);
        data.requested_cpu_hz = Some(u32::MAX);
        data.configured_cpu_hz = Some(u32::MAX);
        data.requested_spi_hz = Some(u32::MAX);
        data.configured_spi_hz = Some(u32::MAX);
        data.requested_voltage_mv = Some(u32::MAX);
        data.vreg_setting_mv = Some(u32::MAX);
        data.static_ram_kb = Some(u32::MAX);
        data.ram_total_kb = Some(u32::MAX);
        data.framebuffer_count = Some(u32::MAX);
        data.framebuffer_bytes = Some(u32::MAX);
        data.source_status = Some(
            "\u{1f980}\u{1f980}\u{1f980}\u{1f980}\u{1f980}\u{1f980}\u{1f980}\u{1f980}\u{1f980}\u{1f980}\u{1f980}\\
             u{1f980}\u{1f980}\u{1f980}\u{1f980}\u{1f980}\u{1f980}\u{1f980}\u{1f980}\nignored",
        );
        data.settings_status = data.source_status;
        data.reset_cause = data.source_status;
        data.config_fault = Some(true);
        data.config_fault_label = data.source_status;
        data.trace = Some(
            FrameTrace::finish(
                FrameToken {
                    buffer: BufferId::Second,
                    sequence: 1,
                },
                RenderTrace {
                    end_us: u64::MAX,
                    queued_us: u64::MAX,
                    sample_us: Some(0),
                    ..RenderTrace::instant(0)
                },
                u64::MAX,
                u64::MAX,
                2,
            )
            .checked()?,
        );
        let map = ControlMap::default();
        for target in [
            Rectangle::new(Point::zero(), Size::new(320, 240)),
            Rectangle::new(Point::new(7, 9), Size::new(190, 222)),
            Rectangle::new(Point::new(-10, -10), Size::new(350, 270)),
        ] {
            let page = DebugPage::new(&data, &map);
            for line in DebugLine::ALL {
                let mut guard = Guard {
                    target,
                    allowed: bounds(line).intersection(&target),
                    pixels: 0,
                    escaped: None,
                };
                page.draw_line(&mut guard, line);
                check_eq!(guard.escaped, None, "escaped operation in {line:?}");
                if guard.allowed.size != Size::zero() {
                    check!(guard.pixels > 0);
                }
            }
            let mut guard = Guard {
                target,
                allowed: Rectangle::new(Point::zero(), Size::new(320, 240)).intersection(&target),
                pixels: 0,
                escaped: None,
            };
            page.draw(&mut guard);
            check_eq!(guard.escaped, None, "escaped debug page");
        }
        Ok(())
    }

    /// Extreme numeric fields preserve units/colour/order, ordinary backpressure stays white, and invalid work stays
    /// unavailable.
    ///
    /// # Errors
    /// Returns an error for a misplaced unit, value color or clock label.
    #[test]
    fn max_numeric_text_keeps_color_units_and_configured_requested_order() -> Result<(), String> {
        let map = ControlMap::default();
        let data = DebugData {
            buffer_waits: Some(u32::MAX),
            cpu0_util_percent: Some(u32::MAX),
            vreg_setting_mv: Some(u32::MAX),
            requested_voltage_mv: Some(u32::MAX),
            ..Default::default()
        };
        for (line, x, y, text, color) in [
            // Waiting for an in-flight transfer is ordinary pipeline backpressure.
            (DebugLine::Waits, 4_i32, 156_i32, "Waits: 4294967295", WHITE),
            (DebugLine::Core0Utilization, 164_i32, 26_i32, "UI work: --", WHITE),
            (
                DebugLine::VregSetting,
                164_i32,
                146_i32,
                "Vset:4294967295/4294967295mV",
                WHITE,
            ),
        ] {
            let mut actual = AlignedFrame::boxed();
            let mut expected = AlignedFrame::boxed();
            DebugPage::new(&data, &map).draw_line(&mut St7789Renderer::new(&mut actual.0), line);
            literal(&mut expected, x, y, 156, text, color)?;
            check!(actual.0 == expected.0);
        }
        Ok(())
    }

    /// Negative completed-transfer FPS renders the same unavailable marker as missing timing evidence.
    ///
    /// # Errors
    /// Returns an error for a negative rate rendered as a measurement.
    #[test]
    fn negative_fps_is_unavailable_instead_of_a_negative_transfer_rate() -> Result<(), String> {
        let map = ControlMap::default();
        let data = DebugData {
            current_fps: Some(-1.0),
            ..Default::default()
        };
        let mut actual = AlignedFrame::boxed();
        let mut expected = AlignedFrame::boxed();
        DebugPage::new(&data, &map).draw_line(&mut St7789Renderer::new(&mut actual.0), DebugLine::DoneFps);
        literal(&mut expected, 4, 26, 156, "Done FPS: --", YELLOW)?;
        check!(actual.0 == expected.0);
        Ok(())
    }

    /// Used-over-capacity, missing stack and nonphysical buffer indices remain explicitly unavailable.
    ///
    /// # Errors
    /// Returns an error for an impossible memory or buffer value shown as valid.
    #[test]
    fn impossible_memory_and_buffer_observations_remain_unavailable() -> Result<(), String> {
        let map = ControlMap::default();
        let data = DebugData {
            core0_stack_used_kb: Some(33),
            core0_stack_total_kb: Some(32),
            core1_stack_used_kb: None,
            core1_stack_total_kb: Some(32),
            static_ram_kb: Some(513),
            ram_total_kb: Some(512),
            render_buffer_idx: Some(2),
            ..Default::default()
        };
        for (line, x, y, text) in [
            (DebugLine::Core0Stack, 164_i32, 54_i32, "SP now: --K/32K"),
            (DebugLine::Core1Stack, 164_i32, 100_i32, "SP seen: --K/32K"),
            (DebugLine::Ram, 164_i32, 174_i32, "Static: --K/512K"),
            (DebugLine::RenderBuffer, 4_i32, 170_i32, "Render: --"),
        ] {
            let mut actual = AlignedFrame::boxed();
            let mut expected = AlignedFrame::boxed();
            DebugPage::new(&data, &map).draw_line(&mut St7789Renderer::new(&mut actual.0), line);
            literal(&mut expected, x, y, 156, text, WHITE)?;
            check!(actual.0 == expected.0, "{text}");
        }
        Ok(())
    }

    /// Remapped navigation hints retain protected Y recovery and HAL-versus-scanout wording within the two footer rows.
    ///
    /// # Errors
    /// Returns an error for a clipped recovery hint or missing scanout qualification.
    #[test]
    fn remapped_footer_preserves_scanout_qualification_and_recovery_below_fault_rows() -> Result<(), String> {
        use dashboard_config::{ButtonId, ControlAction, ControlPage};
        let mut map = ControlMap::default();
        let screen = map.screens.get_mut(ControlPage::Debug.index()).checked()?;
        screen.buttons.get_mut(ButtonId::YGp15.index()).checked()?.tap = ControlAction::Dashboard;
        screen.buttons.get_mut(ButtonId::AGp12.index()).checked()?.hold = ControlAction::Logs;
        let data = measured()?;
        let mut actual = AlignedFrame::boxed();
        let mut expected = AlignedFrame::boxed();
        let page = DebugPage::new(&data, &map);
        for line in [DebugLine::TransferNote, DebugLine::ControlsHint] {
            page.draw_line(&mut St7789Renderer::new(&mut actual.0), line);
        }
        literal(&mut expected, 4, 226, 316, "*HAL return, not scanout", GREEN)?;
        literal(&mut expected, 4, 236, 316, "A hold:Logs | Y hold 2s:Dash/Full", GREEN)?;
        check!(actual.0 == expected.0);
        check!(actual.0.get(..219 * 320 * 2).checked()?.iter().all(|byte| *byte == 0));
        check!(actual.0.get(239 * 320 * 2..).checked()?.iter().all(|byte| *byte == 0));
        Ok(())
    }
}
