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
//! Pixel-boundary and evidence-region checks for live probe, saved capture and slot screens.
#[cfg(test)]
#[path = "../../dashboard-config/tests/support/checks.rs"]
pub mod checks;

#[cfg(test)]
mod tests {
    //! Pixel-boundary and evidence-region checks for live probe, saved capture and slot screens.
    extern crate alloc;
    use core::convert::Infallible;
    use core::ops::Range;

    use dashboard_core::discovery::*;
    use dashboard_core::display::telemetry::FrameRate;
    use embedded_graphics::pixelcolor::Rgb565;
    use embedded_graphics::prelude::*;

    use self::alloc::collections::BTreeMap;
    use super::checks::{Checked as _, check, check_eq};
    #[derive(Default)]
    /// Pixel oracle that rejects any renderer write outside the native landscape panel.
    struct ScreenTarget {
        /// First escaped coordinate, retained even if the caller ignores the target result.
        escaped: Option<Point>,
        /// Last written RGB565 color at each target coordinate.
        pixels: BTreeMap<(i32, i32), Rgb565>,
    }
    impl OriginDimensions for ScreenTarget {
        /// Returns the probe's native 320x240 logical dimensions.
        fn size(&self) -> Size { Size::new(320, 240) }
    }
    impl DrawTarget for ScreenTarget {
        /// Native panel pixel format.
        type Color = Rgb565;
        /// The drawing target records violations independently of the renderer.
        type Error = Infallible;

        /// Retains the latest color at each coordinate in `pixels`.
        ///
        /// # Errors
        /// This target cannot reject writes. The enclosing image check reports out-of-panel coordinates.
        fn draw_iter<I>(
            &mut self,
            pixels: I,
        ) -> Result<(), Self::Error>
        where
            I: IntoIterator<Item = Pixel<Rgb565>>,
        {
            for Pixel(point, color) in pixels {
                if self.escaped.is_none() && !inside_panel(point) {
                    self.escaped = Some(point);
                }
                *self.pixels.entry((point.x, point.y)).or_insert(color) = color;
            }
            Ok(())
        }
    }
    /// Checks the panel extent shared by both targets, excluding column 320 and row 240.
    fn inside_panel(point: Point) -> bool { (0_i32..320_i32).contains(&point.x) && (0_i32..240_i32).contains(&point.y) }

    /// Runs one screen `draw` on a fresh target and returns the final color at every written point.
    ///
    /// # Errors
    /// Reports the first escaped write, even if a later draw covers it.
    fn image(draw: impl FnOnce(&mut ScreenTarget) -> Result<(), Infallible>) -> Result<ScreenTarget, String> {
        let mut target = ScreenTarget::default();
        draw(&mut target).checked()?;
        check_eq!(target.escaped, None, "outside the 320 by 240 panel");
        Ok(target)
    }

    /// Returns a full 48-peer catalogue with long synthetic names and fixed unknown-age observations.
    fn populated() -> Probe {
        let mut probe = Probe::new();
        for index in 0..48 {
            probe.state_mut().catalog.observe(Advertisement::new(
                Peer {
                    address: [index; 6],
                    random: true,
                },
                ReportKind::Connectable,
                -99,
                &[
                    30, 9, b'A', b'A', b'A', b'A', b'A', b'A', b'A', b'A', b'A', b'A', b'A', b'A', b'A', b'A', b'A',
                    b'A', b'A', b'A', b'A', b'A', b'A', b'A', b'A', b'A', b'A', b'A', b'A', b'A', b'A',
                ],
                0,
            ));
        }
        probe
    }
    #[test]
    /// Exercises every radio phase with first/last/invalid selection and maximum clock, rejecting stray pixels.
    ///
    /// # Errors
    /// Any phase or extreme selection causes an out-of-panel write.
    fn every_phase_and_extreme_selection_stays_on_display() -> Result<(), String> {
        let mut probe = populated();
        for phase in [
            RadioPhase::Starting,
            RadioPhase::Scanning,
            RadioPhase::Paused,
            RadioPhase::Stopping,
            RadioPhase::Connecting,
            RadioPhase::Discovering,
            RadioPhase::Disconnecting,
            RadioPhase::Fault,
        ] {
            probe.state_mut().phase = phase;
            for selected in [0, 47, usize::MAX] {
                probe.state_mut().selected = selected;
                check!(
                    !image(|display| render(display, &probe, u64::MAX))?.pixels.is_empty(),
                    "the screen must write pixels"
                );
            }
        }
        Ok(())
    }
    #[test]
    /// Renders a maximum characteristic/value inventory across all pages and proves oversized page indices clamp.
    ///
    /// # Errors
    /// Inventory setup fails, a detail page escapes the panel or clamping changes the final image.
    fn detail_pages_cover_large_inspection_and_clamp() -> Result<(), String> {
        let mut probe = populated();
        check!(matches!(
            probe.input(Input::Click, 0),
            Some(Request {
                action: Action::Inspect(_),
                revision: _,
            })
        ));
        for index in 0..64 {
            probe
                .state_mut()
                .inspection
                .characteristics
                .push(Characteristic {
                    service_start: 1,
                    declaration: index * 2 + 1,
                    handle: index * 2 + 2,
                    properties: 0xFF,
                    uuid: Uuid::from_wire(&[0xFF; 16]).checked()?,
                })
                .checked()?;
        }
        for _ in 0_u8..8 {
            probe
                .state_mut()
                .inspection
                .values
                .push(InfoValue {
                    service_start: 1,
                    handle: 3,
                    failure: None,
                    elapsed_ms: 1,
                    uuid: 0x2A29,
                    value: Payload::new(&[0xFF; 64]),
                    result: ReadResult::Ok,
                })
                .checked()?;
        }
        check!(page_count(&probe) > 20);
        for page in 0..page_count(&probe) {
            probe.state_mut().page = page;
            check!(
                !image(|display| render(display, &probe, 0))?.pixels.is_empty(),
                "the screen must write pixels"
            );
        }
        probe.state_mut().page = usize::MAX;

        let last = image(|display| render(display, &probe, 0))?;
        probe.state_mut().page = page_count(&probe).checked_sub(1).checked()?;

        let expected = image(|display| render(display, &probe, 0))?;
        check_eq!(last.pixels, expected.pixels);
        Ok(())
    }
    #[test]
    /// Verifies the startup spinner changes pixels after 200 ms without a rendered-frame counter.
    ///
    /// # Errors
    /// Rendering fails or the spinner pixels remain unchanged after 200 ms.
    fn spinner_is_elapsed_time_based() -> Result<(), String> {
        let probe = Probe::new();
        let mut initial = ScreenTarget::default();
        let mut advanced = ScreenTarget::default();
        render(&mut initial, &probe, 0).checked()?;
        render(&mut advanced, &probe, 200).checked()?;
        check!(initial.pixels != advanced.pixels, "spinner did not advance");
        Ok(())
    }

    #[test]
    /// Changes diagnostics on both screens and multiple radio phases, asserting only the reserved telemetry rows
    /// change.
    ///
    /// # Errors
    /// Telemetry is missing, either row is unchanged or changes cross the diagnostic band.
    fn telemetry_is_always_visible_and_does_not_overpaint_other_regions() -> Result<(), String> {
        let mut probe = populated();
        for screen in [Screen::List, Screen::Details] {
            probe.state_mut().screen = screen;
            for phase in [
                RadioPhase::Scanning,
                RadioPhase::Paused,
                RadioPhase::Connecting,
                RadioPhase::Fault,
            ] {
                probe.state_mut().phase = phase;
                probe.state_mut().diagnostics = ProbeDiagnostics::default();

                let before = image(|display| render(display, &probe, 500))?;
                probe.state_mut().diagnostics = ProbeDiagnostics {
                    fps: Some(FrameRate {
                        current: 20.0,
                        average: 19.5,
                    }),
                    work: [Some(200), Some(1000)],
                    ram: Some(MemoryUse {
                        used: 372_720,
                        total: 0x0008_0000,
                    }),
                    stacks: [
                        Some(MemoryUse {
                            used: 4097,
                            total: 151_568,
                        }),
                        Some(MemoryUse {
                            used: 2048,
                            total: 0x8000,
                        }),
                    ],
                };

                let after = image(|display| render(display, &probe, 500))?;
                let changes: Vec<_> = before
                    .pixels
                    .iter()
                    .filter(|&(point, color)| after.pixels.get(point) != Some(color))
                    .collect();
                check!(!changes.is_empty(), "telemetry missing for {screen:?}/{phase:?}");
                check!(changes.iter().all(|&(&(column, row), _)| {
                    (10_i32..310_i32).contains(&column) && (25_i32..47_i32).contains(&row)
                }));
                check!(changes.iter().any(|&(&(_, row), _)| (25_i32..35_i32).contains(&row)));
                check!(changes.iter().any(|&(&(_, row), _)| (37_i32..47_i32).contains(&row)));
            }
        }
        Ok(())
    }

    #[test]
    /// Exercises maximum-width failure/scan evidence while preserving header diagnostics and footer pixels on every
    /// page.
    ///
    /// # Errors
    /// Failure or scan evidence changes pixels outside the status and detail regions.
    fn failure_and_scan_pages_preserve_telemetry_and_footer_pixels() -> Result<(), String> {
        let mut probe = populated();
        check!(matches!(
            probe.input(Input::Click, 0),
            Some(Request {
                action: Action::Inspect(_),
                revision: _,
            })
        ));
        probe.state_mut().phase = RadioPhase::Paused;

        let before = image(|display| render(display, &probe, 0))?;
        probe.event(Event::Failure {
            revision: probe.state().request.revision,
            failure: InspectionFailure {
                stage: FailureStage::Characteristics,
                reason: FailureReason::Att(255),
                range: Some((1, u16::MAX)),
                last_accepted: Some((0xFFFE, u16::MAX)),
                rejected: Some(RejectedDeclaration::from_wire(u16::MAX, &[0xFF; 253])),
                elapsed_ms: Some(u32::MAX),
            },
        });
        probe.event(Event::FailureContext {
            revision: probe.state().request.revision,
            context: ConnectionFailureContext {
                local_error: Some(FailureReason::UnexpectedResponse),
                disconnect_reason: Some(255),
            },
        });
        probe.state_mut().scan_diagnostics.record(ScanFailure {
            kind: ScanErrorKind::InvalidSize,
            revision: u32::MAX,
            index: 254,
            total_reports: 255,
            report_bytes: u16::MAX,
            remaining_bytes: u16::MAX,
            declared_data_len: Some(u8::MAX),
            at_ms: u64::MAX,
        });
        probe.state_mut().scan_diagnostics.total = u32::MAX;
        probe.state_mut().scan_diagnostics.invalid_size = u32::MAX;
        probe.state_mut().malformed_reports = u32::MAX;
        for page in 0..page_count(&probe) {
            probe.state_mut().page = page;

            let after = image(|display| render(display, &probe, 0))?;
            let changes: Vec<_> = before
                .pixels
                .iter()
                .filter(|&(point, color)| after.pixels.get(point) != Some(color))
                .collect();
            check!(!changes.is_empty());
            check!(
                changes.iter().all(|&(&(column, row), _)| {
                    (10_i32..310_i32).contains(&column) && (61_i32..198_i32).contains(&row)
                }),
                "failure content escaped status/body or changed header/footer on page {page}"
            );
        }
        Ok(())
    }

    #[test]
    /// Confirms fault-latch hints affect only the status band even when malformed-report counts are saturated.
    ///
    /// # Errors
    /// A latched hint is invisible or alters pixels outside the status band.
    fn latched_scan_hint_changes_only_the_status_band_even_with_saturated_counts() -> Result<(), String> {
        let mut probe = populated();
        probe.state_mut().malformed_reports = u32::MAX;

        let before = image(|display| render(display, &probe, 0))?;
        for latch in [ErrorLatch::ScanOnly, ErrorLatch::Other] {
            probe.state_mut().fault_latch = match latch {
                ErrorLatch::None => FaultLatch::EMPTY,
                ErrorLatch::ScanOnly => FaultLatch::single(Fault::Scan),
                ErrorLatch::Other => {
                    let all = FaultLatch::from_parts(0x1FF, 6).checked()?;
                    check_eq!(all.first(), Some(Fault::Encoder), "schema code 6");
                    all
                }
            };

            let after = image(|display| render(display, &probe, 0))?;
            let changes: Vec<_> = before
                .pixels
                .iter()
                .filter(|&(point, color)| after.pixels.get(point) != Some(color))
                .collect();
            check!(!changes.is_empty());
            check!(
                changes
                    .iter()
                    .all(|&(&(column, row), _)| (10_i32..310_i32).contains(&column) && (61_i32..71_i32).contains(&row))
            );
        }
        Ok(())
    }

    /// Builds the saved-page test's inspection with one service, characteristic, descriptor and short read.
    ///
    /// # Errors
    /// Returns an error if Inspect cannot start, UUID parsing fails or the bounded inventory rejects a row.
    fn saved_probe() -> Result<Probe, String> {
        let mut probe = populated();
        check!(matches!(
            probe.input(Input::Click, 0),
            Some(Request {
                action: Action::Inspect(_),
                revision: _,
            })
        ));
        probe
            .state_mut()
            .inspection
            .services
            .push(Service {
                start: 1,
                end: 9,
                uuid: Uuid::from_wire(&[0, 0x18]).checked()?,
            })
            .checked()?;
        probe
            .state_mut()
            .inspection
            .characteristics
            .push(Characteristic {
                service_start: 1,
                declaration: 2,
                handle: 3,
                properties: 2,
                uuid: Uuid::from_wire(&[1, 0x2A]).checked()?,
            })
            .checked()?;
        probe
            .state_mut()
            .inspection
            .descriptors
            .push(Descriptor {
                service_start: 1,
                characteristic_handle: 3,
                handle: 4,
                uuid: Uuid::from_wire(&[1, 0x29]).checked()?,
            })
            .checked()?;
        probe
            .state_mut()
            .inspection
            .values
            .push(InfoValue {
                service_start: 1,
                handle: 3,
                uuid: 0x2A01,
                value: Payload::new(&[0xFF]),
                result: ReadResult::Ok,
                failure: None,
                elapsed_ms: u32::MAX,
            })
            .checked()?;
        Ok(probe)
    }

    /// Draws the current slot prompt from `ui` with live `diagnostic` values.
    /// The saved-page test exercises an empty slot and three distinct protected or invalid states.
    ///
    /// # Errors
    /// Reports an escaped pixel or a prompt that wrote nothing.
    fn check_slots(
        ui: &capture_ui::CaptureUi,
        diagnostic: ProbeDiagnostics,
    ) -> Result<(), String> {
        let prompt = image(|display| render_slots(display, ui, diagnostic))?;
        check!(!prompt.pixels.is_empty(), "the slot prompt must write pixels");
        Ok(())
    }

    #[test]
    /// Checks saved-page clamping, stable live diagnostics/footer and slot prompts for blocked/empty/unknown/corrupt
    /// states.
    ///
    /// # Errors
    /// Capture admission, page clamping, protected screen regions or slot prompts differ.
    fn saved_pages_and_slot_prompts_fit_and_preserve_the_same_diagnostics_band() -> Result<(), String> {
        use capture_ui::{
            Action as CaptureAction,
            CaptureUi,
            Completion,
            Context,
            Input as CaptureInput,
            SaveAvailability,
            Slot,
        };
        let probe = saved_probe()?;
        let mut bytes = [0; 8192];
        let encoded_len = capture::encode(
            &probe,
            capture::BuildIdentity {
                source_digest: [0xAA; 32],
                cpu_hz: 280_000_000,
                spi_hz: 70_000_000,
                profile: capture::BuildProfile::Expert280,
                source_identity_available: true,
            },
            1,
            &mut bytes,
        )
        .checked()?;
        let mut decoder = capture::Decoder::new();
        let view = decoder.decode(bytes.get(..encoded_len).checked()?).checked()?;
        let diagnostic = ProbeDiagnostics::default();

        let first = image(|display| render_saved(display, &view, 0, 0, diagnostic))?;
        for page in 0..saved_page_count(&view) {
            let target = image(|display| render_saved(display, &view, 0, page, diagnostic))?;
            for (&point, &pixel) in &first.pixels {
                if (25_i32..47_i32).contains(&point.1) || point.1 >= 204_i32 {
                    check_eq!(target.pixels.get(&point), Some(&pixel));
                }
            }
        }
        let last_page = saved_page_count(&view).checked_sub(1).checked()?;
        let clamped = image(|display| render_saved(display, &view, 255, usize::MAX, diagnostic))?;
        let last = image(|display| render_saved(display, &view, 255, last_page, diagnostic))?;
        check_eq!(clamped.pixels, last.pixels);
        let mut ui = CaptureUi::new();
        let context = Context {
            save: SaveAvailability::Ready,
            revision: 1,
        };
        check_eq!(ui.input(CaptureInput::XDown, 0, context), None);
        let CaptureAction::Refresh { id } = ui.tick(2000).checked()? else {
            return Err(String::from("two-second X hold did not refresh the directory"));
        };
        check_slots(&ui, diagnostic)?;
        check!(ui.complete(
            id,
            Completion::listed(
                [
                    Slot::SavedBlocked { generation: u64::MAX },
                    Slot::Empty,
                    Slot::Unsupported,
                    Slot::Corrupt,
                ],
                [None; 4],
            ),
        ));
        check_eq!(ui.input(CaptureInput::XUp, 2001, context), None);
        for selected in 0..4 {
            check_slots(&ui, diagnostic)?;
            check_eq!(ui.input(CaptureInput::XDown, 2100 + selected * 10, context), None);
            let effect = ui.input(CaptureInput::XUp, 2101 + selected * 10, context);
            if selected == 1 {
                check!(matches!(
                    effect,
                    Some(CaptureAction::Save {
                        slot: 1,
                        overwrite: false,
                        id: _,
                        revision: _,
                    })
                ));
            } else {
                check_eq!(effect, None);
            }
            check_slots(&ui, diagnostic)?;
            if let Some(pending_id) = ui.pending() {
                check!(ui.complete(pending_id, Completion::failed(capture_ui::UiError::Storage)));
            }
            check_eq!(ui.input(CaptureInput::Back, 2102 + selected * 10, context), None);
            check_eq!(ui.input(CaptureInput::Turn(1), 2103 + selected * 10, context), None);
        }
        Ok(())
    }

    /// Compare `before` with `after` in the half-open pixel `rows`, returning true on a changed pixel.
    /// The timeout test checks status rows 61 to 70 and footer rows 206 to 215.
    ///
    /// # Errors
    /// Reports a missing target pixel in the reference region.
    fn band_changed(
        before: &ScreenTarget,
        after: &ScreenTarget,
        rows: Range<i32>,
    ) -> Result<bool, String> {
        let mut changed = false;
        for (&point, color) in &before.pixels {
            if rows.contains(&point.1) {
                changed |= after.pixels.get(&point).checked()? != color;
            }
        }
        Ok(changed)
    }

    /// Timeout guidance changes only when the exact owner completes; a failure is not rendered as successful storage.
    ///
    /// # Errors
    /// Stale completion alters the pending status or final status and controls fail to reflect the outcome.
    #[test]
    fn timeout_status_tracks_actual_owner_completion() -> Result<(), String> {
        use capture_ui::{Action, CaptureUi, Completion, Context, Input, SaveAvailability, Slot};
        for failed in [false, true] {
            let mut ui = CaptureUi::new();
            let context = Context {
                save: SaveAvailability::Ready,
                revision: 1,
            };
            let Some(Action::Refresh { id }) = ui.input(Input::XHold, 0, context) else {
                return Err(String::from("X hold did not start a directory operation"));
            };
            check_eq!(ui.tick(30_000), None);

            let pending = image(|display| render_slots(display, &ui, ProbeDiagnostics::default()))?;
            let completion = if failed {
                Completion::failed(capture_ui::UiError::Storage)
            } else {
                Completion::listed([Slot::Empty; 4], [None; 4])
            };
            check!(!ui.complete(id.checked_add(1).checked()?, completion));

            let stale = image(|display| render_slots(display, &ui, ProbeDiagnostics::default()))?;
            check_eq!(pending.pixels, stale.pixels);
            check!(ui.complete(id, completion));

            let finished = image(|display| render_slots(display, &ui, ProbeDiagnostics::default()))?;
            check!(
                band_changed(&pending, &finished, 61_i32..71_i32)?,
                "status must no longer claim an owner is still running"
            );
            check_eq!(ui.input(Input::Back, 30_001, context), None);

            let directory = image(|display| render_slots(display, &ui, ProbeDiagnostics::default()))?;
            check!(
                band_changed(&finished, &directory, 206_i32..216_i32)?,
                "error footer must not advertise ignored slot controls"
            );
        }
        Ok(())
    }

    /// Larger host surface that rejects writes outside the panel and injects one drawing failure.
    struct BoundedFailureTarget {
        /// Number of accepted pixel writes, including overdraw.
        written: usize,
        /// Reject the next pixel when this many writes have succeeded.
        fail_after: usize,
        /// A renderer must propagate the first error without any later target call.
        failed: bool,
        /// A later target call or escaped coordinate invalidates even a correctly propagated injection.
        violated: bool,
    }

    impl OriginDimensions for BoundedFailureTarget {
        /// Returns an intentionally larger surface so panel clipping must come from the renderer.
        fn size(&self) -> Size { Size::new(400, 300) }
    }

    impl DrawTarget for BoundedFailureTarget {
        /// Native utility pixel format.
        type Color = Rgb565;
        /// Distinguishes the injected stop from bounds or ownership violations.
        type Error = String;

        /// Counts writes in `pixels` up to the injected failure, retaining the accepted count.
        ///
        /// # Errors
        /// Fails on an out-of-panel coordinate, a call after failure or the selected stop index.
        fn draw_iter<I>(
            &mut self,
            pixels: I,
        ) -> Result<(), Self::Error>
        where
            I: IntoIterator<Item = Pixel<Rgb565>>,
        {
            self.violated |= self.failed;
            check!(!self.violated, "drawing continued after a target error");
            for Pixel(point, _) in pixels {
                self.violated |= !inside_panel(point);
                check!(!self.violated, "outside panel at {point:?}");
                if self.written == self.fail_after {
                    self.failed = true;
                    return Err(String::from("injected draw failure"));
                }
                self.written = self.written.checked_add(1).checked()?;
            }
            Ok(())
        }
    }

    /// The test targets must report escaped coordinates and attempts to draw after an injected failure.
    ///
    /// # Errors
    /// A valid corner is rejected, an escaped write goes unnoticed or a second call hides the initial error.
    #[test]
    fn pixel_oracles_preserve_bounds_and_first_error_evidence() -> Result<(), String> {
        let corner = Pixel(Point::new(319, 239), Rgb565::WHITE);
        let valid = image(|display| display.draw_iter([corner]))?;
        check_eq!(valid.pixels.get(&(319_i32, 239_i32)), Some(&Rgb565::WHITE));
        for point in [
            Point::new(-1, 0),
            Point::new(0, -1),
            Point::new(320, 0),
            Point::new(0, 240),
        ] {
            let escaped = Pixel(point, Rgb565::BLACK);
            check!(
                image(|display| display.draw_iter([escaped, corner])).is_err(),
                "escaped {point:?}"
            );
            let mut large = BoundedFailureTarget {
                written: 0,
                fail_after: 1,
                failed: false,
                violated: false,
            };
            check!(large.draw_iter([escaped]).is_err());
            check!(large.violated);
            check_eq!(large.written, 0);
        }
        let mut target = BoundedFailureTarget {
            written: 0,
            fail_after: 1,
            failed: false,
            violated: false,
        };
        check_eq!(
            target.draw_iter([corner, corner]),
            Err(String::from("injected draw failure"))
        );
        check!(target.failed && !target.violated);
        check!(target.draw_iter([corner]).is_err());
        check!(target.violated);
        check_eq!(target.written, 1);
        Ok(())
    }

    /// Live/saved/slot rendering retains panel clipping on a larger target and stops on draw failure.
    ///
    /// # Errors
    /// Any screen escapes the panel, draws after failure or reports the wrong write boundary.
    #[test]
    fn all_screens_clip_larger_targets_and_propagate_first_draw_error() -> Result<(), String> {
        let probe = populated();
        let mut bytes = [0; 8192];
        let len = capture::encode(
            &probe,
            capture::BuildIdentity {
                source_digest: [0; 32],
                cpu_hz: 150_000_000,
                spi_hz: 37_500_000,
                profile: capture::BuildProfile::Stock,
                source_identity_available: false,
            },
            1,
            &mut bytes,
        )
        .checked()?;
        let mut decoder = capture::Decoder::new();
        let saved = decoder.decode(bytes.get(..len).checked()?).checked()?;
        for screen in 0_u8..3 {
            let draw = |target: &mut BoundedFailureTarget| {
                match screen {
                    0 => render(target, &probe, 0),
                    1 => render_saved(target, &saved, 0, 0, probe.state().diagnostics),
                    _ => render_slots(target, &capture_ui::CaptureUi::new(), probe.state().diagnostics),
                }
            };
            let mut complete = BoundedFailureTarget {
                written: 0,
                fail_after: usize::MAX,
                failed: false,
                violated: false,
            };
            draw(&mut complete).checked()?;
            check!(!complete.violated);
            for fail_after in [
                0,
                10,
                5000,
                complete.written.checked_div(2).checked()?,
                complete.written.checked_sub(1).checked()?,
                complete.written,
            ] {
                let mut target = BoundedFailureTarget {
                    written: 0,
                    fail_after,
                    failed: false,
                    violated: false,
                };
                let expected = if fail_after < complete.written {
                    Err(String::from("injected draw failure"))
                } else {
                    Ok(())
                };
                check_eq!(draw(&mut target), expected);
                check!(!target.violated);
                check_eq!(target.failed, fail_after < complete.written);
                check_eq!(target.written, fail_after);
            }
        }
        Ok(())
    }
}
