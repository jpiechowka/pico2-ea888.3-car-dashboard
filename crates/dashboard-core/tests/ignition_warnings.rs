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
//! Synthetic group warning thresholds, membership, acknowledgment and popup paging.

#[cfg(test)]
#[path = "../../dashboard-config/tests/support/mod.rs"]
pub mod support;

#[cfg(test)]
mod tests {
    //! Exercise synthetic cylinder warning episodes and their completed popup content.
    use dashboard_config::{
        ControlAction,
        IgnitionWarningPresentation,
        Placement,
        Span,
        ValidatedConfig,
        default_config,
        default_ignition_widget,
        validate,
    };
    use dashboard_core::acquisition::AcquisitionModel;
    use dashboard_core::alarms::{RuleIndex, Status};
    use dashboard_core::dashboard::Overlay;
    use dashboard_core::ignition::Cylinder;
    use dashboard_core::pages::Page;
    use dashboard_core::samples::Quality;
    use dashboard_core::status_led::PresentedScene;
    use dashboard_core::view_state::{WarningPage, WarningPager};
    use dashboard_core::warning_state::{Attention, WarningCommand};
    use dashboard_core::widgets::draw_warning_page;

    use super::support::{Checked as _, check, check_eq};

    /// Returns a single synthetic group with 100 ms on/off dwell; `latch` enables
    /// remembered episodes and five-second snooze.
    ///
    /// # Errors
    /// Reports a full widget list or an invalid warning or control mapping.
    fn config(latch: bool) -> Result<ValidatedConfig, String> {
        let mut config = default_config();
        config.widgets.clear();
        let mut widget = default_ignition_widget(
            1,
            1,
            Placement {
                column: 0,
                row: 0,
                span: Span::OneByOne,
            },
        );
        widget.warning.enabled = true;
        widget.warning.on_ms = 100;
        widget.warning.off_ms = 100;
        widget.warning.advanced.latch = latch;
        widget.warning.advanced.snooze_s = if latch { 5 } else { 0 };
        config.controls.screens[0].buttons[0].tap = ControlAction::AcknowledgeWarnings;
        config.widgets.push(widget).checked()?;
        validate(config).checked()
    }

    /// Returns success when zero stays normal and only fresh negative captures advance shared dwell.
    ///
    /// # Errors
    ///
    /// Reports an invalid rule setup, wrong threshold decision, premature activation or stale mask.
    #[test]
    fn strict_negative_default_and_capture_driven_shared_dwell() -> Result<(), String> {
        let config = config(false)?;
        let mut owner = AcquisitionModel::demo_configured(&config);
        let index = RuleIndex::new(0).checked()?;
        check!(owner.ingest_ignition_demo([0.0, -0.0, 1.0, 0.0], 0));
        check_eq!(owner.snapshot().rule_status_at(index, 0), Status::Normal);
        check!(owner.ingest_ignition_demo([0.0, -2.0, 0.0, 0.0], 100));
        check_eq!(owner.snapshot().rule_status_at(index, 100), Status::Pending);
        owner.tick(200);
        check_eq!(owner.snapshot().rule_status_at(index, 200), Status::Pending);
        check!(owner.ingest_batch([1.0, 90.0, 95.0, 80.0, 30.0, 700.0, 13.8, 1.0], 200));
        check_eq!(owner.snapshot().rule_status_at(index, 200), Status::Pending);
        check!(owner.ingest_ignition_demo([0.0, -2.0, 0.0, 0.0], 200));
        let snapshot = owner.snapshot();
        check_eq!(snapshot.rule_status_at(index, 200), Status::Active);
        check_eq!(snapshot.ignition_warning_mask_at(index, 200), 0b0010);
        check_eq!(snapshot.ignition_warning_mask_at(index, 701), 0);
        check_eq!(snapshot.rule_status_at(index, 701), Status::Unavailable);

        Ok(())
    }

    /// Returns success when cylinders retain independent hysteresis and clearing requires four fresh readings.
    ///
    /// # Errors
    ///
    /// Reports an invalid fixture, incorrect per-cylinder hysteresis or unsafe latch clearance.
    #[test]
    fn independent_hysteresis_and_all_cylinders_required_for_clear() -> Result<(), String> {
        let mut candidate = config(true)?.config().clone();
        candidate.widgets.first_mut().checked()?.warning.trigger = -2.0;
        candidate.widgets.first_mut().checked()?.warning.clear = -1.0;
        let config = validate(candidate).checked()?;
        let mut owner = AcquisitionModel::demo_configured(&config);
        let index = RuleIndex::new(0).checked()?;
        for at in [0, 100] {
            check!(owner.ingest_ignition_demo([-2.0, -3.0, -1.5, 0.0], at));
        }
        check_eq!(owner.snapshot().ignition_warning_mask_at(index, 100), 0b0010);
        check!(owner.ingest_ignition_demo([-3.0, -1.5, -1.5, 0.0], 200));
        check_eq!(owner.snapshot().ignition_warning_mask_at(index, 200), 0b0011);
        check!(owner.mark_ignition_fault(Cylinder::One, Quality::TransportError, 201));
        check_eq!(owner.snapshot().ignition_warning_mask_at(index, 201), 0b0010);
        check!(owner.ingest_ignition_demo([f32::NAN, 0.0, 0.0, 0.0], 300));
        check!(owner.ingest_ignition_demo([f32::NAN, 0.0, 0.0, 0.0], 400));
        let missing = owner.snapshot();
        check_eq!(missing.rule_status_at(index, 400), Status::Unavailable);
        check!(missing.warning_eligibility(index, 400).latched);
        check!(!missing.warning_eligibility(index, 400).cleared);
        check_eq!(missing.ignition_warning_latched_mask(index), 0b0011);
        for at in [500, 600] {
            check!(owner.ingest_ignition_demo([0.0; 4], at));
        }
        check!(owner.snapshot().warning_eligibility(index, 600).cleared);

        Ok(())
    }

    /// Returns success when a joining cylinder renews the episode and a stale sibling cannot hide it.
    ///
    /// # Errors
    ///
    /// Reports an invalid command context, lost sibling warning or acknowledgment covering a new episode.
    #[test]
    fn new_member_changes_episode_identity_and_preserves_fresh_sibling() -> Result<(), String> {
        let config = config(true)?;
        let mut owner = AcquisitionModel::demo_configured(&config);
        let index = RuleIndex::new(0).checked()?;
        for at in [0, 100] {
            check!(owner.ingest_ignition_demo([-1.0, 0.0, 0.0, 0.0], at));
        }
        let previous = owner.snapshot();
        let old_command = WarningCommand {
            request_id: 1,
            run_id: previous.warning_run_id().checked()?,
            observed_event_serial: previous.warning_event_serial(),
            rules: 1,
        };
        check_eq!(owner.apply_warning_command(old_command, 100).accepted, 1);
        check!(owner.ingest_ignition_demo([-1.0, -2.0, 0.0, 0.0], 200));
        let joined = owner.snapshot();
        check!(joined.warning_event_serial() > previous.warning_event_serial());
        check!(!joined.warning_eligibility(index, 200).acknowledged);
        check_eq!(
            joined.warning_eligibility(index, 200).attention_gate,
            Attention::Enabled
        );
        check_eq!(
            owner
                .apply_warning_command(
                    WarningCommand {
                        request_id: 2,
                        ..old_command
                    },
                    200
                )
                .rejected,
            1
        );
        check!(owner.ingest_ignition_demo([f32::NAN, -2.0, 0.0, 0.0], 700));
        let mixed = owner.snapshot();
        check_eq!(mixed.rule_status_at(index, 701), Status::Active);
        check_eq!(mixed.ignition_warning_mask_at(index, 701), 0b0010);

        Ok(())
    }

    /// Returns success when vehicle mode rejects synthetic ignition data and disables the group rule.
    ///
    /// # Errors
    ///
    /// Reports a fixture failure, accepted synthetic vehicle capture or enabled rule.
    #[test]
    fn group_warning_is_disabled_in_vehicle_mode() -> Result<(), String> {
        let config = config(false)?;
        let mut vehicle = AcquisitionModel::configured(&config, 0x7E8);
        check!(!vehicle.ingest_ignition_demo([-3.0; 4], 0));
        check_eq!(
            vehicle.snapshot().rule_status_at(RuleIndex::new(0).checked()?, 0),
            Status::Disabled
        );

        Ok(())
    }

    /// Returns success when fresh clear data after a silent gap cannot revive an old warning.
    ///
    /// # Errors
    ///
    /// Reports a configuration failure, revived active warning or incorrect latch clearance.
    #[test]
    fn silent_gap_requires_new_activation_and_does_not_revive_an_old_warning() -> Result<(), String> {
        for latch in [false, true] {
            let config = config(latch)?;
            let mut owner = AcquisitionModel::demo_configured(&config);
            let index = RuleIndex::new(0).checked()?;
            for at in [0, 100] {
                check!(owner.ingest_ignition_demo([-1.0, 0.0, 0.0, 0.0], at));
            }
            check!(owner.ingest_ignition_demo([0.0; 4], 1_000));
            check!(owner.snapshot().rule_status_at(index, 1_000) != Status::Active);
            owner.tick(1_001);
            check!(owner.snapshot().rule_status_at(index, 1_001) != Status::Active);
            check!(owner.ingest_ignition_demo([0.0; 4], 1_100));
            if latch {
                check!(owner.snapshot().warning_eligibility(index, 1_100).cleared);
            } else {
                check_eq!(owner.snapshot().rule_status_at(index, 1_100), Status::Normal);
            }
        }

        Ok(())
    }

    /// Returns success when clear siblings cannot bridge an interruption in negative evidence.
    ///
    /// # Errors
    ///
    /// Reports an invalid dwell configuration or an activation despite interrupted negative evidence.
    #[test]
    fn clear_siblings_cannot_bridge_a_gap_in_negative_support() -> Result<(), String> {
        let mut candidate = config(false)?.config().clone();
        candidate.widgets.first_mut().checked()?.warning.on_ms = 1000;
        let config = validate(candidate).checked()?;
        let mut owner = AcquisitionModel::demo_configured(&config);
        let index = RuleIndex::new(0).checked()?;
        check!(owner.ingest_ignition_demo([-1.0, 0.0, 0.0, 0.0], 0));
        check!(owner.ingest_ignition_demo([f32::NAN, 0.0, 0.0, 0.0], 500));
        check!(owner.ingest_ignition_demo([f32::NAN, -1.0, 0.0, 0.0], 1000));
        check_eq!(owner.snapshot().rule_status_at(index, 1000), Status::Pending);
        check_eq!(owner.snapshot().ignition_warning_mask_at(index, 1000), 0);

        Ok(())
    }

    /// Returns success when a recovered cylinder must cross its trigger again regardless of sibling activity.
    ///
    /// # Errors
    ///
    /// Reports a failed fixture or a recovered member that keeps its expired hysteresis state.
    #[test]
    fn stale_member_must_retrigger_even_with_a_fresh_negative_sibling() -> Result<(), String> {
        for sibling in [0.0, -3.0] {
            let mut candidate = config(false)?.config().clone();
            candidate.widgets.first_mut().checked()?.warning.trigger = -2.0;
            candidate.widgets.first_mut().checked()?.warning.clear = -1.0;
            let config = validate(candidate).checked()?;
            let mut owner = AcquisitionModel::demo_configured(&config);
            let index = RuleIndex::new(0).checked()?;
            for at in [0, 100] {
                check!(owner.ingest_ignition_demo([-3.0, sibling, 0.0, 0.0], at));
            }
            check!(owner.ingest_ignition_demo([f32::NAN, sibling, 0.0, 0.0], 600));
            check!(owner.ingest_ignition_demo([-1.5, sibling, 0.0, 0.0], 700));
            check_eq!(owner.snapshot().ignition_warning_mask_at(index, 700) & 1, 0);
            if sibling < 0.0 {
                check_eq!(owner.snapshot().ignition_warning_mask_at(index, 700), 2);
            } else {
                check_eq!(owner.snapshot().rule_status_at(index, 700), Status::Normal);
            }
        }

        Ok(())
    }

    /// Returns success when a gap restarts the full clear dwell for both batch and typed recovery.
    ///
    /// # Errors
    ///
    /// Reports a failed capture, premature clearance or missed clearance after a full second of support.
    #[test]
    fn clear_dwell_restarts_after_any_member_gap_in_batch_and_typed_recovery() -> Result<(), String> {
        use dashboard_core::ignition::IgnitionSample;
        use dashboard_core::samples::Source;
        for typed in [false, true] {
            let mut candidate = config(true)?.config().clone();
            candidate.widgets.first_mut().checked()?.warning.off_ms = 1000;
            let config = validate(candidate).checked()?;
            let mut owner = AcquisitionModel::demo_configured(&config);
            let index = RuleIndex::new(0).checked()?;
            for at in [0, 100] {
                check!(owner.ingest_ignition_demo([-1.0, 0.0, 0.0, 0.0], at));
            }
            check!(owner.ingest_ignition_demo([0.0; 4], 200));
            check!(owner.ingest_ignition_demo([f32::NAN, 0.0, 0.0, 0.0], 700));
            if typed {
                owner
                    .ingest_ignition(
                        IgnitionSample {
                            cylinder: Cylinder::One,
                            degrees: 0.0,
                            received_at_ms: 1200,
                            sequence: 4,
                            source: Source::Demo,
                        },
                        1200,
                    )
                    .checked()?;
                check!(owner.ingest_ignition_demo([f32::NAN, 0.0, 0.0, 0.0], 1200));
            } else {
                check!(owner.ingest_ignition_demo([0.0; 4], 1200));
            }
            check!(!owner.snapshot().warning_eligibility(index, 1200).cleared);
            for at in (1300..=2200).step_by(100) {
                check!(owner.ingest_ignition_demo([0.0; 4], at));
            }
            check!(owner.snapshot().warning_eligibility(index, 2200).cleared);
        }

        Ok(())
    }

    /// Returns success when delayed captures preserve continuous support without reviving stale siblings.
    ///
    /// # Errors
    ///
    /// Reports a rejected sample, broken capture continuity or revived sibling after a gap.
    #[test]
    fn delayed_typed_capture_preserves_contiguous_support_without_reviving_siblings() -> Result<(), String> {
        use dashboard_core::ignition::IgnitionSample;
        use dashboard_core::samples::Source;
        let mut candidate = config(false)?.config().clone();
        candidate.widgets.first_mut().checked()?.warning.on_ms = 500;
        candidate.widgets.first_mut().checked()?.warning.trigger = -2.0;
        candidate.widgets.first_mut().checked()?.warning.clear = -1.0;
        let config = validate(candidate).checked()?;
        let index = RuleIndex::new(0).checked()?;
        for degrees in [-3.0, -1.5] {
            let mut owner = AcquisitionModel::demo_configured(&config);
            check!(owner.ingest_ignition_demo([-3.0, -3.0, 0.0, 0.0], 0));
            let sample = IgnitionSample {
                cylinder: Cylinder::One,
                degrees,
                received_at_ms: 500,
                sequence: 2,
                source: Source::Demo,
            };
            owner.ingest_ignition(sample, 1000).checked()?;
            check_eq!(owner.snapshot().rule_status_at(index, 1000), Status::Active);
            check_eq!(owner.snapshot().ignition_warning_mask_at(index, 1000), 1);
            owner
                .ingest_ignition(
                    IgnitionSample {
                        cylinder: Cylinder::Two,
                        degrees: -1.5,
                        received_at_ms: 1000,
                        ..sample
                    },
                    1000,
                )
                .checked()?;
            check_eq!(owner.snapshot().ignition_warning_mask_at(index, 1000), 1);

            let mut observed_gap = AcquisitionModel::demo_configured(&config);
            check!(observed_gap.ingest_ignition_demo([-3.0; 4], 0));
            observed_gap.tick(501);
            observed_gap.ingest_ignition(sample, 1000).checked()?;
            check!(observed_gap.snapshot().rule_status_at(index, 1000) != Status::Active);
        }

        Ok(())
    }

    /// Returns success when all four members share one intact maximum-length message within storage limits.
    ///
    /// # Errors
    ///
    /// Reports a missing group, changed message or membership, or an unexpected popup storage size.
    #[test]
    fn cylinder_popup_keeps_one_message_and_four_explicit_members() -> Result<(), String> {
        let mut candidate = config(false)?.config().clone();
        candidate.widgets.first_mut().checked()?.advanced.ignition_warning = IgnitionWarningPresentation::CylinderLines;
        candidate.widgets.first_mut().checked()?.warning.message = "ABCDEFGHIJKLMNOPQRST".try_into().checked()?;
        let config = validate(candidate).checked()?;
        let mut owner = AcquisitionModel::demo_configured(&config);
        for at in [0, 100] {
            check!(owner.ingest_ignition_demo([-1.0; 4], at));
        }
        let page = WarningPager::new()
            .select(&config, &owner.snapshot(), 1, 100, true)
            .checked()?;
        check_eq!(page.cylinder_mask(), 0b1111);
        check_eq!(page.lines().len(), 1);
        check_eq!(page.lines().first().checked()?.as_str(), "ABCDEFGHIJKLMNOPQRST");
        check_eq!(page.rules(), 1);
        check_eq!(size_of::<WarningPage>(), 88);
        check!(size_of::<Option<Overlay>>() <= 96);

        Ok(())
    }

    /// Returns success when the cylinder group occupies its own page between two three-row warning pages.
    ///
    /// # Errors
    ///
    /// Reports a fixture, timing, page order, overlay phase, membership or presentation identity mismatch.
    #[test]
    fn list_three_gives_cylinder_group_its_own_page_and_retains_ordinary_rows() -> Result<(), String> {
        use dashboard_config::{Channel, WarningMode, default_widget};
        let mut candidate = config(false)?.config().clone();
        candidate.widgets.clear();
        candidate.warnings.mode = WarningMode::ListThree;
        for index in 0..7_u8 {
            let placement = Placement {
                column: index.strict_rem(4),
                row: index.strict_div(4),
                span: Span::OneByOne,
            };
            let mut widget = if index == 3 {
                default_ignition_widget(u16::from(index).strict_add(1), 1, placement)
            } else {
                default_widget(Channel::Boost, u16::from(index).strict_add(1), 1, placement)
            };
            widget.warning.enabled = true;
            widget.warning.on_ms = 100;
            widget.warning.off_ms = 100;
            if index == 3 {
                widget.advanced.ignition_warning = IgnitionWarningPresentation::CylinderLines;
            } else {
                widget.warning.trigger = 1.5;
                widget.warning.clear = 1.0;
            }
            candidate.widgets.push(widget).checked()?;
        }
        let config = validate(candidate).checked()?;
        let period = u64::from(config.config().warnings.page_ms);
        let mut owner = AcquisitionModel::demo_configured(&config);
        let mut pager = WarningPager::new();
        let mut selected = Vec::new();
        let end_ms = 100_u64.checked_add(period.checked_mul(2).checked()?).checked()?;
        for at in (0..=end_ms).step_by(100) {
            check!(owner.ingest_batch([2.0, 90.0, 95.0, 80.0, 30.0, 700.0, 13.8, 1.0], at));
            check!(owner.ingest_ignition_demo([-1.0; 4], at));
            if at >= 100 && at.strict_sub(100).is_multiple_of(period) {
                selected.push(pager.select(&config, &owner.snapshot(), 1, at, true).checked()?);
            }
        }
        check_eq!(selected.len(), 3);
        let [first, group, last]: [_; 3] = selected.as_slice().try_into().checked()?;
        for page in &selected {
            let overlay = Overlay::warnings(*page);
            check_eq!(overlay.warning_phase(), Some(true));
            check_eq!(matches!(overlay, Overlay::SingleWarning(_)), page.number() == 2);
            let snapshot = owner.snapshot();
            let presented = PresentedScene::capture(&config, &snapshot, Page::Dashboard, 1, Some(overlay), end_ms);
            check_eq!(presented.warning.rules, page.rules());
            check_eq!(presented.warning.event_serial, snapshot.warning_event_serial());
        }
        check_eq!(
            (first.number(), first.total(), first.rules(), first.lines().len()),
            (1, 3, 0b111, 3)
        );
        check_eq!(
            (group.number(), group.total(), group.rules(), group.cylinder_mask()),
            (2, 3, 0b1000, 15)
        );
        check_eq!(
            (last.number(), last.total(), last.rules(), last.lines().len()),
            (3, 3, 0b111_0000, 3)
        );

        Ok(())
    }

    /// Returns success when both native layouts paint exactly the centered 216 by 136 popup and nothing outside.
    ///
    /// # Errors
    ///
    /// Reports a fixture error, renderer mismatch or changed pixel coverage inside or outside the popup.
    #[test]
    fn maximum_cylinder_popup_is_clipped_in_both_native_shapes() -> Result<(), String> {
        use dashboard_core::display::{FrameBuffer, St7789Renderer};
        let mut candidate = config(false)?.config().clone();
        candidate.widgets.first_mut().checked()?.advanced.ignition_warning = IgnitionWarningPresentation::CylinderLines;
        candidate.widgets.first_mut().checked()?.warning.message = "ABCDEFGHIJKLMNOPQRST".try_into().checked()?;
        let config = validate(candidate).checked()?;
        let mut owner = AcquisitionModel::demo_configured(&config);
        for at in [0, 100] {
            check!(owner.ingest_ignition_demo([-1.0; 4], at));
        }
        let page = WarningPager::new()
            .select(&config, &owner.snapshot(), 1, 100, true)
            .checked()?;
        for geometry in [
            dashboard_config::Geometry::Landscape,
            dashboard_config::Geometry::Portrait,
        ] {
            let mut frame = Box::new(FrameBuffer::new());
            frame.fill(0xA5);
            draw_warning_page(&mut St7789Renderer::with_geometry(&mut frame, geometry), page);
            let mut captured = Box::new(FrameBuffer::new());
            captured.fill(0xA5);
            let overlay = Overlay::warnings(page);
            overlay.draw(&mut St7789Renderer::with_geometry(&mut captured, geometry));
            check!(captured.iter().eq(frame.iter()));
            let width = usize::from(geometry.width());
            let height = usize::from(geometry.height());
            let center_x = width.midpoint(0);
            let center_y = height.midpoint(0);
            let horizontal = center_x.checked_sub(108).checked()?..center_x.checked_add(108).checked()?;
            let vertical = center_y.checked_sub(68).checked()?..center_y.checked_add(68).checked()?;
            let mut painted = 0_usize;
            let row_bytes = width.checked_mul(2).checked()?;
            check_eq!(frame.len(), row_bytes.checked_mul(height).checked()?);
            for (row_index, row) in frame.chunks_exact(row_bytes).enumerate() {
                let (pixels, remainder) = row.as_chunks::<2>();
                check!(remainder.is_empty());
                for (column, &pixel) in pixels.iter().enumerate() {
                    if horizontal.contains(&column) && vertical.contains(&row_index) {
                        painted = painted.checked_add(usize::from(pixel != [0xA5, 0xA5])).checked()?;
                    } else {
                        check_eq!(pixel, [0xA5, 0xA5], "outside popup at {column}, {row_index}");
                    }
                }
            }
            check_eq!(painted, 216 * 136);
        }

        Ok(())
    }
}
